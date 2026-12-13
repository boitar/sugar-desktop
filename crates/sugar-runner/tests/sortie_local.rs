//! Local, read-only CN captures and labelled OCR fixtures. No driver or device.
//! Run each backend in a separate process for ONNX Runtime DLL isolation.
use std::{
    env,
    path::{Path, PathBuf},
};
use sugar_core::{
    ActionTag, DeliveryReport, EngineEvent, EngineStep, GoalLedger, InputCommand, PageId,
    PauseReason,
    combat::{CombatConfig, Priority, Strategy, Target, TaskMode},
    round::Round,
    settings::{SettingsCatalog, SugarSettings},
    sortie::SortiePanel,
};
use sugar_ocr_onnx::{LocalOcr, ModelConfig, ModelHashes};
use sugar_runner::{LiveObserver, Observer, RunConfiguration};
use sugar_vision::{Config, OcrResult, OcrSite, Rect, RgbaFrame, Rotation};

#[path = "fixtures/hand.rs"]
mod hand;

fn dir(name: &str) -> PathBuf {
    env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {name}"))
}

fn models() -> ModelConfig {
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../../../docs/portable-ocr-models.json")).unwrap();
    let hash = |key: &str| {
        let hex = manifest[key]["sha256"].as_str().unwrap();
        std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
    };
    let config = ModelConfig::from_directory(
        dir("SUGAR_AUDIT_OCR"),
        ModelHashes {
            detector: hash("detector"),
            recognizer: hash("recognizer"),
            dictionary: hash("dictionary"),
            runtime: hash("runtime"),
        },
    );
    if env::var_os("SUGAR_AUDIT_CPU").is_some() {
        config
    } else {
        config.prefer_directml()
    }
}

fn setup() -> (LiveObserver<LocalOcr>, Round) {
    let vision = Config {
        locale: Some("zh-CN".into()),
        farming_mode: true,
        ..Config::default()
    };
    let observer =
        LiveObserver::load_local(dir("SUGAR_AUDIT_ASSETS"), vision.clone(), Some(&models()))
            .unwrap();
    let expect = if env::var_os("SUGAR_AUDIT_CPU").is_some() {
        "CPU"
    } else {
        "DirectML + CPU"
    };
    assert_eq!(
        observer.ocr_backend_name(),
        Some(expect),
        "{:?}",
        observer.ocr_unavailable_reason()
    );
    println!("sortie backend {expect}");
    let catalog = SettingsCatalog::new(observer.assets()).unwrap();
    let current = SugarSettings::defaults(&catalog)
        .unwrap()
        .compile(&catalog, false)
        .unwrap();
    let mut config = RunConfiguration {
        engine: current.engine,
        rules: current.round,
        goals: GoalLedger::new(current.goals),
        vision,
    };
    config
        .set_combat(CombatConfig {
            mode: TaskMode::Sortie,
            strategy: Strategy::Yuki,
            priority: Priority::Attack,
            target: Target::Right,
            accept_entry_cost: true,
            difficulty: Some(65),
            ..Default::default()
        })
        .unwrap();
    observer.prepare(&mut config.rules);
    let round = Round::new(config.engine, config.rules, config.goals, 0);
    (observer, round)
}

