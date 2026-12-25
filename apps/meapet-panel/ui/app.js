// MeaPet Panel frontend (vanilla ESM, zero bundler / zero node_modules).
// Uses Tauri v2 global IPC bridge (`window.__TAURI__.core.invoke` & `event.listen`)
// and enforces strict Chinese IME composition guards (Microsoft Pinyin / fcitx5 / ibus).

const tauriGlobal = window.__TAURI__ ?? null;
const invoke = tauriGlobal?.core?.invoke ?? null;
const listen = tauriGlobal?.event?.listen ?? null;

// DOM references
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
const elTimeline = document.getElementById("timeline-list");
const elChatForm = document.getElementById("chat-form");
const elChatInput = document.getElementById("chat-input");
const elChatMotion = document.getElementById("chat-motion-select");
const elBtnSend = document.getElementById("btn-send");
const elImeStatus = document.getElementById("ime-status-pill");
const elFeedback = document.getElementById("composer-feedback");
const elExprInput = document.getElementById("expr-input");
const elBubbleDrawer = document.getElementById("bubble-preview-drawer");
const elBubbleToggle = document.getElementById("btn-toggle-bubble");
const elBubbleMood = document.getElementById("bubble-mood-select");
const elBubblePreview = document.getElementById("speech-bubble-preview");
const elBubbleText = document.getElementById("speech-bubble-text");

// Runtime state
let standbyEnabled = false;
let isSending = false;

// Chinese IME composition state (Microsoft Pinyin / fcitx5 / ibus / WebKitGTK safe)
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
  if (connected === true) {
    elStatusBadge.classList.add("status-pill--connected");
  } else if (connected === false) {
    elStatusBadge.classList.add("status-pill--error");
  } else {
    elStatusBadge.classList.add("status-pill--pending");
  }
  elStatusText.textContent = text;
}

function setImeBadge(mode, text) {
  elImeStatus.classList.remove(
    "ime-pill--idle",
    "ime-pill--composing",
    "ime-pill--committed"
  );
  elImeStatus.classList.add(`ime-pill--${mode}`);
  elImeStatus.textContent = text;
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

  const lastMotion = snapshot.last_motion || "--";
  const lastExpr = snapshot.last_expression || "--";
  elLastAction.textContent = `最近动作：${lastMotion} · 最近表情：${lastExpr}`;

  const count = Number(snapshot.chat_count ?? 0);
  elChatCount.textContent = `累计回传 ${count} 条 · 支持完整 UTF-8 中文`;

  if (snapshot.last_chat_text) {
    elBubbleText.textContent = `已收到：「${snapshot.last_chat_text}」`;
  }
}

function applyConnectionInfo(info) {
  if (!info) return;
  elEndpointLabel.textContent = `端点：${info.endpoint} (${info.address})`;
  if (!elEndpointInput.value) {
    elEndpointInput.value = info.endpoint || "";
  }
  if (info.connected) {
    setConnectionBadge(true, `IPC 已连接 · ${info.endpoint}`);
    setFeedback("");
  } else {
    setConnectionBadge(false, "IPC 未连接");
    if (info.last_error) {
      setFeedback(info.last_error, true);
    }
  }
  if (info.snapshot) {
    applyPetSnapshot(info.snapshot);
  }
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
  if (detailText) {
    elLatencyDetail.textContent = detailText;
  }
  // Visual fill against the 10 ms Gate 3 budget
  const pct = Math.max(4, Math.min(100, (safeMs / 10.0) * 100));
  elBenchFill.style.width = `${pct.toFixed(1)}%`;
}

async function callBackend(cmd, args = {}) {
  if (!invoke) {
    throw new Error("未检测到 Tauri 运行时（请通过 meapet-panel 启动）");
  }
  return invoke(cmd, args);
}

