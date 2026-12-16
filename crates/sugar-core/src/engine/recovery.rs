//! Local exits, unknown screens, and recovery attempts. An intentional
//! player pause is never cleared by a frame that happens to look healthy.
use super::*;

const WATCHDOG_MS: u64 = 180_000;
const UNKNOWN_SAFE_POINT: LogicalPoint = LogicalPoint::new(640, 30);
const STORY_UNKNOWN_SETTLE_MS: u64 = 3_000;
const QUIET_GAP_MS: u64 = 3_000;
const UNKNOWN_STAGES: [u64; 4] = [10_000, 15_000, 25_000, 35_000];
const ROUND_RESTART_WINDOW_MS: u64 = 12_000;
const RECOVERY_BACKOFF_MS: [u64; 3] = [15_000, 60_000, 180_000];
const EXIT_WAIT_MS: u64 = 8_000;

impl Engine {
    pub(super) fn play_resumed_before_escape(&self, frame: FrameSnapshot) -> bool {
        let RoundRestart::Escaping {
            stalled: Some(stalled),
            ..
        } = self.round_restart
        else {
            return false;
        };
        // Multi-stage events keep their page id. Only a confirmed change of
        // choices counts here, never background motion or a missing board.
        let advanced = match stalled {
            Stall::Loop(sides) => !sides.contains(&frame.page),
            Stall::Page(origin) => {
                origin.page != frame.page
                    || frame.page == PageId::Event && origin.board_changed(frame.key())
            }
        };
        advanced
            && frame.indicates_run()
            && frame.page != PageId::Escape
            && !frame.is_interrupt()
            && !frame.flags.blank_flash
            && !frame.flags.startup_season_observation
    }

    pub(super) fn resolve_hold(&mut self, frame: FrameSnapshot, reason: PauseReason) -> EngineStep {
        // Only a recoverable action failure may try Back. A deliberate stop
        // (including a player's goal or manual handoff) must never touch the game.
        if matches!(
            reason,
            PauseReason::ActionNeedsUser | PauseReason::UnknownInDebug
        ) && self.config.mode == RunMode::Formal
            && self.config.watchdog == Watchdog::Recover
        {
            self.exit_screen(frame)
        } else {
            self.hold(reason)
        }
    }

    pub(super) fn recovery_input(&mut self, action: ActionTag, input: InputCommand) -> EngineStep {
        let Some(attempt) = self.next_attempt() else {
            return self.hold(PauseReason::CounterExhausted);
        };
        EngineStep::Act(ActionIntent {
            attempt,
            action,
            input,
            visit: self.visit,
            transaction: None,
        })
    }

    pub(super) fn exit_screen(&mut self, frame: FrameSnapshot) -> EngineStep {
        if self.task != crate::combat::TaskMode::Farm {
            return self.hold(PauseReason::BattleTakeover);
        }
        self.exit_attempt = Some((frame.key(), self.now.saturating_add(EXIT_WAIT_MS)));
        self.recovery_input(ActionTag::RecoveryBack, InputCommand::Back)
    }

