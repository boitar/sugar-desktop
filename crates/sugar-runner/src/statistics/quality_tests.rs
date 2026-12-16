use super::*;
use serde_json::{Value, json};
use sugar_core::{
    GearChoice, GearSlot, GoalActor, GoalConfig, GoalFact, GoalReceipt, GoalSection, GoalTarget,
    MarkKind, MaskSlot, round::RoundConfig,
};

const HIGH: &str = "精灵王的金冠";
const LOW: &str = "拷问工具箱";

fn replay(
    order: [&str; 2],
    worn: &str,
    copies: usize,
    overwrite: bool,
    storage: Option<StorageResult>,
) -> RoundRecord {
    let slot = GearSlot::Armor;
    let ledger = GoalLedger::new(GoalConfig {
        actor: GoalActor::Middle,
        section: GoalSection::FullFlow,
        opening_chapter: false,
        linked_s3: true,
        quotas: Default::default(),
        targets: vec![
            GoalTarget::gear_priorities(
                slot,
                true,
                order
                    .map(|name| GearChoice {
                        name: name.into(),
                        display_name: name.into(),
                        quality: None,
                    })
                    .to_vec(),
            )
            .unwrap(),
            GoalTarget::strict_marks(
                MarkKind::Equipment,
                "装备刻印",
                vec!["生成增伤".into()],
                vec![],
            )
            .unwrap(),
            GoalTarget::collection(GoalKind::Mask, "旅人", vec!["旅人".into()], 1, true),
            GoalTarget::strict_marks(MarkKind::Mask, "面具刻印", vec![], vec!["光之刻印".into()])
                .unwrap(),
            GoalTarget::cards(&[("沉思".into(), 2, false), ("拦截".into(), 1, true)]).unwrap(),
        ],
    });
    let mut config = RoundConfig::default();
    config.season.season = Season::S3;
    config.neutral_event_map = Some("裁决之沼".into());
    let mut round = Round::new(Default::default(), config, ledger.clone(), 0);
    let mut stats = RunStatistics::default();
    stats.start(&round, 0);
    round.goals = ledger.restarted();
    stats.observe(&round, &ledger, 1);
    let mut i = 0;
    let mut grant = |fact| {
        i += 1;
        assert!(
            round
                .goals
                .receive(GoalReceipt {
                    id: format!("grant-{i}").into(),
                    actor: Some(GoalActor::Middle),
                    confirmed: true,
                    fact
                })
                .unwrap()
        );
    };
    for name in [if worn == HIGH { LOW } else { HIGH }, worn] {
        grant(GoalFact::WornEquipment {
            slot,
            name: name.into(),
            quality: None,
            unknown: false,
        });
    }
    grant(GoalFact::Engraving {
        slot,
        name: "生成增伤".into(),
        in_place: true,
    });
    if overwrite {
        grant(GoalFact::Engraving {
            slot,
            name: "推迟增伤".into(),
            in_place: true,
        });
    }
    grant(GoalFact::Mask("旅人".into()));
    grant(GoalFact::MaskEngraving {
        slot: Some(MaskSlot::First),
        name: "光之刻印".into(),
    });
    grant(GoalFact::Card("拦截".into()));
    for _ in 0..copies {
        grant(GoalFact::Card("沉思".into()));
    }
    round.common.flow.storage_result = storage;
    stats.finish(&round, &round.goals, 498001, RoundResult::Completed, None);
    (*stats.history.rounds[0]).clone()
}

fn archive(rows: Vec<RoundRecord>) -> StatisticsSnapshot {
    let mut history = History::default();
    for (i, mut row) in rows.into_iter().enumerate() {
        // Rebuild projections from the simulated outcome, as on archive load.
        row.missing_groups = None;
        row.missing_label = None;
        row.number = (i + 1) as u64;
        row.starts_run = i == 0;
        history.push(row);
    }
    let snapshot = StatisticsSnapshot {
        history: Arc::new(history),
        ..Default::default()
    };
    let restored = StatisticsSnapshot::from_archive(&snapshot.archive_bytes().unwrap()).unwrap();
    assert_eq!(json!(snapshot.page(0)), json!(restored.page(0)));
    restored
}

