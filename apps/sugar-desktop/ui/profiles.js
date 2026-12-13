import { planTitle, renderGoals } from "./plan.js";

const byId = (id) => document.getElementById(id);

const operations = {
  save: { title: "保存当前设置", submit: "保存", name: true },
  load: { title: "载入存档", submit: "载入", message: (name) => `用「${name}」替换当前运行参数？` },
  overwrite: { title: "覆盖存档", submit: "覆盖", message: (name) => `用当前设置覆盖「${name}」？` },
  rename: { title: "重命名存档", submit: "保存", name: true },
  delete: { title: "删除存档", submit: "删除", message: (name) => `删除「${name}」？` },
  import: { title: "导入设置码", submit: "导入", code: true },
  export: { title: "导出设置码", submit: "复制", code: true },
};

export function bindProfiles({ invoke, errorText, flushParameters, profileLoaded }) {
  const list = byId("profiles-list");
  const status = byId("profiles-status");
  const dialog = byId("profile-dialog");
  const name = byId("profile-name");
  const code = byId("profile-code");
  const submit = byId("profile-submit");
  const cancel = byId("profile-cancel");
  const error = byId("profile-dialog-error");
  const save = byId("profiles-save");
  const importCode = byId("profiles-import");
  const call = (operation, payload = null) =>
    invoke("settings_action", { action: `profile_${operation}`, payload });

  let profiles = [];
  let action = null;
  let loading = false;
  let busy = false;

  function button(text, handler, extraClass = "") {
    const node = document.createElement("button");
    node.type = "button";
    node.className = `action ${extraClass}`.trim();
    node.textContent = text;
    node.addEventListener("click", handler);
    return node;
  }

  function render() {
    const rows = profiles.map((item, index) => {
      const row = document.createElement("li");
      const header = document.createElement("div");
      header.className = "profile-row";
      const label = document.createElement("span");
      label.className = "profile-name";
      label.textContent = item.name;
      const load = button("载入", () => void open("load", item));
      load.setAttribute("aria-label", `载入 ${item.name}`);
      const plan = document.createElement("section");
      plan.className = "profile-preview";
      plan.id = `profile-preview-${index}`;
      plan.hidden = true;
      const preview = button("预览", async () => {
        plan.hidden = !plan.hidden;
        preview.setAttribute("aria-expanded", String(!plan.hidden));
        if (plan.hidden || plan.querySelector("ul")) return;
        plan.textContent = "正在读取目标…";
        try {
          const view = await invoke("settings_action", { action: "preview_plan", payload: { id: item.id } });
          const heading = document.createElement("strong");
          heading.textContent = `${planTitle(view.plan)} · ${view.plan.actor} · ${view.plan.focus}`;
          const text = document.createElement("p");
          text.className = "plain";
          text.textContent = [view.plan.next, view.plan.reason].filter(Boolean).join(" · ");
          const goals = document.createElement("ul");
          goals.className = "goals";
          renderGoals(view.goals, goals, false);
          plan.replaceChildren(heading, text, goals);
        } catch (failure) {
          plan.textContent = errorText(failure);
        }
      }, "quiet");
      preview.setAttribute("aria-label", `预览 ${item.name} 的目标`);
      preview.setAttribute("aria-expanded", "false");
      preview.setAttribute("aria-controls", plan.id);
      const actions = document.createElement("div");
      actions.className = "profile-more";
      actions.id = `profile-actions-${index}`;
      actions.hidden = true;
      const more = button("更多", () => {
        const open = actions.hidden;
        for (const visible of list.querySelectorAll(".profile-more:not([hidden])")) visible.hidden = true;
        for (const expanded of list.querySelectorAll('[aria-controls^="profile-actions-"][aria-expanded="true"]')) expanded.setAttribute("aria-expanded", "false");
        actions.hidden = !open;
        more.setAttribute("aria-expanded", String(open));
      }, "quiet");
      more.setAttribute("aria-expanded", "false");
      more.setAttribute("aria-controls", actions.id);
      more.setAttribute("aria-label", `${item.name} 的更多操作`);
      actions.append(
        button("覆盖", () => void open("overwrite", item)),
        button("改名", () => void open("rename", item)),
        button("导出设置码", () => void open("export", item)),
        button("删除", () => void open("delete", item), "danger"),
      );
      header.append(label, preview, load, more);
      row.append(header, actions, plan);
      return row;
    });
    if (!rows.length) {
      const empty = document.createElement("li");
      empty.className = "plain";
      empty.textContent = "暂无设置存档";
      rows.push(empty);
    }
    list.replaceChildren(...rows);
  }

  function setBusy(value) {
    busy = value;
    submit.disabled = value;
    cancel.disabled = value;
    name.readOnly = value;
    code.readOnly = value || action?.kind === "export";
  }

  function close() {
    action = null;
    dialog.close();
  }

  async function open(kind, item = null) {
    if (dialog.open || loading) return;
    action = { kind, item };
    const operation = operations[kind];
    byId("profile-dialog-title").textContent = operation.title;
    const message = byId("profile-dialog-message");
    message.textContent = operation.message?.(item?.name) || "";
    message.hidden = !message.textContent;
    byId("profile-name-field").hidden = !operation.name;
    byId("profile-code-field").hidden = !operation.code;
    name.required = Boolean(operation.name);
    code.required = kind === "import";
    name.value = kind === "rename" ? item.name : "";
    code.value = "";
    error.hidden = true;
    submit.textContent = operation.submit;
    cancel.textContent = kind === "export" ? "关闭" : "取消";
    setBusy(kind === "export");
    dialog.showModal();
    (operation.name ? name : operation.code ? code : cancel).focus();
    if (kind === "export") {
      try {
        code.value = (await call("export", { id: item.id })).code;
      } catch (failure) {
        error.textContent = errorText(failure);
        error.hidden = false;
      } finally {
        setBusy(false);
        submit.disabled = !code.value;
      }
    }
  }

  byId("profile-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    if (!dialog.open || !action || busy) return;
    const { kind, item } = action;
    error.hidden = true;
    setBusy(true);
    try {
      let result;
      if (kind === "export") {
        try {
          await navigator.clipboard.writeText(code.value);
        } catch {
          code.focus();
          code.select();
          if (!document.execCommand("copy")) throw new Error("可按 Ctrl+C 复制已选中的设置码。");
        }
        status.textContent = "设置码已复制";
      } else {
        if (kind === "save" || kind === "overwrite" || kind === "load") {
          const saved = await flushParameters();
          if (!saved && kind !== "load") throw new Error("请先在运行参数页修正未保存的设置。");
        }
        if (kind === "save" || kind === "overwrite") {
          result = await call("save", {
            ...(item && { id: item.id, confirmed: true }),
            name: item?.name ?? name.value.trim(),
            useActiveSettings: true,
          });
        } else if (kind === "import") {
          result = await call("import", { code: code.value.trim() });
        } else if (kind === "rename") {
          result = await call("rename", { id: item.id, name: name.value.trim() });
        } else {
          result = await call(kind, { id: item.id, confirmed: true });
        }
        if (kind === "load") profileLoaded();
        status.textContent = result.message;
      }
      close();
      if (result?.profiles) {
        profiles = result.profiles;
        render();
        save.focus();
      }
    } catch (failure) {
      error.textContent = errorText(failure);
      error.hidden = false;
    } finally {
      setBusy(false);
    }
  });

  cancel.addEventListener("click", close);
  dialog.addEventListener("cancel", (event) => {
    if (busy) event.preventDefault();
    else action = null;
  });
  save.addEventListener("click", () => void open("save"));
  importCode.addEventListener("click", () => void open("import"));

  return async function refreshProfiles() {
    if (loading || dialog.open) return;
    loading = true;
    save.disabled = true;
    importCode.disabled = true;
    status.textContent = "正在读取存档…";
    try {
      profiles = await call("list");
      status.textContent = "";
      render();
    } catch (failure) {
      list.replaceChildren();
      status.textContent = errorText(failure);
    } finally {
      loading = false;
      save.disabled = false;
      importCode.disabled = false;
    }
  };
}
