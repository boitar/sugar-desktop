//! Private, offline CN captures exercised through the production V5 + Tiny observer.
use std::{env, path::PathBuf, time::Duration};
use sugar_core::{
    ActionTag, DeliveryReport, EngineEvent, EngineStep, GoalActor, GoalKind, GoalLedger,
    InputCommand, LogicalPoint, PageId,
    power_handlers::MaskStage,
    round::Round,
    settings::{SettingsCatalog, SettingsProfile, SugarSettings},
};
use sugar_driver::{
    Delivery, DeviceDriver, Operation, Point, ReplayDelivery, ReplayDriver, Swipe, TimedDriver,
};
use sugar_ocr_onnx::{LocalOcr, ModelConfig, ModelHashes};
use sugar_runner::{CN_GAME_PACKAGE, Control, LiveObserver, Observer, RunEvent, RunState, Runner};
use sugar_vision::{Config, RgbaFrame};

fn path(name: &str) -> PathBuf {
    PathBuf::from(env::var_os(name).unwrap_or_else(|| panic!("set {name}")))
}

fn setup(mask: &str) -> (LiveObserver<LocalOcr>, Round) {
    setup_for(mask, GoalActor::Bottom)
}

fn setup_for(mask: &str, actor: GoalActor) -> (LiveObserver<LocalOcr>, Round) {
    let profile: serde_json::Value =
        serde_json::from_str(include_str!("../../../docs/portable-ocr-models.json")).unwrap();
    let hash = |name: &str| {
        let value = profile[name]["sha256"].as_str().unwrap();
        assert_eq!(value.len(), 64);
        std::array::from_fn(|i| u8::from_str_radix(&value[2 * i..2 * i + 2], 16).unwrap())
    };
    let mut models = ModelConfig::from_directory(
        path("SUGAR_AUDIT_OCR"),
        ModelHashes {
            detector: hash("detector"),
            recognizer: hash("recognizer"),
            dictionary: hash("dictionary"),
            runtime: hash("runtime"),
        },
    );
    if env::var_os("SUGAR_AUDIT_CPU").is_none() {
        models = models.prefer_directml();
    }
    let mut observer =
        LiveObserver::load_local(path("SUGAR_AUDIT_ASSETS"), Config::default(), Some(&models))
            .unwrap();
    println!("backend={:?}", observer.ocr_backend_name());
    assert!(
        observer.ocr_backend_name().is_some(),
        "{:?}",
        observer.ocr_unavailable_reason()
    );
    let catalog = SettingsCatalog::new(observer.assets()).unwrap();
    let defaults = SugarSettings::defaults(&catalog)
        .unwrap()
        .encode_active()
        .unwrap();
    let mut v: serde_json::Value = serde_json::from_slice(&defaults).unwrap();
    v["values"]["c2"] = match actor {
        GoalActor::Top => 0,
        GoalActor::Middle => 1,
        GoalActor::Bottom => 2,
    }
    .into();
    v["values"]["c22"] = 1.into();
    v["values"]["c23"] = 0.into();
    v["values"]["c40"] = 8.into();
    v["seasonOptions"]["targetEnabled"] =
        serde_json::json!({"engraving": false, "mask": true, "memory": false});
    v["seasonOptions"]["s3"]["mask"] = mask.into();
    v["seasonOptions"]["s3"]["marks"] = serde_json::json!(["", ""]);
    let settings =
        SugarSettings::decode_active(&serde_json::to_vec(&v).unwrap(), &catalog).unwrap();
    let ds1 = SettingsProfile::new("面具回执", settings)
        .unwrap()
        .export_ds1()
        .unwrap();
    let imported = SettingsProfile::import_ds1(&ds1, None, &catalog).unwrap();
    let mut compiled = imported.settings().compile(&catalog, false).unwrap();
    observer.prepare(&mut compiled.round);
    observer.configure_vision(Config {
        season: compiled.effective_season.map(i64::from),
        ..Config::default()
    });
    let round = Round::new(
        compiled.engine,
        compiled.round,
        GoalLedger::new(compiled.goals),
        0,
    );
    assert_eq!(round.config.power.actor, Some(actor));
    assert!(round.goals.wants(GoalKind::Mask, Some(&mask.into())));
    assert!(!round.goals.wants(GoalKind::MaskEngraving, None));
    (observer, round)
}

