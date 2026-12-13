// Local PNG/WebP bytes only. The preview command has no runtime/session input.
import { appendAttribution, cardIdentity, renderVitals, tacticalReadings } from "./battle.js";

const id = name => document.getElementById(name);

// The planner returns an aim point even for cards which never require a tap
// on an enemy. Only a resolved card identity can authorize a directed arrow.
function cardHint({ move, width, height, enemyCount, reason, hand }, scope) {
  if (!move) return { text: reason };
  const inside = (point) => Array.isArray(point) && point.length === 2 &&
    point.every(Number.isInteger) && point[0] >= 0 && point[0] < width && point[1] >= 0 && point[1] < height;
  if (!inside(move.from) || !hand.some(card => card.slot === move.slot)) {
    return { text: "没看清手牌，请换一张我方回合的原图。" };
  }
  const { from, to, enemy, count, budget } = move;
  const plan = Number.isInteger(count) && Number.isInteger(budget)
    ? `本手可打 ${count} 张，共 ${budget} 点。` : "";
  const explanation = move.tacticReason ? move.tacticReason + "。" : "";
  const mark = (instruction, target) => ({ from, to: target, text: explanation + plan + instruction });
  switch (scope) {
    case "无需指定目标": return mark("把圈中的牌拖入战场。");
    case "全体敌人": return mark("拖入战场，作用于全体敌人。");
    case "自动选敌": return mark("拖入战场，由游戏自动选敌。");
    case "指定敌人":
    case "指定敌人并溅射": {
      if (!inside(to) || !Number.isInteger(enemy) || !(enemy >= 1 && enemy <= enemyCount)) {
        return mark("没看清敌人的位置，请按牌面提示手动选敌。");
      }
      const splash = scope === "指定敌人并溅射" ? "，附带溅射" : "";
      return mark(`拖向左起第 ${enemy} 个敌人${splash}。`, to);
    }
    default: return mark("没看清目标范围，按牌面提示选目标。");
  }
}

function overlay(canvas, image, { from, to, text }, cards) {
  canvas.width = image.naturalWidth;
  canvas.height = image.naturalHeight;
  const pen = canvas.getContext('2d');
  pen.drawImage(image, 0, 0);
  // Portrait markers use picture coordinates, including for rotated captures.
  // Keep them distinct from the solid gesture and underneath its arrow.
  const marked = [];
  pen.save();
  pen.setLineDash([10, 7]);
  for (const [slot, { marker }] of cards) {
    if (!marker) continue;
    marked.push(slot);
    pen.beginPath();
    pen.arc(...marker, 26, 0, 2*Math.PI);
    for (const [width, color] of [[7, "#173249"],[4, "#c3ecff"]]) {
      pen.strokeStyle = color;
      pen.lineWidth = width;
      pen.stroke();
    }
  }
  pen.restore();
  canvas.title = marked.length ? "虚线圈为第 " + marked.join("、") + " 张旁的角色标记，与牌表归属分别核对。" : "";
  canvas.setAttribute("aria-label", [text, canvas.title].filter(Boolean).join(" "));
  if (!from) return;
  const [x, y] = from;
  pen.save();
  pen.lineCap = "round";
  pen.lineJoin = "round";
  pen.beginPath();
  pen.arc(x, y, 25, 0, 2*Math.PI);
  if (to) {
    const [tx, ty] = to;
    const a = Math.atan2(ty-y,tx-x);
    pen.moveTo(x+28*Math.cos(a), y+28*Math.sin(a));
    pen.lineTo(tx, ty);
    pen.lineTo(tx-23*Math.cos(a+0.6), ty-23*Math.sin(a+0.6));
    pen.moveTo(tx,ty);
    pen.lineTo(tx-23*Math.cos(a-0.6), ty-23*Math.sin(a-0.6));
  }
  for (const [width, color] of [[12, "#163650"],[6, "#e6ffb3"]]) {
    pen.strokeStyle = color;
    pen.lineWidth = width;
    pen.stroke();
  }
  pen.restore();
}

