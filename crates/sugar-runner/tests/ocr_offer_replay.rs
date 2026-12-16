mod ocr_fixture;
use std::path::PathBuf;

use sugar_core::{
    GoalLedger, PageId,
    reward_cards::CardIdentity,
    round::RoundConfig,
    settings::{SettingsCatalog, SugarSettings},
};
use sugar_ocr_onnx::{LocalOcr, ModelConfig};
use sugar_runner::{LiveObserver, Observer};
use sugar_vision::{Config, RgbaFrame};

fn required_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("set {name}")))
}

fn setup_with(models: ModelConfig) -> (LiveObserver<LocalOcr>, RoundConfig, GoalLedger) {
    setup_for_season(models, None)
}

fn setup_for_season(
    models: ModelConfig,
    season: Option<i64>,
) -> (LiveObserver<LocalOcr>, RoundConfig, GoalLedger) {
    let observer = LiveObserver::load_local(
        required_path("SUGAR_AUDIT_ASSETS"),
        Config {
            season,
            locale: Some("zh-CN".into()),
            farming_mode: true,
        },
        Some(&models),
    )
    .unwrap();
    assert!(
        observer.ocr_backend_name().is_some(),
        "{:?}",
        observer.ocr_unavailable_reason()
    );
    let catalog = SettingsCatalog::new(observer.assets()).unwrap();
    let mut compiled = SugarSettings::defaults(&catalog)
        .unwrap()
        .compile(&catalog, false)
        .unwrap();
    observer.prepare(&mut compiled.round);
    (observer, compiled.round, GoalLedger::new(compiled.goals))
}

