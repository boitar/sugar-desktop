//! Single-image advice and deterministic replay. Intentionally no access to RuntimeManager or to a device.
use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
    path::Path,
    sync::Arc,
};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sugar_assets::Assets;
use sugar_core::{
    ActionTag, DeliveryReport, EngineConfig, EngineEvent, EngineStep, FrameSnapshot, GoalActor,
    GoalConfig, GoalLedger, GoalSection, LogicalPoint, PageId, WaitReason,
    combat::{CombatConfig, Plan, Priority, Strategy, Target, TaskMode, plan},
    round::{DecisionDomain, Round, RoundConfig, RoundObservation},
};
use sugar_ocr_onnx::{LocalOcr, ModelConfig};
use sugar_vision::{
    CombatGuide, Config, FrameEvidence, OcrProvider, Recognizer, RgbaFrame, Session, StubOcr,
    m3_evidence::RoundVisionContext, to_physical,
};

const MAX_BASE64: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TargetScope {
    Enemy,
    Splash,
    AllEnemies,
    AutoEnemy,
    NoManualTarget,
}

impl TargetScope {
    fn label(self) -> &'static str {
        match self {
            Self::Enemy => "指定敌人",
            Self::Splash => "指定敌人并溅射",
            Self::AllEnemies => "全体敌人",
            Self::AutoEnemy => "自动选敌",
            Self::NoManualTarget => "无需指定目标",
        }
    }
}

#[derive(Default)]
pub(super) struct CardTargets {
    scopes: BTreeMap<String, TargetScope>,
    guide: CombatGuide,
}

impl CardTargets {
    /// Both indexes are optional. Static target labels are display-only;
    /// only the same guide used by live recognition can affect ranking.
    pub(super) fn load(asset_dir: Option<&Path>) -> Self {
        let scopes = asset_dir
            .and_then(|dir| std::fs::File::open(dir.join("combat-targets.json")).ok())
            .and_then(|file| serde_json::from_reader(file.take(2 * 1024 * 1024)).ok())
            .unwrap_or_default();
        Self {
            scopes,
            guide: CombatGuide::load(asset_dir),
        }
    }

    fn label(&self, name: &str) -> Option<&'static str> {
        self.scopes
            .get(&format!("{:x}", Sha256::digest(name.trim().as_bytes())))
            .map(|scope| scope.label())
    }
}

fn decode_image(image: &str) -> Result<RgbaFrame> {
    ensure!(
        image.len() <= MAX_BASE64,
        "图片过大，请用 6 MB 以内的原始截图"
    );
    let bytes = STANDARD.decode(image).context("无法读取截图数据")?;
    let reader = ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?;
    let Some(format @ (ImageFormat::Png | ImageFormat::WebP)) = reader.format() else {
        bail!("请使用 PNG 或 WebP 原图");
    };
    let (w, h) = reader.into_dimensions().context("截图文件已损坏")?;
    ensure!(
        matches!((w, h), (1280, 720) | (720, 1280)),
        "请用 1280×720 或 720×1280 原图，不要带模拟器边框"
    );
    let image = image::load_from_memory_with_format(&bytes, format)
        .context("无法解码截图")?
        .into_rgba8();
    RgbaFrame::from_capture(image.into_raw(), w, h)
}

const MAX_FRAMES: usize = 16;
const MAX_BATCH_BASE64: usize = 4 * MAX_BASE64;
const MAX_SPAN_MS: u64 = 600_000;
const MAX_CONTINUOUS_GAP_MS: u64 = 900;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct ReplayImage {
    image: String,
    at_ms: u64,
}

fn validate(images: &[ReplayImage]) -> Result<()> {
    ensure!(
        (2..=MAX_FRAMES).contains(&images.len()),
        "连帧复盘需要同一场战斗的 2 至 16 张原图"
    );
    ensure!(images[0].at_ms == 0, "首帧相对时间应为 0");
    let mut bytes = 0;
    for (index, item) in images.iter().enumerate() {
        let n = index + 1;
        ensure!(
            !item.image.is_empty() && item.image.len() <= MAX_BASE64,
            "第 {n} 张为空或超过 6 MB"
        );
        bytes += item.image.len();
        ensure!(
            bytes <= MAX_BATCH_BASE64,
            "这组图片合计超过 24 MB，请分段查看"
        );
        ensure!(
            index == 0 || item.at_ms > images[index - 1].at_ms,
            "第 {n} 张时间未向前推进，请检查是否重复选图"
        );
        ensure!(
            item.at_ms <= MAX_SPAN_MS,
            "同组截图跨度超过 10 分钟，请分段查看"
        );
    }
    Ok(())
}

