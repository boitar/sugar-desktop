//! Confirmation ownership and the only generic confirmation/exit policy.
use crate::{
    ActionIntent, ActionSpec, ActionTag, AttemptId, Completion, DeliveryReport, Engine, EngineStep,
    FrameSnapshot, InputCommand, LogicalPoint, PageId, PauseReason, RuleContext, RuleDecision,
};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ModalObservation {
    pub hide_checked: Option<bool>,
    pub hide_checkbox: Option<LogicalPoint>,
    pub safe_cancel: Option<LogicalPoint>,
    pub ocr_confirm: Option<LogicalPoint>,
    pub ocr_meaning: Option<ModalMeaning>,
    pub ocr_body_fingerprint: Option<u64>,
    pub body_glyph: Option<crate::BoardFingerprint>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModalMeaning {
    Ordinary,
    Risky,
    Removal,
    RemovalSkip,
    PaidShopRefresh,
    CodexObservation,
    CodexGod,
    FreeCardSkip,
    FreeEquipmentRefine,
    MemorySkip,
    RewardMemoryLimit,
    SettlementSkipValidation,
    FreeShopRefresh,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ModalCause {
    ShopRefresh,
    CardSkip,
    Refine,
    MemorySkip,
    MaskRefresh,
    RemovalSkip,
    RemovalSubmit,
    SettlementContinue,
    CodexObservation,
    CodexSynthesis,
    CodexReplacement,
    CodexClaim,
    StorageDisassembly,
    StorageContinue,
    RewardConfirm,
    RewardMemoryLimit,
    Clinic,
    Meditation,
    SafetyRest,
    SafetyTrain,
    EventConfirm,
    Continue,
}

impl ModalCause {
    // An action with a verified secondary confirmation must have its own tag.
    pub(crate) fn from_trigger(
        page: PageId,
        subtype: Option<u16>,
        action: ActionTag,
    ) -> Option<Self> {
        use ActionTag::*;
        use PageId::*;
        Some(match (page, subtype, action) {
            (Shop, _, ShopRefresh) => Self::ShopRefresh,
            (Removal, _, SkipReward | RemovalSafeSkip) => Self::RemovalSkip,
            (Removal, _, RemovalConfirm | RemovalPartialConfirm) => Self::RemovalSubmit,
            (EquipmentOffer, _, RefineFreeEquipment)
            | (EquipmentRecipient, None | Some(0), RefineFreeEquipment) => Self::Refine,
            (MemoryOffer | MemoryReplacement, _, SkipReward) => Self::MemorySkip,
            (MaskOffer | MaskEngraving, _, ActionTag::MaskRefresh) => Self::MaskRefresh,
            (
                CardOffer | TrainingCard | Conversion | OpeningDestiny | EquipmentOffer | MaskOffer
                | MaskEngraving | FlashList | CopyList | DesireReward,
                _,
                SkipReward,
            )
            | (CardRecipient, None | Some(0 | 1), SkipReward)
            | (EquipmentRecipient, None | Some(0), SkipReward)
            | (GearEngraving, _, GearEngravingSkip)
            | (FlashEffect | FlashEffectNext, _, FlashEffectSkip)
            | (FlashList, _, BorrowedFlashSkip | FlashListRecovery)
            | (DesireReward, _, DesireLeave | DesireInheritSkip) => Self::CardSkip,
            (Settlement, _, SettlementContinue) | (CheckpointNotice, _, CheckpointConfirm) => {
                Self::SettlementContinue
            }
            (SeasonList, _, SeasonObservation) | (CodexChoice, _, CodexReroll) => {
                Self::CodexObservation
            }
            (PageId::CodexSynthesis, _, ActionTag::CodexSynthesis) => Self::CodexSynthesis,
            (CodexSlot, _, CodexReplace) => Self::CodexReplacement,
            (StorageList, _, StorageDelete) => Self::StorageDisassembly,
            (StorageList, _, ActionTag::StorageContinue) => Self::StorageContinue,
            (CodexChoice | CodexReward, _, CodexStore | RewardCodexProvisional)
            | (CodexReward, _, CodexFreeClaim) => Self::CodexClaim,
            (EquipmentRecipient | CardRecipient, _, FreeRewardConfirm | PaidRewardConfirm)
            | (MemoryOffer | MemoryReplacement, _, MemoryConfirm)
            | (MaskOffer, _, MaskConfirm | SimpleRewardConfirm)
            | (MaskEngraving, _, MaskEngravingConfirm | SimpleRewardConfirm)
            | (GearEngraving, _, GearEngravingConfirm)
            | (DesireReward, _, DesireConfirm)
            | (PromiseOffer, _, PromiseConfirm) => Self::RewardConfirm,
            (FlashEffect | FlashEffectNext, _, FlashEffectChoose)
            | (CopyList, _, CopyPresetConfirm | EventCopyReceipt)
            | (FlashList, _, FlashPresetConfirm) => Self::RewardMemoryLimit,
            (Event, _, ActionTag::EventConfirm | EventFallbackConfirm) => Self::EventConfirm,
            (Clinic, _, ClinicConfirm) => Self::Clinic,
            (Safety, _, SafetyMeditation) => Self::Meditation,
            (Safety, _, ActionTag::SafetyRest) => Self::SafetyRest,
            (Safety, _, ActionTag::SafetyTrain) => Self::SafetyTrain,
            (Safety, _, SafetySkip)
            | (Shop, _, LeaveShop)
            | (Escape, _, EscapeConfirm)
            | (ExplorationResult, _, ExplorationResultContinue)
            | (Workshop, _, WorkshopLeave)
            | (Battle, _, BattleEndTurn) => Self::Continue,
            _ => return None,
        })
    }

    pub const fn reason(self) -> &'static str {
        match self {
            Self::ShopRefresh => "直通确认(免OCR) · 来源=商店刷新",
            Self::CardSkip => "直通确认(免OCR) · 来源=放弃奖励",
            Self::Refine => "直通确认(免OCR) · 来源=装备提炼",
            Self::MemorySkip => "直通确认(免OCR) · 来源=跳过记忆",
            Self::MaskRefresh => "直通确认(免OCR) · 来源=面具或面具刻印刷新",
            Self::RemovalSkip => "直通确认(免OCR) · 来源=跳过删卡",
            Self::RemovalSubmit => "直通确认(免OCR) · 来源=提交删卡",
            Self::SettlementContinue => "直通确认(免OCR) · 来源=不使用验证卡继续",
            Self::CodexObservation => "直通确认(免OCR) · 来源=法典或赛季观测",
            Self::CodexSynthesis => "直通确认(免OCR) · 来源=法典合成",
            Self::CodexReplacement => "直通确认(免OCR) · 来源=法典重新合成",
            Self::CodexClaim => "直通确认(免OCR) · 来源=领取法典",
            Self::StorageDisassembly => "直通确认(免OCR) · 来源=分解存储数据",
            Self::StorageContinue => "直通确认(免OCR) · 来源=仓库继续",
            Self::RewardConfirm => "直通确认(免OCR) · 来源=确认已选奖励",
            Self::RewardMemoryLimit => "直通确认(免OCR) · 来源=闪光或复制",
            Self::Clinic => "直通确认(免OCR) · 来源=金币治疗",
            Self::Meditation => "直通确认(免OCR) · 来源=冥想",
            Self::SafetyRest => "直通确认(免OCR) · 来源=安全区休息",
            Self::SafetyTrain => "直通确认(免OCR) · 来源=安全区训练",
            Self::EventConfirm => "直通确认(免OCR) · 来源=确认事件选项",
            Self::Continue => "直通确认(免OCR) · 来源=已发起的继续操作",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModalKind {
    Waiting,
    Crystal,
    Reconnect,
    ValidationCard,
    Direct(ModalCause),
    OcrVerified(ActionTag),
    CreditFloor,
    BusinessBlocked,
    KnownSettlementPrompt,
    Unknown,
}

impl ModalKind {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Waiting => "等待确认 · 原因=画面或前一个动作尚未核实",
            Self::Crystal => "红线取消 · 原因=骰子水晶充能",
            Self::Reconnect => "系统中断 · 原因=断线重连",
            Self::ValidationCard => "核对验证卡 · 确认可用余量与按钮",
            Self::Direct(cause) => cause.reason(),
            Self::OcrVerified(_) => "OCR核实后确认 · 已发起的普通操作",
            Self::CreditFloor => "业务取消 · 原因=低于信用点下限",
            Self::BusinessBlocked => "业务取消 · 原因=本次操作未授权继续",
            Self::KnownSettlementPrompt => "OCR核实后确认 · 不使用战利品验证卡",
            Self::Unknown => "保守取消 · 原因=无脚本触发来源",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum BusinessRefusal {
    CreditFloor,
    UnownedOperation,
}

fn ordinary_ocr_prompt(ctx: &RuleContext, obs: &ModalObservation) -> bool {
    matches!(
        obs.ocr_meaning,
        Some(
            ModalMeaning::Ordinary
                | ModalMeaning::FreeCardSkip
                | ModalMeaning::FreeShopRefresh
                | ModalMeaning::MemorySkip
        )
    ) && obs
        .ocr_confirm
        .zip(confirm_point(ctx))
        .is_some_and(|(ocr, layout)| {
            (760..=940).contains(&ocr.0[0]) && ocr.0[1].abs_diff(layout.0[1]) <= 20
        })
}

pub(crate) fn classify(
    ctx: &RuleContext,
    obs: &ModalObservation,
    cause: Option<ModalCause>,
    refusal: Option<BusinessRefusal>,
    validation_card_dialog: bool,
    ocr_trigger: Option<ActionTag>,
) -> ModalKind {
    if ctx.frame.flags.crystal_spend.is_some() {
        return ModalKind::Crystal;
    }
    if ctx.frame.is_reconnect() {
        return ModalKind::Reconnect;
    }
    if validation_card_dialog {
        return ModalKind::ValidationCard;
    }
    match (refusal, cause, obs.ocr_meaning) {
        (Some(BusinessRefusal::CreditFloor), _, _) => ModalKind::CreditFloor,
        (Some(BusinessRefusal::UnownedOperation), _, _) => ModalKind::BusinessBlocked,
        // Recognizing a credit payout is not an instruction to dismantle gear.
        (None, cause, Some(ModalMeaning::FreeEquipmentRefine))
            if cause != Some(ModalCause::Refine) =>
        {
            ModalKind::Unknown
        }
        (
            None,
            Some(ModalCause::CardSkip),
            Some(ModalMeaning::Risky | ModalMeaning::PaidShopRefresh),
        ) => ModalKind::Unknown,
        (None, Some(cause), _) if confirm_point(ctx).is_some() => ModalKind::Direct(cause),
        (None, None, Some(ModalMeaning::SettlementSkipValidation)) if obs.ocr_confirm.is_some() => {
            ModalKind::KnownSettlementPrompt
        }
        (None, None, _) if ordinary_ocr_prompt(ctx, obs) => {
            ocr_trigger.map_or(ModalKind::Unknown, ModalKind::OcrVerified)
        }
        _ => ModalKind::Unknown,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ModalLayout {
    cancel: LogicalPoint,
    confirm: LogicalPoint,
    checkbox: Option<LogicalPoint>,
}

pub(crate) fn layout(page: PageId, subtype: Option<u16>) -> Option<ModalLayout> {
    let (cancel_y, confirm_y, checkbox) = match (page, subtype.unwrap_or_default()) {
        (PageId::Confirmation, _) => (454, 454, Some(LogicalPoint::new(540, 383))),
        (PageId::NetworkDialog, 0) => (483, 483, Some(LogicalPoint::new(540, 405))),
        (PageId::NetworkDialog, 1) => (496, 496, Some(LogicalPoint::new(570, 420))),
        (PageId::NetworkDialog, 2) => (514, 514, None),
        _ => return None,
    };
    Some(ModalLayout {
        cancel: LogicalPoint::new(435, cancel_y),
        confirm: LogicalPoint::new(843, confirm_y),
        checkbox,
    })
}

pub(crate) fn cancel_point(ctx: &RuleContext, obs: &ModalObservation) -> Option<LogicalPoint> {
    obs.safe_cancel
        .or_else(|| layout(ctx.frame.page, ctx.frame.subtype).map(|layout| layout.cancel))
}

pub(crate) fn confirm_point(ctx: &RuleContext) -> Option<LogicalPoint> {
    layout(ctx.frame.page, ctx.frame.subtype).map(|layout| layout.confirm)
}

pub(crate) fn preference(
    ctx: &RuleContext,
    obs: &ModalObservation,
    already_set: bool,
) -> Option<RuleDecision> {
    if obs.hide_checked != Some(false) || already_set {
        return None;
    }
    let point = obs
        .hide_checkbox
        .or_else(|| layout(ctx.frame.page, ctx.frame.subtype)?.checkbox)?;
    Some(tap(ActionTag::PopupPreference, point, Completion::SamePage))
}

pub(crate) fn decide(
    kind: ModalKind,
    ctx: &RuleContext,
    obs: &ModalObservation,
    reconnect: bool,
) -> RuleDecision {
    match kind {
        // Crystal cancellation is issued by Engine, which also owns its bounded pause.
        ModalKind::Crystal | ModalKind::Waiting | ModalKind::ValidationCard => RuleDecision::Idle,
        ModalKind::Reconnect if reconnect => {
            let point = if ctx.frame.flags.network_retry {
                LogicalPoint::new(640, 670)
            } else {
                LogicalPoint::new(822, 552)
            };
            tap(ActionTag::Reconnect, point, Completion::Advanced)
        }
        ModalKind::Reconnect => RuleDecision::Hold(PauseReason::ActionNeedsUser),
        ModalKind::KnownSettlementPrompt | ModalKind::OcrVerified(_) => {
            obs.ocr_confirm.map_or(RuleDecision::Idle, |point| {
                tap(ActionTag::DismissModal, point, Completion::Advanced)
            })
        }
        // RouteSafety owns the request and verifies the transition to the flash list.
        ModalKind::Direct(ModalCause::Meditation) => RuleDecision::Idle,
        ModalKind::Direct(cause) => {
            layout(ctx.frame.page, ctx.frame.subtype).map_or(RuleDecision::Idle, |layout| {
                let point = match cause {
                    // The settlement and refinement layouts have the same footer;
                    // refinement's longer label has its center farther left.
                    ModalCause::Refine => LogicalPoint::new(775, layout.confirm.0[1]),
                    _ => layout.confirm,
                };
                tap(ActionTag::DismissModal, point, Completion::Advanced)
            })
        }
        ModalKind::CreditFloor | ModalKind::BusinessBlocked | ModalKind::Unknown => {
            cancel_point(ctx, obs).map_or(RuleDecision::Idle, |point| {
                tap(ActionTag::DismissModal, point, Completion::Advanced)
            })
        }
    }
}

fn tap(action: ActionTag, point: LogicalPoint, completion: Completion) -> RuleDecision {
    RuleDecision::Offer(ActionSpec::input(action, point, completion).expect("known modal action"))
}

#[derive(Debug)]
pub struct ModalDecisionTrace {
    pub kind: ModalKind,
    pub reason: &'static str,
    pub source_page: Option<PageId>,
    pub meaning: Option<ModalMeaning>,
    pub trigger: Option<ModalTriggerTrace>,
    pub shop: Option<ShopModalChecks>,
    pub causal_confirmation: Option<crate::LogicalPoint>,
}

#[derive(Debug)]
pub struct ModalTriggerTrace {
    pub page: PageId,
    pub action: ActionTag,
    pub attempt: AttemptId,
    pub age_ms: u64,
    pub sent: bool,
    pub valid: bool,
    pub shop_refresh: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct ShopModalChecks {
    pub linked_page: Option<PageId>,
    pub refresh_trigger: bool,
    pub removal_requested: bool,
    pub card_removal_active: bool,
    pub removal_modal: bool,
    pub codex_modal: bool,
    pub suspended_action: bool,
    pub paid_refresh_pending: bool,
    pub free_refresh_pending: bool,
    pub credits_before: Option<u32>,
    pub refresh_minimum: Option<u32>,
}

impl ShopModalChecks {
    pub(crate) fn owns_confirmation(self) -> bool {
        self.linked_page == Some(PageId::Shop)
            && self.refresh_trigger
            && !self.removal_modal
            && !self.codex_modal
            && !self.suspended_action
    }
}

#[derive(Clone, Copy)]
struct ModalTrigger {
    source: PageId,
    source_visit: crate::PageVisit,
    subtype: Option<u16>,
    action: ActionTag,
    attempt: AttemptId,
    at_ms: u64,
    tap: bool,
    delivery: Option<DeliveryReport>,
    bound_visit: Option<(crate::PageVisit, u64)>,
}

impl ModalTrigger {
    fn cause(self) -> Option<ModalCause> {
        ModalCause::from_trigger(self.source, self.subtype, self.action)
    }

    fn sent(self) -> bool {
        self.delivery == Some(DeliveryReport::Sent)
            || (self.delivery == Some(DeliveryReport::DeliveryUnknown)
                && !crate::is_interrupt_page(self.source))
    }
}

const MODAL_CAUSE_WINDOW_MS: u64 = 3_000;
// Non-spending confirmations (skipping rewards, free equipment refine, settlement
// continue, event confirm) tolerate a single 1500 ms OCR timeout during fade-in.
const FREE_MODAL_CAUSE_WINDOW_MS: u64 = 4_500;

impl ModalCause {
    const fn window_ms(self) -> u64 {
        match self {
            Self::CardSkip
            | Self::Refine
            | Self::MemorySkip
            | Self::RemovalSkip
            | Self::SettlementContinue
            | Self::EventConfirm
            | Self::Continue => FREE_MODAL_CAUSE_WINDOW_MS,
            _ => MODAL_CAUSE_WINDOW_MS,
        }
    }
}

// A delivered right-button choice can be retried on this prompt only.
// It is not a new trigger and never authorizes a transaction.
struct ConfirmedPrompt {
    attempt: AttemptId,
    visit: crate::PageVisit,
    key: crate::frame::FrameKey,
    glyph: Option<crate::BoardFingerprint>,
    body: Option<u64>,
    kind: ModalKind,
}

impl ConfirmedPrompt {
    fn same_glyph(&self, obs: &ModalObservation) -> bool {
        self.glyph.is_some() && self.glyph == obs.body_glyph
    }
}

#[derive(Default)]
pub(crate) struct ModalTracker {
    modal_trigger: Option<ModalTrigger>,
    confirmed: Option<ConfirmedPrompt>,
}

impl ModalTracker {
    fn fresh_modal_trigger(&self, now_ms: u64, engine: &Engine) -> Option<ModalTrigger> {
        let source = engine.business_page();
        self.modal_trigger.filter(|trigger| {
            trigger.sent()
                && (trigger.action != ActionTag::StorageDelete
                    || (trigger.delivery == Some(DeliveryReport::Sent)
                        && engine.business_visit() == Some(trigger.source_visit)))
                && match trigger.bound_visit {
                    Some((visit, until)) => visit == engine.visit() && now_ms <= until,
                    None => {
                        let window = trigger
                            .cause()
                            .map_or(MODAL_CAUSE_WINDOW_MS, ModalCause::window_ms);
                        now_ms.saturating_sub(trigger.at_ms) <= window
                    }
                }
                && (source == Some(trigger.source) || crate::is_interrupt_page(trigger.source))
        })
    }

    pub(crate) fn cause(&self, now_ms: u64, engine: &Engine) -> Option<ModalCause> {
        self.fresh_modal_trigger(now_ms, engine)
            .and_then(ModalTrigger::cause)
    }

    pub(crate) fn ocr_trigger(&self, now_ms: u64, engine: &Engine) -> Option<ActionTag> {
        let trigger = self.fresh_modal_trigger(now_ms, engine)?;
        (trigger.cause().is_none()
            && trigger.delivery == Some(DeliveryReport::Sent)
            && trigger.tap
            && engine.business_page() == Some(trigger.source)
            && engine.business_visit() == Some(trigger.source_visit)
            && !crate::is_interrupt_page(trigger.source)
            && trigger.source != PageId::Dice
            && trigger.action.policy().effect != crate::EffectKind::IrreversibleTx
            && !matches!(
                trigger.action,
                ActionTag::RecoveryBack
                    | ActionTag::UnknownSafeTap
                    | ActionTag::CopyPreviewClose
                    | ActionTag::CloseCardDetail
            ))
        .then_some(trigger.action)
    }

    pub(crate) fn trace(
        &self,
        now_ms: u64,
        engine: &Engine,
        meaning: Option<ModalMeaning>,
    ) -> ModalDecisionTrace {
        let source = engine.business_page();
        let trigger = self.fresh_modal_trigger(now_ms, engine);
        ModalDecisionTrace {
            kind: ModalKind::Waiting,
            reason: ModalKind::Waiting.reason(),
            source_page: source,
            meaning,
            trigger: self.modal_trigger.map(|previous| ModalTriggerTrace {
                page: previous.source,
                action: previous.action,
                attempt: previous.attempt,
                age_ms: now_ms.saturating_sub(previous.at_ms),
                sent: previous.sent(),
                valid: trigger.is_some(),
                shop_refresh: previous.cause() == Some(ModalCause::ShopRefresh),
            }),
            shop: None,
            causal_confirmation: None,
        }
    }

    pub(crate) fn record_confirmation(
        &mut self,
        intent: &ActionIntent,
        ctx: &RuleContext,
        obs: &ModalObservation,
        kind: ModalKind,
    ) {
        if !matches!(kind, ModalKind::Direct(_) | ModalKind::OcrVerified(_))
            || !matches!(intent.input, InputCommand::Tap(point) if point.0[0] > 640)
        {
            self.confirmed = None;
            return;
        }
        self.confirmed.get_or_insert(ConfirmedPrompt {
            attempt: intent.attempt,
            visit: ctx.visit,
            key: ctx.frame.key(),
            glyph: obs.body_glyph,
            body: obs.ocr_body_fingerprint,
            kind,
        });
    }

    pub(crate) fn observe_prompt(
        &mut self,
        frame: FrameSnapshot,
        engine: &mut Engine,
        obs: &ModalObservation,
    ) {
        if frame.flags.crystal_spend.is_some() {
            self.pause();
            return;
        }
        let Some(old) = &mut self.confirmed else {
            return;
        };
        // The first click often bypasses OCR. Keep the first readable body
        // only if the original visual sample still matches.
        if old.visit != engine.visit() || old.key != frame.key() || !frame.is_confirmation_dialog()
        {
            self.pause();
            return;
        }
        match old.body.zip(obs.ocr_body_fingerprint) {
            Some((a, b)) if a != b => {
                engine.retire_modal(old.visit, old.key);
                self.pause();
            }
            Some(_) => {}
            None if old.same_glyph(obs) => {
                old.body = old.body.or(obs.ocr_body_fingerprint);
            }
            // Inconclusive pixels cannot authorize a retry or reverse the choice.
            // Keep the decision for the existing single exit on missing evidence.
            None => self.modal_trigger = None,
        }
    }

    pub(crate) fn retry_prompt(
        &self,
        ctx: &RuleContext,
        obs: &ModalObservation,
    ) -> Option<ModalKind> {
        let old = self
            .confirmed
            .as_ref()
            .filter(|old| old.visit == ctx.visit)?;
        // Never extend a purchase, a destructive operation or an unread authorization.
        if old.body.zip(obs.ocr_body_fingerprint).is_none() && !old.same_glyph(obs) {
            return Some(ModalKind::Unknown);
        }
        let ordinary = match old.kind {
            ModalKind::Direct(
                ModalCause::CardSkip | ModalCause::MemorySkip | ModalCause::EventConfirm,
            ) => matches!(
                obs.ocr_meaning,
                None | Some(
                    ModalMeaning::Ordinary | ModalMeaning::FreeCardSkip | ModalMeaning::MemorySkip
                )
            ),
            ModalKind::OcrVerified(_) => ordinary_ocr_prompt(ctx, obs),
            _ => false,
        };
        Some(if ordinary {
            old.kind
        } else {
            ModalKind::Unknown
        })
    }

    pub(crate) fn bind(&mut self, context: &RuleContext) {
        if let Some(trigger) = &mut self.modal_trigger {
            trigger.bound_visit.get_or_insert((
                context.visit,
                context.now_ms.saturating_add(MODAL_CAUSE_WINDOW_MS),
            ));
        }
    }

    pub(crate) fn dispatched(&mut self, intent: &ActionIntent, ctx: &RuleContext) {
        let same_modal = matches!(ctx.frame.page, PageId::Confirmation | PageId::NetworkDialog)
            && matches!(
                intent.action,
                ActionTag::PopupPreference
                    | ActionTag::DismissModal
                    | ActionTag::ShopRefreshConfirm
                    | ActionTag::SeasonObservation
                    | ActionTag::CodexReroll
                    | ActionTag::CodexGodConfirm
                    | ActionTag::RewardCodexProvisional
                    | ActionTag::RemovalPartialConfirm
                    | ActionTag::RemovalMemoryLimitCancel
                    | ActionTag::MeditationConfirm
                    | ActionTag::ExtraRewardConfirm
                    | ActionTag::ExtraRewardCancel
                    | ActionTag::Reconnect
                    | ActionTag::RecoveryBack
            );
        if !same_modal {
            self.confirmed = None;
            self.modal_trigger = Some(ModalTrigger {
                source: ctx.frame.page,
                source_visit: ctx.visit,
                subtype: ctx.frame.subtype,
                action: intent.action,
                attempt: intent.attempt,
                at_ms: ctx.now_ms,
                tap: matches!(intent.input, InputCommand::Tap(_)),
                delivery: None,
                bound_visit: None,
            });
        }
    }

    pub(crate) fn confirmed_purchase(&self, id: AttemptId) -> Option<AttemptId> {
        // record_confirmation only retains positive taps, never the cancel button.
        let prompt = self.confirmed.as_ref()?;
        let trigger = self.modal_trigger?;
        (prompt.attempt == id
            && prompt.kind == ModalKind::Direct(ModalCause::RewardConfirm)
            && trigger.action == ActionTag::PaidRewardConfirm
            && trigger.source == PageId::EquipmentRecipient)
            .then_some(trigger.attempt)
    }

    pub(crate) fn delivered(&mut self, id: AttemptId, report: DeliveryReport) {
        if report != DeliveryReport::Sent
            && self.confirmed.as_ref().is_some_and(|p| p.attempt == id)
        {
            self.confirmed = None;
        }
        if let Some(trigger) = self
            .modal_trigger
            .as_mut()
            .filter(|trigger| trigger.attempt == id)
        {
            trigger.delivery = Some(report);
        }
    }

    pub(crate) fn pause(&mut self) {
        self.confirmed = None;
        self.modal_trigger = None;
    }
}

impl ModalDecisionTrace {
    pub(crate) fn finish(&mut self, frame: FrameSnapshot, step: &EngineStep) {
        if frame.flags.crystal_spend.is_some() {
            self.kind = ModalKind::Crystal;
            self.reason = match step {
                EngineStep::HoldForUser(_) => "红线暂停 · 原因=骰子水晶充能无法取消",
                EngineStep::Act(_) => ModalKind::Crystal.reason(),
                _ => "红线保护 · 正在核实骰子充能弹窗",
            };
        } else if matches!(step, EngineStep::Recover(_)) {
            self.reason = "退出弹窗 · 原因=触发流程恢复";
        } else if let EngineStep::Act(intent) = step {
            match intent.action {
                ActionTag::ExtraRewardConfirm => {
                    self.reason = "使用验证卡 · 原因=已核实可用余量";
                }
                ActionTag::ExtraRewardCancel => {
                    self.reason = "取消使用验证卡 · 原因=余额或按钮未通过核对或设置未启用";
                }
                ActionTag::RemovalMemoryLimitCancel => {
                    self.kind = ModalKind::BusinessBlocked;
                    self.reason = "业务取消 · 原因=删卡会超出模糊记忆上限";
                }
                ActionTag::RecoveryBack => {
                    self.reason = "退出弹窗 · 原因=确认后画面未推进";
                }
                _ => {}
            }
        } else if matches!(step, EngineStep::Wait(_)) && matches!(self.kind, ModalKind::Direct(_)) {
            self.reason = "等待确认 · 原因=正在核对已触发操作";
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EngineConfig, InputCommand};

    #[test]
    fn tracker_preserves_the_sent_cause_for_one_bound_modal_visit() {
        let mut engine = Engine::new(EngineConfig::default(), 0);
        let mut tracker = ModalTracker::default();
        let shop = FrameSnapshot::known(2, PageId::Shop);
        engine.on_frame(0, FrameSnapshot::known(1, PageId::Shop), |_| {
            RuleDecision::Idle
        });
        engine.on_frame(100, shop, |_| RuleDecision::Idle);
        let intent = ActionIntent {
            attempt: AttemptId(1),
            action: ActionTag::ShopRefresh,
            input: InputCommand::Tap([150, 674].into()),
            visit: engine.visit(),
            transaction: None,
        };
        tracker.dispatched(
            &intent,
            &RuleContext {
                frame: shop,
                visit: engine.visit(),
                now_ms: 100,
                has_suspended: false,
            },
        );
        assert_eq!(tracker.cause(100, &engine), None);
        tracker.delivered(intent.attempt, DeliveryReport::NotSent);
        tracker.delivered(AttemptId(9), DeliveryReport::Sent);
        assert_eq!(tracker.cause(150, &engine), None);
        tracker.delivered(intent.attempt, DeliveryReport::DeliveryUnknown);
        assert_eq!(tracker.cause(3_100, &engine), Some(ModalCause::ShopRefresh));
        assert_eq!(tracker.cause(3_101, &engine), None);

        let dialog = FrameSnapshot::known(4, PageId::Confirmation);
        engine.on_frame(1_000, FrameSnapshot::known(3, PageId::Confirmation), |_| {
            RuleDecision::Idle
        });
        engine.on_frame(1_100, dialog, |_| RuleDecision::Idle);
        let ctx = RuleContext {
            frame: dialog,
            visit: engine.visit(),
            now_ms: 1_100,
            has_suspended: false,
        };
        tracker.bind(&ctx);
        for action in [
            ActionTag::PopupPreference,
            ActionTag::ExtraRewardConfirm,
            ActionTag::ExtraRewardCancel,
            ActionTag::Reconnect,
            ActionTag::RecoveryBack,
        ] {
            tracker.dispatched(
                &ActionIntent {
                    attempt: AttemptId(2),
                    action,
                    visit: ctx.visit,
                    ..intent.clone()
                },
                &ctx,
            );
            tracker.delivered(AttemptId(2), DeliveryReport::Sent);
        }
        let trace = tracker.trace(4_100, &engine, None).trigger.unwrap();
        assert!(trace.sent && trace.valid);
        assert_eq!(trace.attempt, AttemptId(1));
        assert_eq!(tracker.cause(4_101, &engine), None);

        let next = FrameSnapshot::known(6, PageId::Shop);
        engine.on_frame(2_000, FrameSnapshot::known(5, PageId::Shop), |_| {
            RuleDecision::Idle
        });
        engine.on_frame(2_100, next, |_| RuleDecision::Idle);
        assert_ne!(engine.visit(), ctx.visit);
        assert_eq!(tracker.cause(3_200, &engine), None);
        tracker.dispatched(
            &ActionIntent {
                visit: engine.visit(),
                ..intent.clone()
            },
            &RuleContext {
                frame: next,
                visit: engine.visit(),
                now_ms: 2_200,
                has_suspended: false,
            },
        );
        tracker.delivered(intent.attempt, DeliveryReport::Sent);
        tracker.pause();
        assert!(tracker.trace(2_300, &engine, None).trigger.is_none());
    }

    #[test]
    fn engraving_and_codex_confirmations_prefer_a_verified_unchecked_box() {
        for (page, tag, expected) in [
            (
                PageId::GearEngraving,
                ActionTag::GearEngravingSkip,
                ModalCause::CardSkip,
            ),
            (
                PageId::MaskEngraving,
                ActionTag::SkipReward,
                ModalCause::CardSkip,
            ),
            (
                PageId::MaskEngraving,
                ActionTag::MaskRefresh,
                ModalCause::MaskRefresh,
            ),
            (
                PageId::CodexChoice,
                ActionTag::CodexReroll,
                ModalCause::CodexObservation,
            ),
        ] {
            let frame = FrameSnapshot {
                subtype: Some(2),
                ..FrameSnapshot::known(1, PageId::NetworkDialog)
            };
            let ctx = RuleContext {
                frame,
                now_ms: 1000,
                visit: crate::PageVisit(1),
                has_suspended: false,
            };
            let point = LogicalPoint::new(540, 443);
            let mut obs = ModalObservation {
                hide_checked: Some(false),
                hide_checkbox: Some(point),
                ..Default::default()
            };
            let cause = ModalCause::from_trigger(page, None, tag);
            assert_eq!(
                classify(&ctx, &obs, cause, None, false, None),
                ModalKind::Direct(expected)
            );
            let Some(RuleDecision::Offer(spec)) = preference(&ctx, &obs, false) else {
                panic!("verified unchecked box must go first for {tag:?}");
            };
            assert_eq!(spec.tag, ActionTag::PopupPreference);
            assert_eq!(spec.input, InputCommand::Tap(point));
            assert!(preference(&ctx, &obs, true).is_none());
            obs.hide_checked = Some(true);
            assert!(preference(&ctx, &obs, false).is_none());
        }
    }

    #[test]
    fn tracked_copy_and_borrowed_flash_actions_own_their_confirmations() {
        for (page, action, expected) in [
            (
                PageId::CopyList,
                ActionTag::EventCopyReceipt,
                ModalCause::RewardMemoryLimit,
            ),
            (
                PageId::FlashList,
                ActionTag::BorrowedFlashSkip,
                ModalCause::CardSkip,
            ),
            (
                PageId::FlashList,
                ActionTag::FlashListRecovery,
                ModalCause::CardSkip,
            ),
        ] {
            assert_eq!(
                ModalCause::from_trigger(page, Some(0), action),
                Some(expected),
                "{action:?}"
            );
            assert_eq!(
                ModalCause::from_trigger(PageId::Shop, Some(0), action),
                None
            );
        }
    }

    #[test]
    fn free_codex_claim_and_checkpoint_continue_own_their_confirmations() {
        assert_eq!(
            ModalCause::from_trigger(PageId::CodexReward, None, ActionTag::CodexFreeClaim),
            Some(ModalCause::CodexClaim)
        );
        assert_eq!(
            ModalCause::from_trigger(PageId::CheckpointNotice, None, ActionTag::CheckpointConfirm,),
            Some(ModalCause::SettlementContinue)
        );
    }

    #[test]
    fn ocr_fallback_does_not_carry_an_action_to_a_new_visit_of_the_same_page() {
        let mut engine = Engine::new(EngineConfig::default(), 0);
        let mut tracker = ModalTracker::default();
        let visit = |engine: &mut Engine, seq, now, page| {
            let frame = FrameSnapshot::known(seq + 1, page);
            engine.on_frame(now, FrameSnapshot::known(seq, page), |_| RuleDecision::Idle);
            engine.on_frame(now + 150, frame, |_| RuleDecision::Idle);
            RuleContext {
                frame,
                visit: engine.visit(),
                now_ms: now + 150,
                has_suspended: false,
            }
        };
        let ctx = visit(&mut engine, 1, 0, PageId::Workshop);
        let attempt = AttemptId(1);
        tracker.dispatched(
            &ActionIntent {
                attempt,
                action: ActionTag::WorkshopProcess,
                input: InputCommand::Tap([1090, 573].into()),
                transaction: None,
                visit: ctx.visit,
            },
            &ctx,
        );
        tracker.delivered(attempt, DeliveryReport::Sent);
        assert_eq!(
            tracker.ocr_trigger(200, &engine),
            Some(ActionTag::WorkshopProcess)
        );
        visit(&mut engine, 3, 400, PageId::Route);
        visit(&mut engine, 5, 800, PageId::Workshop);
        assert_eq!(tracker.ocr_trigger(1000, &engine), None);
    }

    #[test]
    fn business_confirmation_allowlist_requires_the_correct_source_page() {
        use ActionTag as Action;
        use PageId as Page;
        for (page, action, cause) in [
            (
                Page::StorageList,
                Action::StorageContinue,
                ModalCause::StorageContinue,
            ),
            (Page::Safety, Action::SafetyTrain, ModalCause::SafetyTrain),
            (
                Page::EquipmentRecipient,
                Action::FreeRewardConfirm,
                ModalCause::RewardConfirm,
            ),
            (
                Page::EquipmentRecipient,
                Action::PaidRewardConfirm,
                ModalCause::RewardConfirm,
            ),
            (
                Page::CardRecipient,
                Action::FreeRewardConfirm,
                ModalCause::RewardConfirm,
            ),
            (
                Page::CardRecipient,
                Action::PaidRewardConfirm,
                ModalCause::RewardConfirm,
            ),
            (
                Page::MemoryOffer,
                Action::MemoryConfirm,
                ModalCause::RewardConfirm,
            ),
            (
                Page::MemoryReplacement,
                Action::MemoryConfirm,
                ModalCause::RewardConfirm,
            ),
            (
                Page::MaskOffer,
                Action::MaskConfirm,
                ModalCause::RewardConfirm,
            ),
            (
                Page::MaskOffer,
                Action::SimpleRewardConfirm,
                ModalCause::RewardConfirm,
            ),
            (
                Page::MaskEngraving,
                Action::MaskEngravingConfirm,
                ModalCause::RewardConfirm,
            ),
            (
                Page::MaskEngraving,
                Action::SimpleRewardConfirm,
                ModalCause::RewardConfirm,
            ),
            (
                Page::GearEngraving,
                Action::GearEngravingConfirm,
                ModalCause::RewardConfirm,
            ),
            (
                Page::DesireReward,
                Action::DesireConfirm,
                ModalCause::RewardConfirm,
            ),
            (
                Page::FlashList,
                Action::FlashPresetConfirm,
                ModalCause::RewardMemoryLimit,
            ),
            (
                Page::Event,
                Action::EventFallbackConfirm,
                ModalCause::EventConfirm,
            ),
            (
                Page::PromiseOffer,
                Action::PromiseConfirm,
                ModalCause::RewardConfirm,
            ),
            (Page::Battle, Action::BattleEndTurn, ModalCause::Continue),
        ] {
            assert_eq!(ModalCause::from_trigger(page, None, action), Some(cause));
            assert_eq!(ModalCause::from_trigger(Page::Dice, None, action), None);
        }
    }
}
