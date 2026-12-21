//! Independent, opt-in sortie entry. Battles, route choices and ordinary
//! interruptions keep their original owners. Only a sortie result can count.
use crate::{
    ActionIntent, ActionSpec, ActionTag, AttemptId, Completion, DeliveryReport, FrameQuality,
    FrameSnapshot, InputCommand, LogicalPoint, PageId, PauseReason, Rotation, RuleContext,
    RuleDecision,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SortieConfig {
    pub enabled: bool,
    /// A one-off allowance for mainland's 10-aether entry, never a refill.
    pub accept_entry_cost: bool,
    pub difficulty: Option<u8>,
    pub round_limit: u16,
}

impl Default for SortieConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            accept_entry_cost: false,
            difficulty: None,
            round_limit: 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u16)]
pub enum SortiePanel {
    #[default]
    Absent,
    Home,
    Lobby,
    Difficulty,
    Formation,
    Simulation,
    Resume,
    Won,
    Lost,
    ResultUnread,
    Payment,
    ChooseMember,
    Unavailable,
    Command,
    Summary,
    Variables,
    ExtremeConfirm,
    Tip,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SortieEvidence {
    pub panel: SortiePanel,
    /// A positively identified, active action for this panel. Never a payment button.
    pub button: Option<LogicalPoint>,
    pub level: Option<u8>,
    /// Only the requested row or its picker, never a coordinate inferred from its index.
    pub level_button: Option<LogicalPoint>,
    pub rotation: Option<Rotation>,
    /// Positive entry price evidence, independent of a button's visibility.
    pub entry_cost: Option<u16>,
}

impl SortieEvidence {
    pub fn normalize(&self, mut frame: FrameSnapshot) -> FrameSnapshot {
        if self.panel == SortiePanel::Absent
            || frame.flags.network_retry
            || frame.flags.overlay_incomplete
            || frame.flags.crystal_spend.is_some()
            || frame.quality == FrameQuality::Incomplete
            || (frame.page == PageId::NetworkDialog
                && frame.subtype == Some(3)
                && self.panel != SortiePanel::Resume)
            || (matches!(frame.page, PageId::CharacterFlash | PageId::CharacterCopy)
                && !matches!(
                    self.panel,
                    SortiePanel::Payment | SortiePanel::ChooseMember | SortiePanel::Unavailable
                ))
            || (frame.page == PageId::PowerNotice
                && !matches!(
                    self.panel,
                    SortiePanel::Tip
                        | SortiePanel::Summary
                        | SortiePanel::Payment
                        | SortiePanel::ChooseMember
                        | SortiePanel::Unavailable
                ))
            || !matches!(
                frame.page,
                PageId::Unknown
                    | PageId::CharacterFlash
                    | PageId::CharacterCopy
                    | PageId::Sortie
                    | PageId::Home
                    | PageId::HomeAlternate
                    | PageId::Formation
                    | PageId::ExplorationResult
                    | PageId::PowerNotice
                    | PageId::Confirmation
                    | PageId::NetworkDialog
                    | PageId::Settlement
            )
        {
            return frame;
        }
        if self.panel != SortiePanel::Home || frame.page == PageId::Unknown {
            frame.page = PageId::Sortie;
            frame.subtype = Some(self.panel as u16);
            frame.flags.loop_fingerprint =
                Some((self.panel as u64) << 8 | u64::from(self.level.unwrap_or(0)));
            frame.quality = FrameQuality::Known;
            frame.rotation = self.rotation.or(frame.rotation);
        }
        frame
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Target {
    panel: SortiePanel,
    level: Option<u8>,
    tag: ActionTag,
    point: LogicalPoint,
}

impl Target {
    fn same_button(self, other: Self) -> bool {
        self.tag == other.tag
            && self.panel == other.panel
            && self.level == other.level
            && self.point.0[0].abs_diff(other.point.0[0]) <= 5
            && self.point.0[1].abs_diff(other.point.0[1]) <= 5
    }
}

#[derive(Clone, Copy, Debug)]
struct Candidate {
    target: Target,
    first_ms: u64,
    sequence: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Run {
    #[default]
    Detached,
    /// Manual admission is scoped to the verified sortie team and this Start.
    /// It is not proof that a run began or that a result belongs to it.
    ManualEntry,
    Entering,
    InProgress,
    Finished,
}

#[derive(Clone, Debug, Default)]
pub struct SortieState {
    completed: u16,
    wins: u16,
    run: Run,
    panel: Option<(SortiePanel, u64)>,
    lobby_level: Option<u8>,
    candidate: Option<Candidate>,
    offered: Option<(Target, u64)>,
    pending: Option<(AttemptId, Target, u64)>,
    last_send: Option<(ActionTag, u64, bool)>,
    sent: u8,
    entry_actions: u8,
    entry_spent: bool,
    reason: Option<&'static str>,
}

const STABLE_MS: u64 = 120;
const TRANSITION_MS: u64 = 1_650;
const READ_MS: u64 = 4_000;
/// Mainland entry price after the July 29 update. No other amount is authorized.
pub const ENTRY_AETHER: u16 = 10;
// A full entry with one difficulty change takes at most seven actions. Keep
// a finite allowance for dropped navigation even when the panels alternate.
const ENTRY_LIMIT: u8 = 12;

impl SortieState {
    pub fn completed(&self) -> u16 {
        self.completed
    }

    pub fn wins(&self) -> u16 {
        self.wins
    }

    pub fn reason(&self) -> &'static str {
        self.reason.unwrap_or("出击待命")
    }

    pub fn resume(&mut self) {
        // Reset per-panel stall timers and unconfirmed candidates while keeping
        // proven run state (`ManualEntry`, `Entering`, `InProgress`) and the
        // one-time entry spending guard intact.
        self.panel = None;
        self.lobby_level = None;
        self.candidate = None;
        self.offered = None;
        self.pending = None;
        self.last_send = None;
        self.sent = 0;
        self.entry_actions = 0;
    }

    pub fn dispatched(&mut self, intent: &ActionIntent) {
        if let Some((target, at)) = self.offered.take()
            && intent.action == target.tag
            && intent.input == InputCommand::Tap(target.point)
        {
            self.pending = Some((intent.attempt, target, at));
        }
    }

    pub fn delivery(&mut self, attempt: AttemptId, report: DeliveryReport, now_ms: u64) {
        let Some((id, target, at)) = self.pending else {
            return;
        };
        if id != attempt {
            return;
        }
        self.pending = None;
        self.candidate = None;
        if report == DeliveryReport::NotSent {
            self.reason = Some("出击操作未送达，重新核对按钮");
            return;
        }
        self.sent = self.sent.saturating_add(1);
        let paid_entry =
            target.panel == SortiePanel::Formation && target.tag == ActionTag::SortieStart;
        if paid_entry {
            // DeliveryUnknown and TimedOut are spending possibilities too.
            self.entry_spent = true;
        }
        self.entry_actions = self.entry_actions.saturating_add(1);
        // Driver latency must not consume the paid entry's transition window.
        let since = if paid_entry { now_ms } else { at };
        self.last_send = Some((target.tag, since, report != DeliveryReport::Sent));
        // A click cannot certify a run. Wait for a real in-game page, even on resume.
        if target.tag == ActionTag::SortieStart
            || matches!(
                target.panel,
                SortiePanel::Resume | SortiePanel::ExtremeConfirm
            )
        {
            self.run = Run::Entering;
        }
    }

    fn wait(&mut self, why: &'static str) -> Option<RuleDecision> {
        self.reason = Some(why);
        Some(RuleDecision::Idle)
    }

    fn takeover(&mut self, why: &'static str) -> Option<RuleDecision> {
        self.reason = Some(why);
        self.candidate = None;
        Some(RuleDecision::Hold(PauseReason::BattleTakeover))
    }

    fn complete(&mut self) -> Option<RuleDecision> {
        self.reason = Some("出击已达到设定次数，留在结果页");
        Some(RuleDecision::Hold(PauseReason::SortieComplete))
    }

    fn handoff_entry(&mut self, view: &SortieEvidence, why: &'static str) -> Option<RuleDecision> {
        // Only carry a confirmed team screen into a manual launch. Neither a
        // generic charge alert nor a lone battle frame grants this provenance.
        if view.level.is_some()
            && view
                .button
                .is_some_and(|p| p.in_bounds() && p.0[0] >= 825 && p.0[1] >= 510)
            && !matches!(self.run, Run::Entering | Run::InProgress)
        {
            self.run = Run::ManualEntry;
            // A manual payment cannot be disproved after pause. Do not spend
            // the Start allowance automatically on any subsequent team.
            self.entry_spent = true;
        } else if self.run != Run::Entering {
            return self.takeover("请确认编队和难度后继续");
        }
        self.takeover(why)
    }

    fn observe_panel(&mut self, view: &SortieEvidence, now: u64) -> u64 {
        let panel = view.panel;
        if let Some((last, since)) = self.panel
            && last == panel
        {
            // The horizontal difficulty picker never leaves the lobby. Only an
            // observed level change permits another arrow; an unread label does
            // not erase the previous send or restart the overall timeout.
            if panel == SortiePanel::Lobby && view.level.is_some() && view.level != self.lobby_level
            {
                self.lobby_level = view.level;
                self.sent = 0;
                self.last_send = None;
                self.candidate = None;
            }
            return now.saturating_sub(since);
        }
        self.panel = Some((panel, now));
        self.lobby_level = view.level;
        self.sent = 0;
        self.last_send = None;
        self.candidate = None;
        0
    }

    fn shared(&mut self, ctx: &RuleContext) -> Option<RuleDecision> {
        self.candidate = None;
        if ctx.frame.is_confirmation_dialog()
            && (self.run != Run::InProgress || self.last_send.is_some())
        {
            // Don't let an ordinary OCR fallback inherit a sortie tap.
            return self.takeover("请手动确认是否消耗资源");
        }
        if ctx.frame.indicates_run() {
            let inside = matches!(
                ctx.frame.page,
                PageId::Route | PageId::Battle | PageId::Event | PageId::OpeningDestiny
            );
            if !(matches!(self.run, Run::Entering | Run::InProgress)
                || self.run == Run::ManualEntry && inside)
            {
                return self.takeover("未从出击入口进入，无法区分当前对局，请手动接管");
            }
            if inside || self.run == Run::Entering {
                self.run = Run::InProgress;
                self.entry_actions = 0;
            }
            self.panel = None;
            self.last_send = None;
            self.reason = Some("已进入出击，按当前战斗与路线策略推进");
        }
        None
    }

    pub fn decide(
        &mut self,
        ctx: &RuleContext,
        config: SortieConfig,
        view: &SortieEvidence,
    ) -> Option<RuleDecision> {
        use SortiePanel::*;
        if !config.enabled
            || !ctx.frame.is_complete()
            || ctx.frame.flags.network_retry
            || ctx.frame.flags.crystal_spend.is_some()
        {
            return None;
        }
        self.offered = None;
        if self.completed >= config.round_limit.clamp(1, 99) {
            return self.complete();
        }
        // During fade-out the base recognizer can still see Formation after
        // sortie OCR disappears. Preserve Entering only for the team we sent from.
        if self.run == Run::Entering
            && matches!(self.panel, Some((Formation, _)))
            && matches!(
                (ctx.frame.page, view.panel),
                (PageId::Sortie, Formation) | (PageId::Formation, Absent)
            )
            && let Some((ActionTag::SortieStart, at, uncertain)) = self.last_send
        {
            if ctx.now_ms.saturating_sub(at) < TRANSITION_MS {
                return self.wait("等待出击画面切换");
            }
            return self.takeover(if uncertain {
                "入场操作送达不明，仍在编队，请先核对以太是否已扣除"
            } else {
                "点击入场后仍在编队，已暂停，请核对入场结果"
            });
        }
        if ctx.frame.ends_run()
            || matches!(view.panel, Home | Command)
            || (self.run == Run::ManualEntry
                && matches!(view.panel, Lobby | Difficulty | Variables))
        {
            self.run = Run::Detached;
        }
        match ctx.frame.page {
            PageId::Home | PageId::HomeAlternate | PageId::Sortie => {}
            PageId::Formation
            | PageId::NightmarePrompt
            | PageId::EntryBranch
            | PageId::SeasonList
            | PageId::SeasonActivity
            | PageId::OldEntry
            | PageId::OldEntryAlternate
            | PageId::CodexEntry
            | PageId::CodexSystem
            | PageId::CodexSlot
            | PageId::CodexSynthesis
            | PageId::CodexChoice
            | PageId::CodexReward
            | PageId::StorageList
            | PageId::Waypoint44
            | PageId::Waypoint45
            | PageId::Waypoint46
            | PageId::Waypoint47
            | PageId::Waypoint48
            | PageId::Waypoint49
            | PageId::Waypoint50
            | PageId::ClinicReport
            | PageId::Clinic
            | PageId::PowerNotice
            | PageId::CollapseNotice
            | PageId::ExplorationResult => {
                self.run = Run::Detached;
                return self.takeover("请回到主页或出击页再继续");
            }
            _ => return self.shared(ctx),
        }

        let elapsed = self.observe_panel(view, ctx.now_ms);
        if elapsed >= 10_000 || self.entry_actions >= ENTRY_LIMIT {
            return self.takeover("出击页面持续未推进，请手动接管");
        }
        if self.run == Run::InProgress
            && matches!(
                view.panel,
                Lobby | Formation | Difficulty | Variables | ExtremeConfirm
            )
        {
            return self.takeover("上次结果不明，请确认是否继续");
        }
        if view.panel == Payment {
            return self.takeover("涉及理性、额外消耗或价格未核实，请手动确认");
        }
        if view.panel == ChooseMember {
            return self.takeover("出击需要选择主战员，请手动选择后继续");
        }
        if view.panel == Unavailable {
            return self.takeover("请检查队伍或难度");
        }
        if self.pending.is_some() {
            return self.wait("等待出击操作送达");
        }
        let (tag, point, reason) = match view.panel {
            Home => (ActionTag::SortieOpen, view.button, "从主页前往出击入口"),
            Command => (ActionTag::SortieOpen, view.button, "作战指挥 · 选择出击"),
            Lobby | Formation | Difficulty
                if view.panel == Difficulty
                    || config
                        .difficulty
                        .is_some_and(|requested| Some(requested) != view.level) =>
            {
                if config.difficulty.is_none() {
                    return self.takeover("沿用当前难度，请先关闭难度选择列表");
                }
                (
                    ActionTag::SortieDifficulty,
                    view.level_button,
                    "选择指定出击难度",
                )
            }
            Lobby => (ActionTag::SortieOpen, view.button, "前往出击准备"),
            Variables => (
                ActionTag::SortieOpen,
                view.button,
                "沿用当前危险变数，前往编队",
            ),
            ExtremeConfirm => {
                if !matches!(self.run, Run::Entering | Run::ManualEntry) {
                    // ExtremeConfirm is an unambiguous Sortie-only launch confirmation
                    // screen. Still pause for manual confirmation when reached from
                    // Detached (e.g. empty TW Formation where the player selected a
                    // starter and pressed Enter before resuming), but record ManualEntry
                    // so resuming once inside the sortie transitions into InProgress.
                    if view.button.is_some() {
                        self.run = Run::ManualEntry;
                        self.entry_spent = true;
                    }
                    return self.takeover("请先确认编队和入场费用后再继续");
                }
                (
                    ActionTag::SortieContinue,
                    view.button,
                    "确认极限模式提示，进入出击",
                )
            }
            Formation => {
                if !config.accept_entry_cost {
                    return self.handoff_entry(
                        view,
                        "进入出击可能消耗 10 以太，本次未授权，请手动入场后继续",
                    );
                }
                if self.entry_spent {
                    return self.handoff_entry(view, "本次自动入场额度已用，可手动入场后继续");
                }
                if view.entry_cost != Some(ENTRY_AETHER) {
                    self.candidate = None;
                    if view.entry_cost.is_none() && elapsed < READ_MS {
                        return self.wait("正在核对入场所需的 10 以太");
                    }
                    return self
                        .handoff_entry(view, "出击入场费用未核实为 10 以太，请手动入场后继续");
                }
                (
                    ActionTag::SortieStart,
                    view.button,
                    "已授权一次 10 以太，沿用当前主战员入场",
                )
            }
            Simulation | Resume => {
                if config.difficulty.is_some() && view.level.is_none() && elapsed < READ_MS {
                    self.candidate = None;
                    return self.wait("正在复核当前出击难度");
                }
                if config
                    .difficulty
                    .is_some_and(|requested| Some(requested) != view.level)
                {
                    return self.takeover("当前出击难度与指定难度不符或未读清");
                }
                if view.panel == Resume {
                    (ActionTag::SortieContinue, view.button, "继续未完成的出击")
                } else {
                    (
                        ActionTag::SortieStart,
                        view.button,
                        "进入模拟出击，不使用资源",
                    )
                }
            }
            Won | Lost => {
                if self.run == Run::InProgress {
                    self.completed += 1;
                    self.wins += u16::from(view.panel == Won);
                    if self.completed >= config.round_limit.clamp(1, 99) {
                        self.run = Run::Finished;
                        return self.complete();
                    }
                }
                self.run = Run::Finished;
                (
                    ActionTag::SortieContinue,
                    view.button,
                    "出击结果已核对，前往下一步",
                )
            }
            Summary | Tip => (
                ActionTag::SortieContinue,
                view.button,
                "确认出击详情，前往下一步",
            ),
            _ => (ActionTag::SortieOpen, None, "复核出击页面"),
        };
        if let Some((previous, at, uncertain)) = self.last_send {
            if ctx.now_ms.saturating_sub(at) < TRANSITION_MS {
                return self.wait("等待出击画面切换");
            }
            if uncertain || previous == tag && (self.sent >= 2 || tag == ActionTag::SortieStart) {
                return self.takeover("出击后画面没变，已暂停");
            }
        }
        let Some(point) = point.filter(|p| p.in_bounds()) else {
            self.candidate = None;
            if elapsed >= READ_MS {
                return self.takeover("没看清出击画面，请手动接管");
            }
            return self.wait("正在核对出击按钮、难度和结果");
        };
        let target = Target {
            panel: view.panel,
            level: view.level,
            tag,
            point,
        };
        let Some(previous) = self
            .candidate
            .filter(|seen| seen.target.same_button(target))
        else {
            self.candidate = Some(Candidate {
                target,
                first_ms: ctx.now_ms,
                sequence: ctx.frame.sequence,
            });
            return self.wait("等待出击按钮稳定");
        };
        if previous.sequence == ctx.frame.sequence
            || ctx.now_ms.saturating_sub(previous.first_ms) < STABLE_MS
        {
            return self.wait("核对下一帧出击按钮");
        }
        self.reason = Some(reason);
        self.offered = Some((target, ctx.now_ms));
        Some(RuleDecision::Offer(
            ActionSpec::input(tag, point, Completion::SamePage)
                .expect("in-bounds, non-transactional sortie action"),
        ))
    }
}
