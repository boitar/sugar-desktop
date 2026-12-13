use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use sugar_core::{
    ActionTag, DeliveryReport, EngineEvent, EngineStep, GoalLedger, InputCommand, LogicalPoint,
    PageId,
    round::Round,
    settings::{SettingsCatalog, SugarSettings},
};
use sugar_driver::{Delivery, DeviceDriver, Operation, Point, Swipe, TimedDriver};
use sugar_runner::{CN_GAME_PACKAGE, Control, LiveObserver, Observer, RunEvent, Runner};
use sugar_vision::{Config, RgbaFrame};

fn read_frame(path: &Path) -> RgbaFrame {
    let pixels = image::open(path).unwrap().into_rgba8();
    let (width, height) = pixels.dimensions();
    RgbaFrame::from_capture(pixels.into_raw(), width, height).unwrap()
}

struct ColdTransport {
    frame: RgbaFrame,
    revealed: Option<RgbaFrame>,
    ready: bool,
    captured_after_connect: bool,
    checked_focus: bool,
}

impl ColdTransport {
    async fn connect(&mut self) {
        if !self.ready {
            tokio::time::sleep(Duration::from_millis(1800)).await;
            self.ready = true;
        }
    }
}

impl DeviceDriver for ColdTransport {
    const IPC_TOUCH: bool = true;

    fn capture_rgba(&mut self) -> Operation<'_, RgbaFrame> {
        self.captured_after_connect = self.ready;
        self.checked_focus = false;
        Box::pin(async { Ok(self.frame.clone()) })
    }

    fn foreground_package(&mut self) -> Operation<'_, Option<String>> {
        assert!(
            self.revealed.is_some(),
            "known home should not wait for ADB"
        );
        Box::pin(async {
            self.connect().await;
            self.checked_focus = true;
            Ok(Some(CN_GAME_PACKAGE.into()))
        })
    }

    fn tap<'a>(&'a mut self, point: Point, delivery: &'a Delivery) -> Operation<'a, ()> {
        if let Some(home) = self.revealed.take() {
            assert!(self.captured_after_connect && self.checked_focus);
            assert_eq!(point, [640, 30]);
            self.frame = home;
        } else {
            assert!(!self.checked_focus);
            assert_eq!(point, [1090, 644]);
        }
        assert!(delivery.try_mark_sent());
        Box::pin(async { Ok(()) })
    }

    fn swipe_with_hold<'a>(&'a mut self, _: Swipe<'a>, _: &'a Delivery) -> Operation<'a, ()> {
        unreachable!()
    }

    fn touch_up<'a>(&'a mut self, _: &'a Delivery) -> Operation<'a, ()> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
