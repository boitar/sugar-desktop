use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{ColorType, ImageEncoder, ImageResult, codecs::png::PngEncoder, imageops};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sugar_runner::TimingEvent;
use sugar_vision::RgbaFrame;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::incidents::{Evidence, Store};
use super::model::{RuntimeEvent, RuntimeSnapshot, epoch_us};
use crate::platform::PlatformStore;

static SNAPSHOT_INDEX: AtomicU64 = AtomicU64::new(0);
const PERF_LOG_MAX_BYTES: u64 = 16 * 1024 * 1024;
const RUNTIME_LOG_MAX_BYTES: u64 = 32 * 1024 * 1024;
const LOG_NAMES: [&str; 4] = [
    "runtime.previous.jsonl",
    "runtime.jsonl",
    "performance.previous.jsonl",
    "performance.jsonl",
];

enum LogEntry {
    Runtime(RuntimeEvent),
    Timing(Box<TimingEvent>),
    Snapshot(oneshot::Sender<io::Result<Vec<LogSnapshot>>>),
    Clear(oneshot::Sender<io::Result<usize>>),
}

struct LogSnapshot {
    name: &'static str,
    file: File,
    bytes: u64,
}

enum IncidentJob {
    Capture {
        evidence: Evidence,
        saved: Option<oneshot::Sender<()>>,
        time: u64,
        timeline: serde_json::Value,
        session_id: Option<String>,
    },
    RecoveryResult {
        ticket: u64,
        event: RuntimeEvent,
    },
}

struct RecoveryCapture {
    session_id: String,
    ticket: u64,
    store: Store,
    id: String,
    time: u64,
    occurrence: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub sequence: u64,
    pub width: u32,
    pub height: u32,
    pub data_url: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SavedDiagnostic {
    pub image: PathBuf,
    pub diagnosis: PathBuf,
    pub stale: bool,
    pub frame_age_ms: Option<u64>,
}

#[derive(Clone)]
pub(super) struct EventSink {
    broadcast: broadcast::Sender<RuntimeEvent>,
    archive: mpsc::Sender<LogEntry>,
    incidents: Option<mpsc::Sender<IncidentJob>>,
    collection: watch::Sender<bool>,
    session_id: Option<String>,
}

impl EventSink {
    pub fn new(directory: PathBuf) -> Self {
        let (broadcast, _) = broadcast::channel(256);
        let (archive, receiver) = mpsc::channel(4096);
        let diagnostic = broadcast.clone();
        if let Err(error) = thread::Builder::new()
            .name("sugar-desktop-log".into())
            .spawn(move || archive_events(&directory, receiver, diagnostic))
        {
            let _ = broadcast.send(RuntimeEvent::new(
                "error",
                format!("无法启动日志写入线程 {error}"),
                serde_json::Value::Null,
            ));
        }
        Self {
            broadcast,
            archive,
            incidents: None,
            collection: watch::channel(false).0,
            session_id: None,
        }
    }

    pub fn for_session(mut self, id: String) -> Self {
        self.session_id = Some(id);
        self
    }

    pub(super) fn collection_enabled(&self) -> bool {
        *self.collection.borrow()
    }

    pub(super) fn set_collection_enabled(&self, enabled: bool) {
        self.collection.send_if_modified(|current| {
            if *current == enabled {
                return false;
            }
            *current = enabled;
            true
        });
    }

    pub(super) fn collection_changes(&self) -> watch::Receiver<bool> {
        self.collection.subscribe()
    }

    pub fn stamp(&self, mut event: RuntimeEvent) -> RuntimeEvent {
        if event.session_id.is_none() {
            event.session_id.clone_from(&self.session_id);
        }
        event
    }

    pub fn with_incidents(mut self, platform: Arc<PlatformStore>) -> Self {
        let (sender, mut receiver) = mpsc::channel::<IncidentJob>(8);
        let events = self.clone();
        match thread::Builder::new()
            .name("sugar-desktop-diagnostics".into())
            .spawn(move || archive_incidents(&platform, &events, &mut receiver))
        {
            Ok(_) => self.incidents = Some(sender),
            Err(error) => self.emit(RuntimeEvent::new(
                "error",
                format!("无法启动诊断记录 {error}"),
                json!({"stage": "incidentArchive"}),
            )),
        }
        self
    }

