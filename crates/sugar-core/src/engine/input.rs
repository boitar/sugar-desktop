//! Dispatch and resolve the action that currently owns input.
//! The confirmed visit and the action tag own its retry budget.
use super::*;

const RESULT_WINDOW_MS: u64 = 10_000;

// This is the result of comparing one input to one confirmed frame, never stored.
enum Feedback {
    Pending,
    Suspend,
    Superseded,
    Advanced,
    ReleaseReceipt,
    Collected(ReceiptEvidence),
}

impl Pending {
    fn feedback(&self, frame: FrameSnapshot, changed: bool, now: u64) -> Feedback {
        let departed = !self.origin.same_screen(frame.key());
        if self.completion == Completion::Receipt {
            if let Some(token) = self.receipt().filter(|&id| frame.receipt == Some(id)) {
                return Feedback::Collected(token);
            }
            return if departed || changed || self.deadline.elapsed(now) {
                Feedback::ReleaseReceipt
            } else {
                Feedback::Pending
            };
        }
        if self.settlement_interrupted && frame.page == PageId::Settlement
            || self.action == ActionTag::SafetyRest && frame.flags.rest_finished
        {
            return Feedback::Advanced;
        }
        if departed {
            // An unrelated overlay suspends the old input. A business page
            // can take over even if it was not the anticipated destination.
            if !frame.is_interrupt() {
                return Feedback::Superseded;
            }
            let linked = match self.completion {
                Completion::Page(page) => frame.page == page,
                Completion::OneOf(pages) => pages.contains(&frame.page),
                Completion::DepartedOr(pages) => {
                    !frame.flags.network_retry && pages.contains(&frame.page)
                }
                _ => false,
            };
            let preview = self.action.policy().interrupt == InterruptPolicy::RetireOnPreview
                && frame.page == PageId::CardDetail
                && matches!(self.origin.page, PageId::FlashList | PageId::CopyList)
                && matches!(frame.subtype, None | Some(2));
            return if linked || preview {
                Feedback::Superseded
            } else {
                Feedback::Suspend
            };
        }
        if changed {
            if matches!(
                self.completion,
                Completion::Advanced | Completion::BoardChanged
            ) {
                return Feedback::Advanced;
            }
            // A boss highlight can finish selection, never a sent confirmation.
            let confirming_boss = self.action == ActionTag::BossSelect
                && matches!(self.completion, Completion::OneOf(_))
                && self.delivery == DeliveryState::Sent
                && !self.deadline.elapsed(now);
            if self.action.policy().lock_instance && !confirming_boss {
                return Feedback::Superseded;
            }
        }
        Feedback::Pending
    }
}

