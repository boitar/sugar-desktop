use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sugar_assets::{Asset, Assets, Events, Objects};
use sugar_core::settings::{
    ProfileId, SettingsCatalog, SettingsProfile, SettingsProfiles, SugarSettings,
};

const ACTIVE_LIMIT: u64 = 65_536;
const PROFILES_LIMIT: u64 = 4 * 1024 * 1024;
const PROFILE_CAPACITY: usize = 10;
const PROFILE_CODE_LIMIT: usize = 90_000;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RunControls {
    cadence: u8,
    delay: u8,
    debug: bool,
    debug_recovery: bool,
}

impl From<&SugarSettings> for RunControls {
    fn from(settings: &SugarSettings) -> Self {
        Self {
            cadence: settings.controls().choice(37).unwrap_or_default(),
            delay: settings.controls().choice(33).unwrap_or_default(),
            debug: settings.run().debug,
            debug_recovery: settings.controls().checked(28).unwrap_or_default(),
        }
    }
}

impl RunControls {
    fn apply(&self, payload: &mut Value) -> Result<(), String> {
        let values = payload["values"]
            .as_object_mut()
            .ok_or("运行参数缺少控件值")?;
        values.insert("c28".into(), self.debug_recovery.into());
        values.insert("c33".into(), self.delay.into());
        values.insert("c37".into(), self.cadence.into());
        let options = payload["runOptions"]
            .as_object_mut()
            .ok_or("运行参数缺少运行选项")?;
        options.insert("debug".into(), self.debug.into());
        Ok(())
    }
}

pub(crate) struct LocalSettings {
    root: PathBuf,
    transaction: Mutex<()>,
}