fn capture(path: PathBuf) -> RgbaFrame {
    let pixels = image::open(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        .into_rgba8();
    let (width, height) = pixels.dimensions();
    RgbaFrame::from_capture(pixels.into_raw(), width, height).unwrap()
}

#[test]
#[ignore = "requires the local CN shelf/selected equipment pair and portable OCR"]
fn s3_shop_detail_preserves_the_engraving_through_checkout() {
    use sugar_core::{
        ActionTag, DeliveryReport, EngineConfig, EngineEvent, EngineStep, FrameSnapshot, GearSlot,
        GoalActor, GoalConfig, GoalKind, GoalSection, GoalTarget, MarkKind,
        reward_equipment::EngravingRead,
        round::{Round, RoundObservation},
        season_s3::{S3Gate, S3RouteStyle},
        seasons::Season,
    };
    let (mut observer, _, _) = setup_for_season(ocr_fixture::models(), Some(3));
    let root = required_path("SUGAR_AUDIT_ASCRIPT_ROOT")
        .join("checks/evidence/20261125-v3-018-test-collection/cn/1795601724-7cc69318");
    let shelf = capture(root.join("商店_装备变体_货架/000141-023470.png"));
    let detail = capture(root.join("商店_装备变体_详情/000139-023480.png"));
    let mut round_config = RoundConfig::default();
    observer.prepare(&mut round_config);
    round_config.season.season = Season::S3;
    round_config.season.farming = true;
    round_config.season.s3.route_style = S3RouteStyle::Fixed;
    round_config.season.s3.first_floor_gate = S3Gate::Minimum(1);
    round_config.routes.shop.enabled = true;
    round_config.routes.safety.enabled = true;
    round_config.equipment.enabled = true;
    round_config.equipment.s3_linked = true;
    round_config.equipment.engraving_enabled = true;
    round_config.recipient.enabled = true;
    let ledger = GoalLedger::new(GoalConfig {
        actor: GoalActor::Top,
        section: GoalSection::FullFlow,
        linked_s3: true,
        opening_chapter: false,
        quotas: Default::default(),
        targets: vec![
            GoalTarget::strict_marks(
                MarkKind::Equipment,
                "装备刻印",
                vec!["双弃抽安息".into(), "迅捷增伤".into()],
                vec![],
            )
            .unwrap(),
        ],
    });
    let mut round = Round::new(EngineConfig::default(), round_config, ledger, 0);
    let mut seq = 0;
    for (image, tag) in [
        (&shelf, ActionTag::ShopOpen),
        (&detail, ActionTag::SelectCard),
        (&detail, ActionTag::PaidRewardConfirm),
    ] {
        let mut sent = false;
        for _ in 0..10 {
            seq += 1;
            let mut result = observer
                .observe(image, seq, &round.config, &round.goals)
                .unwrap();
            if tag == ActionTag::ShopOpen {
                assert_eq!(result.diagnosis.frame.page, PageId::Shop);
                assert_eq!(result.rules.shop_item_names[3], Some("黑曜石剑".into()));
                result.rules.season.s3.floor1_end_shop = true;
            } else {
                assert_eq!(result.diagnosis.frame.page, PageId::EquipmentRecipient);
                assert_eq!(
                    result.rules.equipment.recipient.mark,
                    EngravingRead::Known("双弃抽安息".into())
                );
                assert_eq!(result.rules.recipient.selected[0], Some(true));
                assert_eq!(result.rules.recipient.paid_ready, Some(true));
            }
            let step = round.on_frame(seq * 300, result.diagnosis.frame, &result.rules);
            if let EngineStep::Act(intent) = step.engine {
                assert_eq!(intent.action, tag, "{intent:?}");
                if tag == ActionTag::ShopOpen {
                    assert_eq!(round.routes.shop.choice().unwrap().index, 3);
                }
                round.control(
                    seq * 300 + 1,
                    EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                );
                sent = true;
                break;
            }
        }
        assert!(sent, "{tag:?}");
    }
    let card = capture(
        required_path("SUGAR_AUDIT_ASCRIPT_ROOT")
            .join("checks/evidence/20261130-s4-manual-run/28-shop-golden-nest-receipt.png"),
    );
    seq += 1;
    let other = observer
        .observe(&card, seq, &round.config, &round.goals)
        .unwrap();
    assert!(other.rules.recipient.readback.purchase_gear.is_none());
    assert_eq!(other.diagnosis.frame.page, PageId::DesireReward);

    // The archive captured a preview, not a completed purchase. Inject only the
    // subsequent named result, never a mark, wear fact or ledger adjustment.
    assert!(round.goals.progress_unknown());
    let mut notice = RoundObservation::default();
    notice.recipient.readback.purchase_gear = Some((GearSlot::Weapon, "黑曜石剑".into()));
    for page in [
        PageId::Notice,
        PageId::Notice,
        PageId::Shop,
        PageId::Shop,
        PageId::Safety,
        PageId::Safety,
    ] {
        seq += 1;
        let blank = RoundObservation::default();
        round.on_frame(
            seq * 300,
            FrameSnapshot::known(seq, page),
            if page == PageId::Notice {
                &notice
            } else {
                &blank
            },
        );
    }
    assert_eq!(
        round
            .goals
            .target_receipt_count(GoalKind::Engraving, &"双弃抽安息".into()),
        1
    );
    assert!(!round.goals.progress_unknown());
    assert!(!round.season.s3.abort_ready());
}

#[test]
#[ignore = "requires the portable OCR bundle, assets, and local CN workshop frame manifest"]
fn workshop_titles_keep_the_bottom_strokes_and_ignore_the_level() {
    #[derive(serde::Deserialize)]
    struct Case {
        path: PathBuf,
        expected: String,
    }
    let (mut observer, round, goals) = setup_with(ocr_fixture::models());
    let cases: Vec<Case> =
        serde_json::from_slice(&std::fs::read(required_path("SUGAR_AUDIT_WORKSHOP")).unwrap())
            .unwrap();
    for expected in ["贪婪", "丧失", "万花筒"] {
        assert!(cases.iter().any(|case| case.expected == expected));
    }
    for (index, case) in cases.into_iter().enumerate() {
        let seen = observer
            .observe(
                &capture(case.path.clone()),
                index as u64 + 1,
                &round,
                &goals,
            )
            .unwrap();
        assert_eq!(
            seen.diagnosis.frame.page,
            PageId::Workshop,
            "{:?}",
            case.path
        );
        assert_eq!(
            seen.rules
                .power
                .workshop_title
                .as_ref()
                .map(|name| name.as_str()),
            Some(case.expected.as_str()),
            "{:?}",
            case.path
        );
    }
}

#[test]
#[ignore = "requires SUGAR_AUDIT_EVENTS with manually transcribed four-line CN options"]
fn extended_event_lines_preserve_tail_digits_without_authorizing_blind_taps() {
    use sugar_core::route_events::EventPanelSafety;
    #[derive(serde::Deserialize)]
    struct Panel {
        visible_lines: Vec<String>,
        game_ellipsis: bool,
    }
    #[derive(serde::Deserialize)]
    struct Case {
        path: PathBuf,
        event_panels: Vec<Panel>,
    }
    let cases: Vec<Case> =
        serde_json::from_slice(&std::fs::read(required_path("SUGAR_AUDIT_EVENTS")).unwrap())
            .unwrap();
    assert!(
        cases
            .iter()
            .flat_map(|c| &c.event_panels)
            .any(|p| p.game_ellipsis)
    );
    let (mut observer, mut round, goals) = setup_with(ocr_fixture::models());
    round.routes.event.enabled = true;
    let letters = |text: &str| {
        text.chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, '%' | '+' | '-'))
            .collect::<String>()
    };
    for (i, case) in cases.into_iter().enumerate() {
        let read = observer
            .observe(&capture(case.path.clone()), i as u64 + 1, &round, &goals)
            .unwrap();
        assert_eq!(read.diagnosis.frame.page, PageId::Event, "{:?}", case.path);
        let panels = &read.rules.route.event.panel_text;
        for expected in case.event_panels {
            let want = letters(&expected.visible_lines.concat());
            let panel = panels
                .iter()
                .find(|p| letters(&p.lines.concat()) == want)
                .unwrap_or_else(|| panic!("{:?}: missing {want} in {panels:?}", case.path));
            if expected.game_ellipsis {
                assert_eq!(panel.safety, EventPanelSafety::Unread);
            }
        }
    }
}

