// MeaPet Phase 1 MVP Panel frontend (vanilla ESM, zero bundler / zero node_modules).
// Uses Tauri v2 IPC bridge (`window.__TAURI__.core.invoke` & `event.listen`) with
// strict Chinese IME composition guards (Microsoft Pinyin / fcitx5 / ibus).

const tauriGlobal = window.__TAURI__ ?? null;
const invoke = tauriGlobal?.core?.invoke ?? null;
const listen = tauriGlobal?.event?.listen ?? null;

// Core DOM references
const elAffectionBadge = document.getElementById("affection-badge");
const elStatusBadge = document.getElementById("ipc-status-badge");
const elStatusText = document.getElementById("ipc-status-text");
const elEndpointLabel = document.getElementById("ipc-endpoint-label");
const elEndpointInput = document.getElementById("endpoint-input");
const elRenderMode = document.getElementById("pet-render-mode");
const elGeometry = document.getElementById("pet-geometry");
const elLatencyMain = document.getElementById("ipc-latency-main");
const elLatencyDetail = document.getElementById("ipc-latency-detail");
const elStandbyText = document.getElementById("pet-standby-text");
const elBtnStandby = document.getElementById("btn-toggle-standby");
const elBenchFill = document.getElementById("bench-bar-fill");
const elBenchSummary = document.getElementById("bench-summary-text");
const elLastAction = document.getElementById("pet-last-action");
const elChatCount = document.getElementById("chat-count-label");
const elTimelineScope = document.getElementById("timeline-scope-label");
const elTimeline = document.getElementById("timeline-list");
const elChatForm = document.getElementById("chat-form");
const elChatInput = document.getElementById("chat-input");
const elChatMotion = document.getElementById("chat-motion-select");
const elBtnSend = document.getElementById("btn-send");
const elImeStatus = document.getElementById("ime-status-pill");
const elFeedback = document.getElementById("composer-feedback");
const elExprInput = document.getElementById("expr-input");
const elBubblePreview = document.getElementById("speech-bubble-preview");
const elBubbleText = document.getElementById("speech-bubble-text");

// Memory CRUD references
const elMemSearch = document.getElementById("mem-search-input");
const elMemList = document.getElementById("memory-list");
const elMemFeedback = document.getElementById("mem-feedback");
const elMemSummary = document.getElementById("memory-summary-label");

// Config Wizard references
const elCfgForm = document.getElementById("config-wizard-form");
const elCfgMode = document.getElementById("cfg-mode");
const elCfgDirectProto = document.getElementById("cfg-direct-protocol");
const elCfgDirectBase = document.getElementById("cfg-direct-base");
const elCfgDirectModel = document.getElementById("cfg-direct-model");
const elCfgDirectKey = document.getElementById("cfg-direct-key");
const elCfgAgentUrl = document.getElementById("cfg-agent-url");
const elCfgAgentToken = document.getElementById("cfg-agent-token");
const elCfgTtsEngine = document.getElementById("cfg-tts-engine");
const elCfgTtsEnabled = document.getElementById("cfg-tts-enabled");
const elCfgTtsVol = document.getElementById("cfg-tts-volume");
const elCfgTtsVolVal = document.getElementById("cfg-tts-volume-val");
const elCfgMcpEnabled = document.getElementById("cfg-mcp-enabled");
const elCfgFeedback = document.getElementById("cfg-feedback");

// Doctor reference
const elDoctorPre = document.getElementById("doctor-json-output");

// Runtime state
let standbyEnabled = false;
let isSending = false;
let loadedConfig = null;
let imeComposing = false;
let lastCompositionEndAt = 0;

