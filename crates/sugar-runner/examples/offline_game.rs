//! Run the desktop recognition and decision loop against a scripted, in-memory game.
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sugar_core::{
    EngineStep, GoalLedger,
    round::Round,
    settings::{SettingsCatalog, SugarSettings},
};
use sugar_driver::{
    Delivery, DeviceDriver, DriverError, InputFailure, Operation, Point, Swipe, TimedDriver,
};
use sugar_ocr_onnx::{ModelConfig, ModelHashes};
use sugar_runner::{CN_GAME_PACKAGE, Control, LiveObserver, Observer, RunEvent, Runner};
use sugar_vision::{Config, RgbaFrame};
use tokio::time::{Instant, timeout};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scenario {
    name: String,
    assets: PathBuf,
    settings: Option<PathBuf>,
    ocr: Option<OcrBundle>,
    time_limit_ms: u64,
    start: String,
    screens: BTreeMap<String, Screen>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OcrBundle {
    directory: PathBuf,
    detector: String,
    recognizer: String,
    dictionary: String,
    runtime: String,
}

impl OcrBundle {
    fn config(&self, root: &Path) -> Result<ModelConfig> {
        fn hash(value: &str) -> Result<[u8; 32]> {
            ensure!(
                value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()),
                "OCR hash must be 64 hexadecimal digits"
            );
            let mut bytes = [0; 32];
            for (i, byte) in bytes.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&value[2 * i..2 * i + 2], 16)?;
            }
            Ok(bytes)
        }
        Ok(ModelConfig::from_directory(
            root.join(&self.directory),
            ModelHashes {
                detector: hash(&self.detector)?,
                recognizer: hash(&self.recognizer)?,
                dictionary: hash(&self.dictionary)?,
                runtime: hash(&self.runtime)?,
            },
        )
        .prefer_directml())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Screen {
    image: PathBuf,
    page: u16,
    #[serde(default)]
    ready_after_ms: u64,
    inputs: Vec<Transition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transition {
    input: ExpectedInput,
    action: String,
    next: Option<String>,
    #[serde(default)]
    swallowed: u32,
    #[serde(default)]
    delay_ms: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ExpectedInput {
    Tap { area: [u16; 4] },
    Swipe { from: [u16; 4], to: [u16; 4] },
    Back,
}

#[derive(Clone, Copy, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Input {
    Tap { point: Point },
    Swipe { from: Point, to: Point },
    Back,
}

impl ExpectedInput {
    fn matches(&self, input: Input) -> bool {
        let inside = |point: Point, &[x1, y1, x2, y2]: &[u16; 4]| {
            (x1..=x2).contains(&point[0]) && (y1..=y2).contains(&point[1])
        };
        match (self, input) {
            (Self::Tap { area }, Input::Tap { point }) => inside(point, area),
            (
                Self::Swipe { from, to },
                Input::Swipe {
                    from: start,
                    to: end,
                },
            ) => inside(start, from) && inside(end, to),
            (Self::Back, Input::Back) => true,
            _ => false,
        }
    }
}

#[derive(Serialize)]
struct InputRecord {
    screen: String,
    page: u16,
    expected_action: Option<String>,
    input: Input,
    screen_age_ms: u64,
    result: &'static str,
}

#[derive(Default)]
struct Trace {
    inputs: Vec<InputRecord>,
    reached_end: bool,
    failure: Option<String>,
}

struct SimulatedGame {
    assets: BTreeMap<String, (Screen, RgbaFrame)>,
    screen: String,
    entered: Instant,
    swallowed: Vec<u32>,
    pending: Option<(Instant, Option<String>)>,
    trace: Arc<Mutex<Trace>>,
}

impl SimulatedGame {
    fn new(root: &Path, screens: BTreeMap<String, Screen>, start: String) -> Result<Self> {
        ensure!(screens.contains_key(&start), "unknown start screen {start}");
        for (name, spec) in &screens {
            ensure!(
                !spec.inputs.is_empty(),
                "screen {name} has no input transitions"
            );
            for rule in &spec.inputs {
                if let Some(next) = &rule.next {
                    ensure!(
                        screens.contains_key(next),
                        "screen {name} refers to unknown screen {next}"
                    );
                }
            }
        }
        let assets = screens
            .into_iter()
            .map(|(name, spec)| {
                let image = image::open(root.join(&spec.image))
                    .with_context(|| format!("load image for {name}"))?
                    .into_rgba8();
                ensure!(
                    image.dimensions() == (1280, 720),
                    "screen {name} requires a 1280×720 capture"
                );
                Ok((name, (spec, RgbaFrame::new(image.into_raw())?)))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let swallowed = vec![0; assets[&start].0.inputs.len()];
        Ok(Self {
            assets,
            screen: start,
            entered: Instant::now(),
            swallowed,
            pending: None,
            trace: Arc::default(),
        })
    }

    fn input(&mut self, input: Input, delivery: &Delivery) -> sugar_driver::DriverResult<()> {
        let spec = &self.assets[&self.screen].0;
        let now = Instant::now();
        let age = now.duration_since(self.entered).as_millis() as u64;
        let mut trace = self.trace.lock().unwrap();
        let matches: Vec<_> = spec
            .inputs
            .iter()
            .enumerate()
            .filter(|(_, edge)| edge.input.matches(input))
            .collect();
        let (result, action) = match matches.as_slice() {
            [(index, edge)] if self.pending.is_none() => {
                if !delivery.try_mark_sent() {
                    return Err(delivery.cancel());
                }
                let result = if age < spec.ready_after_ms {
                    "too_early"
                } else if self.swallowed[*index] < edge.swallowed {
                    self.swallowed[*index] += 1;
                    "swallowed"
                } else {
                    self.pending = Some((
                        now + Duration::from_millis(edge.delay_ms),
                        edge.next.clone(),
                    ));
                    "accepted"
                };
                (result, Some(edge.action.clone()))
            }
            _ => {
                let reason = match matches.len() {
                    0 => "unexpected_input",
                    1 => "during_transition",
                    _ => "ambiguous_input",
                };
                trace.failure = Some(format!("{reason} on {}", self.screen));
                (reason, None)
            }
        };
        trace.inputs.push(InputRecord {
            screen: self.screen.clone(),
            page: spec.page,
            expected_action: action,
            input,
            screen_age_ms: age,
            result,
        });
        if trace.failure.is_some() {
            Err(DriverError::NotSent(InputFailure::Rejected))
        } else {
            Ok(())
        }
    }
}

impl DeviceDriver for SimulatedGame {
    fn capture_rgba(&mut self) -> Operation<'_, RgbaFrame> {
        Box::pin(async {
            if self.trace.lock().unwrap().failure.is_some() {
                return Err(DriverError::EndOfReplay);
            }
            if self
                .pending
                .as_ref()
                .is_some_and(|(at, _)| Instant::now() >= *at)
            {
                let (_, next) = self.pending.take().unwrap();
                let Some(next) = next else {
                    self.trace.lock().unwrap().reached_end = true;
                    return Err(DriverError::EndOfReplay);
                };
                self.entered = Instant::now();
                self.swallowed = vec![0; self.assets[&next].0.inputs.len()];
                self.screen = next;
            }
            Ok(self.assets[&self.screen].1.clone())
        })
    }

    fn tap<'a>(&'a mut self, point: Point, delivery: &'a Delivery) -> Operation<'a, ()> {
        Box::pin(async move { self.input(Input::Tap { point }, delivery) })
    }
    fn swipe_with_hold<'a>(
        &'a mut self,
        gesture: Swipe<'a>,
        delivery: &'a Delivery,
    ) -> Operation<'a, ()> {
        Box::pin(async move {
            self.input(
                Input::Swipe {
                    from: gesture.from,
                    to: gesture.to,
                },
                delivery,
            )
        })
    }
    fn back<'a>(&'a mut self, delivery: &'a Delivery) -> Operation<'a, ()> {
        Box::pin(async move { self.input(Input::Back, delivery) })
    }
    fn touch_up<'a>(&'a mut self, _: &'a Delivery) -> Operation<'a, ()> {
        Box::pin(async { Ok(()) })
    }
    fn foreground_package(&mut self) -> Operation<'_, Option<String>> {
        Box::pin(async { Ok(Some(CN_GAME_PACKAGE.into())) })
    }
}

