//! Local OCR replay for mainland S4 events. Input is a UTF-8 list of image paths.
//! Only reads local frames and the installed model manifest, never opens a device.
use std::{env, fs, io::Write, path::PathBuf};
use sugar_core::{
    ActionTag, DeliveryReport, EngineEvent, EngineStep, GoalLedger, InputCommand, LogicalPoint,
    round::Round,
    route_events::EventIdentity,
    season_s4::{DesireKind, DesireTarget},
    seasons::Season,
    settings::{SettingsCatalog, SugarSettings},
};
use sugar_ocr_onnx::{ModelConfig, ModelHashes};
use sugar_runner::{LiveObserver, Observer};
use sugar_vision::{Config, RgbaFrame};

fn path(k: &str) -> PathBuf {
    env::var_os(k).expect(k).into()
}

#[test]
#[ignore = "requires local S4 corpus, assets and OCR bundle"]
fn replay_s4_event_boards() {
    let root = path("SUGAR_TEST_ROOT");
    let manifest = fs::read_to_string(root.join("models-sha256.txt")).unwrap();
    let digest = |file: &str| {
        let hex = manifest
            .lines()
            .find(|s| s.ends_with(file))
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap();
        std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
    };
    let models = ModelConfig::from_directory(
        root.join("models/ppocr"),
        ModelHashes {
            detector: digest("det.onnx"),
            recognizer: digest("rec.onnx"),
            dictionary: digest("ppocr_keys_v1.txt"),
            runtime: digest("onnxruntime.dll"),
        },
    )
    .prefer_directml();
    let mut obs = LiveObserver::load_local(
        root.join("resources/runtime-data.zip"),
        Config::default(),
        Some(&models),
    )
    .unwrap();
    assert!(obs.ocr_backend_name().is_some());
    let catalog = SettingsCatalog::new(obs.assets()).unwrap();
    let mut c = SugarSettings::defaults(&catalog)
        .unwrap()
        .compile(&catalog, false)
        .unwrap();
    c.round.routes.event.enabled = true;
    c.round.season.season = Season::S4;
    c.round.season.event_season = Season::S4;
    c.round.season.farming = true;
    c.round.neutral_season = Some(4);
    c.round.neutral_event_season = Some(4);
    c.round.season.s4.target = DesireTarget::Types(vec![DesireKind::Explore]);
    obs.configure_vision(Config {
        locale: Some("zh-CN".into()),
        season: Some(4),
        farming_mode: true,
        ..Default::default()
    });
    let goals = GoalLedger::new(c.goals);
    let mut reflected = 0;
    let mut checked_target = false;
    let mut log = fs::File::create(path("SUGAR_EVENT_RESULTS")).unwrap();
    for (i, file) in fs::read_to_string(path("SUGAR_EVENT_CASES"))
        .unwrap()
        .lines()
        .enumerate()
    {
        let pixels = image::open(file).unwrap().into_rgba8();
        if !matches!(pixels.dimensions(), (1280, 720) | (720, 1280)) {
            continue;
        }
        let (w, h) = pixels.dimensions();
        let frame = RgbaFrame::from_capture(pixels.into_raw(), w, h).unwrap();
        let row = obs.observe(&frame, i as u64 + 1, &c.round, &goals).unwrap();
        let e = &row.rules.route.event;
        let mut round = Round::new(c.engine, c.round.clone(), goals.clone(), 0);
        let mut first = None;
        for seq in 1..=24 {
            let mut f = row.diagnosis.frame;
            f.sequence = seq;
            let step = round.on_frame(seq * 300, f, &row.rules);
            if let EngineStep::Act(intent) = step.engine {
                first = Some((intent.action, intent.input));
                break;
            }
        }
        let review = e.text_review.as_ref();
        if file.ends_with("desire-accept-selected.png") {
            assert_eq!(e.reflected_desire, Some(DesireKind::Control));
        } else if file.ends_with("s4-telesa-selected-1795079677041.png") {
            assert_eq!(e.reflected_desire, Some(DesireKind::Possession));
        }
        if let Some(r) = review
            && let [Some(first), Some(random), Some(exit)] = r.options.as_slice()
            && first == "接纳欲望"
            && random == "被欲望裹挟"
            && exit == "打起精神"
        {
            assert!(e.reflected_desire.is_some(), "{file}");
        }
        if let Some(r) = review
            && matches!(
                r.title.as_deref(),
                Some("领航者的墓志铭" | "谬误手稿" | "隐秘岩洞" | "蜕皮的痕迹")
            )
        {
            assert!(e.stage.is_some() && e.reflected_desire.is_none(), "{file}");
        }
        if let Some(kind) = e.reflected_desire {
            reflected += 1;
            assert_eq!(e.identity, EventIdentity::Verified, "{file}");
            assert!(review.is_some_and(|r| r.issue.is_none()), "{file}");
            assert_eq!(row.rules.season.s4.reflected, Some(kind));
            let expected = if kind == DesireKind::Explore {
                388
            } else {
                723
            };
            assert_eq!(
                first,
                Some((
                    ActionTag::EventChoice,
                    InputCommand::Tap(LogicalPoint::new(expected, 664))
                )),
                "{file}"
            );
            if !checked_target && e.name.as_deref() == Some("咫尺之遥") {
                assert_eq!(e.stage.as_ref().unwrap().as_str(), "uk_e03_s01_09a");
                assert_eq!(kind, DesireKind::Explore);
                let catalog = SettingsCatalog::new(obs.assets()).unwrap();
                for (wanted, x) in [
                    ("探寻", 388),
                    ("控制", 723),
                    ("占有", 723),
                    ("生存", 890),
                    ("", 890),
                ] {
                    let settings = SugarSettings::defaults(&catalog).unwrap();
                    let mut values: serde_json::Value =
                        serde_json::from_slice(&settings.encode_active().unwrap()).unwrap();
                    values["values"]["c22"] = serde_json::json!(1);
                    values["values"]["c40"] = serde_json::json!(0);
                    values["values"]["c23"] = serde_json::json!(0);
                    values["seasonOptions"]["codexSeason"] = serde_json::json!(4);
                    values["seasonOptions"]["desireTypes"] = if wanted.is_empty() {
                        serde_json::json!([])
                    } else {
                        serde_json::json!([wanted])
                    };
                    let cfg = SugarSettings::decode_active(
                        &serde_json::to_vec(&values).unwrap(),
                        &catalog,
                    )
                    .unwrap()
                    .compile(&catalog, false)
                    .unwrap();
                    assert_eq!(cfg.round.season.season, Season::S4);
                    let mut trial =
                        Round::new(cfg.engine, cfg.round, GoalLedger::new(cfg.goals), 0);
                    let mut actions = vec![];
                    for seq in 1..=24 {
                        let mut f = row.diagnosis.frame;
                        f.sequence = seq;
                        if let EngineStep::Act(intent) =
                            trial.on_frame(seq * 300, f, &row.rules).engine
                        {
                            assert_eq!(
                                intent.input,
                                InputCommand::Tap(LogicalPoint::new(x, 664)),
                                "{wanted} {:?}",
                                intent.action
                            );
                            actions.push(intent.action);
                            trial.control(
                                seq * 300 + 10,
                                EngineEvent::Delivery(intent.attempt, DeliveryReport::Sent),
                            );
                            if actions.len() == 2 {
                                break;
                            }
                        }
                    }
                    assert_eq!(
                        actions,
                        [ActionTag::EventChoice, ActionTag::EventConfirm],
                        "{wanted}"
                    );
                }
                checked_target = true;
            }
        }

        let result = first
            .map(|(tag, input)| format!("{tag:?} {input:?}"))
            .unwrap_or_default();
        let record = serde_json::json!({
            "source": file, "page": row.diagnosis.frame.page.raw(),
            "title": review.and_then(|r|r.title.as_ref()), "name":e.name,
            "labels":review.map(|r|&r.options),
            "lines":e.panel_text.iter().map(|p|&p.lines).collect::<Vec<_>>(),
            "stage":e.stage.as_ref().map(|s|s.as_str()),
            "issue":review.and_then(|r|r.issue.as_ref()).map(|v|format!("{v:?}")),
            "kind":format!("{:?}",row.rules.season.s4.reflected),
            "action":result, "selected":e.selected_ordinal
        });
        writeln!(log, "{record}").unwrap();
    }
    assert!(
        checked_target,
        "include the original 咫尺之遥 board in the replay manifest"
    );
    eprintln!("verified {reflected} reflection boards, five compiled goal configurations");
}