fn new_round(config: CombatConfig) -> Round {
    let settings = RoundConfig {
        combat: config,
        ..Default::default()
    };
    let goals = GoalLedger::new(GoalConfig {
        actor: GoalActor::Top,
        section: GoalSection::FullFlow,
        opening_chapter: false,
        linked_s3: false,
        targets: Vec::new(),
        quotas: Default::default(),
    });
    Round::new(EngineConfig::default(), settings, goals, 0)
}

fn frame_problem(frame: FrameSnapshot) -> Option<&'static str> {
    if frame.flags.network_retry {
        Some("网络提示遮挡战场")
    } else if !frame.is_complete() || frame.rotation.is_none() {
        Some("战斗画面不完整或方向未核实")
    } else if frame.page != PageId::Battle {
        Some("未看到完整战斗界面，请选择我方回合的手牌原图")
    } else {
        None
    }
}

// Share the real visual path and one lazily loaded OCR model across an import.
// The caller drops each full-resolution image before decoding the next.
struct Reader<'a> {
    recognizer: Recognizer<'static>,
    session: Session,
    vision: Config,
    ocr: Option<LocalOcr>,
    models: Option<&'a ModelConfig>,
    targets: &'a CardTargets,
}

impl<'a> Reader<'a> {
    fn new(
        assets: Arc<Assets>,
        models: Option<&'a ModelConfig>,
        targets: &'a CardTargets,
    ) -> Result<Self> {
        Ok(Self {
            recognizer: Recognizer::from_shared(assets, None)?
                .with_combat_guide(targets.guide.clone()),
            session: Session::default(),
            vision: Config {
                locale: Some("zh-CN".into()),
                region: 0,
                farming_mode: true,
                season: None,
            },
            ocr: None,
            models,
            targets,
        })
    }

    fn observe(
        &mut self,
        image: &RgbaFrame,
        round: &Round,
        sequence: u64,
    ) -> Result<(FrameSnapshot, RoundObservation)> {
        let result =
            self.recognizer
                .read_live(image, &mut self.session, &self.vision, &StubOcr::default());
        let frame = result
            .frame
            .to_snapshot(sequence, FrameEvidence::default())
            .map_err(|_| anyhow::anyhow!("未识别完整画面"))?;
        if frame_problem(frame).is_some() {
            self.session = Session::default();
            return Ok((frame, RoundObservation::default()));
        }
        // The model and per-crop cache are shared with the name labels below.
        // Non-tactical plans must not acquire an OCR dependency.
        let ocr = if round.config.combat.priority == Priority::Tactical
            && let Some(models) = self.models
        {
            Some(self.ocr.get_or_insert_with(|| LocalOcr::load(models)) as &dyn OcrProvider)
        } else {
            None
        };
        let rules = self.recognizer.round_observation(
            image,
            &self.vision,
            &result,
            RoundVisionContext {
                config: &round.config,
                goals: &round.goals,
                generation: 0,
                ocr,
                skip_confirmation_ocr: false,
                expects_free_equipment: false,
            },
        );
        Ok((frame, rules))
    }

