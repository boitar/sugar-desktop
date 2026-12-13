//! Explicit packaged-executable smoke entry point. It never constructs a device driver.

use std::{
    fs,
    io::Read,
    path::Path,
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use sugar_core::{
    ActionTag, EngineStep, FrameSnapshot, GoalKind, GoalName, GoalTarget, InputCommand, PageId,
    codex_affixes::{AffixExclusions, AffixFamily},
    reward_cards::CardIdentity,
    round::{Round, RoundObservation},
    settings::SettingsCatalog,
};

use super::{Config, GoalLedger, Observer, Prepared, RgbaFrame, prepare};
use crate::{
    platform::{DesktopPreferences, PlatformStore},
    settings::LocalSettings,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SmokeInput {
    legacy_settings: Value,
    legacy_ds1: String,
    desktop_preferences: Option<DesktopPreferences>,
    frames: Vec<FrameCase>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FrameCase {
    id: String,
    path: PathBuf,
    season: Option<i64>,
}

pub(crate) fn run(input: &Path, output: &Path) -> Result<()> {
    let input: SmokeInput = serde_json::from_slice(&fs::read(input)?)?;
    let executable = std::env::current_exe()?;
    let directory = executable
        .parent()
        .context("missing executable directory")?;
    let workspace = tempfile::tempdir_in(output.parent().context("missing output directory")?)?;
    let app: Value = serde_json::from_str(include_str!("../../tauri.conf.json"))?;
    let id = app["identifier"]
        .as_str()
        .context("missing application identifier")?;
    ensure!(
        id == "local.sugar.desktop",
        "legacy application identifier changed"
    );
    let data = workspace.path().join(id);
    fs::create_dir(&data)?;
    let custom_models = input
        .desktop_preferences
        .as_ref()
        .and_then(|prefs| prefs.ocr_directory.clone());
    let desktop_preferences = match input.desktop_preferences {
        Some(prefs) => serde_json::to_vec(&prefs)?,
        None => br#"{"adb_path":"adb","complete_rounds":2}"#.to_vec(),
    };
    fs::write(data.join("desktop.json"), desktop_preferences)?;
    let legacy = serde_json::to_vec(&input.legacy_settings)?;
    let active = data.join("settings.json");
    fs::write(&active, &legacy)?;
    let store = PlatformStore::for_executable(data.clone(), &executable, None, true)
        .map_err(anyhow::Error::msg)?;
    let prefs = store.preferences().map_err(anyhow::Error::msg)?;
    let (asset_path, assets) = store.assets(&prefs).map_err(anyhow::Error::msg)?;
    let view = serde_json::to_value(store.view().map_err(anyhow::Error::msg)?)?;
    ensure!(
        asset_path == directory.join("resources/runtime-data.zip"),
        "the packaged runtime asset was not selected"
    );
    ensure!(
        prefs.ocr_directory
            == Some(custom_models.unwrap_or_else(|| directory.join("models/ppocr"))),
        "OCR did not select the expected model directory"
    );
    ensure!(
        view["ocr"]["state"] == "ready",
        "portable OCR failed: {}",
        view["ocr"]
    );
    let files = view["ocr"]["files"]
        .as_array()
        .context("missing model verification details")?;
    ensure!(
        files.len() == 4 && files.iter().all(|file| file["status"] == "verified"),
        "models did not all pass SHA-256 verification"
    );
    ensure!(
        prefs.complete_rounds == 2,
        "legacy desktop preferences did not load"
    );

    let settings = LocalSettings::new(data.clone());
    let settings_action = |action, payload| {
        settings
            .action(&assets, action, payload)
            .map_err(anyhow::Error::msg)
    };
    let boot = settings.bootstrap(&assets).map_err(anyhow::Error::msg)?;
    ensure!(
        boot["controls"]
            .as_array()
            .is_some_and(|controls| controls.len() == 44),
        "settings catalog did not load"
    );
    let imported = settings_action(
        "profile_import",
        json!({"code":input.legacy_ds1,"name":"旧版 DS1 烟测"}),
    )?;
    ensure!(
        fs::read(&active)? == legacy,
        "import modified active settings"
    );
    let exported = settings_action("profile_export", json!({"id":imported["selected"]}))?;
    ensure!(
        exported["code"]
            .as_str()
            .is_some_and(|code| code.starts_with("DS1.")),
        "export is not DS1"
    );
    let copy = settings_action(
        "profile_import",
        json!({"code":exported["code"],"name":"导出回读"}),
    )?;
    ensure!(
        imported["selected"] != copy["selected"],
        "import overwrote a profile"
    );
    let original_profile = sugar_core::settings::SettingsProfile::import_ds1(
        &input.legacy_ds1,
        None,
        &SettingsCatalog::new(&assets)?,
    )?;
    let mut draft = settings_action(
        "profile_load",
        json!({"id":copy["selected"],"confirmed":true}),
    )?["settings"]
        .clone();
    for id in [32, 36] {
        let imported = original_profile.settings().controls().choice(id);
        ensure!(
            draft["values"][format!("c{id}")].as_u64() == imported.map(u64::from),
            "DS1 lost legacy c{id}"
        );
    }
    draft["values"]["c2"] = json!(2);
    settings_action("save", draft)?;
    let reopened = LocalSettings::new(data.clone());
    let active_settings = reopened.active(&assets).map_err(anyhow::Error::msg)?;
    ensure!(
        active_settings.controls().choice(2) == Some(2),
        "settings did not persist on reopen"
    );
    let profiles = reopened
        .action(&assets, "profile_list", Value::Null)
        .map_err(anyhow::Error::msg)?;
    ensure!(
        profiles
            .as_array()
            .is_some_and(|profiles| profiles.len() == 2),
        "imported profiles did not persist"
    );

    let mut prepared = prepare(
        asset_path,
        active_settings.clone(),
        prefs.models().map_err(anyhow::Error::msg)?,
        prefs.run_limit(),
    )
    .map_err(anyhow::Error::msg)?;
    ensure!(
        prepared.observer.ocr_unavailable_reason().is_none(),
        "runner could not initialize OCR"
    );
    let mut goals = active_settings
        .compile(&SettingsCatalog::new(&assets)?, false)?
        .goals;
    goals.targets.push(GoalTarget::collection(
        GoalKind::Engraving,
        "刻印烟测",
        vec![GoalName::from("推迟增伤"), GoalName::from("丢安息抽牌")],
        1,
        false,
    ));
    prepared.goals = GoalLedger::new(goals);
    prepared.rules.routes.event.enabled = true;
    prepared.rules.power.mask_mark_enabled = true;
    prepared.rules.codex.codex_exclusions =
        AffixExclusions::new(AffixFamily::ALL.into_iter().map(|family| (family, 1)));
    prepared.rules.codex.season_exclusions = prepared.rules.codex.codex_exclusions.clone();
    let mut frames = Vec::new();
    let mut connection_frame = None;
    for (index, case) in input.frames.into_iter().enumerate() {
        prepared.observer.set_vision_config(Config {
            locale: Some("zh-CN".into()),
            season: case.season,
            farming_mode: true,
            region: 0,
        });
        let bitmap = image::open(case.path)?.into_rgba8();
        let (width, height) = bitmap.dimensions();
        let frame = RgbaFrame::from_capture(bitmap.into_raw(), width, height)?;
        prepared.rules.combat.strategy = sugar_core::combat::Strategy::Yuki;
        prepared.rules.combat.priority = sugar_core::combat::Priority::Tactical;
        connection_frame.get_or_insert_with(|| frame.clone());
        let start = Instant::now();
        let observed = prepared.observer.observe(
            &frame,
            (index + 1) as u64,
            &prepared.rules,
            &prepared.goals,
        )?;
        ensure!(
            observed.diagnosis.ocr_available,
            "OCR unavailable for {}",
            case.id
        );
        let page = observed.diagnosis.frame.page;
        let rules = observed.rules;
        let read = match page {
            PageId::Battle => {
                let view = &rules.common.battle.combat;
                let plan = sugar_core::combat::plan(view, prepared.rules.combat);
                json!({
                    "ap": view.ap,
                    "hand_count": view.hand_count,
                    "auto": view.auto,
                    "enemy_counts": view.enemy_counts,
                    "team_vitals": view.team_vitals,
                    "enemy_vitals": view.enemy_vitals,
                    "tactics": view.tactics.map(|tactic| tactic.label()),
                    "hand_labels": rules.battle_hand.iter().enumerate().map(|(slot, label)| json!({
                        "name": label.name,
                        "catalogOwner": label.catalog_owner,
                        "portraitOwner": label.portrait_owner,
                        "ownerMarker": view.owner_markers[slot].map(|point| point.0),
                    })).collect::<Vec<_>>(),
                    "suggested_slot": match plan {
                        sugar_core::combat::Plan::Play { index, .. } => Some(index + 1),
                        _ => None,
                    },
                })
            }
            PageId::CodexSlot => {
                json!({"map":rules.codex.slot_details.map,"element":rules.codex.slot_details.element})
            }
            PageId::SeasonList => {
                json!({"difficulty": rules.entry.season_rows.iter().position(|rows| rows.as_ref().is_some_and(|rows| !rows.is_empty())).map(|v|v+1),
                "affixes": rules.codex.season_affixes.as_ref().map(|block| block.visible.iter().map(|tag| (tag.family.name(),tag.tier)).collect::<Vec<_>>())})
            }
            PageId::Event => {
                let fixed_choice = rules.route.event.verified_fixed_choice;
                let fixed_action = fixed_choice
                    .map(|_| {
                        replay_tap(
                            &prepared,
                            observed.diagnosis.frame,
                            &rules,
                            ActionTag::EventChoice,
                        )
                    })
                    .transpose()?;
                json!({"identity":format!("{:?}",rules.route.event.identity),"event":rules.route.event.event_id.map(|id|id.as_str().to_owned()),
                "stage":rules.route.event.stage.map(|id|id.as_str().to_owned()),
                "options":rules.route.event.options.iter().map(|option|option.key.as_str()).collect::<Vec<_>>(),
                "verified_fixed_choice":fixed_choice,"fixed_action":fixed_action})
            }
            PageId::Shop => json!({
                "credits": rules.route.shop.credits,
                "shelf_names": rules.shop_item_names.each_ref().map(|name| name.as_ref().map(GoalName::as_str)),
            }),
            PageId::Dice | PageId::Confirmation | PageId::NetworkDialog
                if observed.diagnosis.frame.flags.crystal_spend.is_some() =>
            {
                let point = replay_tap(
                    &prepared,
                    observed.diagnosis.frame,
                    &rules,
                    ActionTag::CrystalCancel,
                )?;
                json!({"crystal_cancel": point})
            }
            PageId::Confirmation
                if rules.common.modal.ocr_meaning
                    == Some(sugar_core::modal::ModalMeaning::SettlementSkipValidation) =>
            {
                let point = replay_tap(
                    &prepared,
                    observed.diagnosis.frame,
                    &rules,
                    ActionTag::DismissModal,
                )?;
                json!({"skip_validation":true,"tap":point})
            }
            PageId::EquipmentRecipient => {
                json!({"gear":rules.equipment.recipient.name.map(|name|name.as_str().to_owned()),"mark":format!("{:?}",rules.equipment.recipient.mark)})
            }
            PageId::Notice => {
                json!({"marks":rules.power.mask.mark_receipts.each_ref().map(|receipt| receipt.as_ref().map(|item|item.known_name.as_str()))})
            }
            PageId::CardOffer => {
                json!({"cards":rules.cards.offered.each_ref().map(|card| match card {CardIdentity::Named(name)=>Some(name.as_str()),_=>None})})
            }
            _ => return Err(anyhow!("unrecognized smoke page {page:?} for {}", case.id)),
        };
        frames.push(json!({"id":case.id,"page":page.raw(),"proof":observed.diagnosis.proof,"read":read,"cold_ms":start.elapsed().as_secs_f64()*1000.0}));
    }
    let connection = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(replay_connection(
            &data.join("logs"),
            prepared,
            connection_frame.context("a real replay frame is required")?,
        ))?;
    fs::write(
        output,
        serde_json::to_vec_pretty(
            &json!({"version":env!("CARGO_PKG_VERSION"),"app_id":id,"ocr":view["ocr"],"settings":{"legacy_read":true,"read_write":true,"ds1_roundtrip":true,"independent_import":true,"ds1_legacy_controls":true},"connection":connection,"frames":frames}),
        )?,
    )?;
    Ok(())
}

fn replay_tap(
    prepared: &Prepared,
    mut frame: FrameSnapshot,
    rules: &RoundObservation,
    tag: ActionTag,
) -> Result<[u16; 2]> {
    let mut round = Round::new(
        prepared.engine,
        prepared.rules.clone(),
        prepared.goals.clone(),
        0,
    );
    let mut last = None;
    for now in (0..6_000).step_by(250) {
        let result = round.on_frame(now, frame, rules).engine;
        if let EngineStep::Act(intent) = &result {
            ensure!(
                intent.transaction.is_none(),
                "unexpected transaction: {intent:?}"
            );
            if intent.action == tag
                && let InputCommand::Tap(point) = &intent.input
            {
                return Ok(point.0);
            }
            return Err(anyhow!("expected {tag:?}, got {intent:?}"));
        }
        last = Some(result);
        frame.sequence += 1;
    }
    Err(anyhow!("no {tag:?} tap: {last:?}"))
}

async fn replay_connection(
    logs: &Path,
    prepared: super::Prepared,
    frame: RgbaFrame,
) -> Result<Value> {
    let backend = prepared
        .observer
        .ocr_backend_name()
        .context("missing replay OCR backend")?;
    let hash = prepared.resource_sha256.clone();
    let manager = super::RuntimeManager::for_mode(logs.to_owned(), true);
    let driver = sugar_driver::ReplayDriver::new(vec![frame], None);
    let session = manager
        .attach(
            driver,
            prepared,
            super::ConnectionMode::ReadOnly,
            None,
            super::SessionRecovery::Pause,
        )
        .await
        .map_err(anyhow::Error::msg)?;
    *manager.session.lock().await = Some(session);
    manager.disconnect().await.map_err(anyhow::Error::msg)?;
    let path = logs.join("runtime.jsonl");
    let mut connection = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(record) = fs::read_to_string(&path).ok().and_then(|raw| {
                raw.lines()
                    .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                    .find(|record| record["kind"] == "connection")
            }) {
                break record;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("no runtime.jsonl connection record")?;
    let data = &connection["data"];
    ensure!(
        connection["sessionId"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
            && data["appVersion"] == env!("CARGO_PKG_VERSION")
            && option_env!("SUGAR_APP_COMMIT").is_some_and(|commit| data["appCommit"] == commit)
            && data["resourceSha256"] == hash
            && data["ocrBackend"] == backend,
        "unexpected replay connection metadata: {connection}"
    );
    // The smoke workspace is isolated. This exercises the actual writer,
    // archive barrier and cleanup without touching installed user logs.
    let diagnostics = logs
        .parent()
        .context("logs have no parent")?
        .join("diagnostics");
    let zip = manager
        .export_logs(diagnostics)
        .await
        .map_err(anyhow::Error::msg)?;
    let mut archive = zip::ZipArchive::new(fs::File::open(&zip)?)?;
    let mut bundled = String::new();
    archive
        .by_name("runtime.jsonl")?
        .read_to_string(&mut bundled)?;
    ensure!(
        bundled.lines().any(|line| {
            serde_json::from_str::<Value>(line).is_ok_and(|record| record == connection)
        }),
        "connection log was not included in ZIP"
    );
    let cleared = manager.clear_logs().await.map_err(anyhow::Error::msg)?;
    ensure!(
        cleared > 0 && !path.exists() && zip.is_file(),
        "temporary log cleanup failed"
    );
    ensure!(
        !manager.collection_enabled(),
        "collection must default to off"
    );
    manager.set_collection_enabled(true);
    ensure!(manager.collection_enabled(), "collection did not start");
    manager.set_collection_enabled(false);
    connection["logTools"] =
        json!({"exported":true,"clearedFiles": cleared, "collectionOffByDefault": true});
    Ok(connection)
}
