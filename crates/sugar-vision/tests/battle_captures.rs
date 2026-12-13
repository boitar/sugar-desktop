//! Optional real-frame check: point SUGAR_BATTLE_CORPUS at the read-only
//! capture root and SUGAR_BATTLE_ZIP at a matching local runtime archive.
//! Neither originals nor visual assets belong in the public repository.
use std::path::PathBuf;
use sugar_assets::Assets;
use sugar_core::LogicalPoint;
use sugar_core::combat::CardKind::{Attack, Power, Skill};
use sugar_core::{
    GoalLedger,
    combat::{CombatView, MAX_ENEMIES, Strategy},
    round::RoundConfig,
};
use sugar_vision::{
    Config, Recognizer, RgbaFrame, Session, StubOcr, m3_evidence::RoundVisionContext,
};

const BASIC: &str = "assets/回归样本/战斗/双按钮控制/hand-count-lit-battle.png";
const PROMPTS: &str = "assets/回归样本/战斗/自主选牌";
const FOUR_ENEMIES: &str = "checks/evidence/20261122-s5-reliable-completion/国服/1795402569-1d3f8d61/操作后/004738-000435.png";
const FIVE_ENEMIES: &str = "checks/evidence/20261122-s5-reliable-completion/国服/1795400467-58de1bfe/操作后/004692-003935.png";

#[test]
#[ignore = "report local release-mode recognition latency without decoding or capture"]
fn battle_read_latency() {
    use std::time::Instant;
    let corpus = PathBuf::from(std::env::var_os("SUGAR_BATTLE_CORPUS").unwrap());
    let assets = Assets::load_runtime(std::env::var_os("SUGAR_BATTLE_ZIP").unwrap()).unwrap();
    let reader = Recognizer::new(&assets, None).unwrap();
    let frames = [BASIC, FOUR_ENEMIES].map(|file| {
        let image = image::open(corpus.join(file)).unwrap().into_rgba8();
        RgbaFrame::new(image.into_raw()).unwrap()
    });
    for (name, strategy) in [("baseline", Strategy::Game), ("manual", Strategy::Yuki)] {
        let mut timings = Vec::new();
        for i in 0..210 {
            let start = Instant::now();
            let view = observe(&reader, &frames[i % frames.len()], strategy);
            std::hint::black_box(view);
            if i >= 10 {
                timings.push(start.elapsed().as_micros());
            }
        }
        timings.sort_unstable();
        let n = timings.len();
        println!(
            "{name}: {n} samples, P50={} us, P95={} us",
            timings[n / 2 - 1],
            timings[n * 95 / 100 - 1]
        );
    }
}

fn observe(reader: &Recognizer<'_>, frame: &RgbaFrame, strategy: Strategy) -> CombatView {
    let config = Config::default();
    let result = reader.read_live(frame, &mut Session::default(), &config, &StubOcr::default());
    let mut round = RoundConfig::default();
    round.combat.strategy = strategy;
    let observation = reader.round_observation(
        frame,
        &config,
        &result,
        RoundVisionContext {
            config: &round,
            goals: &GoalLedger::new(sugar_core::GoalConfig {
                actor: sugar_core::GoalActor::Middle,
                section: sugar_core::GoalSection::FullFlow,
                opening_chapter: false,
                linked_s3: false,
                targets: Vec::new(),
                quotas: Default::default(),
            }),
            generation: 1,
            ocr: None,
            skip_confirmation_ocr: false,
            expects_free_equipment: false,
        },
    );
    observation.common.battle.combat
}

fn portrait(frame: &RgbaFrame) -> RgbaFrame {
    let mut bytes = vec![0; frame.bytes().len()];
    for (i, rgba) in frame.bytes().as_chunks::<4>().0.iter().enumerate() {
        let at = (i % 1280 * 720 + 719 - i / 1280) * 4;
        bytes[at..at + 4].copy_from_slice(rgba);
    }
    RgbaFrame::from_capture(bytes, 720, 1280).unwrap()
}