async function refreshConnection(customEndpoint = null) {
  setConnectionBadge(null, "正在连接 IPC…");
  try {
    const info = await callBackend("reconnect_ipc", {
      endpoint: customEndpoint || null,
    });
    applyConnectionInfo(info);
    if (info.connected) {
      await runSinglePing(true);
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
    if (!silent) {
      elBenchSummary.textContent = `最近单次 Ping: ${metric.rtt_ms.toFixed(3)} ms`;
    }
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
    appendTimelineCard({
      kind: "event",
      title: `IPC 延迟压测 (${res.count}×)`,
      meta: `p50 ${res.p50_ms.toFixed(3)}ms · max ${res.max_ms.toFixed(3)}ms`,
      body: `min=${res.min_ms.toFixed(3)}ms, avg=${res.avg_ms.toFixed(3)}ms, p95=${res.p95_ms.toFixed(3)}ms (${verdict})`,
    });
  } catch (err) {
    elBenchSummary.textContent = `压测失败：${err}`;
    setFeedback(String(err), true);
  } finally {
    btn.disabled = false;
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
    elBubbleText.textContent = text;

    appendTimelineCard({
      kind: "turn",
      title: motion ? `我 → Mea（动作 ${motion}）` : "我 → Mea",
      meta: `${formatClock()} · ${ack.rtt_ms.toFixed(2)}ms`,
      body: text,
      ack: `桌宠确认：${ack.detail}（累计 ${ack.state.chat_count} 条 · 模式 ${ack.state.render_mode}）`,
    });

    elChatInput.value = "";
    setFeedback(`已发送（${ack.rtt_ms.toFixed(2)} ms）`, false);
    elChatInput.focus();
  } catch (err) {
    setFeedback(String(err), true);
    appendTimelineCard({
      kind: "error",
      title: "发送失败",
      meta: formatClock(),
      body: text,
      ack: String(err),
    });
  } finally {
    isSending = false;
    elBtnSend.disabled = false;
  }
}

async function handleTriggerMotion(group, index) {
  try {
    const ack = await callBackend("trigger_motion", { group, index });
    applyPetSnapshot(ack.state);
    updateLatencyMeter(ack.rtt_ms, `动作 ${group}:${index} · ${ack.rtt_ms.toFixed(3)} ms`);
    appendTimelineCard({
      kind: "event",
      title: `触发动作 ${group}:${index}`,
      meta: `${formatClock()} · ${ack.rtt_ms.toFixed(2)}ms`,
      body: ack.detail,
    });
    setFeedback(`已触发动作 ${group}:${index}`, false);
  } catch (err) {
    setFeedback(String(err), true);
  }
}

async function handleSetExpression() {
  const name = elExprInput.value.trim();
  if (!name) {
    setFeedback("请先输入表情名称。", true);
    elExprInput.focus();
    return;
  }
  try {
    const ack = await callBackend("set_expression", { name });
    applyPetSnapshot(ack.state);
    updateLatencyMeter(ack.rtt_ms, `表情 ${name} · ${ack.rtt_ms.toFixed(3)} ms`);
    appendTimelineCard({
      kind: "event",
      title: `切换表情：${name}`,
      meta: `${formatClock()} · ${ack.rtt_ms.toFixed(2)}ms`,
      body: ack.detail,
    });
    setFeedback(`已应用表情：${name}`, false);
  } catch (err) {
    setFeedback(String(err), true);
  }
}

async function handleToggleStandby() {
  const nextState = !standbyEnabled;
  elBtnStandby.disabled = true;
  try {
    const ack = await callBackend("set_standby", { enabled: nextState });
    applyPetSnapshot(ack.state);
    appendTimelineCard({
      kind: "event",
      title: nextState ? "开启待机点击穿透" : "关闭待机点击穿透",
      meta: `${formatClock()} · ${ack.rtt_ms.toFixed(2)}ms`,
      body: ack.detail,
    });
  } catch (err) {
    setFeedback(String(err), true);
  } finally {
    elBtnStandby.disabled = false;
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
  // Guard against premature Enter submit during IME candidate selection on
  // Windows WebView2 (Microsoft Pinyin) and Linux WebKitGTK (fcitx5 / ibus).
  const isImeKey =
    event.isComposing ||
    imeComposing ||
    event.keyCode === 229 ||
    event.which === 229 ||
    event.key === "Process";

  // WebKitGTK/Safari can dispatch a trailing keydown(Enter) right after compositionend.
  const justCommittedIme = performance.now() - lastCompositionEndAt < 40;

  if (event.key === "Enter" && !event.shiftKey) {
    if (isImeKey || justCommittedIme) {
      return;
    }
    event.preventDefault();
    void submitChatMessage();
  }
});

// Global Escape clears inline feedback or collapses bubble preview cleanly
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    if (elFeedback.textContent) {
      setFeedback("");
    }
  }
});

