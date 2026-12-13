use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sugar_runner::{DiagnosticIncident, FrameTiming, RouteSurveyFrame};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::{
    diagnostics::frame_description, io::encode_png, model::RuntimeEvent,
    route_diagnostics::frame_description as route_frame_description,
};

const MAX_RECORDS: usize = 20;
const MAX_BYTES: u64 = 120 * 1024 * 1024;
const MAX_EVENT_SAMPLES: usize = 60;
const MAX_EVENT_SAMPLE_BYTES: u64 = 90 * 1024 * 1024;
const MAX_COLLECTION_RECORDS: usize = 100;
const MAX_COLLECTION_BYTES: u64 = 160 * 1024 * 1024;
const MANIFEST: &str = "manifest.json";

pub(crate) struct Store {
    directory: PathBuf,
}

pub(super) enum Evidence {
    Scene(Arc<DiagnosticIncident>),
    Survey(Arc<[RouteSurveyFrame]>),
}

impl Evidence {
    pub(super) fn recovery_ticket(&self) -> Option<u64> {
        match self {
            Self::Scene(scene) => scene.details["ticket"].as_u64(),
            Self::Survey(_) => None,
        }
    }

    pub fn timing(&self) -> Option<&FrameTiming> {
        let diagnosis = match self {
            Self::Scene(scene) => &scene.frames.last()?.diagnosis,
            Self::Survey(frames) => &frames.last()?.diagnosis,
        };
        diagnosis.timing.as_deref()
    }

    pub fn archive(self, store: &Store, time: u64, timeline: Value) -> Result<Record> {
        match self {
            Self::Scene(scene) => {
                let mut details = scene.details.clone();
                if details["ticket"].is_u64()
                    && let Some(session) = timeline["sessionId"].as_str()
                {
                    details["sessionId"] = json!(session);
                }
                store.record(&scene.key, &scene.title, time, details, |directory| {
                    write_evidence(
                        directory,
                        &timeline,
                        scene
                            .frames
                            .iter()
                            .take(3)
                            .map(|frame| (&frame.image, frame_description(&frame.diagnosis))),
                    )
                })
            }
            Self::Survey(frames) => {
                let Some(last) = frames.last() else {
                    bail!("扫图诊断缺少取证帧");
                };
                let decision = &last.decision;
                let key = format!("route-survey:{:?}:{}", decision.season, decision.reason);
                store.record(
                    &key,
                    "天使导航扫图失败",
                    time,
                    json!({"reason": decision.reason, "season": format!("{:?}", decision.season)}),
                    |directory| {
                        write_evidence(
                            directory,
                            &timeline,
                            frames
                                .iter()
                                .take(12)
                                .map(|frame| (&frame.image, route_frame_description(frame))),
                        )
                    },
                )
            }
        }
    }
}