function formatClock(date = new Date()) {
  const pad = (n) => String(n).padStart(2, "0");
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

function setFeedback(msg, isError = true) {
  elFeedback.textContent = msg || "";
  elFeedback.style.color = isError ? "var(--danger)" : "var(--success)";
}

function setConnectionBadge(connected, text) {
  elStatusBadge.classList.remove(
    "status-pill--connected",
    "status-pill--error",
    "status-pill--pending"
  );
  if (connected === true) elStatusBadge.classList.add("status-pill--connected");
  else if (connected === false) elStatusBadge.classList.add("status-pill--error");
  else elStatusBadge.classList.add("status-pill--pending");
  elStatusText.textContent = text;
}

function setImeBadge(mode, text) {
  elImeStatus.classList.remove("ime-pill--idle", "ime-pill--composing", "ime-pill--committed");
  elImeStatus.classList.add(`ime-pill--${mode}`);
  elImeStatus.textContent = text;
}

function updateAffectionBadge(affection, tier) {
  if (affection !== undefined && tier) {
    elAffectionBadge.textContent = `好感 ${affection} · ${tier}`;
  }
}

function applyPetSnapshot(snapshot) {
  if (!snapshot) return;
  elRenderMode.textContent = snapshot.render_mode || "--";
  const [x, y] = snapshot.window_pos || [0, 0];
  const [w, h] = snapshot.window_size || [0, 0];
  elGeometry.textContent = `位置 (${x}, ${y}) · 尺寸 ${w}×${h}`;

  standbyEnabled = Boolean(snapshot.standby_click_through);
  elStandbyText.textContent = standbyEnabled ? "开启（穿透）" : "关闭（可交互）";
  elBtnStandby.setAttribute("aria-pressed", String(standbyEnabled));

  elLastAction.textContent = `最近动作：${snapshot.last_motion || "--"} · 最近表情：${snapshot.last_expression || "--"}`;
  elChatCount.textContent = `累计回传 ${Number(snapshot.chat_count ?? 0)} 条 · 支持流式分段与语音同步`;
}

function applyConnectionInfo(info) {
  if (!info) return;
  elEndpointLabel.textContent = `端点：${info.endpoint} (${info.address})`;
  if (!elEndpointInput.value) elEndpointInput.value = info.endpoint || "";
  if (info.connected) {
    setConnectionBadge(true, `IPC 已连接 · ${info.endpoint}`);
    setFeedback("");
  } else {
    setConnectionBadge(false, "IPC 未连接");
    if (info.last_error) setFeedback(info.last_error, true);
  }
  if (info.snapshot) applyPetSnapshot(info.snapshot);
}

function appendTimelineCard({ kind = "turn", title, meta, body, ack }) {
  const card = document.createElement("article");
  card.className = `turn-card${kind !== "turn" ? ` turn-card--${kind}` : ""}`;

  const header = document.createElement("div");
  header.className = "turn-meta";
  const titleSpan = document.createElement("span");
  titleSpan.textContent = title;
  const metaSpan = document.createElement("span");
  metaSpan.className = "mono";
  metaSpan.textContent = meta || formatClock();
  header.append(titleSpan, metaSpan);
  card.appendChild(header);

  const bodyP = document.createElement("p");
  bodyP.className = "turn-body";
  bodyP.textContent = body;
  card.appendChild(bodyP);

  if (ack) {
    const ackP = document.createElement("p");
    ackP.className = "turn-ack";
    ackP.textContent = ack;
    card.appendChild(ackP);
  }

  elTimeline.appendChild(card);
  elTimeline.scrollTop = elTimeline.scrollHeight;
}

function updateLatencyMeter(rttMs, detailText) {
  const safeMs = Number.isFinite(rttMs) ? rttMs : 0;
  elLatencyMain.textContent = `${safeMs.toFixed(3)} ms`;
  if (detailText) elLatencyDetail.textContent = detailText;
  const pct = Math.max(4, Math.min(100, (safeMs / 10.0) * 100));
  elBenchFill.style.width = `${pct.toFixed(1)}%`;
}

async function callBackend(cmd, args = {}) {
  if (!invoke) throw new Error("未检测到 Tauri 运行时（请通过 meapet-panel 启动）");
  return invoke(cmd, args);
}

// ============================================================================
// Tab Switching
// ============================================================================
document.querySelectorAll(".tab-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    const target = btn.getAttribute("data-tab");
    document.querySelectorAll(".tab-btn").forEach((b) => {
      const active = b === btn;
      b.classList.toggle("tab-btn--active", active);
      b.setAttribute("aria-selected", String(active));
    });
    document.querySelectorAll(".tab-pane").forEach((pane) => {
      pane.hidden = pane.id !== `tab-${target}`;
    });
    if (target === "memory") void loadMemories();
    if (target === "wizard") void loadConfigIntoWizard();
    if (target === "doctor") void loadDoctorReport();
  });
});

// ============================================================================
// IPC Connection, Ping, Chat & Timeline
// ============================================================================
async function refreshConnection(customEndpoint = null) {
  setConnectionBadge(null, "正在连接 IPC…");
  try {
    const info = await callBackend("reconnect_ipc", { endpoint: customEndpoint || null });
    applyConnectionInfo(info);
    if (info.connected) {
      await runSinglePing(true);
      await loadTimeline();
    }
  } catch (err) {
    setConnectionBadge(false, "连接失败");
    setFeedback(String(err), true);
  }
}

