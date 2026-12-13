use std::path::{Path, PathBuf};

use sugar_core::{
    ActionTag, DeliveryReport, EngineEvent, EngineStep, GoalLedger, InputCommand, LogicalPoint,
    PageId,
    round::Round,
    season_s5::{BossId, BossPreference},
    seasons::Season,
    settings::{SettingsCatalog, SugarSettings},
};
use sugar_ocr_onnx::LocalOcr;
use sugar_runner::{LiveObserver, Observer};
use sugar_vision::{Config, RgbaFrame};

const RELEASE_CAPTURE: &str = "checks/evidence/20261202-v3-056-release/test-live";
const CHOICE_CAPTURE: &str = "checks/evidence/20261202-v3-056-boss-choice";

fn read_image(root: &Path, directory: &str, file: &str) -> RgbaFrame {
    let pixels = image::open(root.join(directory).join(file))
        .unwrap()
        .into_rgba8();
    let (w, h) = pixels.dimensions();
    RgbaFrame::from_capture(pixels.into_raw(), w, h).unwrap()
}

fn replay() -> (PathBuf, LiveObserver<LocalOcr>, Round) {
    let archive = PathBuf::from(
        std::env::var_os("SUGAR_AUDIT_ASCRIPT_ROOT").expect("set SUGAR_AUDIT_ASCRIPT_ROOT"),
    );
    let assets =
        PathBuf::from(std::env::var_os("SUGAR_AUDIT_ASSETS").expect("set SUGAR_AUDIT_ASSETS"));
    let observer = LiveObserver::load_local(
        assets,
        Config {
            locale: Some("zh-CN".into()),
            season: Some(5),
            farming_mode: true,
            ..Config::default()
        },
        None,
    )
    .unwrap();
    let catalog = SettingsCatalog::new(observer.assets()).unwrap();
    let mut run = SugarSettings::defaults(&catalog)
        .unwrap()
        .compile(&catalog, false)
        .unwrap();
    run.round.season.season = Season::S5;
    run.round.season.event_season = Season::S5;
    run.round.season.farming = true;
    observer.prepare(&mut run.round);
    let round = Round::new(run.engine, run.round, GoalLedger::new(run.goals), 0);
    (archive, observer, round)
}

#[test]
#[ignore = "requires the local runtime assets and archived S5 boss screenshots"]
fn photographed_s5_boss_board_selects_then_confirms_and_advances() {
    let (archive, mut observer, mut round) = replay();

    for (folder, file, page, ready, selected) in [
        (
            RELEASE_CAPTURE,
            "cn-branch-current.png",
            PageId::BossChoice,
            Some(false),
            None,
        ),
        (
            RELEASE_CAPTURE,
            "cn-boss-selected.png",
            PageId::BossChoice,
            Some(true),
            Some(0),
        ),
        (
            RELEASE_CAPTURE,
            "cn-boss-confirmed.png",
            PageId::Unknown,
            None,
            None,
        ),
        (
            RELEASE_CAPTURE,
            "cn-boss-next.png",
            PageId::Settlement,
            None,
            None,
        ),
        (
            RELEASE_CAPTURE,
            "cn-boss-paused.png",
            PageId::CharacterFlash,
            None,
            None,
        ),
        (
            RELEASE_CAPTURE,
            "cn-boss-controls.png",
            PageId::BossChoice,
            Some(false),
            None,
        ),
        (
            CHOICE_CAPTURE,
            "cn-candidate-active.png",
            PageId::Unknown,
            None,
            None,
        ),
        (
            CHOICE_CAPTURE,
            "cn-before-swap.png",
            PageId::Unknown,
            None,
            None,
        ),
    ] {
        let frame = read_image(&archive, folder, file);
        let observed = observer
            .observe(&frame, 0, &round.config, &round.goals)
            .unwrap();
        let boss = &observed.rules.season.s5;
        println!(
            "{file} {:?} proof={:?} ready={:?} selected={:?} candidates={:?}",
            observed.diagnosis.frame.page,
            observed.diagnosis.proof,
            boss.boss_ready,
            boss.boss_selected,
            boss.bosses
        );
        assert_eq!(observed.diagnosis.frame.page, page, "{file}");
        assert_eq!(boss.boss_ready, ready, "{file}");
        assert_eq!(boss.boss_selected, selected, "{file}");
        if page == PageId::BossChoice {
            assert_eq!(
                boss.bosses,
                [Some(BossId::JudgmentSeraph), Some(BossId::Valteloti)],
                "{file}"
            );
        }
    }

    let mut sequence = 0;
    let mut actions = Vec::new();
    for (file, times, page) in [
        ("cn-branch-current.png", [0, 250, 500], PageId::BossChoice),
        (
            "cn-boss-selected.png",
            [800, 1050, 1300],
            PageId::BossChoice,
        ),
        ("cn-boss-confirmed.png", [1550, 1800, 2050], PageId::Unknown),
        ("cn-boss-next.png", [2300, 2550, 2800], PageId::Settlement),
    ] {
        let frame = read_image(&archive, RELEASE_CAPTURE, file);
        for now in times {
            sequence += 1;
            let observed = observer
                .observe(&frame, sequence, &round.config, &round.goals)
                .unwrap();
            assert_eq!(observed.diagnosis.frame.page, page, "{file}");
            let step = round.on_frame(now, observed.diagnosis.frame, &observed.rules);
            println!("{file} t={now} {step:?}");
            if let EngineStep::Act(intent) = step.engine {
                actions.push((intent.action, intent.input));
                round.control(
                    now + 1,
                    EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                );
            }
        }
    }

    assert!(
        actions.starts_with(&[
            (
                ActionTag::BossSelect,
                InputCommand::Tap(LogicalPoint::new(463, 324))
            ),
            (
                ActionTag::BossSelect,
                InputCommand::Tap(LogicalPoint::new(1163, 671))
            ),
        ]),
        "{actions:?}"
    );
    assert_eq!(
        actions
            .iter()
            .filter(|(tag, _)| *tag == ActionTag::BossSelect)
            .count(),
        2
    );
    assert_eq!(round.engine.current_page(), Some(PageId::Settlement));
}

