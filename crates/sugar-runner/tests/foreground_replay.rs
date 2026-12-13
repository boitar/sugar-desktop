use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use sugar_core::{
    ActionTag, DeliveryReport, EngineStep, GoalLedger,
    round::Round,
    settings::{SettingsCatalog, SugarSettings},
};
use sugar_driver::{
    Delivery, DeviceDriver, DriverError, InputFailure, Operation, Point, Swipe, TimedDriver,
};
use sugar_runner::{CN_GAME_PACKAGE, Control, InputRejection, LiveObserver, RunEvent, Runner};
use sugar_vision::{Config, RgbaFrame};

struct RetainedGameFrame {
    frame: RgbaFrame,
    game_focused: Arc<AtomicBool>,
    taps: Arc<AtomicUsize>,
}

impl DeviceDriver for RetainedGameFrame {
    fn capture_rgba(&mut self) -> Operation<'_, RgbaFrame> {
        // This driver uses the strict ADB path even with a recognizable game frame.
        Box::pin(async { Ok(self.frame.clone()) })
    }

    fn tap<'a>(&'a mut self, point: Point, delivery: &'a Delivery) -> Operation<'a, ()> {
        Box::pin(async move {
            assert_eq!(point, [1140, 659]);
            if !delivery.try_mark_sent() {
                return Err(DriverError::NotSent(InputFailure::Deadline));
            }
            self.taps.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    fn swipe_with_hold<'a>(&'a mut self, _: Swipe<'a>, _: &'a Delivery) -> Operation<'a, ()> {
        unreachable!("the settlement fixture only taps")
    }

    fn touch_up<'a>(&'a mut self, _: &'a Delivery) -> Operation<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn foreground_package(&mut self) -> Operation<'_, Option<String>> {
        Box::pin(async {
            let package = if self.game_focused.load(Ordering::Relaxed) {
                CN_GAME_PACKAGE
            } else {
                "fixture.other.app"
            };
            Ok(Some(package.into()))
        })
    }
}

#[tokio::test]
#[ignore = "requires local assets and the photographed settlement frame"]
async fn adb_settlement_cannot_send_a_tap_to_another_app() {
    let assets = std::env::var_os("SUGAR_AUDIT_ASSETS").expect("set SUGAR_AUDIT_ASSETS");
    let archive = PathBuf::from(
        std::env::var_os("SUGAR_AUDIT_ASCRIPT_ROOT").expect("set SUGAR_AUDIT_ASCRIPT_ROOT"),
    );
    let pixels = image::open(
        archive.join("checks/live/s4-20261119/s4-inheritance-scar-receipt-1795080547461.png"),
    )
    .unwrap()
    .into_rgba8();
    let (width, height) = pixels.dimensions();
    let frame = RgbaFrame::from_capture(pixels.into_raw(), width, height).unwrap();
    let observer = LiveObserver::load_local(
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
    let config = SugarSettings::defaults(&catalog)
        .unwrap()
        .compile(&catalog, false)
        .unwrap();
    let round = Round::new(
        config.engine,
        config.round,
        GoalLedger::new(config.goals),
        0,
    );
    let game_focused = Arc::new(AtomicBool::new(false));
    let taps = Arc::new(AtomicUsize::new(0));
    let driver = RetainedGameFrame {
        frame,
        game_focused: Arc::clone(&game_focused),
        taps: Arc::clone(&taps),
    };
    let (runner, mut channels) = Runner::new(
        TimedDriver::new(driver, Duration::from_secs(2)),
        observer,
        round,
    );
    let task = tokio::spawn(runner.run());
    channels.control.send(Control::Start).await.unwrap();

    tokio::time::timeout(Duration::from_secs(8), async {
        let mut attempt = None;
        let mut rejected = false;
        let mut first_delivered = false;
        loop {
            match channels.events.recv().await.unwrap() {
                RunEvent::Decision(EngineStep::Act(intent), ..) => {
                    assert_eq!(intent.action, ActionTag::SettlementContinue);
                    attempt = Some(intent.attempt);
                }
                RunEvent::InputRejected {
                    attempt: id,
                    reason,
                } if attempt == Some(id) => {
                    assert_eq!(reason, InputRejection::ForeignForeground);
                    rejected = true;
                }
                RunEvent::Delivery {
                    attempt: id,
                    report,
                } if attempt == Some(id) => {
                    if first_delivered {
                        assert_eq!(report, DeliveryReport::Sent);
                        assert_eq!(taps.load(Ordering::Relaxed), 1);
                        break;
                    }
                    assert_eq!(report, DeliveryReport::NotSent);
                    assert!(rejected);
                    assert_eq!(taps.load(Ordering::Relaxed), 0);
                    first_delivered = true;
                    game_focused.store(true, Ordering::Relaxed);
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