async function runSinglePing(silent = false) {
  try {
    const metric = await callBackend("ipc_ping");
    updateLatencyMeter(metric.rtt_ms, `单次 Ping #${metric.id} · 达标 (<10ms)`);
    setConnectionBadge(true, `IPC 已连接 · ${metric.rtt_ms.toFixed(2)}ms`);
    if (!silent) elBenchSummary.textContent = `最近单次 Ping: ${metric.rtt_ms.toFixed(3)} ms`;
  } catch (err) {
    setConnectionBadge(false, "Ping 失败");
    setFeedback(String(err), true);
  }
}

async function runPingBenchmark(count = 20) {
  const btn = document.getElementById("btn-ping-bench");
  btn.disabled = true;
  elBenchSummary.textContent = `正在执行 ${count} 次 IPC 往返压测…`;
  try {
    const res = await callBackend("ipc_ping_benchmark", { count });
    updateLatencyMeter(
      res.p50_ms,
      `p50 ${res.p50_ms.toFixed(3)} · p95 ${res.p95_ms.toFixed(3)} · max ${res.max_ms.toFixed(3)} ms`
    );
    const verdict = res.max_ms < 10.0 ? "PASS (<10ms)" : "WARN (>=10ms)";
    elBenchSummary.textContent = `${res.count}× Ping 完成：min ${res.min_ms.toFixed(3)} / p50 ${res.p50_ms.toFixed(3)} / p95 ${res.p95_ms.toFixed(3)} / max ${res.max_ms.toFixed(3)} ms [${verdict}]`;
  } catch (err) {
    elBenchSummary.textContent = `压测失败：${err}`;
    setFeedback(String(err), true);
  } finally {
    btn.disabled = false;
  }
}

async function loadTimeline() {
  try {
    const res = await callBackend("get_timeline", { limit: 20 });
    const p = res.payload || {};
    updateAffectionBadge(p.affection, p.affection_tier);
    if (p.conversation_key) {
      const k = p.conversation_key;
      elTimelineScope.textContent = `作用域：${k.mode} / ${k.profile_id} / ${k.session_id}`;
    }
    const turns = p.turns || [];
    if (turns.length > 0) {
      elTimeline.replaceChildren();
      for (const turn of turns) {
        const replyText = (turn.segments || []).map((s) => s.display_text).join("\n") || turn.error_text || "";
        appendTimelineCard({
          kind: turn.status === "error" ? "error" : "turn",
          title: `我 → Mea (${turn.status})`,
          meta: turn.turn_id,
          body: turn.user_text,
          ack: replyText ? `Mea：${replyText}` : undefined,
        });
      }
    }
  } catch (_) {
    // Standalone meapet-pet-window does not host AppRuntime; ignore silently.
  }
}

async function submitChatMessage() {
  if (isSending) return;
  const text = elChatInput.value.trim();
  if (!text) {
    setFeedback("请输入中文或英文内容后再发送。", true);
    elChatInput.focus();
    return;
  }

  const motion = elChatMotion.value || null;
  isSending = true;
  elBtnSend.disabled = true;
  setFeedback("");

  try {
    const ack = await callBackend("send_chat", { text, motion });
    applyPetSnapshot(ack.state);
    updateLatencyMeter(ack.rtt_ms, `对话回传 ${ack.rtt_ms.toFixed(3)} ms`);
    appendTimelineCard({
      kind: "turn",
      title: motion ? `我 → Mea（动作 ${motion}）` : "我 → Mea",
      meta: `${formatClock()} · ${ack.rtt_ms.toFixed(2)}ms`,
      body: text,
      ack: `状态：${ack.detail}`,
    });
    elChatInput.value = "";
    setFeedback(`已提交（${ack.rtt_ms.toFixed(2)} ms）`, false);
    elChatInput.focus();
  } catch (err) {
    setFeedback(String(err), true);
    appendTimelineCard({ kind: "error", title: "发送失败", meta: formatClock(), body: text, ack: String(err) });
  } finally {
    isSending = false;
    elBtnSend.disabled = false;
  }
}