impl Engine {
    pub(super) fn delivery(&mut self, id: AttemptId, report: DeliveryReport) -> EngineStep {
        self.page_loop.delivery(id, report);
        if let Some(guard) = &mut self.crystal
            && guard.cancel_attempt == Some(id)
        {
            guard.cancel_attempt = None;
            if report == DeliveryReport::NotSent {
                guard.cancels = guard.cancels.saturating_sub(1);
            }
            guard.blocked_before_send = report == DeliveryReport::NotSent;
            return self.paused.map_or(
                EngineStep::Wait(WaitReason::AwaitingEvidence),
                EngineStep::HoldForUser,
            );
        }
        if self
            .same_page_dispatch
            .is_some_and(|(attempt, _)| attempt == id)
        {
            self.same_page_dispatch = None;
            if report != DeliveryReport::NotSent {
                self.cool_after_input();
            }
            return self
                .paused
                .map_or(EngineStep::Wait(WaitReason::Idle), EngineStep::HoldForUser);
        }
        let awaiting = |p: &Pending| p.attempt == id && p.delivery == DeliveryState::AwaitingReport;
        if report == DeliveryReport::NotSent {
            let state = if self.pending.as_ref().is_some_and(awaiting) {
                self.pending.take()
            } else if let Some(i) = self.suspended.iter().position(awaiting) {
                Some(self.suspended.remove(i))
            } else {
                self.observing
                    .iter()
                    .position(awaiting)
                    .map(|i| self.observing.remove(i))
            };
            if let Some(state) = state {
                if let Some(receipt) = state.receipt() {
                    self.spent.remove(&receipt.transaction);
                    self.quarantined.remove(&(state.visit, state.action));
                }
                if let Some(record) = self.retries.get_mut(&(state.visit, state.action)) {
                    record.sends = record.sends.saturating_sub(1);
                    record.fallback_ready = false;
                }
            }
        } else {
            let pending = self
                .pending
                .iter_mut()
                .chain(self.suspended.iter_mut())
                .chain(self.observing.iter_mut())
                .find(|p| awaiting(p));
            if let Some(pending) = pending {
                pending.delivery = if report == DeliveryReport::Sent {
                    if pending.action == ActionTag::NightmareConfirm
                        && self
                            .retries
                            .get(&(pending.visit, pending.action))
                            .is_some_and(|r| r.sends == 1)
                    {
                        pending.nightmare_retry_at = Some(self.now.saturating_add(1200));
                    }
                    DeliveryState::Sent
                } else {
                    DeliveryState::Uncertain
                };
                // A refused retry never took the place of the original receipt.
                // Match the assignment commit, which also runs on delivery.
                if pending.action == ActionTag::FreeRewardConfirm {
                    let visit = pending.visit;
                    self.observing.retain(|p| {
                        p.action != ActionTag::FreeRewardConfirm
                            || p.visit != visit
                            || p.attempt == id
                    });
                }
            }
        }
        self.paused.map_or(
            EngineStep::Wait(WaitReason::AwaitingEvidence),
            EngineStep::HoldForUser,
        )
    }

    pub(super) fn cool_after_input(&mut self) {
        self.not_before_ms = self
            .now
            .saturating_add(500 + 100 * u64::from(self.config.delay_multiplier));
    }

    fn begin_board(&mut self, frame: FrameSnapshot) -> bool {
        if !self.allocate_visit() {
            return false;
        }
        if !frame.is_interrupt() {
            self.business = Some((frame.key(), self.visit));
        }
        true
    }

    pub(super) fn advance(
        &mut self,
        frame: FrameSnapshot,
        evidence: Option<&RewardReadback>,
    ) -> Option<EngineStep> {
        let key = frame.key();
        if is_settlement_interrupt(frame.page) && !frame.flags.network_retry {
            for pending in self.pending.iter_mut().chain(self.suspended.iter_mut()) {
                if pending.action.policy().interrupt == InterruptPolicy::Settlement
                    && pending.origin.page == PageId::Settlement
                {
                    pending.settlement_interrupted = true;
                }
            }
        }
        loop {
            if self.pending.is_none()
                && self
                    .suspended
                    .last()
                    .is_some_and(|p| !frame.is_interrupt() || p.origin.same_screen(key))
            {
                self.pending = self.suspended.pop();
                if let Some(pending) = &mut self.pending {
                    pending.deadline.resume(self.now);
                }
            }
            let mut pending = self.pending.take()?;

            let changed = pending.origin.board_changed(key);
            let new_board = changed && pending.action.policy().lock_instance;
            let collected = match pending.feedback(frame, changed, self.now) {
                Feedback::Pending => {
                    if let Some(step) = self.wait_or_retry(pending, frame) {
                        return Some(step);
                    }
                    continue;
                }
                Feedback::Suspend => {
                    pending.deadline.freeze(self.now);
                    self.suspended.push(pending);
                    return None;
                }
                Feedback::Collected(token) => Some(token),
                Feedback::ReleaseReceipt => {
                    let on_origin = pending.origin.same_screen(key) && !changed;
                    if let Some(step) = self.release_receipt(pending, frame, evidence, on_origin) {
                        return Some(step);
                    }
                    None
                }
                Feedback::Superseded => None,
                Feedback::Advanced => {
                    if pending.settlement_interrupted {
                        self.retire_retry(pending.visit, pending.action);
                    }
                    if new_board || pending.action == ActionTag::SafetyRest {
                        self.note_progress();
                    }
                    None
                }
            };
            if new_board && !self.begin_board(frame) {
                return Some(self.hold(PauseReason::CounterExhausted));
            }
            if let Some(token) = collected {
                self.note_progress();
                return Some(EngineStep::Collected(token));
            }
        }
    }

