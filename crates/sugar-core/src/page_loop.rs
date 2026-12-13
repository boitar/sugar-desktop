use crate::{
    ActionIntent, ActionTag, AttemptId, DeliveryReport, FrameSnapshot, InputCommand, PageId,
    ReceiptPolicy, Rotation,
};
use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
};

// The observed skip/cancel cycle can take just under ten seconds per round trip.
const LOOP_WINDOW_MS: u64 = 25_000;
const PRIOR_ACTIONS: usize = 5;

pub(crate) fn dialog_fingerprint(frame: FrameSnapshot) -> u64 {
    let mut hash = DefaultHasher::new();
    (
        frame.page,
        frame.subtype,
        frame.motion.map(|motion| motion.0),
    )
        .hash(&mut hash);
    hash.finish()
}

/// Frame sequences from the two sides of a repeated navigation loop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PageLoopEvidence {
    pub prior_sequences: [u64; 2],
    pub current_sequence: u64,
    pub fingerprints: [u64; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Screen {
    page: PageId,
    subtype: Option<u16>,
    rotation: Option<Rotation>,
    fingerprint: u64,
}

impl Screen {
    fn from_frame(frame: FrameSnapshot) -> Option<Self> {
        let page = frame.page;
        if !frame.is_complete()
            || frame.flags.network_retry
            || frame.flags.blank_flash
            || frame.flags.crystal_spend.is_some()
            || matches!(page, PageId::Battle | PageId::Dice | PageId::Loading)
        {
            return None;
        }
        let fingerprint = frame.flags.loop_fingerprint.or_else(|| match page {
            PageId::Shop => None,
            PageId::Confirmation | PageId::NetworkDialog if frame.is_confirmation_dialog() => {
                Some(dialog_fingerprint(frame))
            }
            PageId::NetworkDialog => None,
            _ => frame
                .board
                .map(|board| board.0)
                .or(frame.motion.map(|motion| motion.0)),
        })?;
        Some(Self {
            page,
            subtype: frame.subtype,
            rotation: frame.rotation,
            fingerprint,
        })
    }
}

#[derive(Debug)]
struct Sample {
    screen: Screen,
    sequence: u64,
    action: ActionTag,
    input: InputCommand,
    at_ms: u64,
    has_receipt: bool,
}

impl Sample {
    fn cancels_dialog(&self) -> bool {
        matches!(
            self.screen.page,
            PageId::Confirmation | PageId::NetworkDialog
        ) && matches!(
            self.action,
            ActionTag::DismissModal
                | ActionTag::RemovalMemoryLimitCancel
                | ActionTag::ExtraRewardCancel
        ) && matches!(self.input, InputCommand::Tap(point) if point.0[0] < 640)
    }

    fn matches(&self, other: &Self) -> bool {
        self.screen == other.screen
            && self.action == other.action
            && match (&self.input, &other.input) {
                (InputCommand::Tap(a), InputCommand::Tap(b)) => {
                    a.0[0].abs_diff(b.0[0]) <= 4 && a.0[1].abs_diff(b.0[1]) <= 4
                }
                (InputCommand::Back, InputCommand::Back) => true,
                _ => false,
            }
    }
}

#[derive(Debug, Default)]
pub(crate) struct PageLoop {
    staged: Option<(AttemptId, Sample)>,
    sent: VecDeque<Sample>,
}

impl PageLoop {
    pub(crate) fn contains_sequence(&self, sequence: u64) -> bool {
        self.sent.iter().any(|sample| sample.sequence == sequence)
    }

    pub(crate) fn observe(&mut self, frame: FrameSnapshot) {
        let Some(screen) = Screen::from_frame(frame) else {
            *self = Self::default();
            return;
        };
        // A genuine third screen (or a different shelf/board) invalidates the pair.
        if let Some(last) = self.sent.back()
            && screen != last.screen
            && let Some(other) = self
                .sent
                .iter()
                .rev()
                .find(|item| item.screen != last.screen)
            && screen != other.screen
        {
            *self = Self::default();
        }
    }

    pub(crate) fn prepare(
        &mut self,
        frame: FrameSnapshot,
        now_ms: u64,
        intent: &ActionIntent,
    ) -> Option<PageLoopEvidence> {
        use ActionTag::{
            CrystalCancel, DiceCancel, DiceContinue, EscapeConfirm, EscapeMenu, HoldSwipe,
            Reconnect, RecoveryBack, Scroll, StorySafeTap, UnknownSafeTap,
        };
        let screen = Screen::from_frame(frame);
        let Some(screen) = screen.filter(|_| {
            matches!(intent.input, InputCommand::Tap(_) | InputCommand::Back)
                && !matches!(
                    intent.action,
                    CrystalCancel
                        | DiceCancel
                        | DiceContinue
                        | EscapeConfirm
                        | EscapeMenu
                        | HoldSwipe
                        | RecoveryBack
                        | Reconnect
                        | Scroll
                        | StorySafeTap
                        | UnknownSafeTap
                )
        }) else {
            *self = Self::default();
            return None;
        };
        let sample = Sample {
            screen,
            sequence: frame.sequence,
            action: intent.action,
            input: intent.input.clone(),
            at_ms: now_ms,
            has_receipt: intent.transaction.is_some()
                || intent.action.policy().receipt != ReceiptPolicy::None,
        };
        while self
            .sent
            .front()
            .is_some_and(|item| now_ms.saturating_sub(item.at_ms) > LOOP_WINDOW_MS)
        {
            self.sent.pop_front();
        }
        let evidence = (self.sent.len() == PRIOR_ACTIONS
            && !same_page(self.sent[0].screen, self.sent[1].screen)
            && ((!self.sent[0].has_receipt && !self.sent[1].has_receipt)
                || self.sent[0].cancels_dialog()
                || self.sent[1].cancels_dialog())
            && self.sent[0].matches(&self.sent[2])
            && self.sent[0].matches(&self.sent[4])
            && self.sent[1].matches(&self.sent[3])
            && self.sent[1].matches(&sample))
        .then(|| PageLoopEvidence {
            prior_sequences: [self.sent[3].sequence, self.sent[4].sequence],
            current_sequence: sample.sequence,
            fingerprints: [
                self.sent[3].screen.fingerprint,
                self.sent[4].screen.fingerprint,
            ],
        });
        if evidence.is_some() {
            *self = Self::default();
        } else {
            self.staged = Some((intent.attempt, sample));
        }
        evidence
    }

    pub(crate) fn delivery(&mut self, attempt: AttemptId, report: DeliveryReport) {
        if !self.staged.as_ref().is_some_and(|(id, _)| *id == attempt) {
            return;
        }
        let Some((_, sample)) = self
            .staged
            .take()
            .filter(|_| report == DeliveryReport::Sent)
        else {
            return;
        };
        if self.sent.back().is_some_and(|prior| prior.matches(&sample)) {
            self.sent.pop_back();
        }
        self.sent.push_back(sample);
        if self.sent.len() > PRIOR_ACTIONS {
            self.sent.pop_front();
        }
    }
}

fn same_page(first: Screen, second: Screen) -> bool {
    (first.page, first.subtype) == (second.page, second.subtype)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BoardFingerprint, LogicalPoint, MotionFingerprint, PageVisit, TransactionId};

    #[test]
    fn a_transactional_entry_is_counted_with_a_cancel_but_not_with_a_confirm() {
        for cancel in [false, true] {
            let mut detector = PageLoop::default();
            for seq in 1..=6 {
                let entry = seq % 2 == 1;
                let frame = if entry {
                    FrameSnapshot::known(seq, PageId::CodexSynthesis)
                        .with_board(BoardFingerprint(31))
                } else {
                    FrameSnapshot {
                        subtype: Some(1),
                        motion: Some(MotionFingerprint(22)),
                        ..FrameSnapshot::known(seq, PageId::NetworkDialog)
                    }
                };
                let intent = ActionIntent {
                    attempt: AttemptId(seq),
                    visit: PageVisit(seq),
                    transaction: entry.then_some(TransactionId(seq)),
                    action: if entry {
                        ActionTag::CodexSynthesis
                    } else {
                        ActionTag::DismissModal
                    },
                    input: InputCommand::Tap(if entry {
                        LogicalPoint::new(200, 665)
                    } else {
                        LogicalPoint::new(if cancel { 435 } else { 843 }, 496)
                    }),
                };
                detector.observe(frame);
                assert_eq!(
                    detector.prepare(frame, seq * 1500, &intent).is_some(),
                    cancel && seq == 6
                );
                detector.delivery(intent.attempt, DeliveryReport::Sent);
            }
        }
    }
}
