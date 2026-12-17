//! In-memory recovery transport. No subprocess, device discovery or live input.
use super::*;
use std::collections::VecDeque;
use tokio::time::sleep;

const HOME: &str = "com.example.home";
const GAME: &str = CN_GAME_PACKAGE;
const ENTRY: &str = "com.tencent.czn/.LaunchActivity";
const OTHER: &str = "com.example.chat";

#[derive(Default)]
struct Device {
    focus: VecDeque<&'static str>,
    resolve_ms: u64,
    stop_ms: u64,
    start_ms: u64,
    stop_error: bool,
    start_error: bool,
    writes: Vec<&'static str>,
    closed: bool,
}

impl Device {
    fn game(after: &'static str) -> Self {
        Self {
            focus: [GAME, GAME, after, after].into(),
            ..Self::default()
        }
    }
}

impl RecoveryDevice for Device {
    async fn foreground(&mut self) -> Result<Option<String>, String> {
        match self.focus.pop_front().expect("unexpected foreground probe") {
            "offline" => Err("ADB offline".into()),
            "" => Ok(None),
            package => Ok(Some(package.into())),
        }
    }

    async fn shell(&mut self, args: &[&str]) -> Result<String, String> {
        match args {
            [
                "cmd",
                "package",
                "resolve-activity",
                ..,
                "android.intent.category.LAUNCHER",
                TW_GAME_PACKAGE,
            ] => {
                sleep(Duration::from_millis(self.resolve_ms)).await;
                Ok("No activity found".into())
            }
            [
                "cmd",
                "package",
                "resolve-activity",
                ..,
                "android.intent.category.LAUNCHER",
                GAME,
            ] => {
                sleep(Duration::from_millis(self.resolve_ms)).await;
                Ok(ENTRY.into())
            }
            [
                "cmd",
                "package",
                "resolve-activity",
                ..,
                "android.intent.category.HOME",
            ] => Ok("com.example.home/.Launcher".into()),
            ["am", "force-stop", GAME] => {
                self.writes.push("stop");
                sleep(Duration::from_millis(self.stop_ms)).await;
                if self.stop_error {
                    return Err("ADB offline".into());
                }
                Ok(String::new())
            }
            ["am", "start", "-W", "-n", ENTRY] => {
                self.writes.push("start");
                sleep(Duration::from_millis(self.start_ms)).await;
                if self.start_error {
                    return Err("ADB offline".into());
                }
                Ok("Status: ok".into())
            }
            _ => panic!("unexpected command: {args:?}"),
        }
    }
}

async fn replay(device: &mut Device) -> (Result<(), String>, Vec<RuntimeEvent>) {
    let tmp = tempfile::tempdir().unwrap();
    let events = EventSink::new(tmp.path().into());
    let mut log = events.subscribe();
    let (closed, mut signal) = oneshot::channel();
    let result = tokio::time::timeout(
        sugar_runner::HOST_RECOVERY_TIMEOUT,
        restart_checked(device, &events, closed),
    )
    .await
    .expect("runner cancelled the recovery");
    device.closed = signal.try_recv().is_ok();
    let mut records = Vec::new();
    while let Ok(event) = log.try_recv() {
        println!("{} {}", event.detail, event.data);
        records.push(event);
    }
    println!("result={result:?} writes={:?}", device.writes);
    (result, records)
}

#[tokio::test]
async fn slow_preflight_does_not_cancel_a_stop_already_in_effect() {
    let mut device = Device {
        resolve_ms: 3800,
        stop_ms: 500,
        ..Device::game(HOME)
    };
    let (result, log) = replay(&mut device).await;
    assert_eq!(device.writes, ["stop", "start"]);
    assert!(device.closed);
    result.unwrap();
    let stages: Vec<_> = log
        .iter()
        .map(|e| e.data["phase"].as_str().unwrap())
        .collect();
    assert_eq!(stages, ["preflight", "stop", "checkAfterStop", "start"]);
    assert!(log.iter().all(|e| e.data["status"] == "ok"));
}

#[tokio::test]
async fn app_switch_after_stop_blocks_launch() {
    let mut device = Device::game(OTHER);
    let (result, _) = replay(&mut device).await;
    assert_eq!(device.writes, ["stop"]);
    assert!(result.is_err());
}