// Simulate an inactive (white) control using the original swords' geometry.
// This variant is deliberately not counted as a captured off-state example.
fn inactive_auto(frame: &RgbaFrame) -> RgbaFrame {
    let mut bytes = frame.bytes().to_vec();
    for y in 18..57 {
        for x in 1043..1084 {
            let at = (y * 1280 + x) * 4;
            let [r, g, b] = [bytes[at], bytes[at + 1], bytes[at + 2]];
            if r >= 197 && g >= 161 && r.saturating_sub(b) > 27 {
                bytes[at..at + 3].fill(255);
            }
        }
    }
    RgbaFrame::new(bytes).unwrap()
}

#[test]
fn captures_when_available() {
    let Some(corpus) = std::env::var_os("SUGAR_BATTLE_CORPUS") else {
        return;
    };
    let root = PathBuf::from(corpus);
    let assets = Assets::load_runtime(
        std::env::var_os("SUGAR_BATTLE_ZIP")
            .expect("set SUGAR_BATTLE_ZIP alongside SUGAR_BATTLE_CORPUS"),
    )
    .unwrap();
    let reader = Recognizer::new(&assets, None).unwrap();
    let load = |file: &str| {
        let raw = image::open(root.join(file))
            .unwrap_or_else(|e| panic!("{file}: {e}"))
            .into_rgba8();
        let (width, height) = raw.dimensions();
        RgbaFrame::from_capture(raw.into_raw(), width, height).unwrap()
    };
    let read = |frame: &RgbaFrame| observe(&reader, frame, Strategy::Yuki);
    let sample = load(BASIC);
    let view = read(&sample);
    assert_eq!(
        view.team_vitals.status_icons,
        Some(7),
        "{:?}",
        view.team_vitals
    );
    assert_eq!(
        observe(&reader, &sample, Strategy::Game),
        CombatView::default()
    );
    assert_eq!(view.hand_count, Some(5));
    assert_eq!(view.ap, Some(3));
    assert_eq!(view.team_vitals.hp_percent, Some(100));
    assert_eq!(view.auto, Some(true));
    assert_eq!(view.speed, Some(true));
    assert_eq!(view.enemy_counts, [Some(10), None, None, None, None]);
    assert!(!view.manual_toolbar);
    assert_eq!(view.auto_point, Some(LogicalPoint::new(1063, 38)));
    assert_eq!(view.speed_point, Some(LogicalPoint::new(1146, 38)));
    assert_eq!(view.end_turn, Some(LogicalPoint::new(1187, 624)));
    assert_eq!(
        view.enemies,
        [Some(LogicalPoint::new(887, 317)), None, None, None, None]
    );
    assert_eq!(
        view.hand
            .iter()
            .flatten()
            .map(|c| (c.kind, c.cost.unwrap()))
            .collect::<Vec<_>>(),
        [(Skill, 1), (Skill, 0), (Skill, 0), (Power, 1), (Attack, 1)]
    );
    assert!(view.hand.iter().flatten().all(|c| c.identity != 0));
    assert_ne!(
        view.hand[1].unwrap().identity,
        view.hand[2].unwrap().identity
    );
    let rotated = portrait(&sample);
    for frame in [sample.reversed(), rotated.reversed(), rotated] {
        assert_eq!(read(&frame), view);
    }
    assert_eq!(
        read(&inactive_auto(&sample)),
        CombatView {
            auto: Some(false),
            ..view
        }
    );

    let before = read(&load(
        "checks/evidence/20261125-two-round-collection/cn-battle-start-stall-original.png",
    ));
    assert_eq!(
        (before.hand_count, before.ap, before.end_turn),
        (Some(5), Some(3), None)
    );
    assert!(before.hand.iter().all(Option::is_none));
    let solo = read(&load("checks/evidence/fd924db1306f/sphere-live/battle.png"));
    assert_eq!(
        (solo.auto, solo.auto_point, solo.speed, solo.speed_point),
        (Some(true), Some(LogicalPoint::new(1125, 38)), None, None)
    );
    let animation = read(&load(
        "assets/回归样本/战斗/双按钮控制/auto-on-speed-on.png",
    ));
    assert_eq!(
        (animation.auto, animation.speed, animation.end_turn),
        (Some(true), Some(true), None)
    );
    for path in [
        "assets/回归样本/战斗/双按钮控制/controls-hidden.png",
        "assets/回归样本/战斗/怪物简介-open.png",
    ] {
        assert_eq!(read(&load(path)), CombatView::default(), "{path}");
    }

    // Real captures of overlapping hands, lowered cards, missing targets,
    // and one/two/three/four enemy layouts. '?' means insufficient evidence.
    for (path, ap, costs, enemies) in [
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795411413-c796bc9e/操作后/005204-001611.png",
            2,
            "2012",
            1,
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795393491-8d71126c/操作后/004328-004978.png",
            1,
            "??01?",
            2,
        ),
        (
            "checks/evidence/20261122-action-review-0032/国服/1795277938-48bb75e9/操作后/000029-001098.png",
            2,
            "220112",
            2,
        ),
        (FOUR_ENEMIES, 2, "202102", 4),
        (
            "checks/evidence/20261122-action-review-0032/国服/1795277938-48bb75e9/操作后/000053-001843.png",
            0,
            "??1??0?",
            0,
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795406496-552aae82/操作后/004981-006514.png",
            3,
            "2101?102",
            3,
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795414601-3a1297f6/操作后/005390-003152.png",
            5,
            "20111?12",
            0,
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795419521-495626ea/操作后/005614-000849.png",
            2,
            "20111002",
            1,
        ),
        (
            "checks/evidence/20261122-action-review-0032/国服/1795277938-48bb75e9/操作后/000030-001174.png",
            3,
            "201010012",
            3,
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795393491-8d71126c/操作后/004344-005986.png",
            4,
            "?0?110??2",
            3,
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795405674-b160c073/操作后/004906-000844.png",
            2,
            "21011100?2",
            3,
        ),
    ] {
        let board = read(&load(path));
        assert_eq!(board.hand_count, Some(costs.len() as u8), "{path}");
        assert_eq!(board.ap, Some(ap), "{path}");
        assert_eq!(board.end_turn, Some(LogicalPoint::new(1139, 624)), "{path}");
        for (i, expected) in costs.chars().enumerate() {
            let cost = board.hand[i].and_then(|c| c.cost);
            assert_eq!(
                cost,
                expected.to_digit(10).map(|n| n as u8),
                "{path}, slot {i}"
            );
        }
        let targets = board.enemies.iter().flatten().collect::<Vec<_>>();
        assert_eq!(targets.len(), enemies, "{path}");
        if path == FOUR_ENEMIES {
            assert_eq!(
                board.enemy_counts, [None; MAX_ENEMIES],
                "infinity is not a count"
            );
        }
        assert!(targets.windows(2).all(|pair| pair[0].0[0] < pair[1].0[0]));
    }
    // Small action diamonds can place the 5's middle stroke above centre
    // or shrink the top of the leading 1 in 12 to two scanlines.
    let countdowns = [
        "checks/evidence/20261122-s5-reliable-completion/国服/1795393491-8d71126c/操作后/004328-004978.png",
        "checks/evidence/20261122-s5-reliable-completion/国服/1795411413-c796bc9e/操作后/005203-001585.png",
        "checks/evidence/20261122-s5-reliable-completion/国服/1795419521-495626ea/操作后/005687-004946.png",
    ].map(|file| read(&load(file)).enemy_counts);
    assert_eq!(
        countdowns,
        [
            [Some(5), None, None, None, None],
            [Some(12), None, None, None, None],
            [Some(6), Some(7), Some(5), None, None],
        ],
    );
    check_enemy_layouts(load, read);
    let covered = read(&load(
        "checks/evidence/20261122-s5-reliable-completion/国服/1795421212-92411743/操作后/005785-005770.png",
    ));
    assert_eq!(covered.hand_count, Some(6));
    assert_eq!((covered.auto, covered.auto_point), (None, None));

    for (file, expected) in [
        (
            "battle-card-choice.png",
            &[(Attack, 1), (Skill, 0), (Skill, 1)][..],
        ),
        (
            "battle-hand-choice.png",
            &[(Skill, 1), (Skill, 2), (Skill, 2)],
        ),
        ("battle-hand-choice-two.png", &[(Skill, 0), (Attack, 1)]),
    ] {
        let choice = read(&load(&format!("{PROMPTS}/{file}")));
        assert_eq!(
            choice
                .choices
                .iter()
                .flatten()
                .map(|c| (c.kind, c.cost.unwrap()))
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            (choice.hand_count, choice.end_turn, choice.auto),
            (None, None, None)
        );
    }
}