fn frame(path: &Path) -> RgbaFrame {
    let image = image::open(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .into_rgba8();
    assert_eq!(image.dimensions(), (1280, 720));
    RgbaFrame::new(image.into_raw()).unwrap()
}

fn execute(
    observer: &mut LiveObserver<LocalOcr>,
    round: &mut Round,
    path: &Path,
    now: u64,
) -> EngineStep {
    let input = frame(path);
    execute_input(
        observer,
        round,
        &input,
        path.file_name().unwrap().to_string_lossy().as_ref(),
        now,
    )
}

fn execute_input(
    observer: &mut LiveObserver<LocalOcr>,
    round: &mut Round,
    input: &RgbaFrame,
    label: &str,
    now: u64,
) -> EngineStep {
    for offset in [0, 250, 530, 810, 1100] {
        let sequence = now + offset;
        let observed = observer
            .observe(input, sequence, &round.config, &round.goals)
            .unwrap();
        if offset == 0 {
            if observed.rules.sortie.panel == SortiePanel::Home {
                assert!(matches!(
                    observed.diagnosis.frame.page,
                    PageId::Home | PageId::HomeAlternate
                ));
            }
            println!(
                "{} → {:?}/{:?} {:?} {:?}",
                label,
                observed.diagnosis.frame.page,
                observed.rules.sortie.panel,
                observed.diagnosis.frame.rotation,
                observed.diagnosis.proof
            );
        }
        let step = round
            .on_frame(sequence, observed.diagnosis.frame, &observed.rules)
            .engine;
        if !matches!(step, EngineStep::Wait(_)) || offset == 1100 {
            return step;
        }
    }
    unreachable!()
}

#[test]
#[ignore = "requires local OCR bundle, runtime data and real mainland home / non-sortie captures"]
fn real_home_uses_the_sortie_shortcut_and_existing_farm_pages_are_not_entered() {
    let (mut observer, mut round) = setup();
    let root = dir("SUGAR_AUDIT_ASCRIPT_IMAGES");
    let ocr = LocalOcr::load(&models());
    let goals = round.goals.clone();
    let mut num = 0;
    let mut now = 1;
    let mut recognized = 0;
    for file in std::fs::read_dir(dir("SUGAR_SORTIE_HOME_FIXTURES")).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "png") {
            continue;
        }
        let image = frame(&path);
        let crop = image
            .view(Rotation::Normal, None)
            .crop(Rect {
                x: 1090,
                y: 144,
                w: 154,
                h: 208,
            })
            .unwrap();
        if let Some(OcrResult::Text(lines)) = ocr.infer(OcrSite::EntryList, crop).unwrap()
            && lines.iter().any(|line| line.text.trim() == "出击")
        {
            recognized += 1;
        }
        round.restart(now, &goals);
        observer.clear();
        num += 1;
        let step = execute(&mut observer, &mut round, &path, now + 10);
        let EngineStep::Act(intent) = step else {
            panic!("{path:?}: {step:?}")
        };
        assert_eq!(intent.action, ActionTag::SortieOpen);
        assert_eq!(intent.input, InputCommand::Tap([1150, 192].into()));
        assert_eq!(round.sortie.completed(), 0);
        now += 2_000;
    }
    println!("home captures {num}, standalone OCR label hits {recognized}");
    assert!(num > 0);
    assert_eq!(recognized, num);
    for file in [
        "入口/法典槽位/codex-slot-0-0.png",
        "战斗/双按钮控制/hand-count-lit-battle.png",
        "入口/结果结算/normal-observed.png",
    ] {
        round.restart(now, &goals);
        observer.clear();
        let step = execute(
            &mut observer,
            &mut round,
            &root.join("回归样本").join(file),
            now + 10,
        );
        assert_eq!(
            step,
            EngineStep::HoldForUser(PauseReason::BattleTakeover),
            "{file}"
        );
        assert_eq!(round.sortie.completed(), 0);
        now += 2_000;
    }
}

fn battle_without_auto_controls(battle: &Path) -> RgbaFrame {
    // Farm capture with the auto controls hidden in memory to simulate sortie.
    let original = frame(battle);
    let mut pixels = original.bytes().to_vec();
    for row in pixels.as_chunks_mut::<{ 1280 * 4 }>().0.iter_mut().take(70) {
        row[1010 * 4..1190 * 4].fill(0);
    }
    RgbaFrame::new(pixels).unwrap()
}

fn confirmed_play(observer: &mut LiveObserver<LocalOcr>, round: &mut Round, now: u64) {
    let assets = dir("SUGAR_AUDIT_ASCRIPT_IMAGES");
    let manual = |path: &str| {
        let mut image = image::open(assets.parent().unwrap().join(path))
            .unwrap()
            .into_rgba8();
        hand::manual(&mut image);
        RgbaFrame::new(image.into_raw()).unwrap()
    };
    let before = manual(hand::BEFORE);
    let after = manual(hand::AFTER);
    let step = execute_input(observer, round, &before, "manual battle", now);
    let EngineStep::Act(intent) = step else {
        panic!("missing play: {step:?} · {}", round.combat.reason)
    };
    assert_eq!(intent.action, ActionTag::BattlePlay);
    let InputCommand::Swipe { from, to, .. } = intent.input else {
        panic!("expected a drag")
    };
    assert!(hand::expected_drag(from.0, to.0), "{from:?} → {to:?}");
    assert_eq!(
        (round.combat.view.hand_count, round.combat.view.ap),
        (Some(5), Some(3))
    );
    assert_eq!(round.combat.cards_played, 0);
    round.control(
        now + 1200,
        EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
    );
    assert_eq!(round.combat.pending_action(), Some(ActionTag::BattlePlay));
    // Simulated delivery and a stale hand must not earn play credit.
    for (offset, image, count) in [
        (1900, &before, 0),
        (2150, &before, 0),
        (2400, &after, 0),
        (2650, &after, 1),
    ] {
        let at = now + offset;
        let observed = observer
            .observe(image, at, &round.config, &round.goals)
            .unwrap();
        assert_eq!(observed.diagnosis.frame.page, PageId::Battle);
        let decision = round.on_frame(at, observed.diagnosis.frame, &observed.rules);
        assert!(
            matches!(decision.engine, EngineStep::Wait(_)),
            "{:?}",
            decision.engine
        );
        assert_eq!(round.combat.cards_played, count, "offset {offset}");
    }
    assert_eq!(
        (round.combat.view.hand_count, round.combat.view.ap),
        (Some(4), Some(2))
    );
    assert_eq!(round.combat.pending_action(), None);
    assert_eq!(round.sortie.completed(), 0);
    println!("simulated delivery: {from:?} → {to:?}, hand 5 → 4, AP 3 → 2, one verified play");
}