#[tokio::test]
async fn preflight_cannot_send_input_if_focus_changes_or_the_probe_times_out() {
    for focus in [
        vec![GAME, OTHER],
        vec![HOME, OTHER],
        vec![OTHER, OTHER],
        vec!["offline"],
        vec![""],
    ] {
        let mut device = Device {
            focus: focus.into(),
            ..Default::default()
        };
        assert!(replay(&mut device).await.0.is_err());
        assert!(device.writes.is_empty());
        assert!(!device.closed);
    }
    let mut device = Device {
        resolve_ms: 4500,
        ..Device::game(HOME)
    };
    let (result, log) = replay(&mut device).await;
    assert!(result.is_err());
    assert!(device.writes.is_empty());
    assert_eq!(log[0].data["status"], "timeout");
}

#[tokio::test]
async fn late_stop_and_launch_replies_recheck_focus_without_a_second_stop() {
    // The missed stop and start responses together exceed the old 15s host deadline.
    let mut device = Device {
        focus: [GAME, GAME, GAME, "", HOME, HOME, GAME].into(),
        stop_ms: 5500,
        start_ms: 10500,
        ..Default::default()
    };
    let (result, log) = replay(&mut device).await;
    result.unwrap();
    assert_eq!(device.writes, ["stop", "start"]);
    assert_eq!(log[1].data["status"], "timeout");
    assert_eq!(log[3].data["status"], "timeout");
    assert_eq!(log[4].data["phase"], "checkAfterStart");
    assert_eq!(log[4].data["status"], "ok");
}

#[tokio::test]
async fn lost_stop_reply_only_allows_launch_from_a_verified_desktop() {
    for (focus, success) in [
        (vec![GAME, GAME, HOME, HOME], true),
        (vec![GAME, GAME, "offline"], false),
        (vec![GAME, GAME, HOME, OTHER], false),
        (vec![GAME, GAME, OTHER, OTHER], false),
        (vec![GAME; 30], false),
    ] {
        let mut device = Device {
            focus: focus.into(),
            stop_error: true,
            ..Default::default()
        };
        let (result, log) = replay(&mut device).await;
        assert_eq!(result.is_ok(), success);
        assert_eq!(device.closed, success);
        assert_eq!(log[1].data["status"], "failed");
        assert_eq!(
            device.writes,
            if success {
                vec!["stop", "start"]
            } else {
                vec!["stop"]
            }
        );
    }
}

#[tokio::test]
async fn cold_start_from_home_has_its_own_budget_and_no_stop() {
    let mut device = Device {
        focus: [HOME, HOME].into(),
        start_ms: 6500,
        ..Default::default()
    };
    let (result, log) = replay(&mut device).await;
    result.unwrap();
    assert_eq!(device.writes, ["start"]);
    assert!(!device.closed);
    assert_eq!(log[1].data["phase"], "start");
    assert_eq!(log[1].data["status"], "ok");
}

#[tokio::test]
async fn confirmed_stop_survives_both_launch_timeouts() {
    let mut device = Device {
        focus: [GAME, GAME]
            .into_iter()
            .chain(std::iter::repeat_n(HOME, 30))
            .collect(),
        start_ms: 10500,
        ..Default::default()
    };
    let (result, log) = replay(&mut device).await;
    assert!(result.is_err());
    assert_eq!(log[3].data["status"], "timeout");
    assert_eq!(log[4].data["status"], "timeout");
    assert!(device.closed);
    assert_eq!(device.writes, ["stop", "start"]);
}

#[tokio::test]
async fn late_game_focus_after_launch_timeout_ends_recovery_without_retry() {
    let mut device = Device {
        focus: [HOME, HOME, HOME, "", HOME, GAME].into(),
        start_ms: 10500,
        ..Default::default()
    };
    let (result, log) = replay(&mut device).await;
    assert_eq!(device.writes, ["start"]);
    result.unwrap();
    assert_eq!(log[1].data["status"], "timeout");
    assert_eq!(log[2].data["status"], "ok");
}

#[tokio::test]
async fn system_overlays_never_authorize_a_launch() {
    for overlay in ["android", "com.android.systemui"] {
        for focus in [vec![overlay, overlay], vec![GAME, GAME, overlay, overlay]] {
            let mut device = Device {
                focus: focus.into(),
                ..Default::default()
            };
            assert!(replay(&mut device).await.0.is_err());
            assert!(!device.writes.contains(&"start"));
        }
    }
}

#[tokio::test]
async fn lost_launch_reply_does_not_claim_success_without_game_focus() {
    for after in [HOME, OTHER, "offline", ""] {
        let mut device = Device {
            focus: [HOME, HOME]
                .into_iter()
                .chain(std::iter::repeat_n(after, 30))
                .collect(),
            start_error: true,
            ..Default::default()
        };
        let (result, log) = replay(&mut device).await;
        assert!(result.is_err());
        assert_eq!(device.writes, ["start"]);
        assert_ne!(log.last().unwrap().data["status"], "ok");
    }
}