    pub fn archive_incident(&self, evidence: Evidence, timeline: serde_json::Value) {
        self.queue_capture(evidence, timeline, None);
    }

    pub(super) fn archive_sample(
        &self,
        sample: super::collection::Sample,
        timeline: serde_json::Value,
    ) {
        self.queue_capture(sample.evidence, timeline, Some(sample.saved));
    }

    fn queue_capture(
        &self,
        evidence: Evidence,
        mut timeline: serde_json::Value,
        saved: Option<oneshot::Sender<()>>,
    ) {
        if let Some(session) = &self.session_id {
            timeline["sessionId"] = json!(session);
        }
        self.queue_incident(IncidentJob::Capture {
            evidence,
            saved,
            time: epoch_us() / 1_000,
            timeline,
            session_id: self.session_id.clone(),
        });
    }

    pub(super) fn archive_recovery_result(&self, ticket: u64, event: RuntimeEvent) {
        self.queue_incident(IncidentJob::RecoveryResult {
            ticket,
            event: self.stamp(event),
        });
    }

    fn queue_incident(&self, job: IncidentJob) {
        if let Some(queue) = &self.incidents
            && queue.try_send(job).is_err()
        {
            self.emit(RuntimeEvent::new(
                "error",
                "自动诊断写入队列不可用",
                json!({"stage": "incidentArchive"}),
            ));
        }
    }

    pub fn emit(&self, event: RuntimeEvent) {
        let event = self.stamp(event);
        self.enqueue(LogEntry::Runtime(event.clone()));
        let _ = self.broadcast.send(event);
    }

    pub fn archive_timing(&self, timing: Box<TimingEvent>) {
        self.enqueue(LogEntry::Timing(timing));
    }