#[test]
fn labelled_attack_rejects_the_left_enemy_and_the_wrong_card() {
    assert!(hand::expected_drag([606, 593], [1080, 404]));
    assert!(!hand::expected_drag([606, 593], [815, 396]));
    assert!(!hand::expected_drag([480, 593], [1080, 404]));
}

#[test]
#[ignore = "requires local OCR, synthetic team10 and result panels, and a CN battle capture"]
fn paid_sortie_enters_battle_after_a_delayed_team_transition() {
    let (mut observer, mut round) = setup();
    let labels = dir("SUGAR_SORTIE_LABEL_FIXTURES");
    let team = frame(&labels.join("team10.png"));
    let battle = battle_without_auto_controls(
        &dir("SUGAR_AUDIT_ASCRIPT_IMAGES")
            .join("回归样本/战斗/双按钮控制/hand-count-lit-battle.png"),
    );
    for now in [100, 320, 600, 1250, 1800] {
        let seen = observer
            .observe(&team, now, &round.config, &round.goals)
            .unwrap();
        assert_eq!(seen.rules.sortie.panel, SortiePanel::Formation);
        assert_eq!(seen.rules.sortie.entry_cost, Some(10));
        let step = round
            .on_frame(now, seen.diagnosis.frame, &seen.rules)
            .engine;
        println!("team10 t={now}: {step:?} · {}", round.sortie.reason());
        match step {
            EngineStep::Act(intent) if now == 600 => {
                assert_eq!(intent.action, ActionTag::SortieStart);
                round.control(
                    610,
                    EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                );
            }
            EngineStep::Wait(_) if now != 600 => {}
            other => panic!("unexpected team input or pause at {now}: {other:?}"),
        }
    }
    assert_eq!(round.sortie.completed(), 0);
    let step = execute_input(
        &mut observer,
        &mut round,
        &battle,
        "simulated sortie battle",
        1900,
    );
    assert!(
        matches!(step, EngineStep::Wait(_)),
        "hidden controls: {step:?}"
    );
    assert_eq!(round.engine.current_page(), Some(PageId::Battle));
    assert_eq!(round.sortie.completed(), 0);
    confirmed_play(&mut observer, &mut round, 3300);
    let end = execute(&mut observer, &mut round, &labels.join("won.png"), 6300);
    assert_eq!(end, EngineStep::HoldForUser(PauseReason::SortieComplete));
    assert_eq!((round.sortie.completed(), round.sortie.wins()), (1, 1));
}