fn capture(relative: &str) -> RgbaFrame {
    let image = image::open(path("SUGAR_AUDIT_ASCRIPT_ROOT").join(relative))
        .unwrap()
        .into_rgba8();
    assert_eq!(image.dimensions(), (1280, 720));
    RgbaFrame::new(image.into_raw()).unwrap()
}

#[test]
#[ignore = "requires D6.3 CN mask offers and local OCR"]
fn d7_mask_engraving_offers_match_each_visible_effect() {
    let (mut observer, mut round) = setup_for("丢牌增伤", GoalActor::Middle);
    round.config.power.mask_mark_enabled = true;
    let mut differences = Vec::new();
    for (seq, expected) in [
        (1318, "抽攻击共鸣"),
        (1334, "自身增伤"),
        (1905, "光之祝福"),
        (1911, "抽迅捷"),
        (1921, "移面具牌"),
        (1931, "丟安息牌"),
        (2587, "抽迅捷"),
        (2593, "光五脆弱抽牌"),
        (2614, "暗四安息增伤"),
        (2624, "每光刻反击"),
        (3839, "暗四安息增伤"),
        (3845, "丟安息牌"),
        (3855, "光之祝福"),
        (3865, "被丢启动"),
    ] {
        let file = path("SUGAR_D6_IMAGES").join(format!("d63-live/001600-{seq}-page-58.png"));
        let frame = RgbaFrame::new(image::open(file).unwrap().into_rgba8().into_raw()).unwrap();
        let seen = observer
            .observe(&frame, seq, &round.config, &round.goals)
            .unwrap();
        assert_eq!(seen.diagnosis.frame.page, PageId::MaskEngraving);
        let actual = seen
            .rules
            .power
            .mask
            .mark_name
            .as_ref()
            .map(|name| name.as_str());
        if actual != Some(expected) {
            differences.push(format!("{seq} expected {expected}, got {actual:?}"));
        }
    }
    assert!(differences.is_empty(), "{differences:?}");
}

#[test]
#[ignore = "requires the CN double dark engraving notice and local OCR"]
fn double_dark_receipt_identifies_only_the_second_mark() {
    let (mut observer, mut round) = setup_for("丢牌增伤", GoalActor::Middle);
    round.config.power.mask_mark_enabled = true;
    let frame = capture(path("SUGAR_DOUBLE_DARK").to_str().unwrap());
    for seq in 1..=2 {
        let seen = observer
            .observe(&frame, seq, &round.config, &round.goals)
            .unwrap();
        assert_eq!(seen.diagnosis.frame.page, PageId::Notice);
        let marks = &seen.rules.power.mask.mark_receipts;
        assert!(marks[0].is_none());
        assert_eq!(
            marks[1].as_ref().map(|r| r.known_name.as_str()),
            Some("自身增伤")
        );
    }
}

const ARCHIVE: &str = "checks/evidence/679ae08e91cd/s3-material-collection";
const LIBRARY: &str = "assets/素材库/原图/面具/S3";
const RECEIPTS: &[(&str, &str)] = &[
    (
        "面具本体/非培养位采集/面具_received_5d02afe4d3a2.png",
        "抽攻击士气",
    ),
    (
        "面具本体/非培养位2采集/面具_received_3762cbd89952.png",
        "冲击波",
    ),
    (
        "面具本体/card_ds03_eid_00010/奥义师攻击_痛苦层数增伤实际领取_d61648de83e1.png",
        "痛苦增伤",
    ),
    (
        "面具本体/card_ds03_eid_00006/泰妮技能面具实际领取_66a376fb301c.png",
        "丢安息牌",
    ),
    (
        "面具本体/card_ds03_eid_00006/守卫技能面具实际领取_979b437104c9.png",
        "丢安息牌",
    ),
    (
        "面具本体/card_ds03_eid_00005/猎人攻击面具05_实际领取_7488cc5f232f.png",
        "生成后增伤",
    ),
    (
        "面具本体/card_ds03_eid_00003/猎人通用技能面具03_实际领取_1d0dfc31a862.png",
        "丢牌增伤",
    ),
    (
        "面具本体/card_ds03_eid_00002/非培养前锋实际领取_92d361b4c6c9.png",
        "死亡烙印",
    ),
    (
        "面具本体/card_ds03_eid_00002/泰妮攻击面具02实际领取_736cd16e4841.png",
        "死亡烙印",
    ),
    (
        "card_ds03_eid_00015/receipt15_05c357e5c38c.png",
        "弹药伤害恢复",
    ),
    ("card_ds03_eid_00014/receipt14_4a597967c292.png", "护盾反击"),
];