function showReadings(facts, report) {
  const readings = [[
    report.ap != null ? "行动点 " + report.ap : null,
    report.handCount != null ? "手牌 " + report.handCount : null,
    report.enemyCount ? "已定位 " + report.enemyCount + " 敌" : null,
    report.manualLock ? "仅可手动" : report.auto != null ? "自律" + (report.auto ? "已开" : "已关") : null,
  ].filter(Boolean).join(" · ")];
  readings.push(...tacticalReadings(report, report.skills));
  facts.replaceChildren(...readings.filter(Boolean).map(text => {
    const line = document.createElement("span");
    line.textContent = text;
    if (text.startsWith("敌方行动")) line.title = "从左到右排列。— 表示未读清或无限。";
    if (text.startsWith("EP ")) line.title = "仅提示亮起的位置，EGO 需手动释放。";
    return line;
  }));
}

// Only diagnostic frame names carry a capture clock. File modification times
// may reflect a chat download, so other filenames use a clearly labelled clock.
function orderedImages(files) {
  if (files.length > 16) throw new Error("一次最多复盘 16 张，请按时间分段选择。");
  let bytes = 0;
  const photos = files.map((file) => {
    if (!file.size || file.size > 6 * 1024 * 1024 || !["image/png", "image/webp"].includes(file.type)) {
      throw new Error(file.name + " 无法使用。请选择 6 MB 内的 PNG 或 WebP 原图。");
    }
    bytes += file.size;
    const stamp = /^frame-(\d{13})(?:[-_.]|$)/i.exec(file.name);
    return { file, stamp: stamp ? Number(stamp[1]) : null };
  });
  if (bytes > 24 * 1024 * 1024) throw new Error("所选图片合计超过 24 MB，请分段查看。");
  const timed = photos.every(photo => photo.stamp != null);
  photos.sort((a,b) => timed ? a.stamp - b.stamp : a.file.name.localeCompare(b.file.name, "zh-CN", { numeric: true }));
  photos.forEach((photo,index) => {
    photo.atMs = timed ? photo.stamp - photos[0].stamp : 300 * index;
    if (index && photo.atMs === photos[index-1].atMs) throw new Error("同组有两张截图时间相同，请移除重复帧。");
    if (photo.atMs > 600_000) throw new Error("同组截图跨度超过 10 分钟，请分段选择。");
  });
  return { photos, timed };
}

function dataUrl(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error(file.name + " 读取失败，请重新选择。"));
    reader.onload = () => resolve(reader.result);
    reader.readAsDataURL(file);
  });
}

function drawHand(hand, report, choiceIndex, cards) {
  hand.replaceChildren(...report.hand.map(card => {
    const row = document.createElement("li");
    if (choiceIndex === card.slot) row.className = "trial-selected";
    const identity = cards.get(card.slot) ?? cardIdentity(card, report.width, report.height);
    const { name, targetScope, evidence } = identity;
    const slot = document.createElement("span");
    const label = document.createElement("span");
    const cost = document.createElement("span");
    slot.textContent = "#" + card.slot + " ";
    label.textContent = name || card.kind || "未识别";
    cost.textContent = " " + (card.cost ?? "?") + " 费";
    row.title = [slot.textContent.trim(), name, card.kind, cost.textContent.trim(),
      card.tactic, evidence, targetScope].filter(Boolean).join(" · ");
    row.setAttribute("aria-label", row.title);
    row.append(slot, label, cost);
    appendAttribution(row, identity);
    return row;
  }));
  const selected = hand.querySelector(".trial-selected");
  hand.scrollTop = selected ? selected.offsetTop - (hand.clientHeight - selected.clientHeight) / 2 : 0;
}

function showTrace(frames, photos, at) {
  const report = frames[at], { trace } = report;
  const prior = trace.source ? frames[trace.source-1] : frames[at-1];
  const delta = [];
  if (prior && !["reset", "break", "stopped"].includes(trace.kind)) {
    for (const [key,label] of [["handCount","手牌"], ["ap","行动点"]]) {
      if (prior[key] != null && report[key] != null && prior[key] !== report[key]) {
        delta.push(label+" "+prior[key]+" → "+report[key]);
      }
    }
    if (prior.auto != null && report.auto != null && prior.auto !== report.auto) {
      delta.push(report.auto ? "自律开启" : "自律关闭");
    }
  }
  id("trial-step").textContent = "第 "+(at+1)+" / "+frames.length+" 帧　+"+(report.atMs/1000).toFixed(3)+" 秒";
  id("trial-filename").textContent = photos[at].file.name;
  const back = id("trial-source");
  back.hidden = !trace.source;
  back.textContent = trace.source ? "回看第 "+trace.source+" 帧" : "";
  const title = id("trial-verdict");
  title.dataset.kind = trace.kind;
  title.textContent = (trace.kind === "play" || trace.kind === "action" ? "模拟操作 · " : "") + trace.title;
  id("trial-feedback").textContent = [delta.join(" · "), trace.reason].filter(Boolean).join("　");
  id("trial-previous").disabled = at === 0;
  id("trial-next").disabled = at === frames.length-1;
  const track = id("trial-track");
  if (track.childElementCount !== frames.length) {
    track.replaceChildren(...frames.map((_,index) => {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = index+1;
      return button;
    }));
  }
  frames.forEach((frame, i) => {
    const tick = track.children[i];
    tick.dataset.kind = frame.trace.kind;
    tick.setAttribute("aria-current", i === at ? "step" : "false");
    tick.title = photos[i].file.name + " · " + frame.trace.title;
    tick.setAttribute("aria-label", "第 " + (i+1) + " 帧 · " + frame.trace.title);
  });
}

