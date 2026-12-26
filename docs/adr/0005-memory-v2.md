# ADR 0005 — Memory v2 记忆系统重构（SQLite Schema v7、混合检索与睡眠期整理）

- **状态**：Accepted / Verified（2026-12-26）
- **背景**：Phase 3 路线图（[`docs/phase3-roadmap.md`](../phase3-roadmap.md) §5）明确淘汰旧版 Python 自动摘要流水线与 2048 维哈希词袋检索，要求以现代本地优先 AI 伴侣记忆架构重新设计 `meapet-memory` 及配套配置、直连上下文与面板管理界面。

---

## 1. 架构决策

1. **模式边界（主攻 Direct 直连模式）**
   - Direct 模式下运行完整的本地记忆引擎（核心档案、双时间线事实/情景记忆、角色每日日记、关键词世界书、时效惦记事项、原文 FTS5 兜底与睡眠期异步整理）。
   - Agent 模式（OpenClaw / Hermes / Agent Link v1）下本地仅保留隔离对话时间线、好感度与桌面互动状态，不写入/不注入本地长期记忆，避免与外部 Agent 自带记忆系统冲突。
2. **写入与整理（Sleep-time Consolidation 睡眠期异步整理）**
   - 前台对话零额外 LLM 调用，仅做轻检索与写原文日志；
   - 后台在空闲达到 `idle_minutes`（默认 10 分钟）且未整理消息 ≥ `min_messages`（默认 4 条），或积累满 `max_batch_messages`（默认 24 条）时，通过 `meapet-core::memory_worker` 异步调用 Direct LLM（支持独立便宜模型 / 本地 Ollama 覆盖，默认复用 `llm.direct`）执行结构化 JSON 整理，并支持面板一键手动触发；
   - 关闭自动整理或模型失败时优雅退化为原文 FTS5 + 手动维护，未整理消息保持 `consolidated = 0` 自动重试。
3. **存储真源与检索底座（SQLite Schema v7 + FTS5 + 可选 Embedding RRF）**
   - 升级 `SCHEMA_VERSION` 从 `6` 至 `7`；打开老库前仍自动物理备份 `mea_memory.db.bak.<ts>`，原地无损迁移并自动用 `jieba-rs` 回填 `memories_fts` / `chat_history_fts` 倒排索引。
   - 检索融合 4 路能力：Lorebook 关键词确定性触发 → SQLite FTS5 BM25（`jieba-rs` 搜索分词 + CJK 二元组保底）→ 可选 OpenAI `/v1/embeddings` / Ollama `/api/embed` 稠密向量余弦扫描（2 秒前台超时保护）→ RRF 融合排序 + 重要度/时效/访问强化；记忆召回稀疏时自动由 `chat_history_fts` 原文片段兜底。
   - 支持一键导出人类可读的 Markdown 记忆本。
4. **Prompt Prefix Cache 友好拼装与双时间线软失效**
   - Direct 模式不再将动态记忆与 80 字截断聊天记录塞入单条 `system` 消息；
   - 改为：`system` 固定输出协议 + 冻结核心档案槽位（默认 1,000 字上限）+ 钉选记忆 + 好感状态（保持前缀缓存命中）；中间为真实多轮 `user`/`assistant` 滑动窗口；动态召回块（世界书 / 惦记事项 / 近两天日记 / 相关回忆 / 原文兜底）紧贴当前用户消息注入。
   - 冲突更新采用双时间线软失效（`valid_from` / `valid_until` / `superseded_by`），保留历史可追溯并支持面板恢复；`pinned` / `locked` / `user_edited` 项受写入保护。
5. **多渠道分域隔离与隐私红线**
   - `MemoryScope::Owner`：桌面主会话 + `memory.owner_onebot_user_ids` 白名单内 QQ 私聊；
   - `MemoryScope::OneBotGroup(<gid>)` 与非主人 `MemoryScope::OneBotUser(<uid>)` 严格分域隔离，**绝不注入主人核心档案、好感度、日记或惦记事项**，也不允许跨域污染；
   - 主动看屏 Watcher（`source == "watcher"`）画面观测严格临时上下文，**绝不写入 `chat_history` 或长期记忆库**。

---

## 2. 落地范围

- [`crates/meapet-memory`](../../crates/meapet-memory)：拆分为 `types.rs`、`schema.rs`、`embedding.rs`、`retrieval.rs`、`consolidation.rs`、`export.rs` 与 `lib.rs`；严格保持 0 UI / 0 HTTP / 0 tokio 依赖。
- [`crates/meapet-config`](../../crates/meapet-config/src/memory.rs)：新增 `MemoryConfig`（睡眠整理、独立模型覆盖、可选 Embedding、检索预算、主人 QQ 白名单与 `$ENV_VAR` 密钥脱敏）。
- [`crates/meapet-direct`](../../crates/meapet-direct/src/embedding.rs)：新增 `DirectClient::complete_text`（4 协议非流式文本完成）与 `EmbeddingClient`（OpenAI / Ollama）。
- [`crates/meapet-core`](../../crates/meapet-core/src/memory_worker.rs)：接通分域路由、Prompt Cache 友好多轮 Direct 回合、Watcher 不落库隐私护栏、后台睡眠期调度器与全量新 `PanelCommand` 处理器。
- [`crates/meapet-protocol`](../../crates/meapet-protocol/src/messages.rs) & [`apps/meapet-panel`](../../apps/meapet-panel)：新增完整记忆本 IPC/Tauri 命令，升级 Tab 2 为 5 子视图“伴侣记忆本”（核心档案 / 记忆流 / 角色日记 / 世界书 / 惦记事项 + 分域切换 + 立即整理 + Markdown 导出），向导新增 6.5 记忆配置区，保持 0 XSS 危险汇。

---

## 3. 验证结果（2026-12-26 Windows x64）

- **全仓单测与集成测试**（`cargo test --workspace --locked`）：**`157 passed, 0 failed, 0 ignored`**
  - 含 Schema v6 → v7 物理备份与 FTS5 回填实测、混合 RRF + 稠密向量 + 世界书 + 惦记事项 + QQ 群聊防泄露隐私测试、睡眠期整理与锁定保护测试，以及 `meapet-core` Mock HTTP（SSE + 非流式整理 + `/v1/embeddings` + Watcher 不落库 + QQ 群隔离）端到端测试。
- **严格 Clippy**：`cargo clippy --workspace --all-targets --locked -- -D warnings` 与 `--all-features` 均 **0 警告**。
- **依赖与安全审计**：
  - `meapet-memory`：0 UI / 图形 / WebView / HTTP / tokio 依赖；
  - `meapet-core`：0 UI / 图形 / WebView 依赖；
  - `apps/meapet-panel/ui/`：0 XSS 危险汇，`node --check apps/meapet-panel/ui/app.js` 通过。