#[test]
#[ignore = "requires CN captures, runtime assets, local catalogs and the packaged OCR bundle"]
fn mask_receipt_names_are_verified_from_the_card() {
    let (mut observer, round) = setup("丢牌增伤");
    let library = RECEIPTS
        .iter()
        .map(|&(file, name)| (format!("{LIBRARY}/{file}"), name));
    // The single-candidate capture is distinct. Other archived receipts are copies
    // of library frames and are exercised in their original sequences below.
    let single = (
        format!("{ARCHIVE}/mask-single-candidate-632/target-received.png"),
        "丢牌增伤",
    );
    for (index, (source, expected)) in library.chain([single]).enumerate() {
        let seen = observer
            .observe(
                &capture(&source),
                index as u64 + 1,
                &round.config,
                &round.goals,
            )
            .unwrap();
        let mask = &seen.rules.power.mask;
        assert_eq!(seen.diagnosis.frame.page, PageId::Notice, "{source}");
        assert_eq!(
            mask.body_receipt_name.as_ref().map(|name| name.as_str()),
            Some(expected),
            "{source}"
        );
        assert!(mask.mark_receipts.iter().all(Option::is_none), "{source}");
    }
}

#[test]
#[ignore = "requires CN captures, runtime assets, local catalogs and the packaged OCR bundle"]
fn equipped_mask_requires_a_selected_actor_and_intact_left_card() {
    use GoalActor::{Bottom, Middle, Top};
    let (mut observer, round) = setup_for("丢牌增伤", Middle);
    let mut seq = 0;
    let mut read = |image: &RgbaFrame| {
        seq += 1;
        let seen = observer
            .observe(image, seq, &round.config, &round.goals)
            .unwrap();
        assert_eq!(seen.diagnosis.frame.page, PageId::MaskEngraving);
        let mask = seen.rules.power.mask;
        assert_eq!(mask.stage, Some(MaskStage::Offer));
        assert!(mask.body_receipt_name.is_none());
        assert!(mask.mark_receipts.iter().all(Option::is_none));
        mask
    };
    let middle = "hunter-umbra09-1794816813/before";
    for (file, actor, expected) in [
        (middle, Middle, "丢牌增伤"),
        ("class-mark-1794806698/guardian-lux01", Top, "护盾反击"),
        (
            "class-mark-1794804295/hunter-umbra03",
            Bottom,
            "弹药伤害恢复",
        ),
        (
            "psionic-mark-1794809635/initial-umbra06",
            Bottom,
            "丢安息牌",
        ),
        (
            "mark-after-network-1794810469/initial-umbra19",
            Bottom,
            "丢安息牌",
        ),
        ("guardian-lux03-1794815212/before", Top, "丢安息牌"),
        (
            "three-actor-mark-1794811533/duplicate02-before",
            Middle,
            "死亡烙印",
        ),
    ] {
        let frame = capture(&format!("{ARCHIVE}/{file}.png"));
        let mask = read(&frame);
        assert_eq!(mask.selected_actor, Some(actor), "{file}");
        assert_eq!(
            mask.equipped_body_name.as_ref().map(|v| v.as_str()),
            Some(expected),
            "{file}: {mask:?}"
        );
    }
    let original = capture(&format!("{ARCHIVE}/{middle}.png"));
    for (x, y, w, h) in [
        (140, 372, 16, 56),
        (166, 204, 263, 392),
        (196, 490, 214, 35),
    ] {
        let mut rgba = original.bytes().to_vec();
        for row in y..y + h {
            let offset = (row * 1280 + x) * 4;
            rgba[offset..offset + w * 4].fill(0);
        }
        let mask = read(&RgbaFrame::new(rgba).unwrap());
        assert!(mask.equipped_body_name.is_none(), "occlusion at {x},{y}");
    }
}

