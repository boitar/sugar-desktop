import { goalProgress } from "./plan.js";
import { getLocale, tName } from "./locale.js";

const byId = (id) => document.getElementById(id);
const pageSize = 10;
const percent = new Intl.NumberFormat("zh-CN", { style: "percent", maximumFractionDigits: 1 });
const startedAt = new Intl.DateTimeFormat("zh-CN", { dateStyle: "short", timeStyle: "short" });
const results = {
  completed: "通关",
  goalReached: "达标结束",
  failed: "失败",
  restarted: "重开",
  abandoned: "提前退出",
  stopped: "已停止",
  unverified: "未核实",
};
const storageLabels = { qualified: "达标留档", kept: "已保留", discarded: "未留档" };
const outcomes = { qualified: "达标留档", kept: "其他通关", abandoned: "提前退出", restarted: "重开", failed: "失败", other: "其他" };
function outcome(row) {
  if (row.result === "completed") return row.missingGroups === 0 ? "qualified" : "kept";
  return Object.hasOwn(outcomes, row.result) ? row.result : "other";
}

function storageLabel(round) {
  if (round.result !== "completed") return "";
  if (round.keptUnverified) return "已留档，目标待核实";
  if (round.storage === "qualified" && round.missingGroups !== 0) return storageLabels.kept;
  return storageLabels[round.storage] || (round.streak ? "本轮无需留档" : "留档未核实");
}

function description(row) {
  const missing = row.missingGroups === 1 && row.missingLabel ? `只差${tName(row.missingLabel)}` : "";
  return [`第 ${row.number} 轮`, row.map ? tName(row.map) : row.mode, duration(row.elapsedMs),
    row.result === "completed" ? `通关 · ${storageLabel(row)}` : results[row.result],
    missing].filter(Boolean).join(" · ");
}

export async function showLastReview(invoke) {
  // Once per app launch, only until the first session event arrives.
  let history;
  try {
    history = await invoke("runtime_round_statistics", { offset: 0 });
  } catch {
    return; // The statistics tab will show the read error on demand.
  }
  const recent = history?.insights?.recent;
  if (!recent?.length || !byId("log-empty") || history.archiveError) return;
  const { requirementsMet, assessedRounds } = history.insights;
  const abandoned = recent.filter((r) => r.result === "abandoned").length;
  byId("last-summary").textContent = assessedRounds
    ? `累计达标留档 ${requirementsMet} 份 · ${percent.format(requirementsMet / assessedRounds)}`
    : "暂无已核实必达目标的通关记录";
  byId("last-outcomes").replaceChildren(...recent.map((r) => {
    const segment = document.createElement("i");
    segment.dataset.outcome = outcome(r);
    return segment;
  }));
  byId("last-caption").textContent = `最近 ${recent.length} 轮 · ${abandoned ? `提前退出 ${abandoned} 轮` : `通关 ${recent.filter((r) => r.result === "completed").length} 轮`}`;
  byId("log-scroll").hidden = true;
  byId("logs-title").textContent = "最近记录";
  byId("last-review").hidden = false;
}

function duration(ms) {
  if (ms == null) return "—";
  const seconds = Math.floor(ms / 1000);
  const minutes = Math.floor(seconds / 60);
  const hours = Math.floor(minutes / 60);
  return hours ? `${hours} 小时 ${minutes % 60} 分`
    : minutes ? `${minutes} 分 ${seconds % 60} 秒` : `${seconds} 秒`;
}

function node(tag, text, className = "") {
  const item = document.createElement(tag);
  if (className) item.className = className;
  item.textContent = text;
  return item;
}

function streakLabel(round) {
  const credit = round.streak;
  if (!credit) return round.result === "completed" ? "未记录连续轮数" : "";
  if (credit.status === "counted") return `已连续通关 ${credit.rounds} 轮`;
  if (credit.status === "notFullFlow") return "本模式不统计连续通关";
  const reason = {
    interrupted: "中途暂停或中断",
    notRetained: "有必达目标，本轮未留档",
    untrackedSave: "未核实养成槽留档",
    storageUnverified: "仓库结果未核实",
    resultUnverified: "结算未核实",
    notCleared: "未通关",
  }[credit.status];
  return reason ? `${reason}，不计连续轮数` : "";
}

