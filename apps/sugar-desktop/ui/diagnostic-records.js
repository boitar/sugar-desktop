export function bindDiagnosticRecords({ invoke, errorText, prepareLogClear, announce }) {
  const byId = (id) => document.getElementById(id);
  const dialog = byId("diagnostic-records");
  const list = byId("diagnostic-list");
  const listStatus = byId("diagnostic-list-status");
  const layout = byId("diagnostic-layout");
  const image = byId("diagnostic-image");
  const imageStatus = byId("diagnostic-image-status");
  const frameControls = byId("diagnostic-frame-controls");
  const previous = byId("diagnostic-previous");
  const next = byId("diagnostic-next");
  const exportButton = byId("diagnostic-export");
  const exportStatus = byId("diagnostic-export-status");
  const path = byId("diagnostic-path");
  const copyButton = byId("copy-diagnostic-path");
  const logExport = byId("log-export");
  const logClear = byId("log-clear");
  const confirmClear = byId("log-clear-dialog");
  const samples = byId("scope-collection");
  const category = byId("collection-category");
  const toggle = byId("collection-toggle");
  const time = new Intl.DateTimeFormat("zh-CN", { timeStyle: "medium", dateStyle: "short", hour12: false });
  const timestamp = (value) => Number.isFinite(value) && value > 0 && value <= 8.64e15 ? time.format(value) : "—";
  let entries = [];
  let records = [];
  let currentId;
  let index = 0;
  let request = 0;
  let timer;
  let loading = false;
  let refreshPending = false;
  let working = false;
  let settingCollection = false;

  function feedback(message, file = "", error = false) {
    byId("diagnostic-result").textContent = message;
    path.textContent = file;
    copyButton.hidden = !file;
    copyButton.textContent = "复制路径";
    exportStatus.hidden = false;
    if (dialog.open) exportStatus.scrollIntoView({ block: "nearest" });
    else announce([message, file].filter(Boolean).join(" "), error);
  }

  async function runFileAction(command, args) {
    if (working) return;
    const clearScreenLog = command === "runtime_log_clear" ? prepareLogClear() : null;
    working = true;
    logExport.disabled = logClear.disabled = exportButton.disabled = true;
    feedback(clearScreenLog ? "正在清理日志…" : "正在导出…");
    try {
      const result = await invoke(command, args);
      if (clearScreenLog) {
        clearScreenLog();
        feedback(result.removedFiles ? `已清理 ${result.removedFiles} 个日志文件。` : "没有需要清理的日志文件。");
      } else {
        feedback("已导出到", result.path);
      }
    } catch (error) {
      feedback((clearScreenLog ? "清理失败。" : "导出失败。") + errorText(error), "", true);
    } finally {
      working = false;
      logExport.disabled = logClear.disabled = exportButton.disabled = false;
    }
  }

  async function syncCollection(enabled) {
    if (settingCollection) return;
    settingCollection = true;
    toggle.disabled = true;
    try {
      const state = enabled == null
        ? await invoke("runtime_collection_status")
        : await invoke("runtime_collection_set", { enabled });
      toggle.setAttribute("aria-checked", String(state.enabled));
      toggle.textContent = state.enabled ? "暂停采集" : "开启采集";
      toggle.disabled = false;
    } catch (error) {
      feedback("采集状态未更新，请刷新后重试。" + errorText(error), "", true);
    } finally {
      settingCollection = false;
    }
  }

  async function showFrame(record) {
    const expectedRequest = ++request;
    image.removeAttribute("src");
    image.hidden = true;
    imageStatus.hidden = false;
    frameControls.hidden = record.imageCount < 2;
    previous.disabled = index === 0;
    next.disabled = index + 1 >= record.imageCount;
    byId("diagnostic-image-number").textContent = `${index + 1} / ${record.imageCount}`;
    imageStatus.textContent = record.imageCount ? "正在读取截图…" : "这条记录只有运行日志。";
    if (!record.imageCount) return;
    try {
      const frame = await invoke("runtime_diagnostic_preview", { id: record.id, index });
      if (!dialog.open || expectedRequest !== request) return;
      if (!/^data:image\/png;base64,[a-zA-Z0-9+/=]+$/.test(frame?.image || "")) {
        throw new Error("无法读取诊断截图。");
      }
      image.src = frame.image;
      image.hidden = false;
      imageStatus.hidden = true;
    } catch (error) {
      if (dialog.open && expectedRequest === request) imageStatus.textContent = errorText(error);
    }
  }

  function select(record, loadFrame) {
    currentId = record.id;
    for (const button of list.querySelectorAll("button")) {
      if (button.dataset.id === currentId) button.setAttribute("aria-current", "true");
      else button.removeAttribute("aria-current");
    }
    byId("diagnostic-case-title").textContent = record.title;
    const recovery = record.recoveryOutcome ? ` · 最近恢复 · ${record.recoveryOutcome}` : "";
    byId("diagnostic-case-meta").textContent = `出现 ${record.count} 次 · 首次 ${timestamp(record.firstAt)} · 最近 ${timestamp(record.lastAt)}${recovery}`;
    exportButton.disabled = working;
    if (loadFrame) {
      index = 0;
      void showFrame(record);
    }
  }

  function visibleRecords() {
    if (!samples.checked) return entries.filter((record) => record.kind !== "collection");
    const collected = entries.filter((record) => record.kind === "collection");
    const kind = (record) => record.category || "其他";
    const options = [...new Set(collected.map(kind))].sort();
    const previous = category.value;
    category.replaceChildren(new Option("全部类别", ""), ...options.map((value) => new Option(value, value)));
    if (options.includes(previous)) category.value = previous;
    category.disabled = options.length === 0;
    const filtered = category.value ? collected.filter((record) => kind(record) === category.value) : collected;
    const pages = new Set(filtered.map((record) => record.pageId).filter(Number.isInteger));
    byId("collection-coverage").textContent = `共 ${filtered.length} 份 · 覆盖 ${pages.size} 个页面`;
    return filtered;
  }

  function renderRecords(retryFrame = false) {
    const old = records.find((record) => record.id === currentId);
    records = visibleRecords();
    const focusId = list.contains(document.activeElement) ? document.activeElement.dataset.id : null;
    const buttons = records.map((record) => {
      const item = document.createElement("li");
      const button = document.createElement("button");
      const title = document.createElement("strong");
      const meta = document.createElement("span");
      button.type = "button";
      button.dataset.id = record.id;
      title.textContent = record.title;
      if (samples.checked) {
        const label = document.createElement("span");
        label.textContent = [record.category || "其他", record.pageId == null ? "" : `第 ${record.pageId} 页`].filter(Boolean).join(" · ");
        button.append(label);
      }
      meta.textContent = `${record.count} 次 · ${timestamp(record.lastAt)}`;
      button.append(title, meta);
      button.addEventListener("click", () => select(record, currentId !== record.id));
      item.append(button);
      return item;
    });
    list.replaceChildren(...buttons);
    layout.hidden = !records.length;
    listStatus.hidden = !!records.length;
    if (!records.length) {
      currentId = undefined;
      ++request;
      image.removeAttribute("src");
      image.hidden = true;
      listStatus.textContent = samples.checked ? "暂无采集样本。" : "暂无自动诊断记录。";
      return;
    }
    const record = records.find((entry) => entry.id === currentId) || records[0];
    select(record, currentId !== record.id || old?.imageCount !== record.imageCount || (retryFrame && image.hidden && record.imageCount > 0));
    if (focusId) [...list.querySelectorAll("button")].find((button) => button.dataset.id === focusId)?.focus({ preventScroll: true });
  }

  async function refresh(retryFrame = false) {
    if (!dialog.open) return;
    if (loading) {
      refreshPending = true;
      return;
    }
    loading = true;
    if (!records.length) listStatus.textContent = "正在读取诊断记录…";
    try {
      const updated = await invoke("runtime_diagnostic_list");
      if (!dialog.open) return;
      entries = updated;
      renderRecords(retryFrame);
    } catch (error) {
      if (dialog.open) {
        listStatus.hidden = false;
        listStatus.textContent = `读取诊断记录失败。${errorText(error)}`;
      }
    } finally {
      loading = false;
      if (refreshPending) {
        refreshPending = false;
        scheduleRefresh();
      }
    }
  }

  function scheduleRefresh() {
    if (!dialog.open || timer !== undefined) return;
    timer = window.setTimeout(() => {
      timer = undefined;
      void refresh();
    }, 250);
  }

  function changeFrame(delta) {
    const record = records.find((entry) => entry.id === currentId);
    if (!record || index + delta < 0 || index + delta >= record.imageCount) return;
    index += delta;
    void showFrame(record);
  }

  byId("open-diagnostic-records").addEventListener("click", () => {
    if (!dialog.open) {
      dialog.showModal();
      void refresh();
      if (samples.checked) void syncCollection();
    }
  });
  byId("diagnostic-refresh").addEventListener("click", () => {
    void refresh(true);
    if (samples.checked) void syncCollection();
  });
  byId("diagnostic-scope").addEventListener("change", () => {
    byId("collection-tools").hidden = byId("collection-note").hidden = !samples.checked;
    exportButton.textContent = samples.checked ? "导出这份样本" : "导出这次诊断";
    image.alt = samples.checked ? "采集原图" : "故障诊断原图";
    list.setAttribute("aria-label", samples.checked ? "采集样本列表" : "自动留证记录");
    if (samples.checked) void syncCollection();
    renderRecords();
  });
  category.addEventListener("change", () => renderRecords());
  toggle.addEventListener("click", () => void syncCollection(toggle.getAttribute("aria-checked") !== "true"));
  dialog.addEventListener("close", () => {
    ++request;
    currentId = undefined;
    image.removeAttribute("src");
    image.hidden = true;
    if (!working) exportStatus.hidden = true;
  });
  previous.addEventListener("click", () => changeFrame(-1));
  next.addEventListener("click", () => changeFrame(1));
  exportButton.addEventListener("click", () => {
    if (currentId) void runFileAction("runtime_diagnostic_export", { id: currentId });
  });
  logExport.addEventListener("click", () => void runFileAction("runtime_log_export"));
  logClear.addEventListener("click", () => confirmClear.showModal());
  byId("log-clear-confirm").addEventListener("click", () => {
    if (!confirmClear.open) return;
    confirmClear.close();
    void runFileAction("runtime_log_clear");
  });
  copyButton.addEventListener("click", async () => {
    const file = path.textContent;
    try {
      await navigator.clipboard.writeText(file);
      if (path.textContent === file) copyButton.textContent = "已复制";
    } catch {
      if (!dialog.open || path.textContent !== file) return;
      window.getSelection().selectAllChildren(path);
      copyButton.textContent = "请按 Ctrl+C 复制";
    }
  });
  return scheduleRefresh;
}