#[test]
#[ignore = "requires the O3 CN per-image inventory and its read-only source captures"]
fn o3_cn_equipped_mask_engraving_frames() {
    let (mut observer, round) = setup_for("丢牌增伤", GoalActor::Middle);
    let table = std::fs::read_to_string(path("SUGAR_AUDIT_O3_CN")).unwrap();
    let mut names = std::collections::BTreeMap::new();
    let mut count = 0;
    let mut discard_count = 0;
    for row in table.lines() {
        let mut columns = row.split('\t');
        let (Some(hash), Some(file), _, Some("58")) = (
            columns.next(),
            columns.next(),
            columns.next(),
            columns.next(),
        ) else {
            continue;
        };
        count += 1;
        let seen = observer
            .observe(&capture(file), count, &round.config, &round.goals)
            .unwrap();
        let mask = seen.rules.power.mask;
        assert_eq!(seen.diagnosis.frame.page, PageId::MaskEngraving, "{file}");
        assert_eq!(mask.stage, Some(MaskStage::Offer), "{file}");
        // O3 didn't read these four offers. All four show the same +50% dark discard effect.
        let reference: serde_json::Value = serde_json::from_str(
            &columns
                .next_back()
                .unwrap()
                .trim_matches('"')
                .replace("\"\"", "\""),
        )
        .unwrap();
        let expected = if ["737423d8", "739095db", "17ae6391", "8033f2cd"]
            .iter()
            .any(|prefix| hash.starts_with(prefix))
        {
            discard_count += 1;
            "弃牌每暗刻增伤"
        } else {
            reference["mark"].as_str().unwrap()
        };
        assert_eq!(
            mask.mark_name.as_ref().map(|v| v.as_str()),
            Some(expected),
            "{file}"
        );
        let name = mask
            .equipped_body_name
            .as_ref()
            .unwrap_or_else(|| panic!("unread: {file}"));
        *names.entry(name.as_str().to_owned()).or_insert(0usize) += 1;
    }
    println!("{count}: {names:?}");
    assert_eq!(count, 167);
    assert_eq!(discard_count, 4);
    // Nine different effect panels, manually read on one representative
    // from each group of captures with the same left-hand text.
    for (name, expected) in [
        ("丢安息牌", 2),
        ("丢牌增伤", 62),
        ("冲击波", 3),
        ("弹药持续增伤", 4),
        ("手牌攻击增伤", 12),
        ("抽攻击士气", 19),
        ("死亡烙印", 28),
        ("生成后增伤", 24),
        ("移攻击牌", 13),
    ] {
        assert_eq!(names.get(name), Some(&expected), "{name}");
    }
}

#[test]
#[ignore = "requires CN captures, runtime assets, local catalogs and the packaged OCR bundle"]
fn equipped_mask_credits_only_the_wearer_if_the_notice_was_missed() {
    let name = "丢牌增伤";
    let equipped = capture(&format!("{ARCHIVE}/hunter-umbra09-1794816813/before.png"));
    for (actor, expected) in [(GoalActor::Middle, 1), (GoalActor::Bottom, 0)] {
        let (mut observer, mut round) = setup_for(name, actor);
        let mut grants = 0;
        for seq in 1..=5 {
            let seen = observer
                .observe(&equipped, seq, &round.config, &round.goals)
                .unwrap();
            assert_eq!(
                seen.rules.power.mask.selected_actor,
                Some(GoalActor::Middle)
            );
            let step = round.on_frame(seq * 180, seen.diagnosis.frame, &seen.rules);
            for result in step.grants {
                assert_eq!(result, Ok(true));
                grants += 1;
            }
            if let EngineStep::Act(intent) = step.engine {
                round.control(
                    seq * 180 + 55,
                    EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                );
            }
        }
        assert_eq!(grants, expected, "{actor:?}");
        assert_eq!(
            round
                .goals
                .target_receipt_count(GoalKind::Mask, &name.into()),
            expected
        );
    }
}

#[test]
#[ignore = "requires CN captures, runtime assets, local catalogs and the packaged OCR bundle"]
fn same_party_two_card_mask_selects_the_matching_portrait_and_pays_once() {
    replay_party(false);
}