fn action(event: RunEvent) -> Option<(String, Option<u16>)> {
    if let RunEvent::Decision(EngineStep::Act(intent), _, _, diagnosis) = event {
        Some((
            format!("{:?}", intent.action),
            diagnosis.map(|d| d.frame.page.raw()),
        ))
    } else {
        None
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let manifest = PathBuf::from(
        args.next()
            .context("usage: offline_game SCENARIO.json [REPORT.json]")?,
    );
    let report_path = args.next().map(PathBuf::from);
    ensure!(args.next().is_none(), "too many arguments");
    let root = manifest.parent().context("invalid scenario path")?;
    let scenario: Scenario = serde_json::from_slice(&fs::read(&manifest)?)?;
    ensure!(
        (1_000..=180_000).contains(&scenario.time_limit_ms),
        "time limit must be between 1 and 180 seconds"
    );
    let models = scenario
        .ocr
        .as_ref()
        .map(|ocr| ocr.config(root))
        .transpose()?;
    let mut observer = LiveObserver::load_local(
        root.join(&scenario.assets),
        Config::default(),
        models.as_ref(),
    )?
    .with_route_survey();
    if models.is_some() {
        ensure!(
            observer.ocr_backend_name().is_some(),
            "local OCR failed: {:?}",
            observer.ocr_unavailable_reason()
        );
    }
    let backend = observer.ocr_backend_name();
    let catalog = SettingsCatalog::new(observer.assets())?;
    let settings = if let Some(path) = &scenario.settings {
        SugarSettings::decode_active(&fs::read(root.join(path))?, &catalog)?
    } else {
        SugarSettings::defaults(&catalog)?
    };
    let compiled = settings.compile(&catalog, false)?;
    observer.configure_vision(Config {
        locale: Some("zh-CN".into()),
        season: compiled.event_season.map(i64::from),
        farming_mode: true,
        ..Default::default()
    });
    let round = Round::new(
        compiled.engine,
        compiled.round,
        GoalLedger::new(compiled.goals),
        0,
    );
    let mut game = SimulatedGame::new(root, scenario.screens, scenario.start)?;
    let trace = Arc::clone(&game.trace);
    game.entered = Instant::now();
    let (runner, mut channels) = Runner::new(
        TimedDriver::new(game, Duration::from_secs(5)),
        observer,
        round,
    );
    channels.control.send(Control::Start).await?;

    let mut actions = VecDeque::new();
    let started = Instant::now();
    let result = timeout(Duration::from_millis(scenario.time_limit_ms), async {
        let mut task = std::pin::pin!(runner.run());
        loop {
            tokio::select! {
                _ = &mut task => break,
                Ok(event) = channels.events.recv() => actions.extend(action(event)),
            }
        }
    })
    .await;
    actions.extend(std::iter::from_fn(|| channels.events.try_recv().ok()).filter_map(action));
    let trace = trace.lock().unwrap();
    let actions_match = trace.inputs.len() == actions.len()
        && trace
            .inputs
            .iter()
            .zip(&actions)
            .all(|(record, (tag, page))| {
                record.expected_action.as_deref() == Some(tag) && *page == Some(record.page)
            });
    let too_early = trace
        .inputs
        .iter()
        .filter(|row| row.result == "too_early")
        .count();
    let passed = result.is_ok()
        && trace.reached_end
        && trace.failure.is_none()
        && actions_match
        && too_early == 0;
    let report = json!({
        "scenario": scenario.name, "passed": passed, "reachedEnd": trace.reached_end,
        "timedOut": result.is_err(), "elapsedMs": started.elapsed().as_millis(),
        "ocr": backend, "tooEarly": too_early, "failure": trace.failure,
        "actionsMatch": actions_match, "actions": actions, "inputs": trace.inputs,
    });
    let output = serde_json::to_string_pretty(&report)?;
    if let Some(path) = report_path {
        fs::write(path, &output)?;
    }
    println!("{output}");
    ensure!(passed, "offline scenario did not pass");
    Ok(())
}