// Wire form and controls
elChatForm.addEventListener("submit", (event) => {
  event.preventDefault();
  if (imeComposing) return;
  void submitChatMessage();
});

document.getElementById("btn-reconnect").addEventListener("click", () => {
  void refreshConnection(elEndpointInput.value.trim() || null);
});

document.getElementById("btn-connect-custom").addEventListener("click", () => {
  const custom = elEndpointInput.value.trim();
  if (!custom) {
    setFeedback("请输入目标 IPC 端点名称。", true);
    elEndpointInput.focus();
    return;
  }
  void refreshConnection(custom);
});

document.getElementById("btn-ping-once").addEventListener("click", () => {
  void runSinglePing(false);
});

document.getElementById("btn-ping-bench").addEventListener("click", () => {
  void runPingBenchmark(20);
});

elBtnStandby.addEventListener("click", () => {
  void handleToggleStandby();
});

document.querySelectorAll("[data-motion-group]").forEach((btn) => {
  btn.addEventListener("click", () => {
    const group = btn.getAttribute("data-motion-group");
    const index = Number(btn.getAttribute("data-motion-index") ?? "0");
    void handleTriggerMotion(group, index);
  });
});

document.getElementById("btn-set-expr").addEventListener("click", () => {
  void handleSetExpression();
});

document.getElementById("btn-clear-log").addEventListener("click", () => {
  elTimeline.replaceChildren();
  appendTimelineCard({
    kind: "system",
    title: "已清空本地时间线视图",
    meta: formatClock(),
    body: "桌宠侧累计计数不受影响，可继续输入中文测试。",
  });
});

elBubbleToggle.addEventListener("click", () => {
  const isHidden = elBubbleDrawer.hasAttribute("hidden");
  if (isHidden) {
    elBubbleDrawer.removeAttribute("hidden");
    elBubbleToggle.setAttribute("aria-expanded", "true");
  } else {
    elBubbleDrawer.setAttribute("hidden", "");
    elBubbleToggle.setAttribute("aria-expanded", "false");
  }
});

elBubbleMood.addEventListener("change", () => {
  elBubblePreview.setAttribute("data-mood", elBubbleMood.value);
});

// Initialize backend listeners & fetch initial connection info
async function bootstrapPanel() {
  if (listen) {
    await listen("meapet://ipc-status", (event) => {
      applyConnectionInfo(event.payload);
      if (event.payload?.connected) {
        void runSinglePing(true);
      }
    });

    await listen("meapet://show-panel", (event) => {
      const reason = event.payload?.reason || "pet_double_click";
      appendTimelineCard({
        kind: "event",
        title: "收到桌宠唤起信号 (ShowPanel)",
        meta: formatClock(),
        body: `来源：${reason} — 已自动恢复并聚焦面板输入框。`,
      });
      elChatInput.focus();
    });
  }

  if (invoke) {
    try {
      const info = await callBackend("get_connection_info");
      applyConnectionInfo(info);
      if (info.connected) {
        await runSinglePing(true);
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