#[test]
#[ignore = "requires the CN mask snapshots and packaged OCR"]
fn complementary_occlusions_on_one_trio_still_identify_the_two_card_owner() {
    replay_party(true);
}

#[test]
#[ignore = "requires CN captures, runtime assets, local catalogs and the packaged OCR bundle"]
fn covered_two_card_corner_never_spends_a_visible_refresh() {
    use sugar_core::power_handlers::MaskCounter;
    let (mut observer, mut round) = setup_for("丢牌增伤", GoalActor::Middle);
    let pair = capture(&format!("{ARCHIVE}/hunter-skill03-1794816564/before.png"));
    let mut raw = pair.bytes().to_vec();
    for y in 163..174 {
        let offset = (y * 1280 + 357) * 4;
        raw[offset..offset + 18 * 4].fill(0);
    }
    let covered = RgbaFrame::new(raw).unwrap();
    let mut actions = vec![];
    for (i, at) in [0, 200, 2400, 2750, 3300].into_iter().enumerate() {
        let seen = observer
            .observe(&covered, i as u64 + 1, &round.config, &round.goals)
            .unwrap();
        assert_eq!(seen.diagnosis.frame.page, PageId::MaskOffer);
        let mask = &seen.rules.power.mask;
        assert!(mask.two_card_bodies.is_none());
        assert_eq!(mask.refresh_available, Some(true));
        assert!(
            matches!(mask.refresh_counter, Some(MaskCounter::Count(1..=3))),
            "{mask:?}"
        );
        if let EngineStep::Act(intent) =
            round.on_frame(at, seen.diagnosis.frame, &seen.rules).engine
        {
            actions.push((at, intent.action));
            break;
        }
    }
    assert_eq!(actions, [(2750, ActionTag::SkipReward)]);
}

fn replay_party(occluded: bool) {
    let name = "丢牌增伤";
    let (mut observer, mut round) = setup_for(name, GoalActor::Middle);
    let image = |file| capture(&format!("{ARCHIVE}/{file}.png"));
    // These are separate snapshots of the same party, not an uninterrupted
    // recording. The gap, action delivery and return to 57 are simulated.
    // The three-card middle portrait moves to the right on the two-card board;
    // the following engraving screen independently verifies the middle row.
    let trio = image("psionic-attack-body10-1794816309/before");
    let cover = |left: usize| {
        if !occluded {
            return trio.clone();
        }
        let mut rgba = trio.bytes().to_vec();
        for y in 181..213 {
            let offset = (y * 1280 + left) * 4;
            rgba[offset..offset + 32 * 4].fill(0);
        }
        RgbaFrame::new(rgba).unwrap()
    };
    let first = cover(465);
    let second = cover(835);
    let pair = image("hunter-skill03-1794816564/before");
    let selected = image("hunter-skill03-1794816564/selected");
    let receipt = image("hunter-skill03-1794816564/receipt");
    let equipped = image("hunter-umbra09-1794816813/before");
    let mut actions = Vec::new();
    let mut grants = Vec::new();
    for (seq, (now, frame)) in [
        (0, &first),
        (200, &first),
        (1650, &second),
        (2350, &pair),
        (2560, &pair),
        (2910, &selected),
        (3611, &receipt),
        (3801, &receipt),
        (4000, &receipt),
        (4310, &receipt),
        (4490, &receipt),
        (4740, &receipt),
        (4900, &pair),
        (5100, &pair),
        (5900, &equipped),
        (6100, &equipped),
        (6450, &equipped),
    ]
    .into_iter()
    .enumerate()
    {
        let seen = observer
            .observe(frame, seq as u64 + 1, &round.config, &round.goals)
            .unwrap();
        let page = seen.diagnosis.frame.page;
        let mask = &seen.rules.power.mask;
        if now >= 5900 {
            assert_eq!(page, PageId::MaskEngraving);
            assert_eq!(mask.selected_actor, Some(GoalActor::Middle));
            assert_eq!(mask.equipped_body_name.as_ref().unwrap().as_str(), name);
        }
        let step = round.on_frame(now, seen.diagnosis.frame, &seen.rules);
        for result in step.grants {
            assert_eq!(result, Ok(true));
            grants.push(page);
        }
        if let EngineStep::Act(intent) = step.engine {
            if (2350..5900).contains(&now) {
                actions.push(intent.action);
            }
            if now >= 4900 {
                assert_ne!(intent.action, ActionTag::MaskRefresh);
            }
            if intent.action == ActionTag::SelectCard {
                assert_eq!(intent.input, InputCommand::Tap(LogicalPoint::new(847, 335)));
            }
            if intent.action == ActionTag::MaskConfirm {
                assert_eq!(seen.rules.power.selected_center, Some(847));
                assert_eq!(seen.rules.power.confirmation_ready, Some(true));
            }
            println!(
                "t={now} page={page:?} {:?} {:?}",
                intent.action, intent.input
            );
            round.control(
                now + 55,
                EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
            );
        }
    }
    assert_eq!(
        actions,
        [
            ActionTag::SelectCard,
            ActionTag::MaskConfirm,
            ActionTag::CloseNotice,
            ActionTag::SkipReward
        ]
    );
    assert_eq!(grants, [PageId::Notice]);
    assert_eq!(
        round
            .goals
            .target_receipt_count(GoalKind::Mask, &name.into()),
        1
    );
}