function roundDetail(round) {
  const details = document.createElement("details");
  details.className = "statistics-round";
  details.dataset.round = round.number;
  const summary = document.createElement("summary");
  const mapLabel = rowMap(round.map);
  const mode = mapLabel && mapLabel !== round.mode ? `${round.mode} · ${mapLabel}` : round.mode;
  summary.append(
    node("span", `第 ${round.number} 轮`),
    node("span", mode),
    node("span", duration(round.elapsedMs), "plain"),
    node("span", round.result === "completed" && (round.storage || round.keptUnverified) ? storageLabel(round) :
      results[round.result] || "未核实", "statistics-round-result"),
  );
  summary.dataset.outcome = outcome(round);
  const body = document.createElement("div");
  body.className = "statistics-detail";
  const storage = storageLabel(round);
  // An archived u64 can exceed the date range supported by the WebView.
  const timestamp = new Date(round.startedAtMs);
  const date = round.startedAtMs && Number.isFinite(timestamp.getTime()) ? startedAt.format(timestamp) : null;
  const reason = round.streak && round.reason === "结算或留档未核实" ? "" : round.reason;
  const verdict = round.result === "completed" ? results.completed : "";
  const summaryLine = [verdict, storage, reason, streakLabel(round)].filter(Boolean).join(" · ");
  if (summaryLine) body.append(node("p", summaryLine));
  if (verdict && (round.groups.length || round.quality) && round.groups.every((g) => g.required != null)) {
    body.append(node("p", goalSummary(round).join(" · ")));
  }
  body.append(node("p", [date, `删卡 ${round.removed}，复制 ${round.copied}`].filter(Boolean).join(" · "), "plain"));
  const missing = Object.entries(round.requirements || {}).filter(([, left]) => left > 0);
  if (missing.length) body.append(node("p", `还差 ${missing.map(([key, n]) => n > 1 ? `${tName(key)}（剩 ${n}）` : tName(key)).join("、")}`, "round-gap"));
  if (round.groups.length) {
    const progress = document.createElement("ul");
    progress.append(...round.groups.map((group) => {
      const status = group.remaining == null || (group.required && group.requiredRemaining == null)
        ? "未核实" : group.owned ? `已穿戴 ${tName(group.owned)}`
        : `已获取 ${Math.max(0, group.total - group.remaining)} / ${group.total}`;
      const evidence = group.required == null ? "" : group.required ? "含必达" : "优先";
      return node("li", [tName(group.label), status, evidence].filter(Boolean).join(" · "));
    }));
    body.append(progress);
  }
  if (round.targets.length) {
    const targets = document.createElement("ul");
    targets.append(...round.targets.map((goal) =>
      node("li", `${tName(goal.name)} · ${goal.received ? `获得 ${goal.received}` : goal.unverified ? "未核实，不计入统计" : "未确认获得"}`, goal.received ? "" : "plain")));
    const receipts = document.createElement("details");
    receipts.append(node("summary", "本轮获得记录（含已替换）"), targets);
    body.append(receipts);
  } else {
    body.append(node("p", "本轮未配置刷取目标", "plain"));
  }
  details.append(summary, body);
  return details;
}

function showRecent(recent, jump) {
  byId("recent-report").hidden = !recent.length;
  if (!recent.length) return;
  byId("recent-heading").textContent = `最近 ${recent.length} 轮`;
  const legend = new Set(recent.map(outcome));
  byId("recent-legend").replaceChildren(...Object.keys(outcomes).filter((k) => legend.has(k)).map((key) => {
    const item = node("span", outcomes[key]);
    item.dataset.outcome = key;
    return item;
  }));
  const detail = byId("recent-detail");
  const longest = Math.max(...recent.map((r) => r.elapsedMs), 1);
  const container = byId("recent-rounds");
  const select = (button, row) => {
    container.querySelector(".highlight")?.classList.remove("highlight");
    button.classList.add("highlight");
    detail.textContent = description(row);
  };
  const bars = recent.map((r) => {
    const button = document.createElement("button");
    button.type = "button";
    button.dataset.outcome = outcome(r);
    button.setAttribute("aria-label", description(r));
    button.style.setProperty("--duration", `${100 * r.elapsedMs / longest}%`);
    button.addEventListener("mouseenter", () => select(button, r));
    button.addEventListener("focus", () => select(button, r));
    button.addEventListener("click", () => jump(r.number, r.offset));
    return button;
  });
  container.replaceChildren(...bars);
  select(bars.at(-1), recent.at(-1));
}

