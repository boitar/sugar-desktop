import { getLocale, tName, tText } from "./locale.js";

const byId = (id) => document.getElementById(id);
const rendered = new WeakMap();

function label(text, className) {
  const node = document.createElement("span");
  node.className = className;
  node.textContent = text;
  return node;
}

export function goalProgress(groups, required) {
  const goals = groups.filter((goal) => goal.required === required);
  if (!goals.length) return { done: 0, text: required ? "无必达门槛" : "" };
  if (goals.some((goal) => goal.remaining == null)) {
    return { done: null, text: required ? "必达进度待核实" : "优先进度待核实" };
  }
  const total = goals.reduce((n, goal) => n + goal.total, 0);
  const done = goals.reduce((n, goal) => n + goal.total - goal.remaining, 0);
  return { done, text: `${required ? "必达" : "优先完成"} ${done}/${total}` };
}

function summarize(goals, live) {
  const required = goals.filter((g) => g.required);
  const confirmed = required.filter((g) => g.remaining === 0).length;
  if (live && !required.length && goals.length) return goalProgress(goals, false).text;
  if (!required.length) return goals.length ? "只有优先目标" : "无指定目标";
  if (!live) return `必达 ${required.length} 项 · 优先 ${goals.length - required.length} 项`;
  if (required.some((g) => g.remaining == null)) return "必达进度待核实";
  return confirmed === required.length ? "必达已齐" : `必达 ${confirmed} / ${required.length} 项`;
}

export function renderGoals(goals = [], container, live = true) {
  const key = JSON.stringify([goals, live, getLocale()]);
  if (rendered.get(container) === key) return;
  rendered.set(container, key);
  const rows = goals.map((g) => {
    const row = document.createElement("li");
    const tag = g.required ? "必达" : "优先";
    const name = label(tName(g.label), "goal-label");
    if (g.owned && live) name.append(label(`已穿戴 · ${tName(g.owned)}`, "goal-owned"));
    const type = label(tName(g.category || "目标"), "goal-category");
    const priority = label(tag, "goal-priority");
    if (g.required) priority.classList.add("required");
    const count = !live ? `× ${g.total}` : g.remaining == null ? "待核实"
      : g.unavailable && g.remaining > 0 ? "当前不可获取"
      : g.remaining === 0 ? (g.total > 1 ? `已齐 ${g.total}` : "已获取")
      : `${g.acquired} / ${g.total}`;
    const result = label(count, "goal-values");
    result.classList.toggle("goal-done", live && g.remaining === 0);
    result.title = !live ? `本轮目标数量 ${g.total}` : g.remaining == null
      ? "暂时没有可靠的到账信息" : `已获取 ${g.acquired} · 剩余 ${g.remaining}`;
    row.append(priority, type, name, result);
    return row;
  });
  if (!rows.length) {
    const row = document.createElement("li");
    row.className = "plain";
    row.textContent = live ? "本局未设目标" : "还没设置目标";
    rows.push(row);
  }
  const top = container.scrollTop;
  container.replaceChildren(...rows);
  container.scrollTop = top;
}

export function planTitle(plan) {
  return [plan.season, plan.map ? tName(plan.map) : null].filter(Boolean).join(" · ");
}

function stopText(view, prefs, live) {
  if (live) {
    if (view.qualifiedLimit) return `本次达标留档 ${view.qualifiedSaves} / ${view.qualifiedLimit} 份`;
    const streak = view.consecutiveLimit ? ` · 连续通关 ${view.consecutiveRounds} / ${view.consecutiveLimit} 轮` : "";
    if (!view.goals.some((g) => g.required)) return `无必达门槛${streak}`;
    return `本次达标留档 ${view.qualifiedSaves ?? 0} 份${streak}`;
  }
  const n = prefs?.complete_rounds || 0;
  if (!n) return !view.continueAfterGoal && view.goals.some((g) => g.required)
    ? "达标后停止" : "不限轮数";
  if (!view.plan.fullFlow) return "请先切换到完整通关，或更换停止条件";
  if (prefs?.stop_basis !== "qualified_saves") return `连续通关 ${n} 轮后停止`;
  if (!view.goals.some((g) => g.required)) return "请先指定必达目标，或更换停止条件";
  return `本次留到 ${n} 份达标存档后停止`;
}

function storageText(view) {
  if (!view.plan.fullFlow) return "到指定阶段就结束";
  if (!view.goals.some((g) => g.required)) return "按通关设置留档";
  return view.saveCleared ? "未达标也保存，单独统计" : "必达目标齐了就保存";
}