// Hold each archived screenshot until the actual Runner sends a tap to its
// in-memory ReplayDriver. This keeps the animation/capture simulation independent
// of host speed; observation, debounce, timeouts and status reporting run live.
struct UntilTap {
    replay: ReplayDriver,
    held: Option<RgbaFrame>,
}

impl DeviceDriver for UntilTap {
    fn capture_rgba(&mut self) -> Operation<'_, RgbaFrame> {
        Box::pin(async {
            if let Some(image) = &self.held {
                return Ok(image.clone());
            }
            let image = self.replay.capture_rgba().await?;
            self.held = Some(image.clone());
            Ok(image)
        })
    }

    fn tap<'a>(&'a mut self, point: Point, delivery: &'a Delivery) -> Operation<'a, ()> {
        Box::pin(async move {
            self.replay.tap(point, delivery).await?;
            self.held = None;
            Ok(())
        })
    }

    fn swipe_with_hold<'a>(&'a mut self, _: Swipe<'a>, _: &'a Delivery) -> Operation<'a, ()> {
        unreachable!("mask replay uses taps only")
    }

    fn touch_up<'a>(&'a mut self, delivery: &'a Delivery) -> Operation<'a, ()> {
        self.replay.touch_up(delivery)
    }

    fn foreground_package(&mut self) -> Operation<'_, Option<String>> {
        self.replay.foreground_package()
    }
}