function renderInsights(insights, jump) {
  byId("statistics-insights").hidden = !insights?.recent.length;
  showRecent(insights?.recent || [], jump);
  if (!insights?.recent.length) return;
  const link = (title, summary, row) => {
    const item = node("li", "");
    const button = node("button", "");
    button.type = "button";
    button.title = `查看第 ${row.lastRound} 轮`;
    button.append(node("span", title), node("span", summary));
    button.addEventListener("click", () => jump(row.lastRound, row.lastOffset));
    item.append(button);
    return item;
  };
  const { results: times, elapsedMs, assessedRounds, nearMissRounds, bottlenecks, earlyExits = [] } = insights;
  const breakdown = times.filter((r) => r.count).sort((a, b) => b.elapsedMs - a.elapsedMs);
  const first = breakdown[0];
  const share = (ms) => elapsedMs ? percent.format(ms / elapsedMs) : "—";
  byId("time-insight").textContent = elapsedMs
    ? `${results[first.result]}占局内用时的 ${share(first.elapsedMs)}` : "还没有可统计的局内时长";
  byId("time-distribution").replaceChildren(...breakdown.map((r) => {
    const part = document.createElement("i");
    part.dataset.result = r.result;
    part.style.flexGrow = r.elapsedMs;
    return part;
  }));
  byId("time-results").replaceChildren(...breakdown.map((r) => {
    const item = node("li", "");
    item.dataset.result = r.result;
    item.append(node("span", results[r.result]), node("span", `${r.count} 轮`), node("span", duration(r.elapsedMs)));
    return item;
  }));
  byId("exit-breakdown").hidden = !earlyExits.length;
  byId("exit-reasons").replaceChildren(...earlyExits.map((r) => link(r.reason, `${r.count} 轮 · ${duration(r.elapsedMs)}`, r)));
  byId("gap-insight").textContent = assessedRounds
    ? `${assessedRounds} 轮有记录，${nearMissRounds} 轮只差一项`
    : "暂无必达记录";
  byId("gap-list").replaceChildren(...bottlenecks.map((g) => link(
    tName(g.label), `缺 ${g.missingRounds} / ${g.sampleRounds} 轮`, g,
  )));
  const note = byId("gap-note");
  const single = insights.latestNearMiss;
  if (single) {
    const button = node("button", "");
    button.type = "button";
    button.append(node("span", `只差「${tName(single.label)}」`), node("span", `查看第 ${single.round} 轮`));
    button.addEventListener("click", () => jump(single.round, single.offset));
    note.replaceChildren(button);
  } else {
    note.textContent = !assessedRounds
      ? "还没有可比较的通关记录"
      : bottlenecks.length ? "只统计设了该目标的通关记录。" : "必达目标都齐了";
  }
}

function goalSummary({ groups }) {
  return [goalProgress(groups, true).text, goalProgress(groups, false).text].filter(Boolean);
}

function saveType(row) {
  return row.groups.some((g) => g.required) ? "达标存档" : "存档";
}

function saveReason({ best, others, offset, qualified, tied, count }) {
  if (!qualified) {
    const gaps = best.groups.filter((g) => g.required && g.remaining)
      .map((g) => tName(g.label) + (g.remaining > 1 ? ` ×${g.remaining}` : ""));
    return `${storageLabels[best.storage]}，还差${gaps.join("、")}。`;
  }
  if (tied > 1) return `有 ${tied} 份存档并列，优先目标完成数和各档装备件数都相同，下面可以逐份对比。`;
  if (count === 1) return `这是同一方案下唯一可核实的${saveType(best)}。`;
  const done = goalProgress(best.groups, false).done;
  const next = others[0];
  if (!offset && next) {
    const diff = done - goalProgress(next.groups, false).done;
    if (diff > 0) {
      const extra = best.groups.find((g) => !g.required && g.category === "装备刻印"
        && next.groups.some((other) => !other.required && other.category === g.category
          && other.label === g.label && other.remaining > g.remaining));
      const detail = extra ? `，多保留了「${tName(extra.label)}」刻印` : "";
      return `比第 ${next.number} 轮多完成 ${diff} 项优先目标${detail}。`;
    }
    for (const tier of [1, 2, 3]) {
      const pieces = (row) => row.equipment.filter((item) => item.tier === tier).length;
      if (pieces(best) > pieces(next)) {
        return `优先目标完成数相同，比第 ${next.number} 轮多穿了 ${pieces(best) - pieces(next)} 件第${"一二三"[tier - 1]}档装备。`;
      }
    }
  }
  return "先比较优先目标完成数，再依次比较第一、二、三档装备的件数。";
}

