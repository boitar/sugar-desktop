use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use sugar_core::{
    GoalLedger, PageId,
    settings::{SettingsCatalog, SugarSettings},
};
use sugar_runner::{LiveObserver, Observer, SceneContinuity, SceneTransition};
use sugar_vision::{Config, RgbaFrame};

#[test]
#[ignore = "requires local runtime assets and the two frozen battle screenshots"]
fn hidden_battle_controls_are_a_temporary_display_transition_only() {
    let assets = std::env::var_os("SUGAR_AUDIT_ASSETS").expect("set SUGAR_AUDIT_ASSETS");
    let directory = PathBuf::from(
        std::env::var_os("SUGAR_AUDIT_ASCRIPT_ROOT").expect("set SUGAR_AUDIT_ASCRIPT_ROOT"),
    )
    .join("assets/回归样本/战斗/双按钮控制");
    let capture = |file: &str| {
        let pixels = image::open(directory.join(file)).unwrap().into_rgba8();
        let (w, h) = pixels.dimensions();
        RgbaFrame::from_capture(pixels.into_raw(), w, h).unwrap()
    };
    let battle = capture("auto-on-speed-on.png");
    let animation = capture("controls-hidden.png");
    let mut observer = LiveObserver::load_local(
        PathBuf::from(assets),
        Config {
            locale: Some("zh-CN".into()),
            farming_mode: true,
            ..Config::default()
        },
        None,
    )
    .unwrap();
    let catalog = SettingsCatalog::new(observer.assets()).unwrap();
    let mut config = SugarSettings::defaults(&catalog)
        .unwrap()
        .compile(&catalog, false)
        .unwrap();
    observer.prepare(&mut config.round);
    let goals = GoalLedger::new(config.goals);
    let mut display = SceneContinuity::default();
    let start = Instant::now();
    let mut seq = 0;
    let mut check = |image: &RgbaFrame, ms, page, transition| {
        seq += 1;
        let mut diagnosis = observer
            .observe(image, seq, &config.round, &goals)
            .unwrap()
            .diagnosis;
        let raw = diagnosis.frame;
        assert_eq!(raw.page, page, "frame {seq}: {:?}", diagnosis.proof);
        display.annotate(&mut diagnosis, start + Duration::from_millis(ms));
        assert_eq!(diagnosis.transition, transition, "frame {seq}");
        assert_eq!(diagnosis.frame, raw);
    };

    // Replay the 33-frame, 3.465 s gap from the 0.2.14 trace. The images are
    // independent frozen fixtures, not a recording of that specific battle.
    check(&battle, 0, PageId::Battle, None);
    check(&battle, 105, PageId::Battle, None);
    for i in 0..33 {
        check(
            &animation,
            210 + i * 105,
            PageId::Unknown,
            Some(SceneTransition::Battle),
        );
    }
    let resumed = 210 + 33 * 105;
    check(&battle, resumed, PageId::Battle, None);
    check(
        &animation,
        resumed + 6999,
        PageId::Unknown,
        Some(SceneTransition::Battle),
    );
    check(&animation, resumed + 7000, PageId::Unknown, None);
}