#[tokio::test]
#[ignore = "requires CN captures, runtime assets, local catalogs and the packaged OCR bundle"]
async fn runner_reports_the_two_card_owner_and_credits_the_live_ledger_once() {
    let name = "丢牌增伤";
    let (observer, round) = setup_for(name, GoalActor::Middle);
    let image = |file| capture(&format!("{ARCHIVE}/{file}.png"));
    let pair = image("hunter-skill03-1794816564/before");
    // Same-party captures stitched across time. In particular the repeated
    // offer after the notice deliberately tests a stale return to page 57.
    let frames = vec![
        image("psionic-attack-body10-1794816309/before"),
        pair.clone(),
        image("hunter-skill03-1794816564/selected"),
        image("hunter-skill03-1794816564/receipt"),
        pair,
        image("hunter-umbra09-1794816813/before"),
    ];
    let driver = UntilTap {
        replay: ReplayDriver::new(frames, Some(CN_GAME_PACKAGE.into()))
            .with_simulated_delivery([ReplayDelivery::Sent; 6]),
        held: None,
    };
    let (runner, mut channels) = Runner::new(
        TimedDriver::new(driver, Duration::from_secs(2)),
        observer,
        round,
    );
    let task = tokio::spawn(runner.run());
    channels.control.send(Control::Start).await.unwrap();
    let mut progress = Vec::new();
    let finished = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let (state, ledger) = {
                let status = channels.status.borrow_and_update();
                (status.state, status.ledger.clone())
            };
            let row = ledger
                .progress_rows()
                .into_iter()
                .find(|v| v.kind == GoalKind::Mask)
                .unwrap();
            assert_eq!(row.total, 1);
            let received = ledger.target_receipt_count(GoalKind::Mask, &name.into());
            if row.remaining.is_none() {
                assert!(ledger.mask().is_none());
                assert_eq!(received, 0, "the pending selection is not a receipt");
                assert!(!ledger.required_complete());
            }
            progress.push((received, row.remaining));
            if state == RunState::Stopped {
                break;
            }
            channels.status.changed().await.unwrap();
        }
        task.await.unwrap()
    })
    .await
    .expect("replay did not reach the final engraving screen");
    progress.dedup();
    // A selection awaiting the banner must not count as either a miss or a hit.
    assert_eq!(progress, [(0, Some(1)), (0, None), (1, Some(0))]);
    assert_eq!(finished.goals.mask().unwrap().as_str(), name);
    let mut actions = vec![];
    let mut deliveries = 0;
    let mut credits = vec![];
    let mut receipts = vec![];
    let mut matched = vec![];
    while !channels.events.is_empty() {
        match channels.events.try_recv().unwrap() {
            RunEvent::PageObserved { diagnosis, .. } => {
                let Some(scene) = &diagnosis.evidence else {
                    continue;
                };
                if let Some(credit) = scene["maskCredited"].as_str() {
                    assert_eq!(credit, name);
                    assert_eq!(diagnosis.frame.page, PageId::Notice);
                    credits.push(diagnosis.frame.sequence);
                }
                if let Some(EngineStep::Act(intent)) =
                    diagnosis.last_decision.as_ref().map(|d| &d.step)
                    && diagnosis.frame.page == PageId::MaskOffer
                {
                    assert_eq!(scene["maskPart"], "body");
                    assert_eq!(scene["targetActor"], "Middle");
                    if intent.action == ActionTag::MaskRefresh {
                        assert_eq!(scene["maskReason"], "未命中目标");
                        assert!(scene["refreshRemaining"].is_number(), "{scene}");
                        continue;
                    }
                    if intent.action == ActionTag::SkipReward {
                        assert_eq!(scene["maskReason"], "本轮无需再领面具");
                        assert!(scene["otherVisibleCandidates"].is_null());
                        assert!(scene["pairOwner"].is_null());
                        continue;
                    }
                    assert_eq!(scene["pairOwner"], "matched");
                    assert_eq!(scene["ownerCenter"], 847);
                    assert_eq!(scene["name"], name);
                    matched.push(intent.action);
                }
            }
            RunEvent::Decision(EngineStep::Act(intent), ..) => actions.push(intent.action),
            RunEvent::Decision(EngineStep::Collected(_), _, _, Some(diagnosis)) => {
                assert_eq!(diagnosis.evidence.as_ref().unwrap()["maskCredited"], name);
                receipts.push(diagnosis.frame.sequence);
            }
            RunEvent::Delivery { report, .. } => {
                assert_eq!(report, DeliveryReport::Sent);
                deliveries += 1;
            }
            RunEvent::ObservationFailed(reason) => panic!("{reason}"),
            RunEvent::InputRejected { reason, .. } => panic!("{reason:?}"),
            _ => {}
        }
    }
    println!(
        "actions={actions:?} matched={matched:?} credits={credits:?} receipts={receipts:?} ledger={progress:?}"
    );
    use ActionTag::*;
    assert_eq!(
        actions,
        [
            MaskRefresh,
            SelectCard,
            MaskConfirm,
            CloseNotice,
            SkipReward,
            SkipReward
        ]
    );
    assert_eq!(deliveries, actions.len());
    assert_eq!(matched, [SelectCard, MaskConfirm]);
    // The page record and the UI receipt must point to one and the same frame.
    assert_eq!(credits.len(), 1);
    assert_eq!(receipts, credits);
}