function reviewButton(text, click) {
  const button = node("button", text);
  button.type = "button";
  button.addEventListener("click", click);
  return button;
}

function rowMap(map) {
  return map ? tName(map) : "";
}

function saveLine(row, jump) {
  const line = node("div", "", "save-line");
  const name = reviewButton(`第 ${row.number} 轮`, () => jump(row.number, row.offset));
  name.title = "查看本轮详情";
  line.append(name, node("span", [row.mode, rowMap(row.map), duration(row.elapsedMs)].filter(Boolean).join(" · "), "save-location"),
    ...goalSummary(row).map((text) => node("span", text)));
  return line;
}

function saveContents(row) {
  const contents = node("div", "", "save-contents");
  function item(label, value, note) {
    const part = node("div", "");
    part.append(node("span", label), node("strong", value));
    if (note) part.append(node("small", note));
    contents.append(part);
  }
  for (const gear of row.equipment) {
    const tier = gear.tier ? `第${"一二三"[gear.tier - 1]}档` : "";
    item(tName(gear.slot), gear.name ? tName(gear.name) : "名称未核实", [tier, gear.mark ? tName(gear.mark) : ""].filter(Boolean).join(" · "));
  }
  if (row.mask || row.marks.length) item("面具", row.mask ? tName(row.mask) : "名称未核实", row.marks.map(tName).join(" · "));
  for (const group of row.groups) {
    const got = group.total - group.remaining;
    if (!got || ["武器", "防具", "饰品"].includes(group.category)) continue;
    if (group.category === "面具" && row.mask === group.label) continue;
    if (group.category === "面具刻印" && row.marks.filter((m) => m === group.label).length >= got) continue;
    if (group.category === "装备刻印" && row.equipment.filter((g) => g.mark === group.label).length >= got) continue;
    const label = tName(group.label.replace(/^记忆：/, ""));
    item(tName(group.category), label + (got > 1 ? ` ×${got}` : ""), group.required ? "" : "优先");
  }
  return contents;
}

function renderComparison(data, latest, jump, turn) {
  const root = byId("save-review");
  const open = root.querySelector("details")?.open;
  root.replaceChildren();
  root.hidden = false;
  if (!data) {
    root.append(node("p", latest ? "本次运行尚无可对比的已结算存档。"
      : "存档对比 · 通关并核实留档结果后，就能比较同一方案的表现。", "plain"));
    return;
  }
  const { best, count, others, offset, qualified } = data;
  root.classList.toggle("near", !qualified);
  const header = node("div", "", "save-heading");
  header.append(node("h3", qualified ? (latest ? "本次最佳存档" : "同方案最佳存档") : "最接近达标的一轮"),
    node("span", latest ? "本次运行 · 同一目标方案" : "按最近已核实的通关方案对比"));
  root.append(header, saveLine(best, jump), node("p", saveReason(data), "save-reason"), saveContents(best));
  const missing = best.groups.filter((g) => !g.required && g.remaining)
    .map((g) => tName(g.label) + (g.remaining > 1 ? ` ×${g.remaining}` : ""));
  if (missing.length) root.append(node("p", `优先目标还差 ${missing.join("、")}`, "save-gap"));
  if (!others.length) return;
  const panel = node("details", "");
  panel.open = Boolean(open);
  panel.append(node("summary", `对比其他 ${count - 1} 份${saveType(best)}`));
  for (const row of others) panel.append(saveLine(row, jump), saveContents(row));
  if (others.length < count - 1) {
    const pager = node("div", "", "save-pager");
    const back = reviewButton("上一组", () => turn(-data.pageSize));
    const more = reviewButton("下一组", () => turn(others.length));
    back.disabled = offset === 0;
    more.disabled = offset + others.length >= count - 1;
    pager.append(back, node("span", `${offset + 1}–${offset + others.length} / ${count - 1}`), more);
    panel.append(pager);
  }
  root.append(panel);
}