impl LocalSettings {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            transaction: Mutex::new(()),
        }
    }

    pub(crate) fn active(&self, assets: &Assets) -> Result<SugarSettings, String> {
        let _transaction = self.lock()?;
        self.active_in(&SettingsCatalog::new(assets).map_err(failure)?)
    }

    pub(crate) fn bootstrap(&self, assets: &Assets) -> Result<Value, String> {
        let _transaction = self.lock()?;
        let catalog = SettingsCatalog::new(assets).map_err(failure)?;
        let mut boot = serde_json::from_str::<Value>(include_str!(concat!(
            env!("OUT_DIR"),
            "/settings-catalog.json"
        )))
        .map_err(failure)?;
        let active = encode(&self.active_in(&catalog)?)?;
        let active = active.as_object().ok_or("生效设置格式错误")?;
        let fields = boot.as_object_mut().ok_or("内置设置分类格式错误")?;
        fields.extend(active.clone());
        if let Some(Asset::Controls(controls)) = assets.entries.get("controls.json") {
            fields.insert("controls".into(), json!(controls));
        }
        if let Some(Asset::Entry(entry)) = assets.entries.get("entry_data.json") {
            fields.insert("maps".into(), json!(entry.maps));
            fields.insert("elements".into(), json!(entry.elements));
        }
        if let Some(Asset::Routes(routes)) = assets.entries.get("route_private.json") {
            fields.insert("routeNodes".into(), json!(routes.nodes));
        }
        if let Some(Asset::OpeningDestinies(destinies)) = assets.entries.get("destiny_opening.json")
        {
            fields.insert("openingDestinies".into(), json!(destinies));
        }
        if let Some(Asset::Reference(reference)) = assets.entries.get("reference.json")
            && let Some(metadata) = reference.data.get("中立卡开局掉落")
        {
            fields.insert(
                "neutralCardMetadata".into(),
                json!(neutral_card_labels(metadata, catalog.neutral_cards())),
            );
        }
        if let Some(Asset::Events(events)) = assets.entries.get("event_catalog.json") {
            fields.insert(
                "eventCatalog".into(),
                json!({
                    "categories": events.categories, "chains": events.chains,
                    "events": events.events, "equipmentLabels": events.equipment_labels,
                }),
            );
            if let Some(Asset::Objects(objects)) = assets.entries.get("object_data.json") {
                fields.insert("eventCoverage".into(), json!(coverage(events, objects)));
            }
        }
        if let Some(Asset::TargetNames(names)) = assets.entries.get("target_names_tw.json") {
            fields.insert("targetNamesTw".into(), json!(names));
        }
        let (list, error) = match self.profiles_in(&catalog) {
            Ok(profiles) => (profile_list(&profiles), String::new()),
            Err(error) => (json!([]), format!("存档暂不可用：{error}")),
        };
        fields.insert("profileCapacity".into(), json!(PROFILE_CAPACITY));
        fields.insert("profileCodeLimit".into(), json!(PROFILE_CODE_LIMIT));
        fields.insert("profiles".into(), list);
        fields.insert("profilesError".into(), json!(error));
        Ok(boot)
    }

    pub(crate) fn action(
        &self,
        assets: &Assets,
        action: &str,
        payload: Value,
    ) -> Result<Value, String> {
        let _transaction = self.lock()?;
        let catalog = SettingsCatalog::new(assets).map_err(failure)?;
        match action {
            "preview_plan" => {
                if payload.get("id").is_some() {
                    let profiles = self.profiles_in(&catalog)?;
                    let profile = find(&profiles, profile_id(&payload)?)?;
                    crate::runtime::preview_plan(profile.settings(), &catalog)
                } else {
                    crate::runtime::preview_plan(&self.active_in(&catalog)?, &catalog)
                }
            }
            "read_run_controls" => {
                let active = self.active_in(&catalog)?;
                Ok(json!({
                    "controls": RunControls::from(&active),
                    "delayOptions": delay_options(assets)?,
                }))
            }
            "save_run_controls" => {
                let controls: RunControls = serde_json::from_value(payload).map_err(failure)?;
                if controls.cadence > 2
                    || usize::from(controls.delay) >= delay_options(assets)?.len()
                {
                    return Err("采帧节奏或操作延迟不在可选范围内".into());
                }
                let mut active = encode(&self.active_in(&catalog)?)?;
                controls.apply(&mut active)?;
                self.persist_active(&decode(&active, &catalog)?)?;
                Ok(json!({"controls": controls}))
            }
            "read_locale" => {
                let active = self.active_in(&catalog)?;
                let labels = match assets.entries.get("target_names_tw.json") {
                    Some(Asset::TargetNames(names)) => json!(names),
                    _ => json!({}),
                };
                Ok(json!({
                    "locale": active.run().recognition_locale.code(),
                    "targetNamesTw": labels,
                }))
            }
            "set_locale" => {
                let locale = required_text(&payload, "locale")?;
                if !matches!(locale, "zh-CN" | "zh-TW") {
                    return Err("不支持的游戏语言，仅支持 zh-CN 或 zh-TW".into());
                }
                let mut active = encode(&self.active_in(&catalog)?)?;
                let options = active["runOptions"]
                    .as_object_mut()
                    .ok_or("运行参数缺少运行选项")?;
                options.insert("recognitionLocale".into(), json!(locale));
                let updated = decode(&active, &catalog)?;
                self.persist_active(&updated)?;
                Ok(json!({"locale": updated.run().recognition_locale.code()}))
            }
            "save" | "save_script" => {
                let mut payload = payload;
                if action == "save_script" {
                    let current = self.active_in(&catalog)?;
                    RunControls::from(&current).apply(&mut payload)?;
                    if let Some(options) = payload["runOptions"].as_object_mut() {
                        options.insert(
                            "recognitionLocale".into(),
                            json!(current.run().recognition_locale.code()),
                        );
                    }
                }
                let active = decode(&payload, &catalog)?;
                self.persist_active(&active)?;
                Ok(json!({"settings": encode(&active)?}))
            }
            "profile_list" => {
                let profiles = self.profiles_in(&catalog)?;
                Ok(profile_list(&profiles))
            }
            "profile_export" => {
                let profiles = self.profiles_in(&catalog)?;
                let code = find(&profiles, profile_id(&payload)?)?
                    .export_ds1()
                    .map_err(failure)?;
                Ok(json!({"code":code}))
            }
            "profile_load" => {
                require_confirmation(&payload)?;
                let current_locale = self.active_in(&catalog)?.run().recognition_locale;
                let profiles = self.profiles_in(&catalog)?;
                let profile = find(&profiles, profile_id(&payload)?)?;
                let mut loaded = encode(profile.settings())?;
                if let Some(options) = loaded["runOptions"].as_object_mut() {
                    options.insert("recognitionLocale".into(), json!(current_locale.code()));
                }
                let loaded = decode(&loaded, &catalog)?;
                self.persist_active(&loaded)?;
                Ok(json!({"message":"设置已载入", "settings": encode(&loaded)?}))
            }
            "profile_import" | "profile_save" | "profile_delete" | "profile_rename" => {
                let mut profiles = self.profiles_in(&catalog)?;
                let (selected, message) = match action {
                    "profile_import" => {
                        let code = required_text(&payload, "code")?;
                        let profile =
                            SettingsProfile::import_ds1(code, payload["name"].as_str(), &catalog)
                                .map_err(failure)?;
                        let id = next_id(&profiles)?;
                        profiles.insert(id, profile).map_err(failure)?;
                        (Some(id), "已导入为独立存档")
                    }
                    "profile_save" => {
                        let name = required_text(&payload, "name")?;
                        let settings = if payload["useActiveSettings"] == true {
                            self.active_in(&catalog)?
                        } else {
                            let mut snapshot = payload["settings"].clone();
                            if payload["useActiveRunControls"] == true {
                                RunControls::from(&self.active_in(&catalog)?)
                                    .apply(&mut snapshot)?;
                            }
                            decode(&snapshot, &catalog)?
                        };
                        let profile = SettingsProfile::new(name, settings).map_err(failure)?;
                        let id = if payload.get("id").is_some() {
                            require_confirmation(&payload)?;
                            let id = profile_id(&payload)?;
                            profiles.replace(id, profile).map_err(failure)?;
                            id
                        } else {
                            let id = next_id(&profiles)?;
                            profiles.insert(id, profile).map_err(failure)?;
                            id
                        };
                        (Some(id), "设置存档已保存")
                    }
                    "profile_delete" => {
                        require_confirmation(&payload)?;
                        profiles
                            .remove(profile_id(&payload)?)
                            .ok_or("未找到该存档")?;
                        (None, "设置存档已删除")
                    }
                    "profile_rename" => {
                        let id = profile_id(&payload)?;
                        let current = find(&profiles, id)?.settings().clone();
                        let profile =
                            SettingsProfile::new(required_text(&payload, "name")?, current)
                                .map_err(failure)?;
                        profiles.replace(id, profile).map_err(failure)?;
                        (Some(id), "已修改存档名称")
                    }
                    _ => unreachable!(),
                };
                write_json_atomic(
                    &self.root.join("settings-profiles.json"),
                    &profiles.encode().map_err(failure)?,
                )?;
                Ok(json!({
                    "profiles":profile_list(&profiles),
                    "selected":selected.map(display_id),
                    "message":message,
                }))
            }
            _ => Err("未知的设置操作".into()),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, ()>, String> {
        self.transaction.lock().map_err(|_| "设置事务不可用".into())
    }

    fn active_in(&self, catalog: &SettingsCatalog<'_>) -> Result<SugarSettings, String> {
        match read_optional(&self.root.join("settings.json"), ACTIVE_LIMIT)? {
            Some(bytes) => SugarSettings::decode_active(&bytes, catalog).map_err(failure),
            None => SugarSettings::defaults(catalog).map_err(failure),
        }
    }

    fn persist_active(&self, settings: &SugarSettings) -> Result<(), String> {
        write_json_atomic(
            &self.root.join("settings.json"),
            &settings.encode_active().map_err(failure)?,
        )
    }

    fn profiles_in(&self, catalog: &SettingsCatalog<'_>) -> Result<SettingsProfiles, String> {
        match read_optional(&self.root.join("settings-profiles.json"), PROFILES_LIMIT)? {
            Some(bytes) => SettingsProfiles::decode(&bytes, catalog).map_err(failure),
            None => Ok(SettingsProfiles::default()),
        }
    }
}

pub(crate) fn write_json_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let folder = path.parent().ok_or("配置路径没有父目录")?;
    fs::create_dir_all(folder).map_err(failure)?;
    let mut temporary = tempfile::NamedTempFile::new_in(folder).map_err(failure)?;
    temporary.write_all(bytes).map_err(failure)?;
    temporary.as_file().sync_all().map_err(failure)?;
    temporary.persist(path).map_err(failure)?;
    Ok(())
}