#[test]
#[ignore = "requires local OCR bundle and simulated text/button panels; does not certify a live run"]
fn synthetic_panels_through_the_real_detector_recognizer_and_round() {
    let (mut observer, mut round) = setup();
    let labels = dir("SUGAR_SORTIE_LABEL_FIXTURES");
    let mut now = 100;
    for (name, expected) in [
        ("level", ActionTag::SortieDifficulty),
        ("lobby", ActionTag::SortieOpen),
        ("team10", ActionTag::SortieStart),
        ("confirm", ActionTag::SortieStart),
        ("resume", ActionTag::SortieContinue),
    ] {
        let path = labels.join(format!("{name}.png"));
        let step = execute(&mut observer, &mut round, &path, now);
        let EngineStep::Act(intent) = step else {
            panic!("{path:?}: {step:?} · {}", round.sortie.reason())
        };
        assert_eq!(intent.action, expected);
        if name == "confirm" {
            let InputCommand::Tap(point) = intent.input else {
                panic!("simulation selection")
            };
            assert!(
                point.0[0].abs_diff(490) < 10 && point.0[1].abs_diff(584) < 10,
                "must select the free simulation, not the paid option {point:?}"
            );
        }
        round.control(
            now + 1_300,
            EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
        );
        now += 2_200;
    }
    let battle = dir("SUGAR_AUDIT_ASCRIPT_IMAGES")
        .join("回归样本/战斗/双按钮控制/hand-count-lit-battle.png");
    let manual = battle_without_auto_controls(&battle);
    let observed = observer
        .observe(&manual, now, &round.config, &round.goals)
        .unwrap();
    assert_eq!(observed.diagnosis.frame.page, PageId::Battle);
    assert_eq!(observed.rules.common.battle.combat.auto, None);
    let mut altered = manual.bytes().to_vec();
    for (n, row) in altered
        .as_chunks_mut::<{ 1280 * 4 }>()
        .0
        .iter_mut()
        .enumerate()
    {
        if (44..79).contains(&n) {
            row.copy_within(179 * 4..335 * 4, 502 * 4);
        }
        if (85..145).contains(&n) {
            row.copy_within(760 * 4..954 * 4, 980 * 4);
        }
    }
    let additional = RgbaFrame::new(altered).unwrap();
    let extra = observer
        .observe(&additional, now + 1, &round.config, &round.goals)
        .unwrap();
    assert_eq!(extra.diagnosis.frame.page, PageId::Battle);
    println!(
        "synthetic extra portraits and second enemy → {:?}, {:?}",
        extra.diagnosis.frame.page, extra.rules.common.battle.combat.enemies
    );
    let combat = execute_input(
        &mut observer,
        &mut round,
        &manual,
        "synthetic-hidden-auto",
        now + 2,
    );
    assert!(
        matches!(combat, EngineStep::Wait(_)),
        "hidden controls: {combat:?}"
    );
    now += 1400;
    confirmed_play(&mut observer, &mut round, now);
    let end = execute(
        &mut observer,
        &mut round,
        &labels.join("won.png"),
        now + 3_000,
    );
    assert_eq!(end, EngineStep::HoldForUser(PauseReason::SortieComplete));
    assert_eq!((round.sortie.completed(), round.sortie.wins()), (1, 1));
    now += 4_500;
    round.restart(now, &round.goals.clone());
    let resume = execute(
        &mut observer,
        &mut round,
        &labels.join("resume.png"),
        now + 10,
    );
    let EngineStep::Act(intent) = resume else {
        panic!("{resume:?}")
    };
    round.control(
        now + 1200,
        EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
    );
    assert_eq!(
        execute(&mut observer, &mut round, &battle, now + 1800),
        EngineStep::HoldForUser(PauseReason::BattleTakeover)
    );
    assert_eq!(round.sortie.completed(), 0);
    for (name, is_visible) in [
        (
            "素材库/原图/战斗/S5_凝结于雪上的约定/塞内克图斯/塞内克图斯_2492d7d928f1.png",
            true,
        ),
        ("回归样本/战斗/双按钮控制/controls-hidden.png", false),
    ] {
        let sample = frame(&dir("SUGAR_AUDIT_ASCRIPT_IMAGES").join(name));
        let snapshot = observer
            .observe(&sample, now + 3_100, &round.config, &round.goals)
            .unwrap();
        println!(
            "{name} → {:?} {:?}, end={:?}",
            snapshot.diagnosis.frame.page,
            snapshot.diagnosis.proof,
            snapshot.rules.common.battle.combat.end_turn
        );
        if is_visible {
            assert_eq!(snapshot.diagnosis.frame.page, PageId::Battle);
        } else {
            assert!(snapshot.rules.common.battle.combat.end_turn.is_none());
        }
    }
    for (file, expected) in [
        ("team", SortiePanel::Payment), // Legacy 30-aether offer.
        ("cost", SortiePanel::Payment),
        ("join", SortiePanel::ChooseMember),
    ] {
        now += 4_000;
        round.restart(now, &round.goals.clone());
        let path = labels.join(format!("{file}.png"));
        let observed = observer
            .observe(&frame(&path), now + 1, &round.config, &round.goals)
            .unwrap();
        println!(
            "{file} first frame {:?}, {:?} {:?} {:?}",
            observed.rules.sortie.panel,
            observed.diagnosis.frame.page,
            observed.diagnosis.frame.rotation,
            observed.diagnosis.proof
        );
        assert_eq!(observed.rules.sortie.panel, expected);
        assert_eq!(
            execute(&mut observer, &mut round, &path, now + 20),
            EngineStep::HoldForUser(PauseReason::BattleTakeover)
        );
    }
}