    fn enqueue(&self, entry: LogEntry) {
        if let Err(error) = self.archive.try_send(entry) {
            let _ = self.broadcast.send(RuntimeEvent::new(
                "error",
                format!("日志写入队列不可用 {error}"),
                serde_json::Value::Null,
            ));
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RuntimeEvent> {
        self.broadcast.subscribe()
    }

    pub(super) async fn export_logs(&self, diagnostics: PathBuf) -> Result<PathBuf, String> {
        let files = self.log_request(LogEntry::Snapshot).await?;
        if files.is_empty() {
            return Err("没有可导出的运行或性能日志。".into());
        }
        tokio::task::spawn_blocking(move || write_log_zip(&diagnostics.join("exports"), files))
            .await
            .map_err(|error| format!("导出日志任务中止。{error}"))?
            .map_err(|error| format!("导出日志失败。{error}"))
    }

    pub(super) async fn clear_logs(&self) -> Result<usize, String> {
        self.log_request(LogEntry::Clear).await
    }

    async fn log_request<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<io::Result<T>>) -> LogEntry,
    ) -> Result<T, String> {
        let (reply, response) = oneshot::channel();
        self.archive
            .send(command(reply))
            .await
            .map_err(|_| "日志写入服务已关闭。".to_owned())?;
        response
            .await
            .map_err(|_| "日志写入服务未回报结果。".to_owned())?
            .map_err(|error| format!("无法访问日志文件。{error}"))
    }
}

fn archive_incidents(
    platform: &PlatformStore,
    events: &EventSink,
    receiver: &mut mpsc::Receiver<IncidentJob>,
) {
    let mut pending = VecDeque::<RecoveryCapture>::new();
    while let Some(job) = receiver.blocking_recv() {
        let (mut notification, session_id) = match job {
            IncidentJob::Capture {
                evidence,
                saved,
                time,
                timeline,
                session_id,
            } => {
                let ticket = evidence.recovery_ticket();
                let result = platform.preferences().and_then(|prefs| {
                    let store = Store::new(prefs.diagnostic_path());
                    let record = evidence
                        .archive(&store, time, timeline)
                        .map_err(|error| format!("{error:#}"))?;
                    Ok((store, record))
                });
                let notification = match result {
                    Ok((store, record)) => {
                        if let Some(saved) = saved {
                            let _ = saved.send(());
                        }
                        if let (Some(session), Some(ticket)) = (&session_id, ticket) {
                            // The runner reports a result before requesting another recovery.
                            // Reconnecting or restarting cannot leave an unbounded waiter list.
                            pending.retain(|capture| {
                                capture.session_id != *session || capture.ticket != ticket
                            });
                            if pending.len() == 8 {
                                pending.pop_front();
                            }
                            pending.push_back(RecoveryCapture {
                                session_id: session.clone(),
                                ticket,
                                store,
                                id: record.id.clone(),
                                time,
                                occurrence: record.count,
                            });
                        }
                        RuntimeEvent::new(
                            "diagnostic",
                            if record.is_collection() && record.count == 1 {
                                format!("已保存采集样本 · {}", record.title)
                            } else if record.count == 1 {
                                format!("已自动留证 · {}", record.title)
                            } else {
                                format!("{} · 已出现 {} 次", record.title, record.count)
                            },
                            json!({"incidentId": record.id, "count": record.count}),
                        )
                    }
                    Err(error) => RuntimeEvent::new(
                        "error",
                        format!("自动诊断保存失败 {error}"),
                        json!({"stage": "incidentArchive"}),
                    ),
                };
                (notification, session_id)
            }
            IncidentJob::RecoveryResult { ticket, event } => {
                let Some(index) = pending.iter().position(|capture| {
                    capture.ticket == ticket
                        && Some(capture.session_id.as_str()) == event.session_id.as_deref()
                }) else {
                    continue;
                };
                let capture = pending.remove(index).expect("located recovery capture");
                let notification = match capture.store.record_recovery_result(
                    &capture.id,
                    capture.time,
                    capture.occurrence,
                    ticket,
                    &event,
                ) {
                    Ok(true) => RuntimeEvent::new(
                        "diagnostic",
                        format!("已补记恢复结果 · {}", event.detail),
                        json!({"incidentId": capture.id, "recoveryOutcome": event.detail}),
                    ),
                    Ok(false) => continue,
                    Err(error) => RuntimeEvent::new(
                        "error",
                        format!("保存诊断恢复结果失败 {error:#}"),
                        json!({"stage": "incidentArchive"}),
                    ),
                };
                (notification, event.session_id)
            }
        };
        notification.session_id = session_id;
        events.emit(notification);
    }
}

/// Take a consistent snapshot in the writer thread, then compress it elsewhere.
/// Each already-open file is read only up to the length it had at snapshot time.
fn snapshot_logs(directory: &Path) -> io::Result<Vec<LogSnapshot>> {
    let mut result = Vec::new();
    for name in LOG_NAMES {
        let path = directory.join(name);
        if let Some(meta) = log_metadata(&path)? {
            result.push(LogSnapshot {
                name,
                file: File::open(path)?,
                bytes: meta.len(),
            });
        }
    }
    Ok(result)
}

fn log_metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(Some(meta)),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("日志必须是普通文件 {}", path.display()),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn clear_logs(directory: &Path) -> io::Result<usize> {
    let mut paths = Vec::new();
    for name in LOG_NAMES {
        let path = directory.join(name);
        if log_metadata(&path)?.is_some() {
            paths.push(path);
        }
    }
    let mut removed = 0;
    for path in paths {
        match fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!(
                        "已清理 {removed} 个文件，无法删除 {}。{error}",
                        path.display()
                    ),
                ));
            }
        }
    }
    Ok(removed)
}