#[test]
#[ignore = "requires the local CN training offer and portable OCR"]
fn training_skips_dim_slots_without_mistaking_a_fade_for_a_disabled_row() {
    let (mut observer, round, goals) = setup_with(ocr_fixture::models());
    let dir = required_path("SUGAR_S5_TRAINING");

    let image = image::open(dir.join("001147-p29.png"))
        .unwrap()
        .into_rgba8();
    for (seq, disabled) in [None, Some(0), Some(1), Some(2), None]
        .into_iter()
        .enumerate()
    {
        let mut sample = image.clone();
        if seq > 0 {
            // Disabled slots keep their class badges bright. A fade dims those too.
            let left = [176, 498, 820][disabled.unwrap_or(0)];
            let (right, bottom) = if disabled.is_some() {
                (left + 282, 250)
            } else {
                (1105, 597)
            };
            for (x, y, p) in sample.enumerate_pixels_mut() {
                if (left..right).contains(&x) && (171..bottom).contains(&y) {
                    for v in &mut p.0[..3] {
                        *v = (*v as u16 * 2 / 5) as u8;
                    }
                }
            }
        }
        let frame = RgbaFrame::new(sample.into_raw()).unwrap();
        let seen = observer
            .observe(&frame, seq as u64 + 1, &round, &goals)
            .unwrap();
        assert_eq!(
            seen.diagnosis.frame.page,
            PageId::TrainingCard,
            "{disabled:?} {:?}",
            seen.diagnosis.frame
        );
        for (i, card) in seen.rules.cards.offered.iter().enumerate() {
            assert_eq!(
                card == &CardIdentity::Unavailable,
                Some(i) == disabled,
                "{disabled:?} {i} {card:?}"
            );
        }
    }
}

#[test]
#[ignore = "requires photographed CN offer cards and portable OCR"]
fn card_offer_keeps_disabled_slots_during_a_row_fade() {
    let (mut observer, round, goals) = setup_with(ocr_fixture::models());
    let fixtures = required_path("SUGAR_AUDIT_OCR_SAMPLES");
    for (file, grey) in [
        ("opening-card-layout-dim.png", true),
        ("opening-card-layout-02.png", false),
    ] {
        let original = image::open(fixtures.join(file)).unwrap().into_rgba8();
        for (i, percent) in [100, 45, 60, 62, 63, 100].into_iter().enumerate() {
            let mut pixels = original.clone();
            for (x, y, pixel) in pixels.enumerate_pixels_mut() {
                if (219..1139).contains(&x) && (182..622).contains(&y) {
                    for channel in &mut pixel.0[..3] {
                        *channel = (u16::from(*channel) * percent / 100) as u8;
                    }
                }
            }
            let seen = observer
                .observe(
                    &RgbaFrame::new(pixels.into_raw()).unwrap(),
                    i as u64 + 1,
                    &round,
                    &goals,
                )
                .unwrap();
            assert_eq!(seen.diagnosis.frame.page, PageId::CardOffer);
            assert_eq!(
                seen.rules
                    .cards
                    .offered
                    .map(|c| c == CardIdentity::Unavailable),
                [false, grey, grey],
                "{file} at {percent}%"
            );
        }
    }
}