fn fixture(name: &str, page: &Value) {
    if let Some(dir) = std::env::var_os("SUGAR_SAVE_REVIEW_FIXTURES") {
        std::fs::write(
            std::path::PathBuf::from(dir).join(name),
            serde_json::to_vec(page).unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn final_wear_breaks_ties_and_independent_preferred_copies_count() {
    let played = |name, copies| {
        replay(
            [HIGH, LOW],
            name,
            copies,
            false,
            Some(StorageResult::Qualified),
        )
    };
    let history = archive(vec![played(LOW, 2), played(HIGH, 1), played(HIGH, 2)]);
    let page = json!(history.scoped_page(0, true));
    let list = &page["comparison"];
    assert_eq!(list["count"], 3);
    assert_eq!(list["best"]["number"], 3);
    assert_eq!(list["others"][0]["number"], 1);
    assert_eq!(list["others"][1]["number"], 2);
    assert_eq!(list["best"]["equipment"][0]["tier"], 1);
    assert_eq!(list["others"][0]["equipment"][0]["tier"], 2);
    assert_eq!(list["others"][0]["equipment"][0]["name"], LOW);
    assert_eq!(list["best"]["mask"], "旅人");
    assert_eq!(list["best"]["marks"], json!(["光之刻印"]));
    fixture("e07-best.json", &page);
}

#[test]
fn overwritten_mark_is_a_specific_gap_even_after_an_earlier_receipt() {
    let missed = replay([HIGH, LOW], HIGH, 2, true, Some(StorageResult::Kept));
    let lost = replay(
        [HIGH, LOW],
        "其他防具",
        2,
        true,
        Some(StorageResult::Discarded),
    );
    let page = json!(archive(vec![missed, lost]).page(0));
    let list = &page["comparison"];
    assert_eq!(list["qualified"], false);
    assert_eq!(list["best"]["number"], 1);
    assert_eq!(list["best"]["equipment"][0]["mark"], "推迟增伤");
    assert!(
        list["best"]["groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["label"] == "生成增伤" && g["remaining"] == 1)
    );
    fixture("e07-near.json", &page);
}

#[test]
fn changed_priority_unverified_legacy_and_inconsistent_rows_never_win() {
    let good = replay([HIGH, LOW], LOW, 0, false, Some(StorageResult::Qualified));
    let different = replay([LOW, HIGH], LOW, 2, false, Some(StorageResult::Qualified));
    let unknown = replay([HIGH, LOW], HIGH, 2, false, None);
    let inconsistent = replay([HIGH, LOW], HIGH, 2, true, Some(StorageResult::Qualified));
    let mut legacy = good.clone();
    legacy.quality = None;
    assert!(archive(vec![legacy.clone()]).page(0).comparison.is_none());
    let mut unread = good.clone();
    unread.groups[0].remaining = None;
    let snapshot = archive(vec![different, unknown, legacy, inconsistent, unread, good]);
    let page = json!(snapshot.page(0));
    assert_eq!(page["totalRounds"], 6);
    assert_eq!(page["comparison"]["count"], 1);
    assert_eq!(page["comparison"]["best"]["number"], 6);
}

#[test]
fn comparison_paging_and_start_boundaries_are_independent_of_history_pages() {
    let row = replay([HIGH, LOW], HIGH, 1, false, Some(StorageResult::Qualified));
    let mut snapshot = archive(vec![row.clone(); 12]);
    let mut last = row;
    last.number = 13;
    last.starts_run = true;
    Arc::make_mut(&mut snapshot.history).push(last);
    let page = json!(snapshot.comparison_page(0, false, 4));
    fixture("e07-more.json", &page);
    let list = &page["comparison"];
    assert_eq!(list["tied"], 13);
    assert_eq!(list["others"][0]["number"], 6);
    assert_eq!(list["best"]["offset"], 10);
    assert_eq!(
        json!(snapshot.scoped_page(0, true))["comparison"]["count"],
        1
    );
    fixture("e07-many.json", &json!(snapshot.page(0)));
}

#[test]
fn latest_run_is_empty_until_its_first_record_without_replacing_the_archive() {
    let row = replay([HIGH, LOW], HIGH, 1, false, Some(StorageResult::Qualified));
    let old = archive(vec![row; 3]);
    let mut stats = RunStatistics::default();
    stats.restore(&old);
    let ledger = GoalLedger::new(GoalConfig {
        targets: vec![GoalTarget::cards(&[("新目标".into(), 1, true)]).unwrap()],
        actor: GoalActor::Middle,
        section: GoalSection::FullFlow,
        opening_chapter: false,
        linked_s3: false,
        quotas: Default::default(),
    });
    let mut round = Round::new(Default::default(), Default::default(), ledger.clone(), 0);
    stats.start(&round, 0);
    let first = stats.snapshot(1, 0);
    assert!(first.same_archive(&old));
    assert_eq!(first.scoped_page(0, true).total_rounds, 0);
    round.goals = ledger.restarted();
    stats.observe(&round, &ledger, 2);
    let active = stats.snapshot(3, 0);
    let latest = active.comparison_page(10, true, 4);
    assert!(latest.latest_only && latest.comparison.is_none());
    assert_eq!(latest.latest_run_start, Some(4));
    assert_eq!(latest.active_round, Some(4));
    assert_eq!(
        (latest.offset, latest.total_rounds, latest.completed_rounds),
        (0, 0, 0)
    );
    assert!(latest.targets.is_empty());
    assert_eq!(active.page(0).total_rounds, 3);
    assert_eq!(
        json!(active.page(0).comparison),
        json!(old.page(0).comparison)
    );

    let reopened = StatisticsSnapshot::from_archive(&active.archive_bytes().unwrap()).unwrap();
    for history in [reopened, active.offline_history()] {
        let latest = history.scoped_page(0, true);
        assert_eq!(latest.total_rounds, 1);
        assert_eq!(latest.rounds[0].result, RoundResult::Unverified);
        assert!(latest.comparison.is_none());
    }

    round.common.flow.storage_result = Some(StorageResult::Kept);
    stats.finish(&round, &round.goals, 4, RoundResult::Completed, None);
    let settled = stats.snapshot(4, 0).scoped_page(0, true);
    assert_eq!(settled.total_rounds, 1);
    assert_eq!(json!(settled.comparison)["best"]["number"], 4);
    stats.start(&round, 5);
    let previous = round.goals.clone();
    round.goals = previous.restarted();
    stats.observe(&round, &previous, 6);
    stats.finish(&round, &round.goals, 7, RoundResult::Stopped, None);
    let stopped = stats.snapshot(7, 0).scoped_page(0, true);
    assert_eq!(stopped.total_rounds, 1);
    assert_eq!(stopped.rounds[0].result, RoundResult::Stopped);
    assert!(stopped.comparison.is_none());
}

#[test]
fn season_and_card_identity_split_otherwise_identical_plans() {
    use sugar_core::{
        MemoryIdentity,
        season_s4::{DesireKind, DesireTarget},
    };
    let record = |season, target, fact, desire| {
        let mut config = RoundConfig::default();
        config.season.season = season;
        config.season.s4.target = desire;
        let ledger = GoalLedger::new(GoalConfig {
            actor: GoalActor::Middle,
            section: GoalSection::FullFlow,
            opening_chapter: false,
            linked_s3: false,
            quotas: Default::default(),
            targets: vec![target],
        });
        let mut round = Round::new(Default::default(), config, ledger.clone(), 0);
        let mut stats = RunStatistics::default();
        stats.start(&round, 0);
        round.goals = ledger.restarted();
        stats.observe(&round, &ledger, 1);
        assert!(
            round
                .goals
                .receive(GoalReceipt {
                    id: "season".into(),
                    actor: Some(GoalActor::Middle),
                    confirmed: true,
                    fact
                })
                .unwrap()
        );
        round.common.flow.storage_result = Some(StorageResult::Qualified);
        stats.finish(&round, &round.goals, 5000, RoundResult::Completed, None);
        (*stats.history.rounds[0]).clone()
    };
    let s5 = |card: &str| {
        record(
            Season::S5,
            GoalTarget::memory("效果", true, MemoryIdentity::AnyOf(vec![card.into()])),
            GoalFact::Memory {
                name: "效果".into(),
                card_name: Some(card.into()),
            },
            DesireTarget::None,
        )
    };
    let s4 = |kind| {
        record(
            Season::S4,
            GoalTarget::collection(GoalKind::Desire, "欲望", vec!["欲望".into()], 1, false),
            GoalFact::Desire("欲望".into()),
            DesireTarget::Composition {
                name: "欲望".into(),
                attributes: vec![kind],
                base_first: true,
            },
        )
    };
    let rows = vec![s4(DesireKind::Control), s5("王国"), s4(DesireKind::Explore)];
    let comparison = json!(archive(rows.clone()).page(0))["comparison"].clone();
    assert_eq!(comparison["count"], 1);
    assert_eq!(comparison["best"]["groups"][0]["category"], "欲望卡");
    let comparison =
        json!(archive([rows, vec![s5("约定")]].concat()).page(0))["comparison"].clone();
    assert_eq!(comparison["count"], 1);
    assert_eq!(comparison["best"]["groups"][0]["label"], "记忆：约定");
}

#[test]
fn no_comparison_for_unverified_storage_or_a_kept_but_unqualified_save_without_known_gaps() {
    let qualified = replay([HIGH, LOW], HIGH, 2, false, Some(StorageResult::Qualified));
    let mut kept = qualified.clone();
    kept.storage = Some(StorageResult::Kept);
    let mut unknown = qualified.clone();
    unknown.storage = None;
    unknown.kept_unverified = true;
    let mut partial = qualified;
    partial.result = RoundResult::Unverified;
    assert!(
        archive(vec![kept, unknown, partial])
            .page(0)
            .comparison
            .is_none()
    );
}

#[test]
fn replaced_preference_counts_only_if_another_slot_still_carries_it() {
    const STRICT: &str = "生成增伤";
    const SOFT: &str = "推迟增伤";
    let play = |keep_elsewhere: bool, upgrade: bool| {
        let mut cfg = RoundConfig::default();
        cfg.season.season = Season::S3;
        cfg.neutral_event_map = Some("裁决之沼".into());
        let ledger = GoalLedger::new(GoalConfig {
            actor: GoalActor::Middle,
            section: GoalSection::FullFlow,
            opening_chapter: false,
            linked_s3: true,
            quotas: Default::default(),
            targets: vec![
                GoalTarget::gear_priorities(
                    GearSlot::Armor,
                    true,
                    [HIGH, LOW]
                        .map(|name| GearChoice {
                            name: name.into(),
                            display_name: name.into(),
                            quality: None,
                        })
                        .to_vec(),
                )
                .unwrap(),
                GoalTarget::strict_marks(
                    MarkKind::Equipment,
                    "装备刻印",
                    vec![STRICT.into()],
                    vec![SOFT.into()],
                )
                .unwrap(),
            ],
        });
        let mut round = Round::new(Default::default(), cfg, ledger.clone(), 0);
        let mut stats = RunStatistics::default();
        stats.start(&round, 0);
        round.goals = ledger.restarted();
        stats.observe(&round, &ledger, 1);
        let mut grant = |id: &str, fact| {
            assert!(
                round
                    .goals
                    .receive(GoalReceipt {
                        id: id.into(),
                        actor: Some(GoalActor::Middle),
                        confirmed: true,
                        fact
                    })
                    .unwrap()
            );
        };
        let wear = |name: &str| GoalFact::WornEquipment {
            slot: GearSlot::Armor,
            name: name.into(),
            quality: None,
            unknown: false,
        };
        let mark = |slot, name: &str| GoalFact::Engraving {
            slot,
            name: name.into(),
            in_place: false,
        };
        if keep_elsewhere {
            grant("weapon", mark(GearSlot::Weapon, SOFT));
            grant("armor", mark(GearSlot::Armor, STRICT));
            grant("low", wear(LOW));
        } else {
            grant("old", mark(GearSlot::Armor, SOFT));
            grant("low", wear(LOW));
            if upgrade {
                grant("new", mark(GearSlot::Armor, STRICT));
                grant("high", wear(HIGH));
            }
        }
        assert_eq!(
            round
                .goals
                .target_receipt_count(GoalKind::Engraving, &SOFT.into()),
            1
        );
        round.common.flow.storage_result = Some(if round.goals.required_complete() {
            StorageResult::Qualified
        } else {
            StorageResult::Kept
        });
        stats.finish(&round, &round.goals, 483001, RoundResult::Completed, None);
        (*stats.history.rounds[0]).clone()
    };
    let upgraded = play(false, true);
    let retained = play(true, false);
    let incomplete = play(false, false);
    let page = json!(archive(vec![upgraded, retained, incomplete]).scoped_page(0, true));
    let comparison = &page["comparison"];
    assert_eq!(comparison["count"], 2);
    assert_eq!(comparison["best"]["number"], 2);
    let changed = &comparison["others"][0];
    assert_eq!(changed["number"], 1);
    assert_eq!(changed["equipment"][0]["name"], HIGH);
    assert_eq!(changed["equipment"][0]["tier"], 1);
    assert_eq!(changed["equipment"][0]["mark"], STRICT);
    assert!(
        changed["groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["label"] == SOFT && g["remaining"] == 1 && g["required"] == false)
    );
    fixture("e07-mixed.json", &page);
}