    fn wait_or_retry(&mut self, pending: Pending, frame: FrameSnapshot) -> Option<EngineStep> {
        if !pending.deadline.elapsed(self.now)
            && pending.nightmare_retry_at.is_none_or(|at| self.now < at)
        {
            let waiting = if pending.delivery == DeliveryState::AwaitingReport {
                WaitReason::AwaitingDelivery
            } else {
                WaitReason::AwaitingEvidence
            };
            self.pending = Some(pending);
            if self.watchdog_due(self.last_progress, frame.flags.blank_flash) {
                return Some(self.watchdog());
            }
            return Some(EngineStep::Wait(waiting));
        }

        let policy = pending.action.policy();
        let ledger = self
            .retries
            .entry((pending.visit, pending.action))
            .or_default();
        let uncertain = pending.delivery != DeliveryState::Sent;
        if pending.action == ActionTag::CloseInterrupt
            && ledger.exhausted(policy.retry)
            && self.config.watchdog == Watchdog::Recover
        {
            return Some(self.watchdog());
        }
        match policy.retry {
            RetryPolicy::Navigation { backoff_ms, .. } if ledger.exhausted(policy.retry) => {
                ledger.ready_at = self.now.saturating_add(backoff_ms);
            }
            // Only repeat actions whose rule rechecks the current button and target.
            RetryPolicy::Limited(limit)
                if uncertain
                    && !matches!(
                        (pending.action, pending.completion),
                        (
                            ActionTag::CloseNotice
                                | ActionTag::ExplorationResultContinue
                                | ActionTag::MemoryConfirm,
                            _
                        ) | (ActionTag::DesireConfirm, Completion::Advanced)
                    ) =>
            {
                ledger.sends = u32::from(limit) + 1;
                return Some(Self::recheck(Recovery::RecheckFrame));
            }
            _ => {}
        }

        if ledger.exhausted(policy.retry) {
            if self.config.mode == RunMode::Debug {
                return Some(self.hold(PauseReason::ActionNeedsUser));
            }
            if pending.action == ActionTag::StoryContinue {
                // A timeout after a sent arrow enables the alternate tap on the next
                // observation. Uncertain delivery above only requests a fresh frame.
                ledger.fallback_ready = true;
                return Some(EngineStep::Wait(WaitReason::Idle));
            }
        }
        None
    }