export function renderStability(stability, error) {
  byId("statistics-stability").hidden = !stability && !error;
  const count = stability?.episodes || 0;
  byId("stability-results").hidden = !count;
  byId("stability-scope").textContent = error || (count
    ? `按仍保留的 ${count} 次异常诊断统计`
    : "暂无已留证的运行异常");
  if (!count) return;
  for (const [id, value] of Object.entries({
    automatic: stability.automatic,
    resumed: stability.resumed,
    round: stability.roundRestarts,
    game: stability.gameRestarts,
    manual: stability.manualTakeovers,
    unknown: stability.unknown,
    elapsed: duration(stability.elapsedMs),
    rate: stability.automaticVerified ? percent.format(stability.automaticResolved / stability.automaticVerified) : "—",
  })) {
    byId(`stability-${id}`).textContent = value;
  }
  byId("stability-basis").textContent =
    `${stability.automaticResolved} 次自动恢复 / ${stability.automaticVerified} 次结果已核实的自动处理（含重开、重启） · 耗时覆盖 ${stability.elapsedCount} 次`;
  const hotspot = stability.hotspot;
  byId("stability-hotspot").hidden = !hotspot;
  byId("stability-hotspot").textContent = hotspot ? `最多卡点 · ${hotspot.page} · ${hotspot.reason}（${hotspot.count} 次）` : "";
}