fn check_enemy_layouts(load: impl Fn(&str) -> RgbaFrame, read: impl Fn(&RgbaFrame) -> CombatView) {
    let frame = load(FIVE_ENEMIES);
    let crowd = read(&frame);
    assert_eq!(crowd.team_vitals.hp_percent, Some(76));
    assert_eq!(crowd.team_vitals.status_icons, Some(4));
    assert_eq!(
        crowd.enemies,
        [(634, 404), (774, 404), (915, 349), (1056, 404), (1197, 404)]
            .map(|(x, y)| Some(LogicalPoint::new(x, y)))
    );
    assert_eq!(
        crowd.enemy_counts,
        [Some(6), Some(10), None, Some(6), Some(6)]
    );
    for (file, counts) in [
        (
            "checks/evidence/20261122-s5-reliable-completion/tw-0d0fc3b19f55-换包检查.png",
            [Some(8), Some(8), Some(5), Some(5), Some(9)],
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国际服/1795412710-1f1467f9/操作后/000415-001647.png",
            [Some(9), Some(8), None, Some(9), Some(9)],
        ),
    ] {
        let view = read(&load(file));
        assert!(view.enemies.iter().all(Option::is_some), "{file}");
        assert_eq!(view.enemy_counts, counts, "{file}");
    }
    // The first slot is flooded by a blue effect. Its neighbours still
    // have one visible status each. The tiny 2230 and 9006 captions must
    // never become 2280 and 8006 through a guessed digit substitution.
    assert_eq!(
        crowd.enemy_vitals.map(|v| v.status_icons),
        [None, Some(1), Some(1), Some(1), Some(1)]
    );
    assert!(
        crowd
            .enemy_vitals
            .iter()
            .all(|v| v.hp.is_none() && v.shield.is_none())
    );
    assert_eq!(crowd.enemy_vitals[2].hp_percent, Some(100));
    let rotated = read(&portrait(&frame));
    assert_eq!(rotated.enemy_vitals, crowd.enemy_vitals);
    assert_eq!(rotated.enemies, crowd.enemies);
    assert_eq!(rotated.enemy_counts, crowd.enemy_counts);

    // Cover only the fifth diamond. The untouched stripe must not create a
    // phantom fifth target or displace the other four.
    let mut raw = frame.bytes().to_vec();
    for y in 248..297 {
        raw[(y * 1280 + 1075) * 4..(y * 1280 + 1128) * 4].fill(0);
    }
    let hidden = read(&RgbaFrame::new(raw).unwrap());
    assert_eq!(hidden.enemy_vitals[4], Default::default());
    assert_eq!(hidden.enemies[..4], crowd.enemies[..4]);
    assert_eq!(hidden.enemy_counts[..4], crowd.enemy_counts[..4]);
    assert_eq!((hidden.enemies[4], hidden.enemy_counts[4]), (None, None));

    // The right edge of a split pair reaches x=1137, further than even the
    // five-enemy group. Other captures have a raised or obscured left target.
    for (file, targets) in [
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795400467-58de1bfe/操作后/004686-003628.png",
            &[(676, 349, 5), (1204, 349, 6)][..],
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795401443-0f436977/操作后/004701-000494.png",
            &[(720, 259, 4), (1097, 319, 4)],
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795405133-4df4545e/操作后/004864-000392.png",
            &[(909, 367, 6), (1166, 377, 6)],
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国服/1795422835-1e5bcec8/操作后/005824-001642.png",
            &[(637, 404, 8), (822, 310, 6), (1002, 404, 3), (1187, 317, 3)],
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/tw-tw-rotate-ready.png",
            &[(811, 404, 7), (1094, 404, 7)],
        ),
        (
            "checks/evidence/20261122-s5-reliable-completion/国际服/1795416827-81dd9296/操作后/000599-001678.png",
            &[(818, 404, 4), (1103, 404, 5)],
        ),
    ] {
        let view = read(&load(file));
        assert_eq!(
            view.enemies.iter().flatten().count(),
            targets.len(),
            "{file}"
        );
        for (i, &(x, y, n)) in targets.iter().enumerate() {
            assert_eq!(view.enemies[i], Some(LogicalPoint::new(x, y)), "{file}");
            assert_eq!(view.enemy_counts[i], Some(n), "{file}");
        }
    }
    let status = |file| read(&load(file)).enemy_vitals;
    let low = status("checks/evidence/20261122-s5-reliable-completion/tw-tw-next-rotate-woman.png");
    assert_eq!(
        (
            low[1].hp_percent,
            low[1].tenacity_percent,
            low[1].status_icons
        ),
        (Some(18), Some(89), Some(2))
    );
    let partial = status(
        "checks/evidence/20261202-v3-056-s5-direct-removal/foreground-cn-1796567322258-material.png",
    );
    assert_eq!(
        partial.map(|v| v.hp_percent),
        [Some(54), Some(100), Some(70), None, None]
    );
    let shields = status(
        "checks/evidence/20261122-s5-reliable-completion/国际服/1795397898-8f5e577a/操作后/007045-014473.png",
    );
    for shielded in &shields[..2] {
        assert_eq!(
            (shielded.hp, shielded.hp_percent, shielded.shield),
            (None, None, None)
        );
    }
    // A damage banner crossing the top row must not erase a real target.
    let banner = read(&load(
        "checks/evidence/20261202-v3-056-s5-direct-removal/foreground-cn-1796579615951-material.png",
    ));
    assert_eq!(banner.enemies[1], Some(LogicalPoint::new(1175, 361)));
    assert_eq!(banner.enemy_counts[1], Some(5));
}