fn write_evidence<'a>(
    directory: &Path,
    timeline: &Value,
    frames: impl Iterator<Item = (&'a sugar_vision::RgbaFrame, Value)>,
) -> Result<usize> {
    write_json(&directory.join("timeline.json"), timeline)?;
    let mut count = 0;
    for (image, description) in frames {
        let png = encode_png(image.bytes(), image.source_size())?;
        fs::write(directory.join(image_name(count)), png)?;
        write_json(&directory.join(frame_name(count)), &description)?;
        count += 1;
    }
    Ok(count)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Record {
    pub id: String,
    pub title: String,
    pub count: u64,
    first_at: u64,
    last_at: u64,
    image_count: usize,
    bytes: u64,
    schema_version: u8,
    app_version: String,
    build: Value,
    first_details: Value,
    last_details: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first_recovery_result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_recovery_result: Option<Value>,
}

impl Record {
    fn kind(&self) -> Option<&str> {
        // Older eventUnread captures acquired a kind only on a later occurrence.
        self.last_details["kind"]
            .as_str()
            .or_else(|| self.first_details["kind"].as_str())
    }

    pub(super) fn is_collection(&self) -> bool {
        self.kind() == Some("collectionSample")
    }

    fn event_sample(&self) -> bool {
        self.kind() == Some("eventSample")
    }

    fn recognition_sample(&self) -> bool {
        matches!(
            self.kind(),
            Some("eventSample" | "eventUnread" | "ocrFallback")
        )
    }

    fn is_normal_event_sample(&self) -> bool {
        self.event_sample()
            && matches!(
                self.first_details.get("sample").and_then(Value::as_str),
                Some("foldedTitle" | "confirmation")
            )
    }
}

impl Store {
    pub(crate) fn new(diagnostics: PathBuf) -> Self {
        Self {
            directory: diagnostics.join("automatic"),
        }
    }

    pub(super) fn record(
        &self,
        key: &str,
        title: &str,
        time: u64,
        details: Value,
        write_evidence: impl FnOnce(&Path) -> Result<usize>,
    ) -> Result<Record> {
        fs::create_dir_all(&self.directory)?;
        let _guard = self.lock()?;
        let id = format!("{:x}", Sha256::digest(key.as_bytes()))[..32].to_owned();
        let destination = self.directory.join(&id);
        if destination.exists() {
            let mut record = self.read(&id)?;
            let previous_kind = record.kind().map(str::to_owned);
            record.count = record.count.saturating_add(1);
            if time >= record.last_at {
                record.last_at = time;
                record.last_details = details;
                record.last_recovery_result = None;
            }
            record.first_at = record.first_at.min(time);
            write_json(&destination.join(MANIFEST), &record)?;
            if previous_kind.as_deref() != record.kind() {
                self.trim(&record)?;
            }
            return Ok(record);
        }
        let staged = tempfile::Builder::new()
            .prefix("pending-")
            .tempdir_in(&self.directory)?;
        let image_count = write_evidence(staged.path())?;
        let bytes = fs::read_dir(staged.path())?.try_fold(0, |total, file| {
            Ok::<_, io::Error>(total + file?.metadata()?.len())
        })?;
        let record = Record {
            id,
            title: title.into(),
            count: 1,
            first_at: time,
            last_at: time,
            image_count,
            bytes,
            schema_version: 1,
            app_version: env!("CARGO_PKG_VERSION").into(),
            build: portable_build(),
            first_details: details.clone(),
            last_details: details,
            first_recovery_result: None,
            last_recovery_result: None,
        };
        write_json(&staged.path().join(MANIFEST), &record)?;
        fs::rename(staged.path(), destination)?;
        self.trim(&record)?;
        Ok(record)
    }

    pub(super) fn record_recovery_result(
        &self,
        id: &str,
        capture_at: u64,
        occurrence: u64,
        ticket: u64,
        result: &RuntimeEvent,
    ) -> Result<bool> {
        let _guard = self.lock()?;
        let mut record = self.read(id)?;
        let matching_request = |details: &Value| {
            details["ticket"].as_u64() == Some(ticket)
                && details["sessionId"].as_str() == result.session_id.as_deref()
        };
        let first = occurrence == 1
            && record.first_at == capture_at
            && matching_request(&record.first_details);
        let latest = record.count == occurrence
            && record.last_at == capture_at
            && matching_request(&record.last_details);
        if !first && !latest {
            return Ok(false);
        }
        let result = serde_json::to_value(result)?;
        if first {
            record.first_recovery_result = Some(result.clone());
        }
        if latest {
            record.last_recovery_result = Some(result);
        }
        write_json(&self.directory.join(id).join(MANIFEST), &record)?;
        Ok(true)
    }

    pub(crate) fn list(&self) -> Result<Value> {
        let entries: Vec<_> = if self.directory.is_dir() {
            let _guard = self.lock()?;
            self.records()?.into_iter().filter(|record| !record.is_normal_event_sample()).map(|record| json!({
                "id": record.id, "title": record.title, "count": record.count,
                "kind": if record.is_collection() { "collection" } else { "diagnostic" },
                "outcome": record.last_details.get("outcome"),
                "category": record.first_details.get("category"),
                "pageId": record.first_details.get("pageId"),
                "firstAt": record.first_at, "lastAt": record.last_at, "imageCount": record.image_count,
                "recoveryOutcome": record.last_recovery_result.as_ref().and_then(|result| result["detail"].as_str()),
            })).collect()
        } else {
            Vec::new()
        };
        Ok(json!(entries))
    }

    pub(crate) fn preview(&self, id: &str, index: usize) -> Result<Value> {
        let _guard = self.lock()?;
        let record = self.read(id)?;
        if index >= record.image_count {
            bail!("该诊断没有这张原图");
        }
        let image = fs::read(self.directory.join(id).join(image_name(index)))?;
        Ok(json!({"image": format!("data:image/png;base64,{}", STANDARD.encode(image))}))
    }

    pub(crate) fn export(&self, id: &str) -> Result<PathBuf> {
        let _guard = self.lock()?;
        let record = self.read(id)?;
        let source = self.directory.join(id);
        let exports = self
            .directory
            .parent()
            .expect("automatic has a parent")
            .join("exports");
        fs::create_dir_all(&exports)?;
        let mut staged = tempfile::NamedTempFile::new_in(&exports)?;
        let mut writer = ZipWriter::new(staged.as_file_mut());
        let plain = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let png = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for file in [MANIFEST.to_owned(), "timeline.json".to_owned()]
            .into_iter()
            .chain((0..record.image_count).flat_map(|index| [image_name(index), frame_name(index)]))
        {
            let options = if file.ends_with(".png") { png } else { plain };
            let mut file_data = File::open(source.join(&file))?;
            writer.start_file(file, options)?;
            io::copy(&mut file_data, &mut writer)?;
        }
        writer.finish()?;
        staged.as_file().sync_all()?;
        let target = exports.join(format!("Sugar-diagnostic-{id}.zip"));
        staged.persist(&target)?;
        Ok(target)
    }

    fn lock(&self) -> Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.directory.join(".lock"))?;
        file.lock()?;
        Ok(file)
    }

    fn read(&self, id: &str) -> Result<Record> {
        if !valid_id(id) {
            bail!("无效的诊断编号");
        }
        let source = self.directory.join(id);
        if !fs::symlink_metadata(&source)?.file_type().is_dir() {
            bail!("诊断记录已不可用");
        }
        let record: Record = serde_json::from_reader(File::open(source.join(MANIFEST))?)?;
        if record.id != id || record.image_count > 12 {
            bail!("无效的诊断清单");
        }
        Ok(record)
    }

    fn records(&self) -> Result<Vec<Record>> {
        let mut records = Vec::new();
        for file in fs::read_dir(&self.directory)? {
            let file = file?;
            if file.file_type()?.is_dir()
                && let Some(id) = file.file_name().to_str()
                && valid_id(id)
                && let Ok(record) = self.read(id)
            {
                records.push(record);
            }
        }
        records
            .sort_unstable_by_key(|record| (std::cmp::Reverse(record.last_at), record.id.clone()));
        Ok(records)
    }

    fn trim(&self, current: &Record) -> Result<()> {
        let mut records = self.records()?;
        let training = current.recognition_sample();
        let collection = current.is_collection();
        records.retain(|record| {
            record.recognition_sample() == training && record.is_collection() == collection
        });
        let (max_records, max_bytes) = if collection {
            (MAX_COLLECTION_RECORDS, MAX_COLLECTION_BYTES)
        } else if training {
            (MAX_EVENT_SAMPLES, MAX_EVENT_SAMPLE_BYTES)
        } else {
            (MAX_RECORDS, MAX_BYTES)
        };
        let mut bytes: u64 = records.iter().map(|record| record.bytes).sum();
        while records.len() > max_records || bytes > max_bytes {
            let Some(oldest) = records.iter().rposition(|record| record.id != current.id) else {
                break;
            };
            let outdated = records.remove(oldest);
            fs::remove_dir_all(self.directory.join(&outdated.id))?;
            bytes -= outdated.bytes;
        }
        Ok(())
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
}