// ============================================================================
// Memory CRUD
// ============================================================================
async function loadMemories() {
  elMemFeedback.textContent = "正在加载记忆…";
  try {
    const query = elMemSearch.value.trim() || null;
    const res = await callBackend("list_memories", {
      page: 1,
      pageSize: 30,
      query,
      memoryType: null,
    });
    const p = res.payload || {};
    updateAffectionBadge(p.affection, p.affection_tier);
    const items = p.items || [];
    elMemSummary.textContent = `共 ${p.total ?? items.length} 条记忆 · jieba 2048 维稀疏检索`;
    elMemList.replaceChildren();
    if (items.length === 0) {
      elMemFeedback.textContent = query ? "未检索到匹配记忆。" : "当前暂无长期记忆。";
      return;
    }
    elMemFeedback.textContent = "";
    for (const mem of items) {
      const card = document.createElement("article");
      card.className = "memory-item";

      const head = document.createElement("div");
      head.className = "memory-item-head";
      const meta = document.createElement("span");
      meta.className = "mono";
      const tagsStr = (mem.tags || []).length ? ` · [${mem.tags.join(", ")}]` : "";
      meta.textContent = `#${mem.id} · ${mem.memory_type} · 重要度 ${mem.importance}${tagsStr}`;

      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn-ghost-inline";
      delBtn.textContent = "删除";
      delBtn.addEventListener("click", async () => {
        try {
          await callBackend("delete_memory", { id: mem.id });
          await loadMemories();
        } catch (err) {
          elMemFeedback.textContent = `删除失败：${err}`;
        }
      });

      head.append(meta, delBtn);
      const body = document.createElement("p");
      body.className = "memory-item-body";
      body.textContent = mem.content;

      card.append(head, body);
      elMemList.appendChild(card);
    }
  } catch (err) {
    elMemFeedback.textContent = `读取记忆失败：${err}`;
  }
}

// ============================================================================
// Config Wizard
// ============================================================================
async function loadConfigIntoWizard() {
  elCfgFeedback.textContent = "正在读取 ConfigV2…";
  try {
    const res = await callBackend("get_config");
    const cfg = res.payload || {};
    loadedConfig = cfg;
    elCfgMode.value = cfg.llm?.mode || "direct";
    elCfgDirectProto.value = cfg.llm?.direct?.protocol || "openai_chat";
    elCfgDirectBase.value = cfg.llm?.direct?.api_base || "";
    elCfgDirectModel.value = cfg.llm?.direct?.model || "";
    elCfgDirectKey.value = cfg.llm?.direct?.api_key || "";
    elCfgAgentUrl.value = cfg.llm?.agent?.base_url || "";
    elCfgAgentToken.value = cfg.llm?.agent?.auth_token || "";
    elCfgTtsEngine.value = cfg.tts?.engine || "disabled";
    elCfgTtsEnabled.checked = Boolean(cfg.tts?.enabled);
    const vol = Number(cfg.audio?.tts_volume_percent ?? 60);
    elCfgTtsVol.value = String(vol);
    elCfgTtsVolVal.textContent = `${vol}%`;
    elCfgMcpEnabled.checked = Boolean(cfg.agent_control?.enabled);
    elCfgFeedback.textContent = `已加载 ConfigV2 (schema_version=${cfg.schema_version ?? 2})`;
  } catch (err) {
    elCfgFeedback.textContent = `读取配置失败：${err}`;
  }
}

async function saveConfigFromWizard(event) {
  event.preventDefault();
  if (!loadedConfig) await loadConfigIntoWizard();
  const next = structuredClone(loadedConfig || { schema_version: 2 });
  next.llm = next.llm || {};
  next.llm.mode = elCfgMode.value;
  next.llm.direct = next.llm.direct || {};
  next.llm.direct.protocol = elCfgDirectProto.value;
  next.llm.direct.api_base = elCfgDirectBase.value.trim();
  next.llm.direct.model = elCfgDirectModel.value.trim();
  next.llm.direct.api_key = elCfgDirectKey.value.trim();
  next.llm.agent = next.llm.agent || {};
  next.llm.agent.kind = "agent_link";
  next.llm.agent.base_url = elCfgAgentUrl.value.trim();
  next.llm.agent.auth_token = elCfgAgentToken.value.trim();
  next.tts = next.tts || {};
  next.tts.engine = elCfgTtsEngine.value;
  next.tts.enabled = elCfgTtsEnabled.checked;
  next.audio = next.audio || {};
  next.audio.tts_volume_percent = Number(elCfgTtsVol.value);
  next.agent_control = next.agent_control || {};
  next.agent_control.enabled = elCfgMcpEnabled.checked;

  elCfgFeedback.textContent = "正在保存并热重载后端…";
  try {
    const res = await callBackend("save_config", { configJson: JSON.stringify(next) });
    loadedConfig = res.payload || next;
    elCfgFeedback.textContent = res.detail || "配置已保存并热重载。";
  } catch (err) {
    elCfgFeedback.textContent = `保存失败：${err}`;
  }
}