    pub(super) fn unknown(&mut self, frame: FrameSnapshot) -> EngineStep {
        self.candidate = None;
        let since = *self.unknown_since.get_or_insert(self.now);
        if self.task != crate::combat::TaskMode::Farm {
            // No wake-up tap, Escape or ADB fallback inside an unverified sortie.
            return if self.now.saturating_sub(since) >= 18_000 {
                self.hold(PauseReason::BattleTakeover)
            } else {
                EngineStep::Wait(WaitReason::Unknown)
            };
        }
        // A flash selection can lead straight to an unclassified results overlay.
        // Its expired, non-transactional input must not own the unknown-screen recovery.
        if frame.page == PageId::Unknown
            && self.pending.as_ref().is_some_and(|p| {
                p.action == ActionTag::FlashEffectChoose
                    && p.transaction.is_none()
                    && p.delivery != DeliveryState::AwaitingReport
                    && p.deadline.elapsed(self.now)
            })
        {
            self.pending = None;
        }
        if self.pending.as_ref().is_some_and(|p| {
            // An unrecognized transition is neither a receipt nor another
            // assignment. The first confirmed page still has to prove the result.
            p.transaction.is_some()
                && p.deadline.elapsed(self.now)
                && !p.awaiting_direct_assignment(self.now)
        }) && let Some(pending) = self.pending.take()
        {
            self.release_input(pending, true);
        }
        if self.config.mode == RunMode::Formal
            && matches!(self.config.watchdog, Watchdog::Recover | Watchdog::Pause)
            && frame.page == PageId::Unknown
            && frame.motion.is_some()
            && self.now.saturating_sub(since) >= UNKNOWN_RESTART_MS
        {
            return self.recover(Recovery::StaticUnknown);
        }
        let in_battle = self.current.is_some_and(|key| key.page == PageId::Battle);
        if self.watchdog_due(
            if in_battle { since } else { self.last_progress },
            frame.flags.blank_flash,
        ) {
            return self.watchdog();
        }
        if self.config.mode == RunMode::Debug
            && !in_battle
            && !frame.flags.blank_flash
            && self.now.saturating_sub(since) >= 6000
            && !self.has_actions()
        {
            return self.hold(PauseReason::UnknownInDebug);
        }
        if self.config.mode == RunMode::Debug
            || self.config.watchdog == Watchdog::Pause
            || frame.page != PageId::Unknown
            || frame.flags.overlay_incomplete
            || frame.flags.network_retry
            || frame.flags.blank_flash
        {
            self.quiet = None;
            return EngineStep::Wait(WaitReason::Unknown);
        }
        if frame.flags.route_survey_exit
            && self
                .current
                .is_some_and(|key| key.page == PageId::ExpandedMap)
            && !self.has_actions()
        {
            return self.recovery_input(ActionTag::RecoveryBack, InputCommand::Back);
        }
        let Some(sample) = frame.motion else {
            self.quiet = None;
            return EngineStep::Wait(WaitReason::Unknown);
        };
        if frame.quality == FrameQuality::Unknown
            && !self.has_actions()
            && let Some(wake) = self.startup_wake
            && self.now >= wake.at_ms
        {
            // A refused or swallowed tap doesn't reveal the home controls. Wait for
            // a fresh frame before retrying, with a separate startup-only budget.
            self.startup_wake = (wake.remaining > 1).then(|| StartupWake {
                at_ms: self.now.saturating_add(STARTUP_WAKE_MS),
                remaining: wake.remaining - 1,
            });
            return self.recovery_input(
                ActionTag::UnknownSafeTap,
                InputCommand::Tap(UNKNOWN_SAFE_POINT),
            );
        }
        let follows_story = self.current.is_some_and(FrameKey::story_arrow)
            && self
                .retries
                .get(&(self.visit, ActionTag::StoryContinue))
                .is_some_and(|retry| retry.sends > 0);
        let story_can_release = follows_story
            && self.same_page_dispatch.is_none()
            && self.suspended.is_empty()
            && self.pending.as_ref().is_none_or(|pending| {
                matches!(
                    pending.action,
                    ActionTag::StoryContinue | ActionTag::StorySafeTap
                ) && pending.transaction.is_none()
                    && pending.delivery == DeliveryState::Sent
                    && pending.deadline.elapsed(self.now)
            });
        if self
            .quiet
            .is_none_or(|q| q.sample != sample || self.now.saturating_sub(q.last) > QUIET_GAP_MS)
        {
            self.quiet = Some(QuietScreen {
                sample,
                since: self.now,
                last: self.now,
                stage: UnknownStage::Clear,
            });
            return EngineStep::Wait(WaitReason::Unknown);
        }
        let Some(quiet) = &mut self.quiet else {
            unreachable!()
        };
        quiet.last = self.now;
        if story_can_release
            && frame.quality == FrameQuality::Unknown
            && self.story_unknown_tapped != Some(self.visit)
            && self.now.saturating_sub(quiet.since) >= STORY_UNKNOWN_SETTLE_MS
        {
            self.story_unknown_tapped = Some(self.visit);
            self.pending = None;
            quiet.stage = UnknownStage::Back;
            return self.recovery_input(
                ActionTag::UnknownSafeTap,
                InputCommand::Tap(UNKNOWN_SAFE_POINT),
            );
        }
        if self.now.saturating_sub(quiet.since) < UNKNOWN_STAGES[quiet.stage.index()] {
            return EngineStep::Wait(WaitReason::Unknown);
        }
        match quiet.stage {
            UnknownStage::Clear => {
                quiet.stage = UnknownStage::FirstTap;
                Self::recheck(Recovery::ClearRecognition)
            }
            UnknownStage::FirstTap | UnknownStage::SecondTap => {
                quiet.stage = if matches!(quiet.stage, UnknownStage::FirstTap) {
                    UnknownStage::SecondTap
                } else {
                    UnknownStage::Back
                };
                if !self.in_run || self.has_actions() || follows_story {
                    return EngineStep::Wait(WaitReason::Unknown);
                }
                self.recovery_input(
                    ActionTag::UnknownSafeTap,
                    InputCommand::Tap(UNKNOWN_SAFE_POINT),
                )
            }
            UnknownStage::Back => {
                quiet.stage = UnknownStage::Finished;
                if self.in_run && !self.has_actions() {
                    self.recovery_input(ActionTag::RecoveryBack, InputCommand::Back)
                } else {
                    EngineStep::Wait(WaitReason::Unknown)
                }
            }
            UnknownStage::Finished => EngineStep::Wait(WaitReason::Unknown),
        }
    }

