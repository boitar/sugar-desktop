use std::path::PathBuf;

use sugar_core::{
    ActionTag, DeliveryReport, EngineEvent, EngineStep, GoalLedger, InputCommand, LogicalPoint,
    PageId,
    round::Round,
    season_s4::{DesireStage, DesireTarget},
    seasons::Season,
    settings::{SettingsCatalog, SugarSettings},
};
use sugar_runner::{LiveObserver, Observer};
use sugar_vision::{Config, RgbaFrame};

#[test]
#[ignore = "requires the local runtime assets and frozen S4 screenshot"]
fn s4_desire_receipt_closes_without_a_goal_or_claim() {
    let assets = std::env::var_os("SUGAR_AUDIT_ASSETS").expect("set SUGAR_AUDIT_ASSETS");
    let receipt = PathBuf::from(
        std::env::var_os("SUGAR_AUDIT_ASCRIPT_ROOT").expect("set SUGAR_AUDIT_ASCRIPT_ROOT"),
    )
    .join("checks/live/s4-20261119/desire-receipt.png");
    let pixels = image::open(receipt).unwrap().into_rgba8();
    let (width, height) = pixels.dimensions();
    let receipt = RgbaFrame::from_capture(pixels.into_raw(), width, height).unwrap();
    let mut observer = LiveObserver::load_local(
        PathBuf::from(assets),
        Config {
            season: Some(4),
            locale: Some("zh-CN".into()),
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
    run.round.season.season = Season::S4;
    run.round.season.event_season = Season::S4;
    run.round.season.farming = true;
    assert!(matches!(run.round.season.s4.target, DesireTarget::None));
    observer.prepare(&mut run.round);
    let mut round = Round::new(run.engine, run.round, GoalLedger::new(run.goals), 0);
    let goals_before = round.goals.clone();

    let mut closed = 0;
    for (index, now) in [0, 200, 650].into_iter().enumerate() {
        let observed = observer
            .observe(&receipt, index as u64 + 1, &round.config, &round.goals)
            .unwrap();
        assert_eq!(observed.diagnosis.frame.page, PageId::DesireReward);
        assert_eq!(observed.rules.season.s4.stage, Some(DesireStage::Receipt));
        assert!(observed.rules.season.s4.close_ready);
        let step = round.on_frame(now, observed.diagnosis.frame, &observed.rules);
        assert!(step.grants.is_empty());
        if let EngineStep::Act(intent) = step.engine {
            assert_eq!(now, 200);
            assert_eq!(intent.action, ActionTag::DesireReceiptClose);
            assert_eq!(intent.input, InputCommand::Tap(LogicalPoint::new(640, 675)));
            closed += 1;
            round.control(
                now + 1,
                EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
            );
        }
    }
    assert_eq!(closed, 1, "recognized S4 reward receipt was left open");
    assert_eq!(round.goals, goals_before);
}