#[ignore = "requires the archived hidden and revealed home and local assets"]
async fn cold_adb_connect_discards_the_old_frame_then_wakes_from_a_fresh_frame() {
    let local = PathBuf::from(std::env::var_os("SUGAR_TEST_ROOT").unwrap());
    let archive = PathBuf::from(std::env::var_os("SUGAR_AUDIT_ASCRIPT_ROOT").unwrap());
    let driver = ColdTransport {
        revealed: Some(read_frame(&archive.join(
            "checks/evidence/20261118-live/fc1f457c-normal-speed/home-revealed.png",
        ))),
        frame: read_frame(
            &local.join("diagnostics/automatic/5456097f6973486d5c4c1c379a21f3dc/frame-01.png"),
        ),
        ready: false,
        captured_after_connect: false,
        checked_focus: false,
    };
    let observer = LiveObserver::load_local(
        local.join("resources/runtime-data.zip"),
        Config {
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
    observer.prepare(&mut run.round);
    let round = Round::new(run.engine, run.round, GoalLedger::new(run.goals), 0);
    let (runner, mut channels) = Runner::new(
        TimedDriver::new(driver, Duration::from_secs(5)),
        observer,
        round,
    );
    let task = tokio::spawn(runner.run());
    channels.control.send(Control::Start).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut stale = false;
        let mut rejected = false;
        let mut sent = 0;
        loop {
            match channels.events.recv().await.unwrap() {
                RunEvent::InputRejected { reason, .. } => {
                    assert_eq!(reason, sugar_runner::InputRejection::StaleFrame);
                    assert!(!stale);
                    stale = true;
                }
                RunEvent::Delivery {
                    report: DeliveryReport::NotSent,
                    ..
                } => {
                    assert!(stale && !rejected);
                    rejected = true;
                }
                RunEvent::Delivery { report, .. } => {
                    assert!(rejected);
                    assert_eq!(report, DeliveryReport::Sent);
                    sent += 1;
                    if sent == 2 {
                        break;
                    }
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    channels.control.send(Control::Stop).await.unwrap();
    task.await.unwrap();
}

#[test]
#[ignore = "requires the locally archived hidden and revealed home screenshots"]
fn hidden_home_retries_a_refused_and_an_ineffective_wake_then_stops_after_reveal() {
    let local = PathBuf::from(std::env::var_os("SUGAR_TEST_ROOT").expect("set SUGAR_TEST_ROOT"));
    let archive = PathBuf::from(
        std::env::var_os("SUGAR_AUDIT_ASCRIPT_ROOT").expect("set SUGAR_AUDIT_ASCRIPT_ROOT"),
    );
    let hidden = read_frame(
        &local.join("diagnostics/automatic/5456097f6973486d5c4c1c379a21f3dc/frame-01.png"),
    );
    let revealed = read_frame(
        &archive.join("checks/evidence/20261118-live/fc1f457c-normal-speed/home-revealed.png"),
    );
    let mut observer = LiveObserver::load_local(
        local.join("resources/runtime-data.zip"),
        Config {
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
    observer.prepare(&mut run.round);
    let mut round = Round::new(run.engine, run.round, GoalLedger::new(run.goals), 0);

    let mut sequence = 0;
    let mut wake_times = Vec::new();
    for now in [0, 2_999, 3_000, 5_999, 6_000, 8_999, 9_000] {
        sequence += 1;
        let frame = observer
            .observe(&hidden, sequence, &round.config, &round.goals)
            .unwrap();
        assert_eq!(frame.diagnosis.frame.page, PageId::Unknown);
        let action = round
            .on_frame(now, frame.diagnosis.frame, &frame.rules)
            .engine;
        println!("hidden home t={now}: {action:?}");
        if let EngineStep::Act(intent) = action {
            assert_eq!(intent.action, ActionTag::UnknownSafeTap);
            assert_eq!(intent.input, InputCommand::Tap(LogicalPoint::new(640, 30)));
            let delivery = if wake_times.is_empty() {
                DeliveryReport::NotSent
            } else {
                DeliveryReport::Sent
            };
            wake_times.push(now);
            round.control(now + 1, EngineEvent::Delivery(intent.attempt, delivery));
        }
    }
    assert_eq!(wake_times, [3_000, 6_000, 9_000]);

    for (now, image) in [(9_300, &revealed), (9_550, &revealed), (12_000, &hidden)] {
        sequence += 1;
        let frame = observer
            .observe(image, sequence, &round.config, &round.goals)
            .unwrap();
        if now < 12_000 {
            assert!(matches!(
                frame.diagnosis.frame.page,
                PageId::Home | PageId::HomeAlternate
            ));
        }
        let action = round
            .on_frame(now, frame.diagnosis.frame, &frame.rules)
            .engine;
        println!(
            "startup after reveal t={now}, page={:?}: {action:?}",
            frame.diagnosis.frame.page
        );
        if let EngineStep::Act(intent) = action {
            assert_ne!(intent.action, ActionTag::UnknownSafeTap);
            round.control(
                now + 1,
                EngineEvent::Delivery(intent.attempt, DeliveryReport::NotSent),
            );
        }
    }
}
