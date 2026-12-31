// A preset is just an editing shortcut. Only an explicit click fetches a catalog.
function target({ protocol, api_base }) {
  let base = api_base.trim().replace(/\/+$/, "");
  if (protocol === "openai_chat") {
    base = base.replace(/\/(?:chat\/completions|models)$/, "").replace(/\/v1$/i, "");
  }
  return protocol + ":" + base;
}

export function createProviderPicker(callBackend) {
  const byId = (id) => document.getElementById(id);
  const preset = byId("cfg-provider-preset");
  const protocol = byId("cfg-direct-protocol");
  const base = byId("cfg-direct-base");
  const key = byId("cfg-direct-key");
  const model = byId("cfg-direct-model");
  const toggle = byId("toggle-models");
  const list = byId("model-options");
  const fetchButton = byId("fetch-models");
  const feedback = byId("model-feedback");

  let presets = [];
  let savedTarget = "";
  let savedKey = "";
  let keyEdited = false;
  let revision = 0;
  let catalog = null;
  let active = -1;

  const connection = () => ({ protocol: protocol.value, api_base: base.value.trim() });
  function match() {
    const current = target(connection());
    return presets.find((p) => p.api_base && target(p) === current);
  }
  const read = () => ({ ...connection(), api_key: key.value.trim(), model: model.value.trim() });

  function close() {
    list.hidden = true;
    model.setAttribute("aria-expanded", "false");
    model.removeAttribute("aria-activedescendant");
    active = -1;
  }

  function highlight(index) {
    list.children[active]?.setAttribute("aria-selected", "false");
    active = index;
    const option = list.children[index];
    if (!option) return;
    option.setAttribute("aria-selected", "true");
    model.setAttribute("aria-activedescendant", option.id);
    option.scrollIntoView({ block: "nearest" });
  }

  function open(filter = "") {
    close();
    const names = catalog ?? match()?.models ?? [];
    const query = filter.toLowerCase();
    const choices = names.filter((s) => s.toLowerCase().includes(query));
    if (!choices.length) return;
    list.replaceChildren(...choices.map((name, i) => {
      const option = document.createElement("li");
      option.id = "model-option-" + i;
      option.setAttribute("role", "option");
      option.textContent = name;
      return option;
    }));
    list.hidden = false;
    list.scrollTop = 0;
    model.setAttribute("aria-expanded", "true");
    highlight(choices.indexOf(model.value));
  }

  function choose(option) {
    model.value = option.textContent;
    close();
    model.focus();
  }

  toggle.addEventListener("click", () => {
    model.focus();
    if (list.hidden) open();
    else close();
  });
  list.addEventListener("mousedown", (event) => event.preventDefault());
  list.addEventListener("click", (event) => {
    if (event.target.getAttribute("role") === "option") choose(event.target);
  });
  model.addEventListener("input", () => open(model.value));
  model.closest(".model-picker").addEventListener("focusout", (event) => {
    if (!event.currentTarget.contains(event.relatedTarget)) close();
  });
  model.addEventListener("keydown", (event) => {
    if (event.isComposing) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (list.hidden) open();
      if (list.hidden) return;
      const last = list.children.length - 1;
      const next = event.key === "ArrowDown" ? active + 1 : active - 1;
      highlight(next < 0 ? last : next > last ? 0 : next);
    } else if (!list.hidden && event.key === "Enter" && active >= 0) {
      event.preventDefault();
      choose(list.children[active]);
    } else if (!list.hidden && event.key === "Escape") {
      event.preventDefault();
      close();
    }
  });

  function invalidate() {
    revision++;
    catalog = null;
    fetchButton.disabled = false;
    feedback.textContent = "";
    close();
  }

  function changeTarget() {
    invalidate();
    preset.value = match()?.id || "";
    if (!keyEdited) key.value = target(connection()) === savedTarget ? savedKey : "";
  }
  base.addEventListener("input", changeTarget);
  protocol.addEventListener("change", changeTarget);
  key.addEventListener("input", () => {
    keyEdited = true;
    invalidate();
  });
  preset.addEventListener("change", () => {
    const chosen = presets.find((p) => p.id === preset.value);
    if (!chosen) return;
    byId("cfg-mode").value = "direct";
    const changed = target(connection()) !== target(chosen);
    if (changed && base.value.trim()) keyEdited = false;
    protocol.value = chosen.protocol;
    base.value = chosen.api_base;
    if (changed || !model.value) model.value = chosen.default_model || "";
    changeTarget();
    if (!chosen.api_base) preset.value = chosen.id;
  });

  fetchButton.addEventListener("click", async () => {
    close();
    const request = ++revision;
    const draft = { ...connection(), api_key: key.value.trim() };
    const previous = model.value;
    feedback.textContent = "";
    fetchButton.disabled = true;
    try {
      const result = await callBackend("list_provider_models", { draft });
      if (revision !== request) return;
      const names = result.payload.models;
      if (!names.length) {
        feedback.textContent = "服务返回的模型列表为空，可以手填模型名。";
        return;
      }
      catalog = names;
      const stillHere = [document.body, fetchButton, model].includes(document.activeElement);
      if (stillHere && model.value === previous && !model.closest(".tab-pane")?.hidden) {
        model.focus();
        open();
      }
    } catch (error) {
      if (revision === request) feedback.textContent = String(error);
    } finally {
      if (revision === request) fetchButton.disabled = false;
    }
  });

  return {
    read,
    hasPresets: () => presets.length > 0,
    setPresets(values) {
      presets = values;
      preset.replaceChildren(new Option("自定义", ""), ...values.map((p) => new Option(p.name, p.id)));
      preset.value = match()?.id || "";
    },
    load(direct) {
      protocol.value = direct.protocol || "openai_chat";
      base.value = direct.api_base || "";
      model.value = direct.model || "";
      savedTarget = target(connection());
      savedKey = direct.api_key || "";
      keyEdited = false;
      changeTarget();
    },
    saved(sent, redacted) {
      savedTarget = target(redacted);
      savedKey = redacted.api_key || "";
      if (target(connection()) === target(sent) && key.value.trim() === sent.api_key) {
        keyEdited = false;
        key.value = savedKey;
      }
    },
  };
}