export function bindPlan({ invoke, changePage, errorText }) {
  let draft = null;
  let generation = 0;
  let priorKey = "";
  let error = "";
  const panel = byId("round-plan");
  const update = (id, value) => {
    const node = byId(id);
    if (node.textContent !== value) node.textContent = value;
  };

  function render(snapshot, prefs, task) {
    const live = ["paused", "running"].includes(snapshot?.state);
    const battle = live ? snapshot.battle : null;
    const config = battle?.config ?? task;
    const standalone = config && config.mode !== "farm";
    const view = live ? snapshot : draft;
    const plan = view?.plan;
    const goals = view?.goals || [];
    const key = JSON.stringify([live, plan, goals, view?.quotas, view?.qualifiedSaves, view?.qualifiedLimit,
      view?.consecutiveRounds, view?.consecutiveLimit, view?.continueAfterGoal, view?.saveCleared,
      prefs?.stop_basis, prefs?.complete_rounds, error, config, battle?.sorties, battle?.wins, getLocale()]);
    if (priorKey === key) return;
    priorKey = key;
    byId("page-console").classList.toggle("is-planning", !live && !!plan);
    byId("route-panel").hidden = !!standalone;
    byId("adjust-plan").hidden = live;
    update("adjust-plan", standalone ? "调整入口" : "调整目标");
    if (standalone) {
      const sortie = config.mode === "sortie";
      const limit = Number.isInteger(config.roundLimit) ? config.roundLimit : "—";
      update("decision-title", live ? "当前决策" : "本次任务");
      update("goals-title", sortie ? "出击进度" : "智能辅助");
      update("goal-summary", sortie ? (battle?.sorties ?? 0) + " / " + limit : "");
      const detail = sortie ? (live ? "已获胜 " + (battle?.wins ?? 0) + " 次" : "结算 " + limit + " 次后停止") : "只在战斗中自动出牌";
      const list = byId("goals");
      rendered.delete(list);
      const item = document.createElement("li");
      item.className = "plain";
      item.textContent = detail;
      list.replaceChildren(item);
      panel.hidden = live;
      update("plan-focus", sortie ? "出击" : "智能辅助");
      update("plan-context", config.strategy === "yuki" ? "友纪出牌" : "自律");
      update("plan-next", detail);
      update("plan-reason", sortie ? "选路沿用常规路线权重" : "");
      byId("plan-upgrades").hidden = true;
      byId("plan-keep-row").hidden = true;
      byId("plan-limit").closest("dl").hidden = true;
      return;
    }
    byId("plan-limit").closest("dl").hidden = false;
    update("decision-title", live ? "当前决策" : "留档计划");
    update("goals-title", live ? "目标进度" : "目标清单");
    update("goal-summary", plan ? summarize(goals, live) : "");
    renderGoals(goals, byId("goals"), live);
    panel.hidden = !plan;
    if (!plan) {
      if (!live) update("decision-value", error || "正在读取运行参数…");
      return;
    }
    update("plan-focus", tText(plan.focus));
    update("plan-context", live ? planTitle(plan) : `目标角色 · ${plan.actor}`);
    update("plan-next", tText(plan.next));
    update("plan-reason", tText(plan.reason));
    const upgrades = byId("plan-upgrades");
    upgrades.hidden = !plan.upgrades.length;
    upgrades.replaceChildren(...plan.upgrades.map((upgrade) => {
      const row = document.createElement("li");
      row.textContent = `${tName(upgrade.slot)} · 已有${tName(upgrade.current)}，可换${tName(upgrade.target)}`;
      return row;
    }));
    byId("plan-keep-row").hidden = live;
    if (!live) update("plan-keep", storageText(view));
    update("plan-limit-label", live ? "进度" : "停止");
    update("plan-limit", stopText(view, prefs, live));
  }

  async function refresh(draw) {
    const request = ++generation;
    try {
      const view = await invoke("settings_action", { action: "preview_plan", payload: null });
      if (request !== generation) return;
      draft = view;
      error = "";
    } catch (failure) {
      if (request !== generation) return;
      draft = null;
      error = `无法预览 · ${errorText(failure)}`;
    }
    draw();
  }
  byId("adjust-plan").addEventListener("click", () => changePage("settings"));
  byId("plan-limit").addEventListener("click", () => {
    changePage("resources");
    byId("stop-basis").focus();
  });
  return { render, refresh, preview: () => draft };
}