    pub(super) fn watchdog_due(&self, since: u64, blank_flash: bool) -> bool {
        (matches!(self.config.watchdog, Watchdog::Recover | Watchdog::Pause)
            || self.config.mode == RunMode::Debug && blank_flash)
            && self.now.saturating_sub(since) >= WATCHDOG_MS
    }

    pub(super) fn watchdog(&mut self) -> EngineStep {
        if self.config.mode == RunMode::Debug {
            return self.hold(PauseReason::StalledInDebug);
        }
        self.recover(Recovery::Watchdog)
    }

    pub(super) fn recheck(reason: Recovery) -> EngineStep {
        EngineStep::Recover(RecoveryIntent {
            reason,
            ticket: None,
        })
    }

    pub(super) fn recover(&mut self, reason: Recovery) -> EngineStep {
        if self.task != crate::combat::TaskMode::Farm {
            return self.hold(PauseReason::BattleTakeover);
        }
        if self.config.watchdog == Watchdog::Pause {
            return self.hold(PauseReason::ActionNeedsUser);
        }
        if self.restarting_round() {
            self.round_restart = RoundRestart::Escalated;
        }
        self.page_loop = PageLoop::default();
        if self.config.mode == RunMode::Formal
            && reason == Recovery::Watchdog
            && let Some(page) = self.business_page().filter(|page| *page != PageId::Login)
        {
            if self.recovery_origin != Some(page) {
                self.recovery_origin = Some(page);
                self.recovery_attempts = 0;
            } else if self.recovery_attempts >= 2 {
                return self.hold(PauseReason::RecoveryExhausted);
            }
        }
        if self.config.mode == RunMode::Debug
            && (self.recovery_failures >= 3 || self.recovery_attempts >= 2)
        {
            return self.hold(PauseReason::RecoveryExhausted);
        }
        let Some(ticket) = self.next_attempt() else {
            return self.hold(PauseReason::CounterExhausted);
        };
        if let Some(pending) = self.pending.take() {
            self.expire_result(&pending);
        }
        self.same_page_dispatch = None;
        self.not_before_ms = 0;
        for pending in std::mem::take(&mut self.suspended) {
            self.expire_result(&pending);
        }
        self.clear_results();
        self.retries.clear();
        self.quarantined.clear();
        self.current = None;
        self.business = None;
        self.candidate = None;
        self.quiet = None;
        self.exit_attempt = None;
        self.recovery = Some(RecoveryAttempt::Dispatch {
            ticket,
            expires: self.now.saturating_add(RECOVERY_TIMEOUT_MS),
        });
        EngineStep::Recover(RecoveryIntent {
            reason,
            ticket: Some(ticket),
        })
    }