fn read_optional(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failure(error)),
    };
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(failure)?;
    if bytes.len() as u64 > limit {
        return Err("配置文件过大".into());
    }
    Ok(Some(bytes))
}

fn failure(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn delay_options(assets: &Assets) -> Result<&[String], String> {
    let Some(Asset::Controls(controls)) = assets.entries.get("controls.json") else {
        return Err("运行资源缺少控件".into());
    };
    controls
        .get(32)
        .and_then(|control| control.options.as_deref())
        .ok_or_else(|| "运行资源缺少操作延迟倍率".into())
}

fn decode(payload: &Value, catalog: &SettingsCatalog<'_>) -> Result<SugarSettings, String> {
    SugarSettings::decode_active(&serde_json::to_vec(payload).map_err(failure)?, catalog)
        .map_err(failure)
}

fn encode(settings: &SugarSettings) -> Result<Value, String> {
    let mut draft: Value =
        serde_json::from_slice(&settings.encode_active().map_err(failure)?).map_err(failure)?;
    draft["seasonOptions"]["maskStrict"] = json!(settings.season().mask_strict);
    draft["seasonOptions"]["memoryStrict"] = json!(settings.season().memory_strict);
    Ok(draft)
}

fn required_text<'a>(payload: &'a Value, field: &str) -> Result<&'a str, String> {
    payload[field]
        .as_str()
        .ok_or_else(|| format!("设置字段缺失或格式错误：{field}"))
}

fn require_confirmation(payload: &Value) -> Result<(), String> {
    (payload["confirmed"].as_bool() == Some(true))
        .then_some(())
        .ok_or("操作需要确认".into())
}

fn display_id(id: ProfileId) -> String {
    format!("{:032x}", id.0)
}

fn profile_id(payload: &Value) -> Result<ProfileId, String> {
    let id = required_text(payload, "id")?;
    if id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return u128::from_str_radix(id, 16).map(ProfileId).map_err(failure);
    }
    Err("存档编号格式错误".into())
}

fn next_id(profiles: &SettingsProfiles) -> Result<ProfileId, String> {
    let next = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(failure)?
        .as_nanos();
    let max_id = profiles
        .catalog()
        .map(|(id, _)| id.0)
        .max()
        .unwrap_or_default();
    Ok(ProfileId(
        next.max(max_id.checked_add(1).ok_or("存档编号已用尽")?),
    ))
}

fn find(profiles: &SettingsProfiles, id: ProfileId) -> Result<&SettingsProfile, String> {
    profiles.get(id).ok_or("未找到该存档".into())
}

fn profile_list(profiles: &SettingsProfiles) -> Value {
    Value::Array(
        profiles
            .catalog()
            .map(|(id, name)| json!({"id":display_id(id),"name":name}))
            .collect(),
    )
}

fn neutral_card_labels<'a>(
    metadata: &'a Value,
    cards: &sugar_core::opening_neutral::NeutralCatalog,
) -> BTreeMap<&'a str, Value> {
    let mut labels = BTreeMap::new();
    if let Some(configured) = metadata["configured"].as_object() {
        for (name, card) in configured {
            if let Some(rarity) = card["rarity"].as_str() {
                let elements: Vec<_> = (0..=5)
                    .filter(|&id| {
                        cards
                            .opening_rarity(name, (id != 0).then_some(id))
                            .is_some()
                    })
                    .collect();
                labels.insert(
                    name.as_str(),
                    json!({"rarity": rarity, "openingElements": elements}),
                );
            }
        }
    }
    if let Some(cards) = metadata["eventCards"].as_object() {
        for (name, card) in cards {
            labels.insert(
                name.as_str(),
                json!({
                    "rarity": "event",
                    "gameRarity": card["gameRarity"],
                    "maps": card["maps"],
                }),
            );
        }
    }
    labels
}