fn without_boss_names(archive: &Path, file: &str) -> image::RgbaImage {
    let mut pixels = image::open(archive.join(RELEASE_CAPTURE).join(file))
        .unwrap()
        .into_rgba8();
    let hidden = image::Rgba([0, 0, 0, 255]);
    for y in 499..=520 {
        for x in (380..=535).chain(740..=895) {
            pixels.put_pixel(x, y, hidden);
        }
    }
    pixels
}

fn masked_selection(archive: &Path) -> RgbaFrame {
    let mut pixels = without_boss_names(archive, "cn-boss-selected.png");
    for y in [220, 324, 530] {
        for x in [323, 598] {
            pixels.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
        }
    }
    let (w, h) = pixels.dimensions();
    RgbaFrame::from_capture(pixels.into_raw(), w, h).unwrap()
}

#[test]
#[ignore = "requires the local runtime assets and archived S5 boss screenshots"]
fn s5_selected_card_with_one_covered_border_still_has_a_unique_highlight() {
    let (archive, mut observer, mut round) = replay();
    round.config.season.s5.boss = BossPreference::Named(BossId::JudgmentSeraph);
    let mut pixels = image::open(archive.join(RELEASE_CAPTURE).join("cn-boss-selected.png"))
        .unwrap()
        .into_rgba8();
    for y in [220, 324, 530] {
        pixels.put_pixel(323, y, image::Rgba([0, 0, 0, 255]));
    }
    let frame = RgbaFrame::new(pixels.into_raw()).unwrap();
    for seq in 1..=2 {
        let seen = observer
            .observe(&frame, seq, &round.config, &round.goals)
            .unwrap();
        assert_eq!(seen.rules.season.s5.boss_selected, Some(0));
        let step = round.on_frame(seq * 250, seen.diagnosis.frame, &seen.rules);
        if seq == 2 {
            assert!(
                matches!(step.engine,EngineStep::Act(a) if a.input==InputCommand::Tap(LogicalPoint::new(1163,671)))
            );
        }
    }
}

#[test]
#[ignore = "requires the local runtime assets and archived S5 boss screenshots"]
fn photographed_s5_boss_names_return_after_fallback_selection() {
    let (archive, mut observer, mut round) = replay();
    round.config.season.s5.boss = BossPreference::Named(BossId::Valteloti);
    let masked = without_boss_names(&archive, "cn-branch-current.png");
    let masked = RgbaFrame::new(masked.into_raw()).unwrap();
    let visible = read_image(&archive, RELEASE_CAPTURE, "cn-boss-selected.png");
    let mut inputs = Vec::new();
    for (i, now) in [0, 250, 3000, 3250, 3500, 3750, 4000]
        .into_iter()
        .enumerate()
    {
        let hidden = now <= 3250;
        let image = if hidden { &masked } else { &visible };
        let seen = observer
            .observe(image, i as u64 + 1, &round.config, &round.goals)
            .unwrap();
        assert_eq!(seen.diagnosis.frame.page, PageId::BossChoice);
        let s5 = &seen.rules.season.s5;
        assert_eq!(s5.boss_ready, Some(!hidden));
        if hidden {
            assert_eq!(s5.bosses, [None; 2]);
        } else {
            assert_eq!(s5.bosses[1], Some(BossId::Valteloti));
            assert_eq!(s5.boss_selected, Some(0));
        }
        if let EngineStep::Act(intent) = round
            .on_frame(now, seen.diagnosis.frame, &seen.rules)
            .engine
        {
            inputs.push((now, intent.action, intent.input));
            round.control(
                now + 1,
                EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
            );
        }
    }
    assert_eq!(
        inputs,
        [
            (
                3250,
                ActionTag::BossSelect,
                InputCommand::Tap(LogicalPoint::new(463, 324))
            ),
            (
                3750,
                ActionTag::BossSelect,
                InputCommand::Tap(LogicalPoint::new(823, 324))
            ),
        ]
    );
}