fn portable_build() -> Value {
    let release = std::env::current_exe().ok().and_then(|exe| {
        let file = File::open(exe.with_file_name("release.json")).ok()?;
        serde_json::from_reader::<_, Value>(file).ok()
    });
    release.map_or(Value::Null, |release| {
        json!({
            "channel": release["channel"], "testBuild": release["test_build"],
            "baseCommit": release["base_commit"], "worktreeSha256": release["worktree_sha256"],
            "exeSha256": release["exe_sha256"],
        })
    })
}

pub(super) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    crate::settings::write_json_atomic(path, &bytes).map_err(anyhow::Error::msg)
}

fn image_name(index: usize) -> String {
    format!("frame-{:02}.png", index + 1)
}

fn frame_name(index: usize) -> String {
    format!("frame-{:02}.json", index + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takeover_log_and_saved_frame_keep_the_specific_combat_reason() {
        use sugar_core::{EngineStep, FrameSnapshot, PageId, PauseReason};
        use sugar_runner::{Diagnosis, IncidentFrame, RunEvent};
        use sugar_vision::{FRAME_BYTES, RgbaFrame};

        let reason = "自律开关隐藏或被遮挡，等待动作结束";
        let frame = Arc::new(Diagnosis {
            frame: FrameSnapshot::known(1824, PageId::Battle),
            source_size: [1280, 720],
            proof: None,
            missing: vec![],
            input_rotation: None,
            ocr_available: false,
            evidence: Some(Arc::new(json!({"combatReason":reason}))),
            last_decision: None,
            transition: None,
            timing: None,
        });
        let log = RuntimeEvent::from_runner(RunEvent::Decision(
            EngineStep::HoldForUser(PauseReason::BattleTakeover),
            None,
            None,
            Some(frame.clone()),
        ))
        .unwrap();
        assert_eq!(log.kind, "pause");
        assert!(log.detail.contains(reason));
        assert_eq!(log.data["reason"], "BattleTakeover");
        assert_eq!(log.data["frame"]["evidence"]["combatReason"], reason);
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path().into());
        let incident = Evidence::Scene(Arc::new(DiagnosticIncident {
            key: "battle-takeover".into(),
            title: log.detail,
            details: log.data,
            frames: vec![IncidentFrame {
                image: RgbaFrame::new(vec![73; FRAME_BYTES]).unwrap(),
                diagnosis: frame,
            }],
        }));
        let record = incident
            .archive(
                &store,
                1,
                json!({"priorInputs":[{"action":"FlashEffectChoose"}]}),
            )
            .unwrap();
        let dir = store.directory.join(record.id);
        let load = |file: &str| -> Value {
            serde_json::from_reader(File::open(dir.join(file)).unwrap()).unwrap()
        };
        let saved = load(&frame_name(0));
        assert_eq!(saved["sequence"], 1824);
        assert_eq!(saved["pageId"], 19);
        assert_eq!(saved["evidence"]["combatReason"], reason);
        assert_eq!(
            image::open(dir.join(image_name(0)))
                .unwrap()
                .into_rgba8()
                .get_pixel(0, 0)
                .0,
            [73; 4]
        );
        assert_eq!(
            load("timeline.json")["priorInputs"][0]["action"],
            "FlashEffectChoose"
        );
    }

    #[test]
    fn loop_archive_preserves_page_pixels_and_ocr_and_deduplicates_repeats() {
        use sugar_core::{FrameSnapshot, PageId};
        use sugar_runner::{Diagnosis, IncidentFrame};
        use sugar_vision::{FRAME_BYTES, RgbaFrame};

        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path().into());
        let incident = Arc::new(DiagnosticIncident {
            key: "S4:repeatedPageLoop:a:b".into(),
            title: "页面反复往返，已触发脱困".into(),
            details: json!({"kind": "repeatedPageLoop"}),
            frames: [
                (PageId::CardOffer, "卡牌奖励"),
                (PageId::Confirmation, "确定要跳过吗？"),
                (PageId::CardOffer, "卡牌奖励"),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (page, text))| {
                let marker = index as u8 + 1;
                let mut pixels = vec![0; FRAME_BYTES];
                pixels[0] = marker;
                IncidentFrame {
                    image: RgbaFrame::new(pixels).unwrap(),
                    diagnosis: Arc::new(Diagnosis {
                        frame: FrameSnapshot::known(u64::from(marker), page),
                        source_size: [1280, 720],
                        proof: None,
                        missing: Vec::new(),
                        input_rotation: None,
                        ocr_available: true,
                        evidence: Some(Arc::new(json!({"ocrLines": [text]}))),
                        last_decision: None,
                        transition: None,
                        timing: None,
                    }),
                }
            })
            .collect(),
        });
        let first = Evidence::Scene(Arc::clone(&incident))
            .archive(&store, 10, json!({"test": "first"}))
            .unwrap();
        assert_eq!(first.image_count, 3);
        let second = Evidence::Scene(incident)
            .archive(&store, 11, json!({"test": "repeat"}))
            .unwrap();
        assert_eq!(second.id, first.id);
        assert_eq!(second.count, 2);
        assert_eq!(store.records().unwrap().len(), 1);
        let path = store.directory.join(&first.id);
        for index in 0..3 {
            let description: Value =
                serde_json::from_reader(File::open(path.join(frame_name(index))).unwrap()).unwrap();
            let expected_text = if index == 1 {
                "确定要跳过吗？"
            } else {
                "卡牌奖励"
            };
            assert_eq!(description["evidence"]["ocrLines"], json!([expected_text]));
            let pixels = image::open(path.join(image_name(index)))
                .unwrap()
                .into_rgba8();
            assert_eq!(pixels.get_pixel(0, 0).0, [index as u8 + 1, 0, 0, 0]);
        }
        let timeline: Value =
            serde_json::from_reader(File::open(path.join("timeline.json")).unwrap()).unwrap();
        assert_eq!(timeline["test"], "first");
    }

    #[test]
    fn history_hides_old_normal_event_samples_only() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path().into());
        for sample in ["foldedTitle", "confirmation", "missedText"] {
            store
                .record(
                    sample,
                    sample,
                    1,
                    json!({"kind": "eventSample", "sample": sample}),
                    |_| Ok(0),
                )
                .unwrap();
        }
        store
            .record("stuck", "卡点", 2, json!({}), |_| Ok(0))
            .unwrap();
        let list = store.list().unwrap();
        let entries = list.as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["title"], "卡点");
        assert_eq!(entries[1]["title"], "missedText");
        assert_eq!(store.records().unwrap().len(), 4);
    }

    #[test]
    fn legacy_event_unread_uses_latest_kind_without_rewriting_first_evidence() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path().into());
        let key = "legacy:eventUnread:01";
        let original = json!({"issue":"UnknownOrder","samples":3});
        let first = store
            .record(key, "事件反复读不清", 1, original.clone(), |_| Ok(0))
            .unwrap();
        store
            .record(
                key,
                "事件反复读不清",
                2,
                json!({"kind":"eventUnread","outcome":"waiting"}),
                |_| panic!("duplicate capture"),
            )
            .unwrap();
        let current = store.read(&first.id).unwrap();
        assert_eq!(current.first_details, original);
        assert_eq!(current.count, 2);
        assert!(current.recognition_sample());
        let mut fallback = current;
        std::mem::swap(&mut fallback.first_details, &mut fallback.last_details);
        assert!(fallback.recognition_sample());
    }

    #[test]
    fn compensated_reads_and_waits_do_not_evict_or_count_as_blockages() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path().into());
        store
            .record(
                "stall",
                "卡点",
                1,
                json!({"kind":"recoveryRequested","outcome":"blocked"}),
                |_| Ok(0),
            )
            .unwrap();
        for n in 0..=MAX_RECORDS {
            let (kind, outcome) = if n % 2 == 0 {
                ("ocrFallback", "advanced")
            } else {
                ("eventUnread", "waiting")
            };
            store
                .record(
                    &format!("sample-{n}"),
                    "识别样本",
                    n as u64 + 2,
                    json!({"kind":kind,"outcome":outcome}),
                    |_| Ok(0),
                )
                .unwrap();
        }
        let list = store.list().unwrap();
        let entries = list.as_array().unwrap();
        assert_eq!(entries.len(), MAX_RECORDS + 2);
        assert_eq!(
            entries.iter().filter(|e| e["outcome"] == "blocked").count(),
            1
        );
        assert_eq!(entries.last().unwrap()["count"], 1);
    }

    #[test]
    fn event_samples_have_a_separate_retention_budget_from_failures() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path().into());
        let failure = store
            .record("failure", "卡点", 0, json!({}), |_| Ok(0))
            .unwrap();
        for index in 0..=MAX_EVENT_SAMPLES {
            store
                .record(
                    &format!("sample-{index}"),
                    "事件样本",
                    index as u64 + 1,
                    json!({"kind":"eventSample"}),
                    |_| Ok(0),
                )
                .unwrap();
        }
        let entries = store.records().unwrap();
        assert_eq!(
            entries
                .iter()
                .filter(|record| record.event_sample())
                .count(),
            MAX_EVENT_SAMPLES
        );
        assert!(entries.iter().any(|record| record.id == failure.id));
        let repeated = store
            .record(
                "sample-1",
                "事件样本",
                MAX_EVENT_SAMPLES as u64 + 2,
                json!({"kind":"eventSample"}),
                |_| panic!("repeated event samples only update the manifest"),
            )
            .unwrap();
        assert_eq!(repeated.count, 2);
        let legacy = store
            .record("legacy", "旧记录", 1, json!({}), |_| Ok(0))
            .unwrap();
        store
            .record(
                "legacy",
                "事件未读",
                MAX_EVENT_SAMPLES as u64 + 3,
                json!({"kind":"eventUnread"}),
                |_| panic!("keep original evidence"),
            )
            .unwrap();
        let entries = store.records().unwrap();
        assert_eq!(
            entries.iter().filter(|r| r.recognition_sample()).count(),
            MAX_EVENT_SAMPLES
        );
        assert!(entries.iter().any(|r| r.id == legacy.id && r.count == 2));
        assert!(entries.iter().any(|r| r.id == failure.id));
    }

    #[test]
    fn collection_is_listed_separately_and_does_not_replace_diagnostics() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path().into());
        store
            .record("stall", "卡点", 1, json!({}), |_| Ok(0))
            .unwrap();
        let details = json!({"kind":"collectionSample", "category":"奖励", "pageId":28});
        let record = store
            .record(
                "collection:cards",
                "卡牌奖励",
                2,
                details.clone(),
                |_| Ok(1),
            )
            .unwrap();
        let repeat = store
            .record("collection:cards", "卡牌奖励", 3, details, |_| {
                panic!("该画面已采集")
            })
            .unwrap();
        assert_eq!(record.id, repeat.id);
        let list = store.list().unwrap();
        assert_eq!(list[0]["count"], 2);
        assert_eq!(list[0]["kind"], "collection");
        assert_eq!(list[0]["category"], "奖励");
        assert_eq!(list[0]["pageId"], 28);
        assert_eq!(list[1]["kind"], "diagnostic");
        assert_eq!(list[1]["title"], "卡点");
    }

    #[test]
    fn repeats_update_one_record_and_export_original_evidence_with_current_count() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path().into());
        let once = store
            .record(
                "s4:shop:refresh",
                "商店刷新循环",
                100,
                json!({"attempt": 3}),
                |directory| {
                    write_json(
                        &directory.join("timeline.json"),
                        &json!({"decisions": ["刷新", "取消"]}),
                    )?;
                    Ok(0)
                },
            )
            .unwrap();
        for at in 101..=109 {
            let same = store
                .record(
                    "s4:shop:refresh",
                    "商店刷新循环",
                    at,
                    json!({"attempt": at}),
                    |_| {
                        panic!("a repeated incident must not encode or save frames again");
                    },
                )
                .unwrap();
            assert_eq!(same.id, once.id);
        }
        let entries = store.records().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            (entries[0].count, entries[0].first_at, entries[0].last_at),
            (10, 100, 109)
        );
        let exported = store.export(&once.id).unwrap();
        let mut zip = zip::ZipArchive::new(fs::File::open(exported).unwrap()).unwrap();
        let entry: Record = serde_json::from_reader(zip.by_name("manifest.json").unwrap()).unwrap();
        assert_eq!(entry.count, 10);
        let timeline: Value =
            serde_json::from_reader(zip.by_name("timeline.json").unwrap()).unwrap();
        assert_eq!(timeline["decisions"], json!(["刷新", "取消"]));
        assert!(store.preview("../outside", 0).is_err());
    }
}