fn coverage<'a>(events: &'a Events, objects: &'a Objects) -> BTreeMap<&'a str, &'static str> {
    let mut matched = BTreeSet::new();
    for key in ["eventOptionFingerprints", "eventOptionTitleFingerprints"] {
        let Some(values) = objects
            .collection_coverage
            .get(key)
            .and_then(Value::as_object)
        else {
            continue;
        };
        for row in values.values() {
            let Some(bindings) = row["bindings"].as_array().filter(|list| list.len() == 1) else {
                continue;
            };
            let allows = row["locales"]
                .as_array()
                .is_none_or(|locales| {
                    locales
                        .iter()
                        .any(|entry| entry == "zh-CN" || entry == "zh-TW")
                });
            if allows && let Some(id) = bindings[0]["event"].as_str() {
                matched.insert(id);
            }
        }
    }
    let titles: BTreeSet<_> = events
        .title_calibration
        .get("templates")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| {
            matches!(
                row["locale"].as_str().unwrap_or("zh-CN"),
                "zh-CN" | "zh-TW"
            )
        })
        .filter_map(|row| row["name"].as_str())
        .collect();
    events
        .events
        .iter()
        .filter_map(|event| {
            let id = event["id"].as_str()?;
            if matched.contains(id)
                || event["stages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .any(|stage| matched.contains(stage))
            {
                Some((id, "options"))
            } else if titles.contains(event["name"].as_str()?) {
                Some((id, "title"))
            } else {
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    fn assets() -> &'static Assets {
        static ASSETS: OnceLock<Assets> = OnceLock::new();
        ASSETS.get_or_init(|| {
            if let Some(archive) = Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .map(|dir| dir.join(".baseline/ascript/res/runtime-data.zip"))
                .find(|candidate| candidate.is_file())
            {
                return Assets::load_pinned(archive).expect("frozen assets");
            }
            let archive = std::env::var_os("SUGAR_REPLAY_RUNTIME")
                .expect("frozen assets location or SUGAR_REPLAY_RUNTIME");
            Assets::load_runtime(archive).expect("runtime assets")
        })
    }

    fn edit(store: &LocalSettings, actor: u8) -> Value {
        let mut draft = encode(&store.active(assets()).unwrap()).unwrap();
        draft["values"]["c2"] = json!(actor);
        draft
    }

    #[test]
    #[ignore = "requires current neutral card catalog"]
    fn u01_opening_preview_follows_actual_codex_without_changing_goals() {
        use sugar_core::{
            GoalLedger, codex_entry::CodexDetails, round::Round, strategy::BuildPlan,
        };
        let assets =
            Assets::load_runtime(std::env::var_os("SUGAR_REPLAY_RUNTIME").unwrap()).unwrap();
        let catalog = SettingsCatalog::new(&assets).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let store = LocalSettings::new(folder.path().into());
        let mut draft = encode(&SugarSettings::defaults(&catalog).unwrap()).unwrap();
        draft["values"]["c3"] = json!(true);
        draft["values"]["c5"] = json!(0);
        draft["values"]["c22"] = json!(1);
        draft["values"]["c23"] = json!(0);
        draft["values"]["c40"] = json!(1);
        draft["runOptions"]["openingEvent"] = json!("neutral-card");
        for second in [true, false] {
            draft["runOptions"]["neutralCardGoals"] = if second {
                json!([{"name":"能量护盾","count":1,"required":false}])
            } else {
                json!([])
            };
            for element in [0, 3, 5] {
                draft["values"]["c42"] = json!(element);
                store.action(&assets, "save_script", draft.clone()).unwrap();
                let boot = store.bootstrap(&assets).unwrap();
                let cfg = store
                    .active(&assets)
                    .unwrap()
                    .compile(&catalog, false)
                    .unwrap();
                let mut round = Round::new(cfg.engine, cfg.round, GoalLedger::new(cfg.goals), 0);
                for actual in [None, Some(3), Some(5), Some(0)] {
                    round.config.entered_codex = actual.map(|id| CodexDetails {
                        element: Some(id),
                        map: Some(1),
                    });
                    let season = actual.unwrap_or(element);
                    let plan = BuildPlan::from_round(&round);
                    let expected = if season == 5 {
                        "环绕之光"
                    } else if second {
                        "能量护盾"
                    } else {
                        "不开局刷卡"
                    };
                    assert!(plan.focus.contains(expected), "{season} {plan:?}");
                    for name in ["环绕之光", "能量护盾"] {
                        let choices = boot["neutralCardMetadata"][name]["openingElements"]
                            .as_array()
                            .unwrap();
                        assert_eq!(
                            choices.contains(&json!(season)),
                            name == "能量护盾" || season == 5
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn s34_mask_marks_stay_drafts_until_a_body_is_enabled() {
        use sugar_core::{GoalKind, GoalLedger, round::Round};
        let catalog = SettingsCatalog::new(assets()).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let store = LocalSettings::new(folder.path().into());
        for (i, enabled) in [false, true, false].into_iter().enumerate() {
            let mut draft = edit(&store, 1);
            let values = &mut draft["values"];
            values["c20"] = json!(true);
            values["c21"] = json!(0);
            values["c22"] = json!(1);
            values["c23"] = json!(0);
            values["c40"] = json!(0);
            let s = &mut draft["seasonOptions"];
            s["season"] = json!(3);
            s["mask"] = json!(0);
            s["codexSeason"] = json!(3);
            s["targetEnabled"] = json!({"engraving":false,"memory":true,"mask":true});
            s["s3"]["mask"] = json!(if enabled { "丢牌增伤" } else { "" });
            if i == 0 {
                s["s3"]["marks"] = json!(["自身增伤", ""]);
                s["s3"]["markStrict"] = json!([true, false]);
            }
            store.action(assets(), "save_script", draft).unwrap();
            let saved = LocalSettings::new(folder.path().into())
                .active(assets())
                .unwrap();
            let code = SettingsProfile::new("S3", saved)
                .unwrap()
                .export_ds1()
                .unwrap();
            let profile = SettingsProfile::import_ds1(&code, None, &catalog).unwrap();
            let settings = profile.settings();
            assert_eq!(settings.controls().checked(20), Some(enabled));
            let targets = settings.season().target_enabled.as_ref().unwrap();
            assert_eq!(targets.mask, enabled);
            assert!(targets.memory);
            assert_eq!(settings.season().s3.marks[0], "自身增伤");
            assert!(settings.season().s3.mark_strict[0]);
            let cfg = settings.compile(&catalog, false).unwrap();
            let run = Round::new(cfg.engine, cfg.round, GoalLedger::new(cfg.goals), 0);
            assert_eq!(run.config.power.mask_enabled, enabled);
            assert_eq!(run.goals.item(GoalKind::Mask).is_some(), enabled);
            assert_eq!(
                run.goals
                    .progress_rows()
                    .iter()
                    .any(|row| { row.kind == GoalKind::MaskEngraving && row.required }),
                enabled
            );
            assert_eq!(
                run.goals
                    .item(GoalKind::MaskEngraving)
                    .map(|g| g.required()),
                enabled.then_some(true)
            );
        }
    }

    #[test]
    fn s33_power_strictness_survives_save_ds1_and_actual_codex_switches() {
        use sugar_core::{GoalKind, GoalLedger, codex_entry::CodexDetails, round::Round};
        let catalog = SettingsCatalog::new(assets()).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let store = LocalSettings::new(folder.path().into());
        for (mask, memory, legacy) in [
            (true, false, false),
            (false, true, false),
            (true, true, true),
            (false, false, true),
        ] {
            let mut draft = edit(&store, 1);
            let values = &mut draft["values"];
            values["c19"] = json!(u8::from(memory));
            values["c21"] = json!(10);
            values["c22"] = json!(1);
            values["c23"] = json!(0);
            values["c40"] = json!(0);
            let s = &mut draft["seasonOptions"];
            s["season"] = json!(5);
            s["memory"] = json!(10);
            s["codexSeason"] = json!(5);
            s["targetEnabled"] = json!({"engraving":false,"memory":true,"mask":true});
            s["s3"]["mask"] = json!("丢牌增伤");
            s["s3"]["marks"] = json!(["自身增伤", ""]);
            s["s3"]["markStrict"] = json!([!mask, false]);
            if legacy {
                s.as_object_mut().unwrap().remove("maskStrict");
                s.as_object_mut().unwrap().remove("memoryStrict");
            } else {
                s["maskStrict"] = json!(mask);
                s["memoryStrict"] = json!(memory);
            }
            store.action(assets(), "save_script", draft).unwrap();
            let saved = LocalSettings::new(folder.path().into())
                .active(assets())
                .unwrap();
            let wire: Value = serde_json::from_slice(&saved.encode_active().unwrap()).unwrap();
            let ui = store.bootstrap(assets()).unwrap();
            for (key, expected) in [("maskStrict", mask), ("memoryStrict", memory)] {
                assert_eq!(wire["seasonOptions"].get(key).is_none(), mask == memory);
                assert_eq!(ui["seasonOptions"][key], expected);
            }
            let ds = SettingsProfile::new("S3 S5", saved)
                .unwrap()
                .export_ds1()
                .unwrap();
            let imported = SettingsProfile::import_ds1(&ds, None, &catalog).unwrap();
            assert_eq!(
                imported.settings().controls().choice(19),
                Some(u8::from(memory))
            );
            let cfg = imported.settings().compile(&catalog, false).unwrap();
            let fresh = || GoalLedger::new(cfg.goals.clone());
            let mut run = Round::new(cfg.engine, cfg.round.clone(), fresh(), 0);
            for (i, element) in [3, 5, 3].into_iter().enumerate() {
                run.config.entered_codex = Some(CodexDetails {
                    element: Some(element),
                    map: Some(1),
                });
                run.restart_with_config(i as u64 + 1, cfg.engine, cfg.round.clone(), fresh());
                for (kind, season, required) in [
                    (GoalKind::Mask, 3, mask),
                    (GoalKind::MaskEngraving, 3, !mask),
                    (GoalKind::Memory, 5, memory),
                ] {
                    assert_eq!(
                        run.goals.item(kind).map(|g| g.required()),
                        (element == season).then_some(required),
                        "{kind:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn s4_explicit_filters_survive_autosave_ds1_shop_and_navigation() {
        use sugar_core::{
            FrameSnapshot, GoalLedger, PageId, PageVisit, RuleContext,
            route_handlers::RouteObservation, season_s4::DesireTarget, seasons::SeasonState,
        };
        let catalog = SettingsCatalog::new(assets()).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let store = LocalSettings::new(folder.path().into());
        for (named, manual, inherit) in [
            (true, false, false),
            (true, false, true),
            (false, false, false),
            (true, true, false),
            (false, true, false),
        ] {
            let mut payload = edit(&store, 1);
            payload["values"]["c22"] = json!(1);
            payload["values"]["c23"] = json!(0);
            payload["values"]["c40"] = json!(0);
            let season = &mut payload["seasonOptions"];
            season["codexSeason"] = json!(4);
            season["desireTypes"] = if manual { json!(["探寻"]) } else { json!([]) };
            season["desireCards"] = if named {
                json!(["战后分析"])
            } else {
                json!([])
            };
            season["desireInheritance"] = if inherit {
                json!(["探寻", "探寻"])
            } else {
                json!([])
            };
            store.action(assets(), "save_script", payload).unwrap();
            let active = LocalSettings::new(folder.path().into())
                .active(assets())
                .unwrap();
            assert_eq!(active.season().desire_types.len(), usize::from(manual));
            let code = SettingsProfile::new("S4", active)
                .unwrap()
                .export_ds1()
                .unwrap();
            let imported = SettingsProfile::import_ds1(&code, None, &catalog).unwrap();
            assert_eq!(
                imported.settings().season().desire_types.len(),
                usize::from(manual)
            );
            let mut compiled = imported.settings().compile(&catalog, false).unwrap();
            let cfg = &compiled.round.season;
            assert!(match cfg.s4.target {
                DesireTarget::Composition { .. } => inherit,
                DesireTarget::Named { .. } => named && !inherit,
                DesireTarget::Types(_) => !named && manual,
                DesireTarget::None => !named && !manual,
            });
            let mut state = SeasonState::default();
            assert_eq!(
                state.desire_shop_target(cfg).map(|n| n.as_str()),
                named.then_some("战后分析")
            );
            let mut route = RouteObservation::default();
            state.configure_route(
                &RuleContext {
                    frame: FrameSnapshot::known(1, PageId::Route),
                    visit: PageVisit(1),
                    now_ms: 0,
                    has_suspended: false,
                },
                cfg,
                &Default::default(),
                &GoalLedger::new(compiled.goals),
                &mut compiled.round.routes,
                &mut route,
            );
            assert_eq!(
                route
                    .map_signals
                    .reward_weights
                    .is_some_and(|w| w.desire > 0.0),
                named || manual
            );
        }
    }

    #[test]
    fn manual_takeover_settings_default_off_and_compile_after_ds1_round_trip() {
        let catalog = SettingsCatalog::new(assets()).unwrap();
        let defaults = SugarSettings::defaults(&catalog).unwrap();
        assert!(!defaults.run().octopus_pause_on_target);
        assert!(!defaults.season().s5_pause_qualified_final_shop);
        let mut payload = encode(&defaults).unwrap();
        payload["runOptions"]["octopusPauseOnTarget"] = json!(true);
        payload["seasonOptions"]["s5PauseQualifiedFinalShop"] = json!(true);
        let active =
            SugarSettings::decode_active(&serde_json::to_vec(&payload).unwrap(), &catalog).unwrap();
        let code = SettingsProfile::new("手动接管", active)
            .unwrap()
            .export_ds1()
            .unwrap();
        let imported = SettingsProfile::import_ds1(&code, None, &catalog).unwrap();
        let compiled = imported.settings().compile(&catalog, false).unwrap();
        assert!(compiled.round.octopus.pause_on_target);
        assert!(compiled.round.season.s5.pause_qualified_final_shop);
    }

    #[test]
    fn custom_route_weights_round_trip_for_general_seasons_and_s3_stages() {
        use sugar_core::season_s3::S3Stage;

        let catalog = SettingsCatalog::new(assets()).unwrap();
        let defaults = SugarSettings::defaults(&catalog).unwrap();
        let mut payload = encode(&defaults).unwrap();
        payload["runOptions"]["routeWeights"] = json!([5, 1, 30, 0, 80, 0, 0, 40]);
        let (s1, s2, s5) = ([1; 8], [2; 8], [0; 8]);
        payload["seasonOptions"]["routeWeights"] = json!({"1":s1, "2":s2, "5":s5});
        payload["seasonOptions"]["s3"]["routeMode"] = json!("custom");
        payload["seasonOptions"]["s3"]["simpleMode"] = json!(false);
        payload["seasonOptions"]["s3"]["routeStyle"] = json!("stages");
        payload["seasonOptions"]["s3"]["stageWeights"] =
            json!({"huntOctopus":[70, 50, 0, 0, 15, 0, 0, 0]});
        let decode = |payload: &Value| {
            SugarSettings::decode_active(&serde_json::to_vec(payload).unwrap(), &catalog)
        };
        let settings = decode(&payload).unwrap();
        let code = SettingsProfile::new("自定义路线", settings.clone())
            .unwrap()
            .export_ds1()
            .unwrap();
        let imported = SettingsProfile::import_ds1(&code, None, &catalog).unwrap();
        assert_eq!(imported.settings(), &settings);
        let round = imported.settings().compile(&catalog, false).unwrap().round;
        assert_eq!(
            round.routes.map.general_weights,
            Some([5, 1, 30, 0, 80, 0, 0, 40])
        );
        assert_eq!(
            round.routes.map.season_weights,
            [Some([1; 8]), Some([2; 8]), None, None, Some([0; 8])]
        );
        assert_eq!(
            round.season.s3.stage_weights.get(&S3Stage::HuntOctopus),
            Some(&[70, 50, 0, 0, 15, 0, 0, 0])
        );

        payload["runOptions"]["routeWeights"][0] = json!(101);
        assert!(decode(&payload).is_err());
        payload["runOptions"]["routeWeights"][0] = json!(0);
        payload["seasonOptions"]["s3"]["stageWeights"]["huntOctopus"] = json!([2, 4]);
        assert!(decode(&payload).is_err());
    }

    #[test]
    fn neutral_card_labels_keep_rarity_and_event_maps_without_gameplay_data() {
        let metadata = json!({
            "configured": {"环绕之光": {"id":"test", "rarity": "legend", "tag": "ds05"}},
            "eventCards": {"无脸女": {"gameRarity":"legend", "maps":["幻象剧场"], "recipientGlyph": {"shape": 1}}},
        });
        let cards = sugar_core::opening_neutral::NeutralCatalog {
            configured: serde_json::from_value(metadata["configured"].clone()).unwrap(),
            ..Default::default()
        };
        let labels = neutral_card_labels(&metadata, &cards);
        assert_eq!(
            labels["环绕之光"],
            json!({"rarity":"legend","openingElements":[5]})
        );
        assert_eq!(
            labels["无脸女"],
            json!({"rarity":"event", "gameRarity":"legend", "maps":["幻象剧场"]})
        );
    }

    #[test]
    #[ignore = "requires the locally exported e69075966 runtime ZIP"]
    fn current_bootstrap_and_saved_draft_expose_all_neutral_cards() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = Assets::load_runtime(root.join("artifacts/m6/runtime-data.zip")).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let store = LocalSettings::new(folder.path().into());
        let boot = store.bootstrap(&assets).unwrap();
        let labels = boot["neutralCardMetadata"].as_object().unwrap();
        assert_eq!(labels.len(), 79);
        assert_eq!(labels["无脸女"]["maps"], json!(["幻象剧场"]));

        let mut draft = encode(&store.active(&assets).unwrap()).unwrap();
        draft["values"]["c3"] = json!(true);
        draft["values"]["c5"] = json!(0);
        draft["runOptions"]["openingEvent"] = json!("neutral-card");
        let goals = json!([{"name":"无脸女", "count":4, "required":true}]);
        draft["runOptions"]["neutralCardGoals"] = goals.clone();
        store.action(&assets, "save", draft).unwrap();
        let loaded = store.bootstrap(&assets).unwrap();
        assert_eq!(loaded["runOptions"]["openingEvent"], "neutral-card");
        assert_eq!(loaded["runOptions"]["neutralCardGoals"], goals);
    }

    #[test]
    #[ignore = "requires local settings resources and catalogs"]
    fn advanced_run_controls_survive_a_stale_script_draft_and_ds1_profile() {
        let folder = tempfile::tempdir().unwrap();
        let store = LocalSettings::new(folder.path().into());
        let stale = edit(&store, 2);
        let controls = json!({"cadence": 2, "delay": 1, "debug": true, "debugRecovery": true});
        store
            .action(assets(), "save_run_controls", controls.clone())
            .unwrap();
        let read = |store: &LocalSettings| {
            store
                .action(assets(), "read_run_controls", Value::Null)
                .unwrap()
        };
        assert_eq!(read(&store)["controls"], controls);
        let saved = store
            .action(assets(), "save_script", stale.clone())
            .unwrap();
        assert_eq!(saved["settings"]["values"]["c2"], 2);
        assert_eq!(read(&store)["controls"], controls);
        let snapshot = store
            .action(
                assets(),
                "profile_save",
                json!({
                    "name": "运行设置回归", "settings": stale, "useActiveRunControls": true,
                }),
            )
            .unwrap();
        let code = store
            .action(
                assets(),
                "profile_export",
                json!({
                    "id": snapshot["selected"],
                }),
            )
            .unwrap();
        let catalog = SettingsCatalog::new(assets()).unwrap();
        let decoded =
            SettingsProfile::import_ds1(code["code"].as_str().unwrap(), None, &catalog).unwrap();
        assert_eq!(json!(RunControls::from(decoded.settings())), controls);
    }

    #[test]
    #[ignore = "requires local settings resources and catalogs"]
    fn profile_page_can_snapshot_and_overwrite_the_latest_saved_settings() {
        let folder = tempfile::tempdir().unwrap();
        let store = LocalSettings::new(folder.path().into());
        store.action(assets(), "save", edit(&store, 2)).unwrap();
        let saved = store
            .action(
                assets(),
                "profile_save",
                json!({"name":"当前设置","useActiveSettings":true}),
            )
            .unwrap();
        let id = saved["selected"].clone();
        store.action(assets(), "save", edit(&store, 1)).unwrap();
        let loaded = store
            .action(assets(), "profile_load", json!({"id":id,"confirmed":true}))
            .unwrap();
        assert_eq!(loaded["settings"]["values"]["c2"], 2);
        store.action(assets(), "save", edit(&store, 1)).unwrap();
        let overwrite = json!({"id":id,"name":"当前设置","useActiveSettings":true});
        assert!(
            store
                .action(assets(), "profile_save", overwrite.clone())
                .is_err()
        );
        let mut overwrite = overwrite;
        overwrite["confirmed"] = json!(true);
        store.action(assets(), "profile_save", overwrite).unwrap();
        let loaded = store
            .action(assets(), "profile_load", json!({"id":id,"confirmed":true}))
            .unwrap();
        assert_eq!(loaded["settings"]["values"]["c2"], 1);
    }

    #[test]
    #[ignore = "export default settings for the offline desktop UI replay"]
    fn export_entry_ui_fixture() {
        let dir = std::env::var_os("SUGAR_DASHBOARD_FIXTURE").unwrap();
        let assets = Assets::load_runtime(std::env::var_os("SUGAR_AUDIT_ASSETS").unwrap()).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let defaults = LocalSettings::new(temp.path().into())
            .bootstrap(&assets)
            .unwrap();
        std::fs::write(
            Path::new(&dir).join("entry-ui.json"),
            serde_json::to_vec(&defaults).unwrap(),
        )
        .unwrap();
    }

    #[test]
    #[ignore = "requires local settings resources and catalogs"]
    fn saves_and_reloads_all_controls_with_catalog() {
        let folder = tempfile::tempdir().unwrap();
        let store = LocalSettings::new(folder.path().into());
        store.action(assets(), "save", edit(&store, 2)).unwrap();
        assert_eq!(
            LocalSettings::new(folder.path().into())
                .active(assets())
                .unwrap()
                .controls()
                .choice(2),
            Some(2)
        );

        let boot = store.bootstrap(assets()).unwrap();
        assert_eq!(boot["controls"].as_array().unwrap().len(), 44);
        assert_eq!(boot["codexAffixes"].as_array().unwrap().len(), 10);
        assert!(
            boot["openingDestinies"]
                .as_object()
                .is_some_and(|pool| !pool.is_empty())
        );
        assert!(
            boot["eventCoverage"]
                .as_object()
                .is_some_and(|coverage| !coverage.is_empty())
        );
    }

    #[test]
    #[ignore = "requires local settings resources and catalogs"]
    fn ds1_import_detached_and_confirmed_load_persists() {
        let folder = tempfile::tempdir().unwrap();
        let store = LocalSettings::new(folder.path().into());
        store.action(assets(), "save", edit(&store, 1)).unwrap();
        let original = fs::read(folder.path().join("settings.json")).unwrap();
        let mut profile = edit(&store, 2);
        // These controls have no desktop UI but older DS1 profiles still carry them.
        profile["values"]["c32"] = json!(3);
        profile["values"]["c36"] = json!(1);
        let saved = store
            .action(
                assets(),
                "profile_save",
                json!({"name":"备份","settings":profile}),
            )
            .unwrap();
        let code = store
            .action(assets(), "profile_export", json!({"id":saved["selected"]}))
            .unwrap();
        assert!(code["code"].as_str().unwrap().starts_with("DS1."));
        let imported = store
            .action(
                assets(),
                "profile_import",
                json!({"name":"导入","code":code["code"]}),
            )
            .unwrap();
        let id = &imported["selected"];
        assert_ne!(*id, saved["selected"]);
        assert_eq!(
            fs::read(folder.path().join("settings.json")).unwrap(),
            original
        );
        assert!(
            store
                .action(assets(), "profile_load", json!({"id":id}))
                .is_err()
        );
        let edited = store
            .action(assets(), "profile_rename", json!({"id":id,"name":"已更名"}))
            .unwrap();
        assert_eq!(edited["profiles"][1]["name"], "已更名");
        store
            .action(assets(), "profile_load", json!({"id":id,"confirmed":true}))
            .unwrap();
        assert_eq!(
            store.active(assets()).unwrap().controls().choice(2),
            Some(2)
        );
        let active = store.active(assets()).unwrap();
        assert_eq!(active.controls().choice(32), Some(3));
        assert_eq!(active.controls().choice(36), Some(1));
        store
            .action(
                assets(),
                "profile_delete",
                json!({"id":id,"confirmed":true}),
            )
            .unwrap();
        assert_eq!(
            store
                .action(assets(), "profile_list", json!({}))
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store.active(assets()).unwrap().controls().choice(2),
            Some(2)
        );
    }

    #[test]
    #[ignore = "requires local settings resources and catalogs"]
    fn capacity_and_invalid_records_preserve_previous_files() {
        let folder = tempfile::tempdir().unwrap();
        let store = LocalSettings::new(folder.path().into());
        let mut active = edit(&store, 0);
        for index in 1..=10 {
            store
                .action(
                    assets(),
                    "profile_save",
                    json!({"name":format!("方案{index}"),"settings":active}),
                )
                .unwrap();
        }
        let profiles = fs::read(folder.path().join("settings-profiles.json")).unwrap();
        assert!(
            store
                .action(
                    assets(),
                    "profile_save",
                    json!({"name":"第十一份","settings":active})
                )
                .is_err()
        );
        assert_eq!(
            fs::read(folder.path().join("settings-profiles.json")).unwrap(),
            profiles
        );

        store.action(assets(), "save", active.clone()).unwrap();
        let saved = fs::read(folder.path().join("settings.json")).unwrap();
        active["values"]["c2"] = json!(9);
        assert!(store.action(assets(), "save", active).is_err());
        assert_eq!(
            fs::read(folder.path().join("settings.json")).unwrap(),
            saved
        );
    }

    #[test]
    fn locale_switch_persists_across_script_saves_and_profile_loads() {
        let folder = tempfile::tempdir().unwrap();
        let store = LocalSettings::new(folder.path().into());
        let boot = store.bootstrap(assets()).unwrap();
        assert_eq!(boot["runOptions"]["recognitionLocale"], "zh-TW");
        if assets().entries.contains_key("target_names_tw.json") {
            assert!(
                boot["targetNamesTw"]
                    .as_object()
                    .is_some_and(|labels| labels.get("阿萨辛之牙") == Some(&json!("第二手段")))
            );
        }

        let initial = store.action(assets(), "read_locale", Value::Null).unwrap();
        assert_eq!(initial["locale"], "zh-TW");

        // Switch to zh-CN and verify stale script draft cannot revert it.
        let stale_tw_draft = edit(&store, 2);
        assert_eq!(stale_tw_draft["runOptions"]["recognitionLocale"], "zh-TW");
        store
            .action(assets(), "set_locale", json!({"locale": "zh-CN"}))
            .unwrap();
        assert_eq!(
            store.action(assets(), "read_locale", Value::Null).unwrap()["locale"],
            "zh-CN"
        );
        let saved = store
            .action(assets(), "save_script", stale_tw_draft)
            .unwrap();
        assert_eq!(saved["settings"]["runOptions"]["recognitionLocale"], "zh-CN");
        assert_eq!(
            store
                .active(assets())
                .unwrap()
                .run()
                .recognition_locale
                .code(),
            "zh-CN"
        );

        // Save a CN profile, switch active locale to zh-TW, load the CN profile,
        // and confirm active locale remains zh-TW.
        let profile = store
            .action(
                assets(),
                "profile_save",
                json!({"name": "CN方案", "useActiveSettings": true}),
            )
            .unwrap();
        store
            .action(assets(), "set_locale", json!({"locale": "zh-TW"}))
            .unwrap();
        let loaded = store
            .action(
                assets(),
                "profile_load",
                json!({"id": profile["selected"], "confirmed": true}),
            )
            .unwrap();
        assert_eq!(loaded["settings"]["runOptions"]["recognitionLocale"], "zh-TW");
        assert_eq!(
            store
                .active(assets())
                .unwrap()
                .run()
                .recognition_locale
                .code(),
            "zh-TW"
        );

        // Reject invalid locale values without corrupting saved settings.
        assert!(
            store
                .action(assets(), "set_locale", json!({"locale": "en-US"}))
                .is_err()
        );
        assert_eq!(
            store
                .active(assets())
                .unwrap()
                .run()
                .recognition_locale
                .code(),
            "zh-TW"
        );
    }
}