export function bindStatistics({ invoke, errorText }) {
  const list = byId("statistics-rounds");
  const table = byId("statistics-rate-table");
  const rates = byId("statistics-rates");
  const older = byId("statistics-older");
  const newer = byId("statistics-newer");
  const scope = byId("statistics-scope");
  const latest = byId("scope-latest");
  const error = byId("statistics-error");
  let offset = 0;
  let totalRounds = 0;
  let cachedRows = "";
  let cachedRates = "";
  let cachedInsights = "";
  let cachedComparison = "";
  let compareOffset = 0;
  let selected = null;
  let lastRead = -Infinity;
  let snapshot = null;
  let reading = false;
  let refreshAfterRead = false;
  let generation = 0;
  let lastRunStart = null;

  function render(page) {
    renderStability(page.stability, page.stabilityError);
    // Old archives have no Start markers. Keep their totals intact rather
    // than guessing where a batch of runs started from a timestamp gap.
    scope.hidden = page.latestRunStart == null;
    if (page.latestOnly && lastRunStart !== page.latestRunStart && page.offset) {
      lastRunStart = page.latestRunStart;
      jump(null, 0);
      return;
    }
    lastRunStart = page.latestRunStart;
    byId(page.latestOnly ? "scope-latest" : "scope-all").checked = true;
    if (page.totalRounds < totalRounds) list.replaceChildren();
    totalRounds = page.totalRounds;
    offset = page.offset;
    byId("statistics-active").textContent = page.activeRound == null ? "" : `第 ${page.activeRound} 轮进行中`;
    byId("statistics-completed").textContent = page.completedRounds;
    const streak = snapshot?.consecutiveRounds ?? 0;
    byId("statistics-consecutive").hidden = page.elapsedMs == null;
    byId("statistics-consecutive").textContent = snapshot?.qualifiedLimit
      ? `本次达标留档 ${snapshot.qualifiedSaves} / ${snapshot.qualifiedLimit} 份` :
      (page.roundLimit ? `连续通关 ${streak} / ${page.roundLimit} 轮` : `连续通关 ${streak} 轮`);
    byId("statistics-elapsed").textContent = duration(page.elapsedMs);
    byId("statistics-average").textContent = duration(page.averageRoundMs);
    byId("statistics-recovery").textContent = `${page.restartedRounds} / ${page.failedRounds}`;
    const { requirementsMet, assessedRounds, elapsedMs } = page.insights;
    byId("statistics-overall").textContent = assessedRounds ? percent.format(requirementsMet / assessedRounds) : "—";
    byId("statistics-sample").textContent = assessedRounds
      ? `${requirementsMet} 份达标留档 / ${assessedRounds} 轮必达目标和仓库均已核实的通关记录`
      : "只统计设有必达目标且已核实留档结果的通关记录";
    const perHour = assessedRounds && elapsedMs ? requirementsMet * 3600000 / elapsedMs : null;
    byId("statistics-yield").textContent = perHour == null ? "—" : perHour > 0 && perHour < 0.01 ? "< 0.01" : perHour.toFixed(2);
    const range = page.latestOnly ? `从第 ${page.latestRunStart} 轮起 · ` : "";
    byId("statistics-recorded").textContent = totalRounds
      ? `${range}共 ${totalRounds} 轮 · 局内 ${duration(page.insights?.elapsedMs)}，含提前退出` : "完成第一轮后自动记录";
    const locale = getLocale();
    const comparison = page.comparison;
    const comparisonKey = JSON.stringify([page.latestOnly, comparison, locale]);
    if (comparisonKey !== cachedComparison) {
      cachedComparison = comparisonKey;
      compareOffset = comparison?.offset ?? 0;
      renderComparison(comparison, page.latestOnly, jump, (delta) => {
        compareOffset += delta;
        generation++;
        void refresh(true);
      });
    }
    const insightKey = JSON.stringify([page.insights, locale]);
    if (insightKey !== cachedInsights) {
      cachedInsights = insightKey;
      renderInsights(page.insights, jump);
    }

    const targetKey = JSON.stringify([page.targets, locale]);
    if (targetKey !== cachedRates) {
      cachedRates = targetKey;
      rates.replaceChildren(...page.targets.map((target) => {
        const tr = document.createElement("tr");
        tr.append(
          node("td", `${tName(target.name)} · ${tName(target.category)}`),
          node("td", `${target.hitRounds} / ${target.sampleRounds}`),
          node("td", target.received),
        );
        return tr;
      }));
      table.hidden = !page.targets.length;
      byId("target-overview").hidden = !page.targets.length;
    }
    const roundKey = JSON.stringify([page.rounds, locale]);
    if (roundKey !== cachedRows || !list.childElementCount) {
      cachedRows = roundKey;
      const expanded = new Set([...list.querySelectorAll(".statistics-round[open]")].map((row) => row.dataset.round));
      const rows = page.rounds.map(roundDetail);
      for (const row of rows) row.open = expanded.has(row.dataset.round);
      list.replaceChildren(...(rows.length ? rows : [node("p", "暂无已结束轮次", "plain")]));
    }
    byId("statistics-range").textContent = totalRounds > pageSize
      ? `${offset + 1}–${offset + page.rounds.length} / ${totalRounds}` : "";
    newer.disabled = offset === 0;
    older.disabled = offset + pageSize >= totalRounds;
    if (selected != null) {
      const row = [...list.children].find((el) => el.dataset.round === String(selected.number));
      // The history is newest first. A new result can push the selected
      // round past the end of this page while the IPC request is in flight.
      if (!row && totalRounds > selected.total && offset + pageSize < totalRounds) {
        jump(selected.number, offset + pageSize);
        return;
      }
      selected = null;
      if (row) {
        row.open = true;
        row.querySelector("summary").focus({ preventScroll: true });
        row.scrollIntoView({ block: "nearest" });
      }
    }
  }

  function jump(number, pageOffset) {
    selected = number == null ? null : { number, total: totalRounds };
    offset = pageOffset;
    generation++;
    void refresh(true);
  }

  async function refresh(force = false) {
    if (byId("page-statistics").hidden) return;
    if (reading) {
      refreshAfterRead ||= force;
      return;
    }
    if (!force && performance.now() - lastRead < 1000) return;
    const requestedGeneration = generation;
    reading = true;
    lastRead = performance.now();
    try {
      const page = await invoke("runtime_round_statistics", { offset, latestOnly: latest.checked, compareOffset });
      if (requestedGeneration === generation && !refreshAfterRead) {
        error.textContent = page.archiveError || "";
        error.hidden = !page.archiveError;
        render(page);
      }
    } catch (failure) {
      if (requestedGeneration === generation) {
        error.textContent = errorText(failure);
        error.hidden = false;
      }
    } finally {
      reading = false;
      if (refreshAfterRead) {
        refreshAfterRead = false;
        void refresh(true);
      }
    }
  }

  newer.addEventListener("click", () => jump(null, Math.max(0, offset - pageSize)));
  older.addEventListener("click", () => jump(null, offset + pageSize));
  scope.addEventListener("change", () => {
    compareOffset = 0;
    jump(null, 0);
  });
  return (current, force = false) => {
    if (snapshot?.sessionId !== current?.sessionId
        || (snapshot?.completedRounds ?? 0) > (current?.completedRounds ?? 0)) {
      offset = 0;
      selected = null;
      generation++;
      force = true;
    }
    snapshot = current;
    void refresh(force);
  };
}