export function bindPreview(invoke) {
  const dialog = id("battle-preview");
  const file = id("trial-file"), canvas = id("trial-canvas");
  const priority = id("trial-priority"), target = id("trial-target");
  const action = id("trial-choice"), facts = id("trial-facts"), reason = id("trial-reason");
  const hand = id("trial-hand"), scope = id("trial-scope");
  const kicker = id("trial-kicker");
  const cache = new Map();
  let generation = 0;
  let photos = [], frames = [], at = 0;
  let visible = null;

  function busy(value) {
    priority.disabled = target.disabled = id("trial-another").disabled = id("trial-choose").disabled = value;
    id("trial-controls").inert = id("trial-trace").inert = value;
    dialog.setAttribute("aria-busy", String(value));
  }
  function reset() {
    generation++;
    photos = [];
    frames = [];
    at = 0;
    visible = null;
    cache.clear();
    file.value = "";
    canvas.width = canvas.height = 0;
    canvas.title = "";
    canvas.removeAttribute("aria-label");
    canvas.hidden = true;
    id("trial-empty").hidden = false;
    id("trial-another").hidden = true;
    dialog.classList.remove("trial-sequence");
    id("trial-title").textContent = "离线看牌";
    id("trial-track").replaceChildren();
    id("trial-filename").textContent = "";
    hand.replaceChildren();
    facts.textContent = "";
    renderVitals(id("trial-vitals"), null);
    kicker.hidden = true;
    kicker.textContent = "";
    action.textContent = "出牌建议";
    scope.hidden = true;
    scope.textContent = "";
    scope.title = "";
    reason.textContent = "";
    busy(false);
  }
  function failed(error) {
    reset();
    action.textContent = "暂时无法看牌";
    reason.textContent = error?.message || String(error);
  }

  async function display(index, job) {
    const photo = photos[index], report = frames[index];
    // Keep only one decoded image, including when revisiting the same frame.
    const picture = visible?.index === index ? visible.picture : new Image();
    if (picture !== visible?.picture) {
      picture.src = photo.url;
      try {
        await picture.decode();
      } catch {
        throw new Error(photo.file.name + " 无法显示，请选择完整的 PNG 或 WebP 原图。");
      }
      if (generation !== job || !dialog.open) return;
      visible = { index, picture };
    }
    at = index;
    const series = frames.length > 1;
    const choice = photo.cards.get(report.move?.slot);
    const hint = cardHint(report, choice?.targetScope);
    const playing = report.trace?.kind === "play" && report.trace.slot === report.move?.slot;
    const mark = !series || playing;
    // A single-frame recommendation is still useful while awaiting feedback,
    // but only an emitted play can place an arrow over a frame in the timeline.
    overlay(canvas, picture, mark ? hint : {text: report.trace.title}, photo.cards);
    canvas.hidden = false;
    id("trial-empty").hidden = true;
    id("trial-another").hidden = false;
    id("trial-another").textContent = series ? "换一组" : "换一张";
    dialog.classList.toggle("trial-sequence", series);
    id("trial-title").textContent = series ? "战斗回放" : "离线看牌";
    if (series) showTrace(frames, photos, at);
    showReadings(facts, report);
    renderVitals(id("trial-vitals"), report);
    const selected = report.hand.find(card => card.slot === report.move?.slot);
    const tactic = priority.value === "tactical" && report.move
      ? selected?.tactic || (report.hand.some(card => card.tactic) ? "已识别卡牌效果" : "效果没看清，按均衡出牌") : "";
    kicker.textContent = [series ? "当前截图" : "", tactic].filter(Boolean).join(" · ");
    kicker.hidden = !kicker.textContent;
    action.textContent = report.title;
    scope.textContent = hint.from && choice?.targetScope || "";
    scope.hidden = !scope.textContent;
    scope.title = scope.hidden ? "" : choice.name + " · 牌面目标范围，仅供离线参考";
    reason.textContent = mark || !hint.from ? hint.text : "";
    drawHand(hand, report, hint.from && report.move.slot, photo.cards);
  }

  async function refresh() {
    if (!photos.length) return;
    const job = ++generation;
    const key = priority.value + "/" + target.value;
    busy(true);
    action.textContent = photos.length > 1 ? "正在回放…" : "正在看牌…";
    scope.hidden = true;
    try {
      let reports = cache.get(key);
      if (!reports) {
        const common = { priority: priority.value, target: target.value,
          readNames: photos[0].cards == null || priority.value === "tactical" };
        const encode = photo => photo.url.slice(photo.url.indexOf(",")+1);
        if (photos.length === 1) {
          reports = [await invoke("battle_preview", { ...common, image: encode(photos[0]) })];
        } else {
          const images = photos.map(photo => ({ image: encode(photo), atMs: photo.atMs }));
          reports = (await invoke("battle_replay", { ...common, images })).frames;
        }
        if (generation !== job || !dialog.open) return;
        if (reports?.length !== photos.length) throw new Error("复盘结果与截图数量不符，请重新选择。");
        // Identities belong to a single, immutable picture, not to its slot
        // on a later frame. Also retain empty recognition results per picture.
        reports.forEach((report,index) => {
          photos[index].cards ??= new Map(report.hand.map(card => {
            const identity = cardIdentity(card, report.width, report.height);
            return [card.slot, { ...identity, targetScope: identity.name && card.targetScope }];
          }));
        });
        cache.set(key, reports);
      }
      frames = reports;
      await display(at, job);
    } catch (error) {
      if (generation === job) failed(error);
    } finally {
      if (generation === job) busy(false);
    }
  }

  async function go(index) {
    if (index < 0 || index >= frames.length || index === at || priority.disabled) return;
    const job = ++generation;
    try {
      await display(index, job);
    } catch (error) {
      if (generation === job) failed(error);
    }
  }
  id("trial-previous").addEventListener("click", () => go(at-1));
  id("trial-next").addEventListener("click", () => go(at+1));
  id("trial-source").addEventListener("click", () => go((frames[at]?.trace?.source ?? 0)-1));
  id("trial-track").addEventListener("click", event => {
    go(Array.from(event.currentTarget.children).indexOf(event.target));
  });
  dialog.addEventListener("keydown", event => {
    if (frames.length < 2 || event.target.closest("select,input") || event.altKey || event.ctrlKey || event.metaKey) return;
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    go(at + (event.key === "ArrowRight" ? 1 : -1));
  });
  id("battle-preview-open").addEventListener("click", () => {
    reset();
    priority.value = "balanced";
    target.value = "center";
    priorityHint();
    dialog.showModal();
  });
  dialog.addEventListener("close", reset);
  id("trial-close").addEventListener("click", () => dialog.close());
  for (const name of ["trial-choose","trial-another"]) {
    id(name).addEventListener("click", () => file.click());
  }
  function priorityHint() {
    priority.title = priority.value === "tactical" ? "看不清牌名时按均衡出牌。" : "";
    if (!photos.length) {
      reason.textContent = priority.title || "";
    }
  }
  priority.addEventListener("change", () => { priorityHint(); void refresh(); });
  target.addEventListener("change", refresh);
  file.addEventListener("change", async () => {
    const files = Array.from(file.files);
    if (!files.length) return;
    reset();
    const job = ++generation;
    busy(true);
    try {
      const batch = orderedImages(files);
      id("trial-clock").textContent = batch.timed ? "按截图时间" : "按文件名 · 模拟间隔 300 毫秒";
      for (const [index,photo] of batch.photos.entries()) {
        action.textContent = "正在读取 " + (index+1) + " / " + files.length;
        photo.url = await dataUrl(photo.file);
        if (generation !== job || !dialog.open) return;
      }
      photos = batch.photos;
      await refresh();
    } catch (error) {
      if (generation === job) failed(error);
    }
  });
}