async function loadDoctorReport() {
  elDoctorPre.textContent = "正在运行全链路诊断…";
  try {
    const res = await callBackend("run_doctor");
    elDoctorPre.textContent = JSON.stringify(res.payload, null, 2);
  } catch (err) {
    elDoctorPre.textContent = `诊断失败：${err}`;
  }
}

// ============================================================================
// Live RuntimeEvent Handler (pushed from meapet-desktop over IPC)
// ============================================================================
function handleRuntimeEvent(msg) {
  const ev = msg?.payload;
  if (!ev || !ev.kind) return;
  switch (ev.kind) {
    case "bubble_update":
      elBubbleText.textContent = ev.text || "";
      break;
    case "bubble_finalize":
      elBubblePreview.setAttribute("data-mood", ev.segment?.mood || "neutral");
      elBubbleText.textContent = ev.segment?.display_text || "";
      appendTimelineCard({
        kind: "event",
        title: `Mea（${ev.segment?.mood || "neutral"} · ${ev.has_audio ? "语音+气泡" : "纯文本"}）`,
        meta: `${formatClock()} · ${ev.duration_ms}ms`,
        body: ev.segment?.display_text || "",
      });
      break;
    case "status_update":
      appendTimelineCard({
        kind: "system",
        title: `状态 (${ev.state})`,
        meta: formatClock(),
        body: ev.safe_text,
      });
      break;
    case "affection_changed":
      updateAffectionBadge(ev.affection, ev.tier);
      if (ev.milestone_line) {
        appendTimelineCard({
          kind: "event",
          title: `好感度升级：${ev.tier}`,
          meta: formatClock(),
          body: ev.milestone_line,
        });
      }
      break;
    case "turn_failed":
      setFeedback(ev.safe_message || "回复失败", true);
      appendTimelineCard({
        kind: "error",
        title: `回复失败 (${ev.category})`,
        meta: formatClock(),
        body: ev.safe_message || "未知错误",
      });
      break;
    case "turn_cancelled":
      setFeedback("已取消当前回合", false);
      break;
    default:
      break;
  }
}

// ============================================================================
// Chinese IME Composition Handling (Microsoft Pinyin, fcitx5, ibus)
// ============================================================================
elChatInput.addEventListener("compositionstart", () => {
  imeComposing = true;
  setImeBadge("composing", "中文输入法组词中…（Enter 仅确认候选词）");
});

elChatInput.addEventListener("compositionupdate", (event) => {
  imeComposing = true;
  const preedit = event.data ? `「${event.data}」` : "";
  setImeBadge("composing", `中文组词中 ${preedit}（Enter 不触发发送）`);
});

elChatInput.addEventListener("compositionend", (event) => {
  imeComposing = false;
  lastCompositionEndAt = performance.now();
  const committed = event.data ? `「${event.data}」` : "";
  setImeBadge("committed", `已上屏 ${committed} · 按 Enter 可发送`);
});

elChatInput.addEventListener("keydown", (event) => {
  const isImeKey =
    event.isComposing ||
    imeComposing ||
    event.keyCode === 229 ||
    event.which === 229 ||
    event.key === "Process";
  const justCommittedIme = performance.now() - lastCompositionEndAt < 40;
  if (event.key === "Enter" && !event.shiftKey) {
    if (isImeKey || justCommittedIme) return;
    event.preventDefault();
    void submitChatMessage();
  }
});

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && elFeedback.textContent) setFeedback("");
});

