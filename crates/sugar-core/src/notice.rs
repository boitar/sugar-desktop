//! Close notice pages only after the relevant visual or receipt evidence has been checked.
use crate::{
    ActionSpec, ActionTag, Completion, GoalFact, LogicalPoint, PageId, RuleContext, RuleDecision,
    reward_flow::RewardReadback,
};

pub(crate) const NOTICE_CLOSE_SETTLE_MS: u64 = 350;
const ORDINARY_NOTICE_CLOSE_SETTLE_MS: u64 = 700;
const ITEM_RECEIPT_CLOSE_SETTLE_MS: u64 = 650;
const RECEIPT_READ_MS: u64 = 3000;
const CLOSE_NOTICE: LogicalPoint = LogicalPoint::new(695, 674);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum NoticePrompt {
    #[default]
    Other,
    CardFlashResult,
    ExplorationRecordUnlocked,
    DifficultyUnlocked,
    GameInterrupt,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoticeReceipt {
    Removal,
    Copy,
    Mask,
    MaskEngraving,
    PaidGear,
    PaidCard,
    PaidReward,
}

impl NoticeReceipt {
    pub fn from_action(action: ActionTag) -> Option<Self> {
        match action {
            ActionTag::RemovalConfirm | ActionTag::RemovalPartialConfirm => Some(Self::Removal),
            ActionTag::EventCopyReceipt | ActionTag::CopyPresetConfirm => Some(Self::Copy),
            ActionTag::MaskConfirm => Some(Self::Mask),
            ActionTag::MaskEngravingConfirm => Some(Self::MaskEngraving),
            ActionTag::PaidRewardConfirm => Some(Self::PaidReward),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReceiptVerification {
    AwaitingEvidence,
    EvidenceRead,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoticeKind {
    Prompt(NoticePrompt),
    Receipt {
        kind: NoticeReceipt,
        verification: ReceiptVerification,
    },
}

impl Default for NoticeKind {
    fn default() -> Self {
        Self::Prompt(NoticePrompt::Other)
    }
}

impl NoticeKind {
    /// Only classify the notice. The engine owns verifying and applying the goal receipt.
    pub fn classify(self, readback: &RewardReadback, owner: Option<NoticeReceipt>) -> Self {
        use NoticePrompt::{CardFlashResult, Other};
        use ReceiptVerification::{AwaitingEvidence, EvidenceRead};

        if !matches!(self, Self::Prompt(Other | CardFlashResult)) {
            return self;
        }
        let evidence = if readback.removal_complete || readback.removal_count.is_some() {
            Some(NoticeReceipt::Removal)
        } else if readback.copy_notice {
            Some(NoticeReceipt::Copy)
        } else {
            match readback.fact {
                Some(GoalFact::Mask(_)) => Some(NoticeReceipt::Mask),
                Some(GoalFact::MaskEngraving { .. }) => Some(NoticeReceipt::MaskEngraving),
                _ if owner == Some(NoticeReceipt::PaidReward) => {
                    if readback.purchase_gear.is_some() {
                        Some(NoticeReceipt::PaidGear)
                    } else {
                        readback
                            .notice_name
                            .as_ref()
                            .map(|_| NoticeReceipt::PaidCard)
                    }
                }
                _ => None,
            }
        };
        if let Some(kind) = evidence {
            return Self::Receipt {
                kind,
                verification: EvidenceRead,
            };
        }
        if self != Self::Prompt(Other) {
            return self;
        }
        owner.map_or(self, |kind| Self::Receipt {
            kind,
            verification: AwaitingEvidence,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NoticeObservation {
    pub kind: NoticeKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoticeDecision {
    WaitForAnimation,
    WaitForReceipt,
    ClosePrompt(LogicalPoint),
    CloseInterrupt,
    CloseAfterReceiptRead,
    CloseAfterReceiptTimeout,
}

impl NoticeDecision {
    pub fn reason(self) -> &'static str {
        match self {
            Self::WaitForAnimation => "等待通知稳定 · 关闭键尚在过渡",
            Self::WaitForReceipt => "等待核对 · 到账回执未读清",
            Self::ClosePrompt(_) => "关闭通知 · 普通提示",
            Self::CloseInterrupt => "关闭游戏错误提示 · 点击屏幕",
            Self::CloseAfterReceiptRead => "关闭通知 · 已读取到账回执",
            Self::CloseAfterReceiptTimeout => "关闭通知 · 回执复核已超时",
        }
    }

    pub fn into_rule(self) -> RuleDecision {
        let point = match self {
            Self::WaitForAnimation | Self::WaitForReceipt => return RuleDecision::Idle,
            Self::ClosePrompt(point) => point,
            Self::CloseInterrupt => {
                return RuleDecision::Offer(
                    ActionSpec::input(
                        ActionTag::CloseInterrupt,
                        LogicalPoint::new(640, 653),
                        Completion::Advanced,
                    )
                    .expect("known interrupt prompt point"),
                );
            }
            Self::CloseAfterReceiptRead | Self::CloseAfterReceiptTimeout => CLOSE_NOTICE,
        };
        RuleDecision::Offer(
            ActionSpec::input(ActionTag::CloseNotice, point, Completion::Advanced)
                .expect("known notice close point"),
        )
    }
}

pub(crate) fn decide(
    ctx: &RuleContext,
    notice: &NoticeObservation,
    entered_at: u64,
    ready_at: Option<u64>,
    debug: bool,
) -> NoticeDecision {
    let elapsed = ctx.now_ms.saturating_sub(entered_at);
    match notice.kind {
        NoticeKind::Prompt(NoticePrompt::GameInterrupt) => NoticeDecision::CloseInterrupt,
        NoticeKind::Receipt {
            verification: ReceiptVerification::AwaitingEvidence,
            ..
        } if debug || elapsed < RECEIPT_READ_MS => NoticeDecision::WaitForReceipt,
        NoticeKind::Receipt {
            verification: ReceiptVerification::AwaitingEvidence,
            ..
        } => NoticeDecision::CloseAfterReceiptTimeout,
        _ if ctx.frame.page == PageId::ItemReceipt && elapsed < ITEM_RECEIPT_CLOSE_SETTLE_MS => {
            NoticeDecision::WaitForAnimation
        }
        NoticeKind::Receipt {
            verification: ReceiptVerification::EvidenceRead,
            ..
        } if ctx.frame.page == PageId::Notice
            && ctx.frame.subtype == Some(0)
            && elapsed < NOTICE_CLOSE_SETTLE_MS =>
        {
            NoticeDecision::WaitForAnimation
        }
        NoticeKind::Receipt {
            verification: ReceiptVerification::EvidenceRead,
            ..
        } => NoticeDecision::CloseAfterReceiptRead,
        // A lost footer can consume the whole initial delay. Require a short
        // visible stretch on return, but never let flicker renew it forever.
        NoticeKind::Prompt(NoticePrompt::Other)
            if ctx.frame.page == PageId::Notice
                && (ctx.frame.flags.blank_flash
                    || elapsed < ORDINARY_NOTICE_CLOSE_SETTLE_MS
                    || (elapsed < 1800 && ready_at.is_some_and(|at| ctx.now_ms < at))) =>
        {
            NoticeDecision::WaitForAnimation
        }
        NoticeKind::Prompt(NoticePrompt::CardFlashResult)
            if ctx.frame.page == PageId::Notice && elapsed < NOTICE_CLOSE_SETTLE_MS =>
        {
            NoticeDecision::WaitForAnimation
        }
        NoticeKind::Prompt(prompt) => NoticeDecision::ClosePrompt(match prompt {
            NoticePrompt::ExplorationRecordUnlocked => LogicalPoint::new(640, 675),
            NoticePrompt::DifficultyUnlocked => LogicalPoint::new(411, 79),
            _ => CLOSE_NOTICE,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FrameSnapshot, PageVisit};

    #[test]
    fn typed_receipt_waits_for_evidence_and_has_a_formal_timeout() {
        let readback = RewardReadback::default();
        let pending = Some(NoticeReceipt::Removal);
        let initial = NoticeKind::default().classify(&readback, pending);
        let mut ctx = RuleContext {
            frame: FrameSnapshot::known(1, PageId::Notice),
            visit: PageVisit(1),
            now_ms: 3099,
            has_suspended: false,
        };
        let mut obs = NoticeObservation { kind: initial };
        assert_eq!(
            decide(&ctx, &obs, 100, None, false),
            NoticeDecision::WaitForReceipt
        );
        ctx.now_ms = 3100;
        assert_eq!(
            decide(&ctx, &obs, 100, None, false),
            NoticeDecision::CloseAfterReceiptTimeout
        );
        assert_eq!(
            decide(&ctx, &obs, 100, None, true),
            NoticeDecision::WaitForReceipt
        );
        obs.kind = NoticeKind::default().classify(
            &RewardReadback {
                removal_complete: true,
                ..readback
            },
            pending,
        );
        assert_eq!(
            decide(&ctx, &obs, 100, None, true),
            NoticeDecision::CloseAfterReceiptRead
        );
    }

    #[test]
    fn identified_ordinary_notice_does_not_wait_for_an_unrelated_receipt() {
        let prompt = NoticeKind::Prompt(NoticePrompt::ExplorationRecordUnlocked);
        assert_eq!(
            prompt.classify(&RewardReadback::default(), Some(NoticeReceipt::Mask),),
            prompt
        );
    }

    #[test]
    fn purchased_card_needs_both_the_purchase_owner_and_the_notice_name() {
        let prompt = NoticeKind::default();
        let readback = RewardReadback {
            notice_name: Some("环绕之光".into()),
            ..RewardReadback::default()
        };
        assert_eq!(prompt.classify(&readback, None), prompt);
        assert_eq!(
            prompt.classify(&readback, Some(NoticeReceipt::PaidReward)),
            NoticeKind::Receipt {
                kind: NoticeReceipt::PaidCard,
                verification: ReceiptVerification::EvidenceRead,
            }
        );
    }
}