    fn advise(
        &mut self,
        image: &RgbaFrame,
        frame: FrameSnapshot,
        rules: &RoundObservation,
        combat: CombatConfig,
    ) -> Result<Value> {
        let battle = &rules.common.battle;
        let rotation = frame.rotation.context("未确认画面方向")?;
        let view = &battle.combat;
        let physical = |p: LogicalPoint| to_physical(p, rotation, image.source_size());
        let mut play = Value::Null;
        let (heading, reason) = if battle.enemy_info == Some(true) {
            (
                "怪物信息遮挡战场".to_owned(),
                "等信息层关闭再看手牌".to_owned(),
            )
        } else if battle.card_choice {
            ("自主选牌".to_owned(), "按提示选牌".to_owned())
        } else if battle.declaration_needed.or(battle.declaration_sample) == Some(true) {
            ("准备宣战".to_owned(), "还没到我方回合".to_owned())
        } else {
            match plan(view, combat) {
                Plan::Play {
                    index,
                    target,
                    cost,
                    budget,
                    count,
                    tactic_reason,
                } => {
                    let card = view.hand[index].context("未核实手牌位置")?;
                    let enemy = view
                        .enemies
                        .iter()
                        .flatten()
                        .position(|p| *p == target)
                        .context("未核实目标")?
                        + 1;
                    play = json!({
                        "slot":index+1,
                        "from":physical(card.point),
                        "to":physical(target),
                        "enemy":enemy,
                        "budget":budget,
                        "count":count,
                        "tacticReason":tactic_reason,
                    });
                    // The UI resolves target scope separately using the exact
                    // name. An aim point alone cannot prove single targeting.
                    let mut reason = format!("本手可打 {count} 张，共 {budget} 点。");
                    if let Some(tactic) = tactic_reason {
                        reason = format!("{tactic}。{reason}");
                    }
                    (
                        format!("第 {} 张 · {} · {} 费", index + 1, card.kind.label(), cost),
                        reason,
                    )
                }
                Plan::End(_) => ("没有能打的牌".to_owned(), "可手动结束回合。".to_owned()),
                Plan::Wait(why) => ("暂不出牌".to_owned(), why.to_owned()),
            }
        };
        let labels = if rules
            .battle_hand
            .iter()
            .any(|label| label != &Default::default())
        {
            rules.battle_hand.clone()
        } else if battle.enemy_info == Some(false) {
            let ocr = self.models.map(|models| {
                self.ocr.get_or_insert_with(|| LocalOcr::load(models)) as &dyn OcrProvider
            });
            self.targets
                .guide
                .read_hand_labels(image.view(rotation.into(), None), view, ocr)
        } else {
            Default::default()
        };
        let cards = view
            .hand
            .iter()
            .zip(labels)
            .enumerate()
            .take(usize::from(view.hand_count.unwrap_or_default()))
            .map(|(i, (card, label))| {
                json!({
                    "slot": i + 1,
                    "kind": card.map_or("未读", |c| c.kind.label()),
                    "cost": card.and_then(|c| c.cost),
                    "name": label.name,
                    "targetScope": label.name.as_deref().and_then(|name| self.targets.label(name)),
                    "catalogOwner": label.catalog_owner,
                    "portraitOwner": label.portrait_owner,
                    "ownerMarker": view.owner_markers[i].and_then(physical),
                    "tactic": view.tactics[i].label(),
                })
            })
            .collect::<Vec<_>>();
        let ego = battle.ego;
        let ready = ego
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| (s.ready == Some(true)).then_some(i + 1))
            .collect::<Vec<_>>();
        let (enemy_counts, enemy_vitals): (Vec<_>, Vec<_>) = view
            .enemies
            .iter()
            .enumerate()
            .filter_map(|(i, enemy)| enemy.map(|_| (view.enemy_counts[i], view.enemy_vitals[i])))
            .unzip();
        Ok(json!({
            "title": heading, "reason": reason, "move": play,
            "ap": view.ap, "auto": view.auto, "manualLock": view.manual_lock,
            "hand": cards, "handCount": view.hand_count,
            "enemyCount": enemy_counts.len(), "enemyCounts": enemy_counts,
            "width": image.source_size()[0], "height": image.source_size()[1],
            "ep": ego.ep, "skills": ready, "hp": view.team_vitals.hp_percent,
            "teamVitals": view.team_vitals, "enemyVitals": enemy_vitals,
        }))
    }
}

pub(super) fn inspect(
    assets: Arc<Assets>,
    data: &str,
    priority: Priority,
    target: Target,
    models: Option<&ModelConfig>,
    targets: &CardTargets,
) -> Result<Value> {
    let image = decode_image(data)?;
    let mut reader = Reader::new(assets, models, targets)?;
    let combat = CombatConfig {
        mode: TaskMode::Current,
        strategy: Strategy::Suggest,
        priority,
        target,
        ..Default::default()
    };
    let (frame, rules) = reader.observe(&image, &new_round(combat), 1)?;
    if let Some(problem) = frame_problem(frame) {
        bail!(problem);
    }
    reader.advise(&image, frame, &rules, combat)
}