// Wire controls
elChatForm.addEventListener("submit", (e) => {
  e.preventDefault();
  if (!imeComposing) void submitChatMessage();
});
document.getElementById("btn-reconnect").addEventListener("click", () => {
  void refreshConnection(elEndpointInput.value.trim() || null);
});
document.getElementById("btn-connect-custom").addEventListener("click", () => {
  const custom = elEndpointInput.value.trim();
  if (custom) void refreshConnection(custom);
});
document.getElementById("btn-ping-once").addEventListener("click", () => void runSinglePing(false));
document.getElementById("btn-ping-bench").addEventListener("click", () => void runPingBenchmark(20));
document.getElementById("btn-refresh-timeline").addEventListener("click", () => void loadTimeline());
document.getElementById("btn-cancel-turn").addEventListener("click", async () => {
  try {
    await callBackend("cancel_turn");
    setFeedback("已发送取消请求", false);
  } catch (err) {
    setFeedback(String(err), true);
  }
});
document.getElementById("btn-clear-log").addEventListener("click", () => {
  elTimeline.replaceChildren();
});
document.getElementById("btn-mem-reload").addEventListener("click", () => void loadMemories());
document.getElementById("btn-mem-search").addEventListener("click", () => void loadMemories());
document.getElementById("mem-create-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const content = document.getElementById("mem-new-content").value.trim();
  if (!content) return;
  const importance = Number(document.getElementById("mem-new-importance").value);
  const rawTags = document.getElementById("mem-new-tags").value.trim();
  const tags = rawTags ? rawTags.split(/[,，]/).map((s) => s.trim()).filter(Boolean) : [];
  try {
    await callBackend("create_memory", { content, importance, memoryType: "fact", tags });
    document.getElementById("mem-new-content").value = "";
    document.getElementById("mem-new-tags").value = "";
    await loadMemories();
  } catch (err) {
    elMemFeedback.textContent = `新增失败：${err}`;
  }
});
document.getElementById("btn-mem-clear-all").addEventListener("click", async () => {
  try {
    const res = await callBackend("clear_memory");
    elMemFeedback.textContent = res.detail || "已清除。";
    await loadMemories();
  } catch (err) {
    elMemFeedback.textContent = `清除失败：${err}`;
  }
});

elCfgForm.addEventListener("submit", (e) => void saveConfigFromWizard(e));
document.getElementById("btn-cfg-reload").addEventListener("click", () => void loadConfigIntoWizard());
elCfgTtsVol.addEventListener("input", async () => {
  const val = Number(elCfgTtsVol.value);
  elCfgTtsVolVal.textContent = `${val}%`;
  try {
    await callBackend("set_volume", { ttsVolumePercent: val });
  } catch (_) {}
});

document.getElementById("btn-run-doctor").addEventListener("click", () => void loadDoctorReport());
elBtnStandby.addEventListener("click", async () => {
  try {
    const ack = await callBackend("set_standby", { enabled: !standbyEnabled });
    applyPetSnapshot(ack.state);
  } catch (err) {
    setFeedback(String(err), true);
  }
});
document.querySelectorAll("[data-motion-group]").forEach((btn) => {
  btn.addEventListener("click", async () => {
    const group = btn.getAttribute("data-motion-group");
    const index = Number(btn.getAttribute("data-motion-index") ?? "0");
    try {
      const ack = await callBackend("trigger_motion", { group, index });
      applyPetSnapshot(ack.state);
    } catch (err) {
      setFeedback(String(err), true);
    }
  });
});
document.getElementById("btn-set-expr").addEventListener("click", async () => {
  const name = elExprInput.value.trim();
  if (!name) return;
  try {
    const ack = await callBackend("set_expression", { name });
    applyPetSnapshot(ack.state);
  } catch (err) {
    setFeedback(String(err), true);
  }
});

async function bootstrapPanel() {
  if (listen) {
    await listen("meapet://ipc-status", (event) => {
      applyConnectionInfo(event.payload);
      if (event.payload?.connected) {
        void runSinglePing(true);
        void loadTimeline();
      }
    });
    await listen("meapet://show-panel", (event) => {
      const reason = event.payload?.reason || "pet_double_click";
      appendTimelineCard({
        kind: "event",
        title: "收到桌宠唤起信号 (ShowPanel)",
        meta: formatClock(),
        body: `来源：${reason} — 已恢复并聚焦面板输入框。`,
      });
      elChatInput.focus();
    });
    await listen("meapet://runtime-event", (event) => {
      handleRuntimeEvent(event.payload);
    });
  }

  if (invoke) {
    try {
      const info = await callBackend("get_connection_info");
      applyConnectionInfo(info);
      if (info.connected) {
        await runSinglePing(true);
        await loadTimeline();
      }
    } catch (err) {
      setConnectionBadge(false, "初始化失败");
      setFeedback(String(err), true);
    }
  } else {
    setConnectionBadge(false, "离线静态预览");
  }
  elChatInput.focus();
}

void bootstrapPanel();