    pub(super) fn propose(&mut self, frame: FrameSnapshot, mut spec: ActionSpec) -> EngineStep {
        let policy = spec.policy();
        if spec.tag == ActionTag::UnknownSafeTap {
            return EngineStep::Wait(WaitReason::BlockedTransaction);
        }
        if policy.interrupt == InterruptPolicy::Dismiss && !policy.dismiss_on.contains(&frame.page)
            || policy.interrupt == InterruptPolicy::Settlement && frame.page != PageId::Settlement
        {
            return EngineStep::Wait(WaitReason::Idle);
        }
        if self.has_actions()
            && !(frame.is_interrupt() && policy.interrupt == InterruptPolicy::Dismiss)
        {
            return EngineStep::Wait(WaitReason::BlockedTransaction);
        }
        if spec.transaction.is_some_and(|id| self.spent.contains(&id)) {
            return EngineStep::Wait(WaitReason::Idle);
        }
        if spec.transaction.is_some() && self.quarantined.contains(&(self.visit, spec.tag)) {
            return self.exit_screen(frame);
        }
        if spec.completion == Completion::SamePage {
            let Some(attempt) = self.next_attempt() else {
                return self.hold(PauseReason::CounterExhausted);
            };
            self.same_page_dispatch = Some((attempt, self.now.saturating_add(policy.timeout_ms)));
            return EngineStep::Act(ActionIntent {
                attempt,
                action: spec.tag,
                input: spec.input,
                visit: self.visit,
                transaction: None,
            });
        }
        let state = self
            .retries
            .get(&(self.visit, spec.tag))
            .copied()
            .unwrap_or_default();
        // A checked hide box alone cannot prove the confirm button is still active.
        if spec.tag == ActionTag::NightmareConfirm
            && state.sends > 0
            && !frame.flags.nightmare_retry_ready
        {
            return EngineStep::Wait(WaitReason::Idle);
        }
        if self.now < state.ready_at {
            return EngineStep::Wait(WaitReason::BackoffUntil(state.ready_at));
        }

        let allowed = !state.exhausted(policy.retry)
            || match policy.retry {
                RetryPolicy::Never => spec.transaction.is_some(),
                RetryPolicy::Limited(_) => false,
                RetryPolicy::Navigation { .. } => self.config.mode == RunMode::Formal,
            };
        if !allowed {
            // The rule still wants the same button on the very last feedback frame.
            // Let it choose a different action only if that page is still present.
            if matches!(spec.tag, ActionTag::CodexEnter | ActionTag::DesireReturn) {
                self.retries
                    .entry((self.visit, spec.tag))
                    .or_default()
                    .fallback_ready = true;
            }
            // The current frame has passed the gateway again after the last tap's deadline.
            // Use the existing single Back and bounded exit check, never replay a purchase.
            if matches!(
                spec.tag,
                ActionTag::CloseNotice
                    | ActionTag::DismissModal
                    | ActionTag::DesireReceiptClose
                    | ActionTag::ExplorationResultContinue
                    | ActionTag::DesireLeave
                    | ActionTag::MemoryConfirm
                    | ActionTag::SimpleRewardConfirm
                    | ActionTag::RouteSelect
                    | ActionTag::TeamEnter
                    | ActionTag::CodexOpen
                    | ActionTag::CodexReplace
                    | ActionTag::BossSelect
            ) || (spec.tag == ActionTag::DesireConfirm
                && spec.completion == Completion::Advanced)
            {
                return self.resolve_hold(frame, PauseReason::ActionNeedsUser);
            }
            return EngineStep::Wait(WaitReason::Idle);
        }
        let Some(attempt) = self.next_attempt() else {
            return self.hold(PauseReason::CounterExhausted);
        };
        let transaction = self.start_transaction(&mut spec);
        self.retries
            .entry((self.visit, spec.tag))
            .or_default()
            .sends = state.sends.saturating_add(1);
        let intent = ActionIntent {
            attempt,
            action: spec.tag,
            input: spec.input.clone(),
            visit: self.visit,
            transaction: spec.transaction,
        };
        self.pending = Some(Pending {
            action: spec.tag,
            completion: spec.completion,
            origin: frame.key(),
            visit: self.visit,
            attempt,
            origin_sequence: frame.sequence,
            delivery: DeliveryState::AwaitingReport,
            deadline: Deadline::Running(self.now.saturating_add(policy.timeout_ms)),
            nightmare_retry_at: None,
            transaction,
            result_until: self.now.saturating_add(RESULT_WINDOW_MS),
            settlement_interrupted: false,
        });
        EngineStep::Act(intent)
    }

    pub(super) fn has_actions(&self) -> bool {
        self.pending.is_some() || self.same_page_dispatch.is_some() || !self.suspended.is_empty()
    }
}