// Each supplied picture enters the same engine exactly once, even when the
// original is unchanged. Assumed delivery is not evidence of a hand change.
struct Replay {
    round: Round,
    pending_frame: Option<u64>,
    stopped: bool,
}

fn trace(kind: &str, title: &str, reason: &str, source: Option<u64>) -> Value {
    json!({"kind":kind,"title":title,"reason":reason,"source":source})
}

impl Replay {
    fn new(combat: CombatConfig) -> Self {
        Self {
            round: new_round(combat),
            pending_frame: None,
            stopped: false,
        }
    }

    fn step(&mut self, at: u64, frame: FrameSnapshot, rules: &RoundObservation) -> Value {
        if self.stopped {
            return trace(
                "stopped",
                "回放已停止",
                "需要手动接管，接下来只看每张图的建议。",
                None,
            );
        }
        let before = self.round.combat.pending_action();
        let previous = self.pending_frame;
        let played = self.round.combat.cards_played;
        let turns = self.round.combat.turns;
        let step = self.round.on_frame(at, frame, rules);
        match step.engine {
            EngineStep::Act(intent) if step.domain == DecisionDomain::Battle => {
                self.pending_frame = Some(frame.sequence);
                let state = &self.round.combat;
                let row = if intent.action == ActionTag::BattlePlay {
                    let mut row = trace(
                        "play",
                        &state.decision,
                        "模拟打出这张牌，等下一张截图确认。",
                        None,
                    );
                    row["slot"] = json!(state.selected_slot.map(|n| n + 1));
                    row
                } else {
                    trace("action", &state.decision, &state.reason, None)
                };
                // No driver is constructed. This report starts the production
                // pending window but cannot itself increment the play count.
                self.round.control(
                    at,
                    EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                );
                row
            }
            EngineStep::HoldForUser(_) => {
                self.stopped = true;
                trace("hold", "需要手动接管", &self.round.combat.reason, previous)
            }
            EngineStep::Wait(WaitReason::Confirming) => trace(
                "wait",
                "核对战斗页面",
                "还需下一帧确认页面，暂不出牌。",
                previous,
            ),
            EngineStep::Wait(WaitReason::BackoffUntil(until)) => trace(
                "wait",
                "操作后冷却",
                &format!("再等 {} 毫秒。", until.saturating_sub(at)),
                previous,
            ),
            EngineStep::Wait(_) if step.domain == DecisionDomain::Battle => {
                let state = &self.round.combat;
                if before.is_some() && state.pending_action().is_none() {
                    self.pending_frame = None;
                    if state.cards_played > played {
                        trace("verified", "已出牌", "这张牌已打出。", previous)
                    } else if state.turns > turns {
                        trace("verified", "回合已切换", "新回合开始了。", previous)
                    } else if before == Some(ActionTag::BattlePlay) {
                        trace(
                            "changed",
                            "画面已变，这张牌不计入出牌数",
                            &state.reason,
                            previous,
                        )
                    } else {
                        trace("changed", "操作区已更新", &state.reason, previous)
                    }
                } else {
                    trace("wait", &state.decision, &state.reason, previous)
                }
            }
            EngineStep::Wait(_) => {
                trace("wait", "等待有效画面", "本帧尚未满足出牌条件。", previous)
            }
            _ => {
                self.stopped = true;
                trace(
                    "hold",
                    "回放已停止",
                    "战斗之外的操作或恢复不在复盘中执行。",
                    previous,
                )
            }
        }
    }
}