fn write_log_zip(directory: &Path, files: Vec<LogSnapshot>) -> anyhow::Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let prefix = format!("Sugar-logs-{}-", epoch_us() / 1_000);
    let mut staged = tempfile::Builder::new()
        .prefix(&prefix)
        .suffix(".partial")
        .tempfile_in(directory)?;
    let mut writer = ZipWriter::new(staged.as_file_mut());
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for log in files {
        writer.start_file(log.name, options)?;
        let copied = io::copy(&mut log.file.take(log.bytes), &mut writer)?;
        anyhow::ensure!(copied == log.bytes, "导出期间日志内容已被外部程序改动");
    }
    writer.finish()?.sync_all()?;
    let path = staged.path().with_extension("zip");
    staged.persist_noclobber(&path)?;
    Ok(path)
}

fn archive_events(
    directory: &Path,
    mut receiver: mpsc::Receiver<LogEntry>,
    diagnostics: broadcast::Sender<RuntimeEvent>,
) {
    if let Err(error) = fs::create_dir_all(directory) {
        let _ = diagnostics.send(RuntimeEvent::new(
            "error",
            format!("日志无法保存 {error}"),
            serde_json::Value::Null,
        ));
        return;
    }
    let mut runtime = RotatingJsonLog {
        path: directory.join("runtime.jsonl"),
        previous: directory.join("runtime.previous.jsonl"),
        max_bytes: RUNTIME_LOG_MAX_BYTES,
        writer: None,
    };
    let mut performance = RotatingJsonLog {
        path: directory.join("performance.jsonl"),
        previous: directory.join("performance.previous.jsonl"),
        max_bytes: PERF_LOG_MAX_BYTES,
        writer: None,
    };
    let mut runtime_available = true;
    let mut timing_available = true;
    while let Some(entry) = receiver.blocking_recv() {
        let event = match entry {
            LogEntry::Runtime(event) => event,
            LogEntry::Timing(timing) => {
                if timing_available && let Err(error) = performance.append(&timing) {
                    timing_available = false;
                    let _ = diagnostics.send(RuntimeEvent::new(
                        "error",
                        format!("性能日志无法保存 {error}"),
                        serde_json::Value::Null,
                    ));
                }
                continue;
            }
            LogEntry::Snapshot(reply) => {
                let _ = reply.send(snapshot_logs(directory));
                continue;
            }
            LogEntry::Clear(reply) => {
                runtime.writer = None;
                performance.writer = None;
                let result = clear_logs(directory);
                if result.is_ok() {
                    runtime_available = true;
                    timing_available = true;
                }
                let _ = reply.send(result);
                continue;
            }
        };
        if runtime_available && let Err(error) = runtime.append(&event) {
            runtime_available = false;
            let _ = diagnostics.send(RuntimeEvent::new(
                "error",
                format!("日志无法保存 {error}"),
                serde_json::Value::Null,
            ));
        }
    }
}

struct RotatingJsonLog {
    path: PathBuf,
    previous: PathBuf,
    max_bytes: u64,
    writer: Option<(BufWriter<File>, u64)>,
}

impl RotatingJsonLog {
    fn open(&self) -> io::Result<(BufWriter<File>, u64)> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        let size = file.metadata()?.len();
        Ok((BufWriter::new(file), size))
    }

    fn append(&mut self, value: &impl Serialize) -> io::Result<()> {
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        let length = line.len() as u64;
        let (mut writer, mut size) = match self.writer.take() {
            Some(open) => open,
            None => self.open()?,
        };
        if size != 0 && size.saturating_add(length) > self.max_bytes {
            drop(writer);
            fs::rename(&self.path, &self.previous)?;
            (writer, size) = self.open()?;
        }
        writer.write_all(&line)?;
        writer.flush()?;
        self.writer = Some((writer, size + length));
        Ok(())
    }
}

pub(super) fn encode_png(bytes: &[u8], [width, height]: [u32; 2]) -> ImageResult<Vec<u8>> {
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(bytes, width, height, ColorType::Rgba8.into())?;
    Ok(png)
}