#[test]
#[ignore = "requires CN captures, runtime assets, local catalogs and the packaged OCR bundle"]
fn unowned_mask_and_engraving_receipts_never_credit_the_body() {
    let (mut observer, mut round) = setup("丢牌增伤");
    let two = format!("{ARCHIVE}/hunter-skill03-1794816564");
    let mut seq = 0;
    for (image, page) in [
        (format!("{two}/before.png"), PageId::MaskOffer),
        (format!("{two}/selected.png"), PageId::MaskOffer),
        (format!("{two}/receipt.png"), PageId::Notice),
        (
            format!("{LIBRARY}/面具刻印/ds03_lux_0001/首枚光刻到账_8fd7831015cb.png"),
            PageId::Notice,
        ),
        (
            format!("{LIBRARY}/双刻印卡面/双刻印到账_警戒面具_0ac11d6b8397.png"),
            PageId::Notice,
        ),
    ] {
        let frame = capture(&image);
        for _ in 0..2 {
            seq += 1;
            let seen = observer
                .observe(&frame, seq, &round.config, &round.goals)
                .unwrap();
            let mask = &seen.rules.power.mask;
            assert_eq!(seen.diagnosis.frame.page, page, "{image}");
            if page == PageId::MaskOffer {
                assert!(mask.body_name.is_none(), "{image}");
                assert_eq!(
                    mask.two_card_bodies.as_ref().unwrap()[1]
                        .1
                        .as_ref()
                        .map(|n| n.as_str()),
                    Some("丢牌增伤")
                );
            } else if image.starts_with(ARCHIVE) {
                assert_eq!(
                    mask.body_receipt_name.as_ref().unwrap().as_str(),
                    "丢牌增伤"
                );
            } else {
                assert!(mask.body_receipt_name.is_none(), "{image}");
            }
            let step = round.on_frame(seq * 120, seen.diagnosis.frame, &seen.rules);
            assert!(step.grants.is_empty(), "{image}");
            if let EngineStep::Act(intent) = step.engine {
                assert_eq!(intent.action, ActionTag::CloseNotice);
                round.control(
                    seq * 120 + 55,
                    EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                );
            }
        }
    }
    assert!(round.goals.wants(GoalKind::Mask, None));
}

#[test]
#[ignore = "requires CN captures, runtime assets, local catalogs and the packaged OCR bundle"]
fn three_slot_mask_selection_credits_once_and_stops_refreshing() {
    for (name, dir, files) in [
        (
            "丢安息牌",
            "psionic-bodies-1794808586",
            ["r3-known-before-select", "selected06", "receipt06"],
        ),
        (
            "弹药伤害恢复",
            "mask-three-class-1794803411",
            ["refresh3", "selected15", "receipt15"],
        ),
    ] {
        let (mut observer, mut round) = setup(name);
        let [offer, selected, receipt] =
            files.map(|file| capture(&format!("{ARCHIVE}/{dir}/{file}.png")));
        let mut grants = 0;
        let mut actions = vec![];
        // Use the observed 560 ms selection-to-confirm and 701 ms confirm-to-notice
        // intervals. Replay the notification, then force a return to the same board.
        for (seq, (now, image)) in [
            (0, &offer),
            (250, &offer),
            (810, &selected),
            (1511, &receipt),
            (1711, &receipt),
            (1961, &receipt),
            (2161, &receipt),
            (2411, &receipt),
            (2661, &receipt),
            (3011, &offer),
            (3261, &offer),
            (3511, &offer),
            (3761, &offer),
            (4011, &offer),
        ]
        .into_iter()
        .enumerate()
        {
            let seen = observer
                .observe(image, seq as u64 + 1, &round.config, &round.goals)
                .unwrap();
            let step = round.on_frame(now, seen.diagnosis.frame, &seen.rules);
            for result in step.grants {
                assert_eq!(seen.diagnosis.frame.page, PageId::Notice);
                assert_eq!(result, Ok(true));
                grants += 1;
            }
            if let EngineStep::Act(intent) = step.engine {
                if intent.action == ActionTag::SelectCard {
                    assert_eq!(
                        intent.input,
                        InputCommand::Tap(LogicalPoint::new(1038, 335))
                    );
                }
                actions.push(intent.action);
                round.control(
                    now + 55,
                    EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                );
                if intent.action == ActionTag::SkipReward {
                    break;
                }
            }
        }
        assert_eq!(grants, 1, "{name} {actions:?}");
        assert_eq!(round.goals.mask().unwrap().as_str(), name);
        assert!(!round.goals.wants(GoalKind::Mask, None));
        assert_eq!(
            actions,
            [
                ActionTag::SelectCard,
                ActionTag::MaskConfirm,
                ActionTag::CloseNotice,
                ActionTag::SkipReward
            ]
        );
    }
}