pub(super) fn replay(
    assets: Arc<Assets>,
    images: &[ReplayImage],
    priority: Priority,
    target: Target,
    models: Option<&ModelConfig>,
    targets: &CardTargets,
) -> Result<Value> {
    validate(images)?;
    let combat = CombatConfig {
        mode: TaskMode::Current,
        strategy: Strategy::Yuki,
        priority,
        target,
        auto_end_turn: true,
        ..Default::default()
    };
    let mut reader = Reader::new(assets, models, targets)?;
    let mut simulation = Replay::new(combat);
    let mut rows = Vec::with_capacity(images.len());
    let mut interrupted = false;
    for (index, item) in images.iter().enumerate() {
        let n = index as u64 + 1;
        let image = decode_image(&item.image)
            .map_err(|error| anyhow::anyhow!("第 {n} 张无法加载。{error}"))?;
        let gap = index > 0 && item.at_ms - images[index - 1].at_ms > MAX_CONTINUOUS_GAP_MS;
        let restart = (gap || interrupted) && !simulation.stopped;
        if restart {
            simulation = Replay::new(combat);
            reader.session = Session::default();
        }
        let (frame, rules) = reader
            .observe(&image, &simulation.round, n)
            .map_err(|error| anyhow::anyhow!("第 {n} 张无法识别。{error}"))?;
        let mut row = if let Some(problem) = frame_problem(frame) {
            interrupted = true;
            json!({"title":"暂停看牌","reason":problem,"hand":[],"move":null,
                "trace":trace("break","没看清画面，回放中断",problem,None)})
        } else {
            interrupted = false;
            let mut row = reader
                .advise(&image, frame, &rules, combat)
                .map_err(|error| anyhow::anyhow!("第 {n} 张无法判断。{error}"))?;
            let mut review = simulation.step(item.at_ms, frame, &rules);
            if restart && review["kind"] == "wait" {
                review = trace(
                    "reset",
                    "从这张图重新开始",
                    if gap {
                        "截图相隔超过 900 毫秒，上次操作不计。"
                    } else {
                        "中间画面不完整，不沿用此前的出牌记录。"
                    },
                    None,
                );
            }
            row["trace"] = review;
            row
        };
        row["atMs"] = json!(item.at_ms);
        rows.push(row);
    }
    Ok(json!({"frames":rows}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_limits_keep_image_sizes_and_relative_time_bounded() {
        let frame = |at_ms| ReplayImage {
            image: "AA==".to_owned(),
            at_ms,
        };
        assert!(validate(&[frame(0), frame(1)]).is_ok());
        assert!(validate(&[frame(0)]).is_err());
        assert!(validate(&(0..17).map(frame).collect::<Vec<_>>()).is_err());
        assert!(validate(&[frame(1), frame(2)]).is_err());
        assert!(validate(&[frame(0), frame(12), frame(12)]).is_err());
        assert!(validate(&[frame(0), frame(20), frame(19)]).is_err());
        assert!(validate(&[frame(0), frame(MAX_SPAN_MS + 1)]).is_err());
        let mut full = (0..5).map(frame).collect::<Vec<_>>();
        for f in &mut full[..4] {
            f.image = "A".repeat(MAX_BASE64);
        }
        assert!(validate(&full[..4]).is_ok());
        assert!(validate(&full).unwrap_err().to_string().contains("24 MB"));
        full[0].image.push('A');
        assert!(
            validate(&full[..2])
                .unwrap_err()
                .to_string()
                .contains("第 1 张")
        );
    }

    #[test]
    fn replay_uses_real_session_feedback_before_counting_or_repeating_a_card() {
        use sugar_core::combat::{CardKind, CombatCard};
        let mut replay = Replay::new(CombatConfig {
            mode: TaskMode::Current,
            strategy: Strategy::Yuki,
            ..Default::default()
        });
        let mut obs = RoundObservation::default();
        let battle = &mut obs.common.battle;
        battle.enemy_info = Some(false);
        battle.declaration_sample = Some(false);
        let v = &mut battle.combat;
        v.signature = 1;
        v.auto = Some(false);
        v.auto_point = Some([1063, 38].into());
        v.ap = Some(3);
        v.hand_count = Some(2);
        v.end_turn = Some([1187, 624].into());
        v.enemies[0] = Some([920, 344].into());
        v.hand[0] = Some(CombatCard {
            point: [490, 612].into(),
            cost: Some(0),
            kind: CardKind::Skill,
            identity: 0x8989,
        });
        v.hand[1] = Some(CombatCard {
            point: [690, 612].into(),
            cost: Some(1),
            kind: CardKind::Attack,
            identity: 0x1010,
        });
        let step = |replay: &mut Replay, n, obs: &RoundObservation| {
            replay.step((n - 1) * 300, FrameSnapshot::known(n, PageId::Battle), obs)
        };
        assert_eq!(step(&mut replay, 1, &obs)["kind"], "wait");
        assert_eq!(step(&mut replay, 2, &obs)["kind"], "wait");
        let sent = step(&mut replay, 3, &obs);
        assert_eq!(sent["kind"], "play");
        assert_eq!(sent["slot"], 1);
        for n in 4..=6 {
            let waiting = step(&mut replay, n, &obs);
            assert_eq!(waiting["kind"], "wait");
            assert_eq!(waiting["source"], 3);
        }
        assert_eq!(replay.round.combat.cards_played, 0);
        obs.common.battle.combat.hand_count = Some(1);
        obs.common.battle.combat.hand[1] = None;
        for n in 7..=8 {
            assert_eq!(step(&mut replay, n, &obs)["kind"], "wait");
        }
        assert_eq!(replay.round.combat.cards_played, 0, "wrong card left");
        obs.common.battle.combat.hand[0].as_mut().unwrap().identity = 0x1010;
        assert_eq!(step(&mut replay, 9, &obs)["kind"], "wait");
        let result = step(&mut replay, 10, &obs);
        assert_eq!(result["kind"], "verified");
        assert_eq!(result["source"], 3);
        assert_eq!(replay.round.combat.cards_played, 1);

        let mut stalled = Replay::new(replay.round.config.combat);
        let mut play_count = 0;
        let mut hold_count = 0;
        for n in 1..=16 {
            let row = stalled.step((n - 1) * 600, FrameSnapshot::known(n, PageId::Battle), &obs);
            play_count += usize::from(row["kind"] == "play");
            hold_count += usize::from(row["kind"] == "hold");
            if n == 16 {
                assert_eq!(row["kind"], "stopped");
            }
        }
        assert_eq!((play_count, hold_count), (1, 1));
        assert_eq!(stalled.round.combat.cards_played, 0);
    }

    #[test]
    #[ignore = "original captures replayed with a synthetic clock, no live inputs"]
    fn sequence_of_originals_respects_breaks_and_pending_feedback() {
        let root = std::path::PathBuf::from(std::env::var_os("SUGAR_BATTLE_CORPUS").unwrap());
        let installed = std::path::PathBuf::from(std::env::var_os("SUGAR_TEST_ROOT").unwrap());
        let sandbox = tempfile::tempdir().unwrap();
        let store = crate::platform::PlatformStore::for_executable(
            sandbox.path().to_owned(),
            &installed.join("友纪战力巡查终端.exe"),
            None,
            true,
        )
        .unwrap();
        let prefs = store.preferences().unwrap();
        let (archive, assets) = store.assets(&prefs).unwrap();
        let raw = |name: &str| STANDARD.encode(std::fs::read(root.join(name)).unwrap());
        let first = raw("assets/回归样本/战斗/双按钮控制/hand-count-lit-battle.png");
        let home = raw(
            "exports/截图分类/语言待核/入口与法典/游戏主页/入口与法典_游戏主页_home-verified-before-entry_8edee3c180.png",
        );
        let five = raw(
            "checks/evidence/20261122-s5-reliable-completion/国服/1795400467-58de1bfe/操作后/004692-003935.png",
        );
        let mut sequence = (0..9)
            .map(|i| ReplayImage {
                image: first.clone(),
                at_ms: 300 * i,
            })
            .collect::<Vec<_>>();
        sequence[6].image = home;
        sequence[8].image = five;
        sequence[8].at_ms += 1000;
        let simulated = replay(
            Arc::clone(&assets),
            &sequence,
            Priority::Balanced,
            Target::Center,
            prefs.models().unwrap().as_ref(),
            &CardTargets::load(archive.parent()),
        )
        .unwrap();
        println!("{simulated}");
        let f = &simulated["frames"];
        assert_eq!(f[0]["trace"]["kind"], "wait");
        assert_eq!(f[2]["trace"]["kind"], "action");
        assert_eq!(f[2]["trace"]["title"], "关闭游戏自律");
        assert_eq!(f[2]["hand"][1]["name"], "水之源");
        assert_eq!(f[5]["trace"]["kind"], "wait");
        assert_eq!(f[5]["trace"]["source"], 3);
        assert_eq!(f[6]["trace"]["kind"], "break");
        assert_eq!(f[7]["trace"]["kind"], "reset");
        assert!(f[7]["trace"]["source"].is_null());
        assert_eq!(f[8]["trace"]["kind"], "reset");
        assert_eq!(f[8]["enemyCount"], 5);
        assert_eq!(f[8]["enemyCounts"].as_array().unwrap().len(), 5);
        assert_eq!(f[8]["enemyVitals"].as_array().unwrap().len(), 5);
        assert_eq!(f[8]["teamVitals"]["hpPercent"], f[8]["hp"]);
        let tactical = replay(
            Arc::clone(&assets),
            &sequence,
            Priority::Tactical,
            Target::Center,
            prefs.models().unwrap().as_ref(),
            &CardTargets::load(archive.parent()),
        )
        .unwrap();
        println!("{}", json!({"tacticalSeries":tactical}));
        let frames = &tactical["frames"];
        if archive
            .parent()
            .unwrap()
            .join("combat-portraits.json")
            .is_file()
        {
            assert_eq!(frames[8]["hand"][2]["portraitOwner"], "罗丝薇瑟");
            assert!(frames[8]["hand"][3]["portraitOwner"].is_null());
        }
        if archive
            .parent()
            .unwrap()
            .join("combat-owners.json")
            .is_file()
        {
            assert!(frames[8]["hand"][0]["catalogOwner"].is_null());
            assert_eq!(frames[8]["hand"][2]["catalogOwner"], "罗丝薇瑟");
        }
        let shield = inspect(
            Arc::clone(&assets),
            &raw("checks/evidence/20261202-v3-056-s5-direct-removal/foreground-cn-1796618086336-material.png"),
            Priority::Tactical,
            Target::Center,
            prefs.models().unwrap().as_ref(),
            &CardTargets::load(archive.parent()),
        ).unwrap();
        println!("{}", json!({"shield":shield}));
        assert_eq!(shield["teamVitals"]["shield"], 77);
        assert_eq!(shield["teamVitals"]["hp"], 1738);
        assert_eq!(shield["teamVitals"]["maxHp"], 1738);
        assert_eq!(frames[0]["teamVitals"]["hp"], 3504);
        assert_eq!(frames[0]["teamVitals"]["maxHp"], 3504);
        assert_eq!(frames[8]["teamVitals"]["hp"], 2004);
        assert_eq!(frames[8]["teamVitals"]["maxHp"], 2641);
        sequence[0].image = "bad".into();
        assert!(
            replay(
                assets,
                &sequence,
                Priority::Attack,
                Target::Left,
                None,
                &CardTargets::default()
            )
            .unwrap_err()
            .to_string()
            .contains("第 1 张")
        );
    }
    #[test]
    fn refuses_invalid_data_and_does_not_rescale() {
        assert!(decode_image("not a png").is_err());
        assert!(decode_image(&"A".repeat(MAX_BASE64 + 1)).is_err());
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(640, 360)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        assert!(
            decode_image(&STANDARD.encode(bytes.get_ref()))
                .err()
                .unwrap()
                .to_string()
                .contains("1280")
        );
    }

    #[test]
    #[ignore = "local battle captures, no emulator or connection"]
    fn actual_hand_and_wrong_screen() {
        let base = std::path::PathBuf::from(std::env::var_os("SUGAR_BATTLE_CORPUS").unwrap());
        let assets =
            Arc::new(Assets::load_runtime(std::env::var_os("SUGAR_BATTLE_ZIP").unwrap()).unwrap());
        let sample = |path: &str, priority| {
            let bytes = std::fs::read(base.join(path)).unwrap();
            inspect(
                Arc::clone(&assets),
                &STANDARD.encode(bytes),
                priority,
                Target::Center,
                None,
                &CardTargets::default(),
            )
        };
        let hand = "assets/回归样本/战斗/双按钮控制/hand-count-lit-battle.png";
        let balanced = sample(hand, Priority::Balanced).unwrap();
        println!("{balanced}");
        assert_eq!(balanced["ap"], 3);
        assert_eq!(balanced["handCount"], 5);
        assert_eq!(balanced["auto"], true);
        assert_eq!(balanced["move"]["slot"], 2);
        assert_eq!(balanced["enemyCount"], 1);
        let tactical = sample(hand, Priority::Tactical).unwrap();
        assert_eq!(tactical["move"], balanced["move"]);
        assert_eq!(tactical["hand"], balanced["hand"]);
        let attack = sample(hand, Priority::Attack).unwrap();
        println!("{attack}");
        assert_eq!(attack["move"]["slot"], 5);
        assert!(sample("exports/截图分类/语言待核/入口与法典/游戏主页/入口与法典_游戏主页_home-verified-before-entry_8edee3c180.png",Priority::Balanced).is_err());
    }

    #[test]
    #[ignore = "local portable OCR and mainland original"]
    fn actual_hand_names_from_the_portable_preset() {
        let root = std::path::PathBuf::from(std::env::var_os("SUGAR_BATTLE_CORPUS").unwrap());
        let installed = std::path::PathBuf::from(std::env::var_os("SUGAR_TEST_ROOT").unwrap());
        let sandbox = tempfile::tempdir().unwrap();
        let store = crate::platform::PlatformStore::for_executable(
            sandbox.path().to_owned(),
            &installed.join("友纪战力巡查终端.exe"),
            None,
            true,
        )
        .unwrap();
        let prefs = store.preferences().unwrap();
        let (archive, assets) = store.assets(&prefs).unwrap();
        let input =
            std::fs::read(root.join("assets/回归样本/战斗/双按钮控制/hand-count-lit-battle.png"))
                .unwrap();
        let data = STANDARD.encode(input);
        let targets = CardTargets::load(archive.parent());
        let inspect_sample = |priority| {
            inspect(
                Arc::clone(&assets),
                &data,
                priority,
                Target::Center,
                prefs.models().unwrap().as_ref(),
                &targets,
            )
            .unwrap()
        };
        let loaded = inspect_sample(Priority::Balanced);
        assert_eq!(loaded["hand"][1]["name"], "水之源");
        assert_eq!(loaded["hand"][4]["name"], "剑光");
        assert!(loaded["hand"][0]["ownerMarker"].is_array());
        assert!(loaded["hand"][1]["ownerMarker"].is_null());
        assert!(loaded["hand"][4]["ownerMarker"].is_array());
        if archive
            .parent()
            .unwrap()
            .join("combat-owners.json")
            .is_file()
        {
            assert_eq!(loaded["hand"][1]["catalogOwner"], "米卡");
            assert_eq!(loaded["hand"][4]["catalogOwner"], "海德玛丽");
        } else {
            assert!(loaded["hand"][1]["catalogOwner"].is_null());
        }
        let has_tags = |v: &Value| {
            v["hand"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["tactic"] != "")
        };
        assert!(!has_tags(&loaded));
        println!("{loaded}");
        let tactical = inspect_sample(Priority::Tactical);
        assert_eq!(tactical["hand"][1]["name"], "水之源");
        assert_eq!(tactical["hand"][4]["name"], "剑光");
        if !targets.guide.has_tactics() {
            assert!(!has_tags(&tactical));
            assert_eq!(loaded["move"], tactical["move"]);
        } else {
            assert!(has_tags(&tactical));
            assert_eq!(tactical["hand"][0]["tactic"], "治愈");
            assert_eq!(tactical["hand"][1]["tactic"], "治愈并回复行动点");
            assert_eq!(tactical["move"]["slot"], 2);
            assert!(
                tactical["move"]["tacticReason"]
                    .as_str()
                    .unwrap()
                    .contains("回复行动点")
            );
        }
        println!("{}", json!({"tactical":tactical}));
    }

    #[test]
    fn optional_target_labels_only_apply_to_exact_names() {
        let targets = CardTargets {
            scopes: BTreeMap::from([(
                format!("{:x}", Sha256::digest("练习牌".as_bytes())),
                TargetScope::Enemy,
            )]),
            ..Default::default()
        };
        assert_eq!(targets.label("练习牌"), Some("指定敌人"));
        assert_eq!(targets.label("练习"), None);
    }
}