pub(super) fn render_preview(sequence: u64, frame: RgbaFrame) -> Result<Preview, String> {
    let [width, height] = frame.source_size();
    let source = image::RgbaImage::from_raw(width, height, frame.bytes().to_vec())
        .ok_or_else(|| "原始画面尺寸无效".to_owned())?;
    let scale = (width.max(height) as f32 / 640.0).max(1.0);
    let width = ((width as f32 / scale).round() as u32).max(1);
    let height = ((height as f32 / scale).round() as u32).max(1);
    let thumb = imageops::resize(&source, width, height, imageops::FilterType::Triangle);
    let png = encode_png(&thumb, [width, height]).map_err(|error| error.to_string())?;
    Ok(Preview {
        sequence,
        width,
        height,
        data_url: format!("data:image/png;base64,{}", STANDARD.encode(png)),
    })
}

pub(super) fn save_capture(
    directory: &Path,
    snapshot: RuntimeSnapshot,
    frame: RgbaFrame,
    history: serde_json::Value,
    requested_at_us: u64,
) -> Result<SavedDiagnostic, String> {
    let saved_at_us = epoch_us();
    let saved_at = saved_at_us / 1_000;
    let png = encode_png(frame.bytes(), frame.source_size()).map_err(|error| error.to_string())?;
    let mut metadata = serde_json::to_value(&snapshot).map_err(|error| error.to_string())?;
    let captured_at_us = snapshot
        .frame_diagnostic
        .as_ref()
        .and_then(|diagnosis| diagnosis.timing.as_ref())
        .and_then(|timing| {
            timing
                .session_start_unix_us
                .checked_add(timing.capture_end_us)
        });
    let stale = captured_at_us.is_none_or(|capture| capture < requested_at_us);
    let frame_age_ms = captured_at_us.map(|capture| saved_at_us.saturating_sub(capture) / 1_000);
    metadata["schemaVersion"] = 4.into();
    metadata["savedAtUnixMs"] = saved_at.into();
    metadata["requestedAtUnixUs"] = requested_at_us.into();
    metadata["capturedAtUnixUs"] = json!(captured_at_us);
    metadata["frameAgeMs"] = json!(frame_age_ms);
    metadata["stale"] = stale.into();
    metadata["imageSha256"] = format!("{:x}", Sha256::digest(&png)).into();
    metadata["appVersion"] = env!("CARGO_PKG_VERSION").into();
    metadata["appCommit"] = json!(option_env!("SUGAR_APP_COMMIT"));
    metadata["timeline"] = history;
    if let Some(diagnosis) = &snapshot.frame_diagnostic {
        metadata["frameDiagnostic"] = super::diagnostics::frame_description(diagnosis);
    }
    let mut json = serde_json::to_vec_pretty(&metadata).map_err(|error| error.to_string())?;
    json.push(b'\n');
    fs::create_dir_all(directory).map_err(|error| {
        format!(
            "无法创建截图诊断目录 {}。请在本地资源中选择可用目录。{error}",
            directory.display()
        )
    })?;
    let index = SNAPSHOT_INDEX.fetch_add(1, Ordering::Relaxed);
    let stem = format!("frame-{saved_at}-{index}");
    let image = directory.join(format!("{stem}.png"));
    let diagnosis = directory.join(format!("{stem}.json"));
    write_new(&image, &png).map_err(|error| error.to_string())?;
    if let Err(error) = write_new(&diagnosis, &json) {
        // The generated image belongs to this pair and has not been shared.
        let _ = fs::remove_file(&image);
        return Err(error.to_string());
    }
    Ok(SavedDiagnostic {
        image,
        diagnosis,
        stale,
        frame_age_ms,
    })
}

fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new().create_new(true).write(true).open(path)?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod timing_tests {
    use super::*;
    use sugar_runner::FrameTiming;

    #[tokio::test]
    async fn collection_retries_the_same_scene_after_full_queue() {
        retry_collection(true).await;
    }

    #[tokio::test]
    async fn collection_retries_the_same_scene_after_write_error() {
        retry_collection(false).await;
    }

    async fn retry_collection(full_queue: bool) {
        use crate::runtime::collection::Sampler;
        use std::time::Duration;
        use sugar_core::{FrameSnapshot, PageId};
        use sugar_runner::Diagnosis;
        let temp = tempfile::tempdir().unwrap();
        let diagnostics = temp.path().join("samples");
        let platform = PlatformStore::open(temp.path().to_owned(), vec![], None, true).unwrap();
        let mut prefs = platform.preferences().unwrap();
        prefs.diagnostics_directory = Some(diagnostics.clone());
        platform.save(prefs).unwrap();
        let mut events = EventSink::new(temp.path().join("logs"))
            .with_incidents(Arc::new(platform))
            .for_session("one".into());
        let mut notices = events.subscribe();
        let original = events.incidents.clone();
        let (queue, _reader) = mpsc::channel(1);
        if full_queue {
            queue
                .try_send(IncidentJob::RecoveryResult {
                    ticket: 1,
                    event: RuntimeEvent::new("watchdog", "占满队列", json!({})),
                })
                .unwrap();
            events.incidents = Some(queue);
        } else {
            fs::create_dir_all(&diagnostics).unwrap();
            fs::write(diagnostics.join("automatic"), b"not a directory").unwrap();
        }
        let image = RgbaFrame::new(vec![100; sugar_vision::FRAME_BYTES]).unwrap();
        let observe = |samples: &mut Sampler, enabled, seq| {
            let view = Diagnosis {
                frame: FrameSnapshot::known(seq, PageId::Shop),
                source_size: [1280, 720],
                proof: None,
                missing: vec![],
                input_rotation: None,
                ocr_available: false,
                evidence: None,
                last_decision: None,
                transition: None,
                timing: None,
            };
            samples.observe(enabled, &view, &image)
        };
        let mut samples = Sampler::default();
        assert!(observe(&mut samples, true, 1).is_none());
        events.archive_sample(observe(&mut samples, true, 2).unwrap(), json!({}));
        let error = tokio::time::timeout(Duration::from_secs(3), notices.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(error.kind, "error");
        assert!(
            error
                .detail
                .contains(if full_queue { "队列" } else { "保存失败" }),
            "{}",
            error.detail
        );
        events.incidents = original;
        if !full_queue {
            fs::remove_file(diagnostics.join("automatic")).unwrap();
        }
        assert!(observe(&mut samples, true, 3).is_none());
        tokio::time::sleep(Duration::from_millis(650)).await;
        let retry =
            observe(&mut samples, true, 4).expect("same scene must be eligible after failure");
        events.archive_sample(retry, json!({}));
        assert!(observe(&mut samples, true, 5).is_none());
        let saved = tokio::time::timeout(Duration::from_secs(3), notices.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.kind, "diagnostic", "{}", saved.detail);
        assert_eq!(saved.data["count"], 1);
        assert!(observe(&mut samples, false, 6).is_none());
        assert!(observe(&mut samples, true, 7).is_none());
        assert!(observe(&mut samples, true, 8).is_none());
        let mut next = Sampler::default();
        let next_events = events.for_session("two".into());
        assert!(observe(&mut next, true, 1).is_none());
        next_events.archive_sample(observe(&mut next, true, 2).unwrap(), json!({}));
        let repeat = tokio::time::timeout(Duration::from_secs(3), notices.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(repeat.data["incidentId"], saved.data["incidentId"]);
        let description: serde_json::Value = serde_json::from_reader(
            File::open(
                diagnostics
                    .join("automatic")
                    .join(saved.data["incidentId"].as_str().unwrap())
                    .join("frame-01.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            description["sequence"], 4,
            "retain the first successful frame across reconnects"
        );
        let list = Store::new(diagnostics).list().unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0]["imageCount"], 1);
    }

    #[tokio::test]
    async fn recovery_results_follow_the_captured_occurrence_across_sessions() {
        use sugar_runner::DiagnosticIncident;

        let root = tempfile::tempdir().unwrap();
        let diagnostics = root.path().join("diagnostics");
        let platform = PlatformStore::open(root.path().to_owned(), vec![], None, true).unwrap();
        let mut prefs = platform.preferences().unwrap();
        prefs.diagnostics_directory = Some(diagnostics.clone());
        platform.save(prefs).unwrap();
        let events = EventSink::new(root.path().join("logs")).with_incidents(Arc::new(platform));
        let mut notifications = events.subscribe();
        let first = events.clone().for_session("first".into());
        let latest = events.clone().for_session("latest".into());
        let unrelated = events.for_session("unrelated".into());
        let request = || {
            Evidence::Scene(Arc::new(DiagnosticIncident {
                key: "startup stall".into(),
                title: "卡点已请求自动恢复".into(),
                details: json!({"kind": "recoveryRequested", "ticket": 2}),
                frames: Vec::new(),
            }))
        };
        let finished = |detail, succeeded| {
            RuntimeEvent::new(
                "watchdog",
                detail,
                json!({"ticket": "2", "succeeded": succeeded}),
            )
        };
        first.archive_incident(request(), json!({"capture": "first"}));
        latest.archive_incident(request(), json!({"capture": "latest"}));
        unrelated.archive_recovery_result(2, finished("wrong session", false));
        latest.archive_recovery_result(2, finished("恢复已提交", true));
        first.archive_recovery_result(2, finished("没有可用的自动恢复动作，已暂停", false));

        let id = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            let captured = notifications.recv().await.unwrap();
            assert_eq!(captured.session_id.as_deref(), Some("first"));
            assert_eq!(captured.data["count"], 1);
            let repeated = notifications.recv().await.unwrap();
            assert_eq!(repeated.session_id.as_deref(), Some("latest"));
            assert_eq!(repeated.data["count"], 2);
            let newest_result = notifications.recv().await.unwrap();
            assert_eq!(newest_result.session_id.as_deref(), Some("latest"));
            let oldest_result = notifications.recv().await.unwrap();
            assert_eq!(oldest_result.session_id.as_deref(), Some("first"));
            captured.data["incidentId"].as_str().unwrap().to_owned()
        })
        .await
        .unwrap();

        let store = Store::new(diagnostics);
        assert_eq!(store.list().unwrap()[0]["recoveryOutcome"], "恢复已提交");
        let file = File::open(store.export(&id).unwrap()).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_reader(archive.by_name("manifest.json").unwrap()).unwrap();
        assert_eq!(manifest["firstRecoveryResult"]["sessionId"], "first");
        assert_eq!(manifest["firstRecoveryResult"]["data"]["succeeded"], false);
        assert_eq!(manifest["lastRecoveryResult"]["sessionId"], "latest");
        assert_eq!(manifest["lastRecoveryResult"]["data"]["succeeded"], true);
        let timeline: serde_json::Value =
            serde_json::from_reader(archive.by_name("timeline.json").unwrap()).unwrap();
        assert_eq!(timeline["capture"], "first");
    }

    #[tokio::test]
    async fn export_and_clear_keep_retained_logs_and_unrelated_saved_evidence_separate() {
        let root = tempfile::tempdir().unwrap();
        let logs = root.path().join("logs");
        let diagnostics = root.path().join("diagnostics");
        fs::create_dir(&logs).unwrap();
        fs::create_dir(&diagnostics).unwrap();
        for name in LOG_NAMES {
            fs::write(logs.join(name), format!("{name}\n")).unwrap();
        }
        fs::write(logs.join("unrelated.json"), b"untouched").unwrap();
        fs::write(diagnostics.join("frame.png"), b"original screenshot").unwrap();
        let events = EventSink::new(logs.clone());
        events.emit(RuntimeEvent::new("status", "before export", json!({})));
        let zip = events.export_logs(diagnostics.clone()).await.unwrap();
        assert!(zip.starts_with(diagnostics.join("exports")));
        let mut archive = zip::ZipArchive::new(File::open(&zip).unwrap()).unwrap();
        assert_eq!(archive.len(), LOG_NAMES.len());
        for name in LOG_NAMES {
            let mut content = String::new();
            archive
                .by_name(name)
                .unwrap()
                .read_to_string(&mut content)
                .unwrap();
            assert!(content.starts_with(name));
            assert_eq!(content.contains("before export"), name == "runtime.jsonl");
        }
        assert_eq!(events.clear_logs().await.unwrap(), 4);
        assert_eq!(events.clear_logs().await.unwrap(), 0);
        assert!(LOG_NAMES.iter().all(|name| !logs.join(name).exists()));
        assert!(zip.is_file());
        assert!(diagnostics.join("frame.png").is_file());
        assert!(logs.join("unrelated.json").is_file());
        events.emit(RuntimeEvent::new("status", "after clear", json!({})));
        // A queued snapshot waits for the new event to reach the same writer.
        let _files = events.log_request(LogEntry::Snapshot).await.unwrap();
        let fresh = fs::read_to_string(logs.join("runtime.jsonl")).unwrap();
        assert!(fresh.contains("after clear"));
        assert!(!fresh.contains("before export"));
    }

    #[test]
    fn export_uses_snapshot_length_and_clear_refuses_a_directory_masquerading_as_log() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        fs::create_dir(&logs).unwrap();
        let current = logs.join("runtime.jsonl");
        fs::write(&current, "previous line\n").unwrap();
        let snapshot = snapshot_logs(&logs).unwrap();
        let mut writer = OpenOptions::new().append(true).open(&current).unwrap();
        writer.write_all(b"new line\n").unwrap();
        drop(writer);
        fs::rename(&current, logs.join("runtime.previous.jsonl")).unwrap();
        fs::write(&current, "next rotation\n").unwrap();
        let exported = write_log_zip(&dir.path().join("exports"), snapshot).unwrap();
        let mut archive = zip::ZipArchive::new(File::open(exported).unwrap()).unwrap();
        let mut contents = String::new();
        archive
            .by_name("runtime.jsonl")
            .unwrap()
            .read_to_string(&mut contents)
            .unwrap();
        assert_eq!(contents, "previous line\n");
        fs::create_dir(logs.join("performance.jsonl")).unwrap();
        assert_eq!(
            clear_logs(&logs).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(current.is_file());
        assert!(logs.join("performance.jsonl").is_dir());
    }

    #[tokio::test]
    async fn runtime_log_rotates_without_losing_current_events_or_creating_more_backups() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("runtime.jsonl");
        let previous = dir.path().join("runtime.previous.jsonl");
        fs::write(&previous, "previous rotation").unwrap();
        File::create(&current)
            .unwrap()
            .set_len(RUNTIME_LOG_MAX_BYTES)
            .unwrap();
        let events = EventSink::new(dir.path().to_owned());
        let mut ui = events.subscribe();
        events.emit(RuntimeEvent::new("status", "new event", json!({})));
        assert_eq!(ui.recv().await.unwrap().detail, "new event");
        drop(events);
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if fs::read_to_string(&current).is_ok_and(|data| data.contains("new event")) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let data: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(current).unwrap()).unwrap();
        assert_eq!(data["detail"], "new event");
        assert_eq!(fs::metadata(previous).unwrap().len(), RUNTIME_LOG_MAX_BYTES);
    }

    #[tokio::test]
    async fn performance_log_rotates_and_never_enters_console_events() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("performance.jsonl");
        let previous = dir.path().join("performance.previous.jsonl");
        fs::write(&previous, "previous rotation").unwrap();
        File::create(&current)
            .unwrap()
            .set_len(PERF_LOG_MAX_BYTES)
            .unwrap();
        let events = EventSink::new(dir.path().to_owned());
        let mut ui = events.subscribe();
        events.archive_timing(Box::new(TimingEvent::Frame(FrameTiming {
            sequence: Some(7),
            outcome: "observed",
            ..FrameTiming::default()
        })));
        events.emit(RuntimeEvent::new("status", "ordinary event", json!({})));
        assert_eq!(ui.recv().await.unwrap().kind, "status");
        drop(events);
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if fs::read_to_string(dir.path().join("runtime.jsonl"))
                    .is_ok_and(|data| data.contains("ordinary event"))
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let data: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(current).unwrap()).unwrap();
        assert_eq!(data["kind"], "frame");
        assert_eq!(data["sequence"], 7);
        assert_eq!(fs::metadata(previous).unwrap().len(), PERF_LOG_MAX_BYTES);
        assert!(ui.try_recv().is_err());
    }
}