    pub(super) fn recovering_frame(&mut self, frame: FrameSnapshot) -> Option<EngineStep> {
        use RecoveryAttempt::*;
        let state = self.recovery?;
        if let Dispatch { ticket, expires } = state {
            return Some(if self.now >= expires {
                self.finish_recovery(ticket, false)
            } else {
                EngineStep::Wait(WaitReason::Recovering)
            });
        }
        // Launch dialogs may be dismissed without extending startup. Keep the
        // candidate so confirm_page can validate the second frame as usual.
        if let Starting { until } = state
            && self.now < until
            && frame.is_complete()
            && !frame.flags.startup_season_observation
            && (frame.page == PageId::Announcement
                || frame.page == PageId::NetworkDialog && frame.is_reconnect())
        {
            return None;
        }
        // A confirmed game screen wins at both deadlines, including late launches.
        let playable =
            frame.is_complete() && !frame.is_interrupt() && !frame.flags.startup_season_observation;
        if playable && self.candidate == Some(frame.key()) {
            self.recovery = None;
            return None;
        }
        self.candidate = playable.then(|| frame.key());
        Some(match state {
            BackingOff { until } if self.now < until => {
                EngineStep::Wait(WaitReason::BackoffUntil(until))
            }
            Starting { until } if self.now < until => EngineStep::Wait(if playable {
                WaitReason::Confirming
            } else {
                WaitReason::Recovering
            }),
            Starting { .. } if self.config.mode == RunMode::Formal => {
                self.schedule_recovery_retry()
            }
            _ => self.recover(Recovery::Watchdog),
        })
    }

    pub(super) fn finish_recovery(&mut self, ticket: AttemptId, success: bool) -> EngineStep {
        if !matches!(self.recovery,Some(RecoveryAttempt::Dispatch {ticket:id,..}) if id==ticket) {
            return EngineStep::Wait(WaitReason::StaleInput);
        }
        self.candidate = None;
        if success {
            self.recovery_attempts = self.recovery_attempts.saturating_add(1);
            self.recovery = Some(RecoveryAttempt::Starting {
                until: self.now.saturating_add(WATCHDOG_MS),
            });
            // Startup dialogs share that deadline, not the stall that caused the restart.
            self.last_progress = self.now;
            self.in_run = false;
            self.unknown_since = Some(self.now);
            return EngineStep::Wait(WaitReason::Confirming);
        }
        self.schedule_recovery_retry()
    }

    /// Switch a watchdog recovery from an external restart to in-game navigation.
    pub(crate) fn begin_round_restart(
        &mut self,
        ticket: AttemptId,
        back_on_unknown: bool,
        stalled: Option<FrameSnapshot>,
    ) -> Option<EngineStep> {
        if self.config.mode != RunMode::Formal
            || !self.in_run
            || self.round_restart != RoundRestart::Available
            || !matches!(self.recovery, Some(RecoveryAttempt::Dispatch { ticket: id, .. }) if id == ticket)
        {
            return None;
        }
        self.recovery = None;
        self.round_restart = RoundRestart::Escaping {
            until: self.now.saturating_add(ROUND_RESTART_WINDOW_MS),
            stalled: stalled.map(|frame| {
                // Diagnostics may consume the evidence before the next frame.
                match self
                    .repeated_page_loop
                    .filter(|e| e.current_sequence == frame.sequence)
                {
                    Some(e) => Stall::Loop(e.pages),
                    None => Stall::Page(frame.key()),
                }
            }),
        };
        self.unknown_since = None;
        self.note_progress();
        Some(if back_on_unknown {
            self.recovery_input(ActionTag::RecoveryBack, InputCommand::Back)
        } else {
            Self::recheck(Recovery::ClearRecognition)
        })
    }

    pub(super) fn round_restart_expired(&self) -> bool {
        matches!(self.round_restart, RoundRestart::Escaping { until, .. } if self.now >= until)
    }

    fn schedule_recovery_retry(&mut self) -> EngineStep {
        self.candidate = None;
        self.recovery_failures = self.recovery_failures.saturating_add(1);
        if self.config.mode == RunMode::Debug && self.recovery_failures >= 3 {
            return self.hold(PauseReason::RecoveryExhausted);
        }
        let stage = usize::from(self.recovery_failures - 1).min(RECOVERY_BACKOFF_MS.len() - 1);
        let delay = if self.config.mode == RunMode::Debug {
            5_000
        } else {
            RECOVERY_BACKOFF_MS[stage]
        };
        let until = self.now.saturating_add(delay);
        self.recovery = Some(RecoveryAttempt::BackingOff { until });
        EngineStep::Wait(WaitReason::BackoffUntil(until))
    }
}