#[test]
#[ignore = "optional local TSV of frozen enemy anchors and action counts"]
fn enemy_target_manifest() {
    use std::fmt::Write;
    let manifest =
        std::fs::read_to_string(std::env::var_os("SUGAR_BATTLE_AUDIT_TSV").unwrap()).unwrap();
    let assets = Assets::load_runtime(std::env::var_os("SUGAR_BATTLE_ZIP").unwrap()).unwrap();
    let reader = Recognizer::new(&assets, None).unwrap();
    let mut total = 0;
    let mut frames = 0;
    for line in manifest.lines().skip(1) {
        let mut fields = line.split('\t');
        let file = fields.next().unwrap();
        let hud = fields.next().unwrap() == "1";
        let expected = fields.nth(1).unwrap();
        let image = image::open(file)
            .unwrap_or_else(|e| panic!("{file}: {e}"))
            .into_rgba8();
        let (width, height) = image.dimensions();
        let frame = RgbaFrame::from_capture(image.into_raw(), width, height).unwrap();
        let view = observe(&reader, &frame, Strategy::Yuki);
        assert_eq!(view.end_turn.is_some(), hud, "{file}");
        for (target, vitals) in view.enemies.iter().zip(view.enemy_vitals) {
            assert_eq!((vitals.hp, vitals.shield), (None, None), "{file}");
            if target.is_none() {
                assert_eq!(vitals, Default::default(), "{file}");
            }
        }
        let mut result = String::new();
        for (point, count) in view.enemies.into_iter().zip(view.enemy_counts) {
            if let Some(LogicalPoint([x, y])) = point {
                if !result.is_empty() {
                    result.push('|');
                }
                write!(result, "{x},{y},").unwrap();
                match count {
                    Some(n) => write!(result, "{n}").unwrap(),
                    None => result.push('?'),
                }
                total += 1;
            } else {
                assert_eq!(count, None, "{file}");
            }
        }
        if result.is_empty() {
            result.push('-');
        }
        assert_eq!(result, expected, "{file}");
        frames += 1;
    }
    assert!(frames > 0);
    println!("{frames} frames, {total} targets");
}