fn apply_masked_selection(
    archive: &Path,
    observer: &mut LiveObserver<LocalOcr>,
    round: &mut Round,
    sequence: u64,
    at: u64,
) -> Option<InputCommand> {
    let frame = masked_selection(archive);
    for (index, now) in [at, at + 250, at + 1_000, at + 3_250, at + 4_000]
        .into_iter()
        .enumerate()
    {
        let seen = observer
            .observe(&frame, sequence + index as u64, &round.config, &round.goals)
            .unwrap();
        assert_eq!(seen.diagnosis.frame.page, PageId::BossChoice);
        let boss = &seen.rules.season.s5;
        assert_eq!(boss.boss_ready, Some(true));
        assert_eq!(boss.boss_selected, None);
        assert_eq!(boss.bosses, [None, None]);
        let step = round.on_frame(now, seen.diagnosis.frame, &seen.rules);
        println!("masked selected board t={now}: {:?}", step.engine);
        if let EngineStep::Act(intent) = step.engine {
            return Some(intent.input);
        }
    }
    None
}

fn deliver_named_choice(
    archive: &Path,
    observer: &mut LiveObserver<LocalOcr>,
    round: &mut Round,
    boss: BossId,
    report: DeliveryReport,
) {
    round.config.season.s5.boss = BossPreference::Named(boss);
    let frame = read_image(archive, RELEASE_CAPTURE, "cn-branch-current.png");
    for (index, now) in [0, 250, 500].into_iter().enumerate() {
        let observed = observer
            .observe(&frame, index as u64 + 1, &round.config, &round.goals)
            .unwrap();
        if let EngineStep::Act(intent) = round
            .on_frame(now, observed.diagnosis.frame, &observed.rules)
            .engine
        {
            let x = match boss {
                BossId::JudgmentSeraph => 463,
                BossId::Valteloti => 823,
            };
            assert_eq!(intent.input, InputCommand::Tap(LogicalPoint::new(x, 324)));
            round.control(now + 1, EngineEvent::Delivery(intent.attempt, report));
            return;
        }
    }
    panic!("no action for the requested boss");
}

#[test]
#[ignore = "requires the local runtime assets and archived S5 boss screenshots"]
fn automatic_s5_boss_confirms_the_ready_button_without_names_or_highlight() {
    let (archive, mut observer, mut round) = replay();
    assert_eq!(
        apply_masked_selection(&archive, &mut observer, &mut round, 1, 0),
        Some(InputCommand::Tap(LogicalPoint::new(1163, 671))),
    );
}

#[test]
#[ignore = "requires the local runtime assets and archived S5 boss screenshots"]
fn named_s5_boss_confirms_after_its_delivered_choice_activates_the_button() {
    let (archive, mut observer, mut round) = replay();
    deliver_named_choice(
        &archive,
        &mut observer,
        &mut round,
        BossId::JudgmentSeraph,
        DeliveryReport::Sent,
    );
    assert_eq!(
        apply_masked_selection(&archive, &mut observer, &mut round, 4, 800),
        Some(InputCommand::Tap(LogicalPoint::new(1163, 671))),
    );
}

#[test]
#[ignore = "requires the local runtime assets and archived S5 boss screenshots"]
fn an_unconfirmed_send_never_authorizes_a_named_boss_confirmation() {
    for report in [
        DeliveryReport::NotSent,
        DeliveryReport::DeliveryUnknown,
        DeliveryReport::TimedOut,
    ] {
        let (archive, mut observer, mut round) = replay();
        deliver_named_choice(
            &archive,
            &mut observer,
            &mut round,
            BossId::JudgmentSeraph,
            report,
        );
        assert_ne!(
            apply_masked_selection(&archive, &mut observer, &mut round, 4, 800),
            Some(InputCommand::Tap(LogicalPoint::new(1163, 671))),
            "{report:?} is not a confirmed send",
        );
    }
}

#[test]
#[ignore = "requires the local runtime assets and archived S5 boss screenshots"]
fn a_visible_conflicting_highlight_reselects_the_named_boss() {
    let (archive, mut observer, mut round) = replay();
    deliver_named_choice(
        &archive,
        &mut observer,
        &mut round,
        BossId::Valteloti,
        DeliveryReport::Sent,
    );
    let frame = read_image(&archive, RELEASE_CAPTURE, "cn-boss-selected.png");
    let mut inputs = Vec::new();
    for (index, now) in [800, 1050, 1300].into_iter().enumerate() {
        let observed = observer
            .observe(&frame, index as u64 + 4, &round.config, &round.goals)
            .unwrap();
        assert_eq!(observed.rules.season.s5.boss_selected, Some(0));
        if let EngineStep::Act(intent) = round
            .on_frame(now, observed.diagnosis.frame, &observed.rules)
            .engine
        {
            inputs.push(intent.input);
            round.control(
                now + 1,
                EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
            );
        }
    }
    assert_eq!(inputs, vec![InputCommand::Tap(LogicalPoint::new(823, 324))]);
}