#[test]
#[ignore = "requires the local OCR model, runtime assets, and photographed card offers"]
fn card_offer_reads_only_available_titles() {
    let (mut observer, round, goals) = setup_with(ocr_fixture::models());
    let fixtures = required_path("SUGAR_AUDIT_OCR_SAMPLES");
    for (seq, (file, expected)) in [
        ("opening-card-layout-dim.png", ["装备包", "", ""]),
        (
            "opening-card-layout-02.png",
            ["战斗准备", "好战", "瞄准射击"],
        ),
        (
            "opening-card-confirmed-01.png",
            ["回收利用", "跃击冲拳", "战略重构"],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let seen = observer
            .observe(&capture(fixtures.join(file)), seq as u64, &round, &goals)
            .unwrap();
        assert_eq!(seen.diagnosis.frame.page, PageId::CardOffer, "{file}");
        assert_eq!(
            seen.rules.cards.offered,
            expected.map(|name| if name.is_empty() {
                CardIdentity::Unavailable
            } else {
                CardIdentity::Named(name.into())
            }),
            "{file}"
        );
    }
}

#[test]
#[ignore = "requires the local OCR model, runtime assets, and photographed memory offers"]
fn memory_offer_reads_five_and_six_refreshes() {
    let (mut observer, round, goals) = setup_with(ocr_fixture::models());
    let evidence = required_path("SUGAR_AUDIT_ASCRIPT_IMAGES").join("../checks/evidence");
    for (seq, (file, remaining)) in [
        (
            "20261208-perf-p2/paired-after/assets/回归样本/记忆/选择/cn-s5-promise-20261202.png",
            5,
        ),
        (
            "20261208-smart-events/live-cn/engine-evidence/篇0_图1_角色3/1796711975-a471bba6/卡牌_候选/000003-000748.png",
            6,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let seen = observer
            .observe(&capture(evidence.join(file)), seq as u64, &round, &goals)
            .unwrap();
        assert_eq!(seen.diagnosis.frame.page, PageId::MemoryOffer, "{file}");
        assert_eq!(
            seen.rules.power.candidates.map(|slot| slot.refresh_remaining),
            [Some(remaining); 3],
            "{file}"
        );
    }
}

#[test]
#[ignore = "requires the local CN workshop and exhausted refresh captures"]
fn f04_workshop_and_zero_refresh_are_distinct_from_unread_controls() {
    let (mut observer, mut round, goals) = setup_for_season(ocr_fixture::models(), Some(5));
    round.power.memory_enabled = true;
    let root = required_path("SUGAR_AUDIT_ASCRIPT_IMAGES").join("回归样本/加工");
    for (seq, (file, page)) in [
        ("标题与材料位置/workshop-live-13.png", PageId::Workshop),
        (
            "加工成功确认/workshop-success-live.png",
            PageId::MemoryUpgrade,
        ),
        ("记忆加工/workshop-choice.png", PageId::MemoryReplacement),
    ]
    .into_iter()
    .enumerate()
    {
        let seen = observer
            .observe(&capture(root.join(file)), seq as u64, &round, &goals)
            .unwrap();
        let p = seen.rules.power;
        assert_eq!(seen.diagnosis.frame.page, page);
        if page == PageId::Workshop {
            assert_eq!(
                (p.workshop_process, p.workshop_change),
                (Some(true), Some(true))
            );
            assert_eq!(p.workshop_title, Some("强制".into()));
        } else if page == PageId::MemoryReplacement {
            assert!(
                p.candidates
                    .iter()
                    .all(|c| c.title.as_ref().is_some_and(|name| name.as_str() == "丧失"))
            );
        }
    }
    let seen = observer
        .observe(
            &capture(required_path("SUGAR_AUDIT_MEMORY_ZERO")),
            4,
            &round,
            &goals,
        )
        .unwrap();
    assert_eq!(seen.diagnosis.frame.page, PageId::MemoryOffer);
    for row in seen.rules.power.candidates {
        assert_eq!(row.refresh_remaining, Some(0));
        assert!(row.refresh_exhausted);
    }
}
