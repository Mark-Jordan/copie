# Personal Agent 实施笔记 — 子任务 A（Harness 核心 / 数据与协议）

> 契约：`docs/personal-agent-contract.md`（阶段 0 已冻结）。本文件记录 A 落地时的
> 契约缺口/实现选择，供整合者与 B/C 对齐。

## 1. 已交付（A owner 文件）

- `pi_backend/projects.rs`：`ProjectRecord` / `ProjectStore`（`~/.copie/projects/<id>.json`，原子写）、
  `PersonalRecord`（`~/.copie/personal.json`）、`canonical_root()`（git toplevel，失败用规范化目录；
  Windows 小写盘符 + `/` 分隔符 + 去 `\\?\` 前缀）、`resolve_project_root()`（自动建目录、拒绝 `..`、
  相对/缺省 root 必须落在 Personal cwd 下、符号链接穿越被拒）、`slugify`、`new_id`。
- `pi_backend/questions.rs`：`QuestionRecord` / `QuestionStore`（`~/.copie/questions/<id>.json`）、
  状态机（`open/clarifying/awaiting_user/answered/closed/timed_out`）、clarify ≤3 轮 / ≤4 问 / ≤400 字、
  卡片 ≤600 字 / ≤3 选项、同项目同主题 24h 合并、`ask_user` 才进 `awaiting_user`、超时、
  一次性提醒集合。
- `pi_backend/messages.rs`：`Message` 信封 + 9 种 `kind`、投递策略（`msg_id` 去重、progress 30s 合并、
  唤醒仅 `result/blocked/question/clarify/clarify_answer`、冷却 60s、每日上限 50、`background_wake` 开关）、
  summary 上限（800 / progress·clarify·clarify_answer 400）、7.10 结果字段类型与
  `validate_result_evidence`（`E_TEST_EVIDENCE_REQUIRED` / `E_TEST_INTEGRITY`）、审计滚动写。
- `pi_backend/grants.rs`：`CrossProjectGrant` / `GrantStore`（`~/.copie/grants/cross_project.json`）、
  `expiry_mode`（task/once/session/long_term，**默认 task，不是 2h TTL**）、`stale_ttl` 24h 滑动、
  `max_lifetime` 7d、ops/paths/memory_access 校验、worker child grant 只能收窄 + 父撤销级联、
  任务/会话/归档失效（写失效原因）、`E_SCOPE_AUTH_REQUIRED` 载荷、审计 `cross_project.jsonl`（5MB / 10k 行滚动）。
- `pi_backend/subagents.rs`：
  - `SubagentRecord` 新字段（role/project_id/worker_function/needs_user/question_id/prompt_version/prompt_hash/task_brief，全部 `serde(default)`）；
  - `AgentsConfig` 新字段（personal=true、background_wake=true、project_workers=3、compact_percent=80、clarify_rounds=3、clarify_timeout_min=30，全部带默认值）；
  - `validate_spawn_parent`（root 或 role=project 可派生；worker/personal 拒绝）；
  - 角色上限：Personal→项目总管 8、项目总管→worker 默认 3（可配 1..=4，硬上限 4）、全局 worker 12；活跃只算 `running`/`starting`；
  - `handle_rpc` 新分支：`project_list/create/send/clarify/status`、`ask_user`、`question_answer`、
    `request_cross_project_access`、`cross_project_grants/revoke`、`personal_relocate`、`memory_*`（转发 B 的 `memory.rs`）；
  - `report` 扩展（9 种 kind、project 的 question/blocked → `waiting_agent` + QuestionRecord、result → 项目 `done/failed` + 任务 grant 失效、needs_user 仅建议、测试真实性字段校验 + 审计 `~/.copie/audit/test_integrity.jsonl`）；
  - `spawn`/`swarm`/`send` 扩展（`worker_function`、`task_brief` 渲染、`grant_id` 子 grant、`cwd` 默认项目根）；
  - `base_options` 注入 `COPIE_AGENT_ROLE`/`COPIE_PROJECT_ID`/`COPIE_WORKER_FUNCTION` 与 B 的 `prompts::static_system`；
  - `reparent_children` / `move_pending`；`deliver_to_parent` 走策略引擎（有 live worker 直接注入，无 worker 且策略允许则 self-wake `start_resume`，否则 pending）。
- `pi_backend/mod.rs`：`BridgeContext` 持有 `ProjectStore/QuestionStore/GrantStore/DeliveryPolicy/explicit_results`；
  注册 `mod grants/memory/messages/projects/prompts/questions`；`agent_settled`：project 每回合自动回报（显式 result 去重）+ 更新注册表；Personal settle 检查未处理问题提醒一次；
  `ensure_personal_session` 在桥启动时确保 Personal 会话存在（复用 `personal.json` 记录的会话，缺失时以 role=personal 新建并 `set_session_name("Personal Agent")`）；
  `take_pending` 消费点扩到 `Watch` 后 / `Send` 前；`Command::RelocatePersonal` → fork 新 Personal 会话、停旧 worker、`reparent_children`/`move_pending`、更新 `personal.json`、发 `Update::PersonalRelocated`；`memory_*` RPC 转发（caller 由 Bridge 绑定）。
- `pi_backend/rpc.rs`：`PiSpawnOptions.fork: Option<PathBuf>` → `pi --fork <session file>`（不带 `--session`）。
- `pi_backend/sessions.rs`：`SessionMeta::info` 优先 `SubagentRecord.parent_session_id`；填 `role/project_id/project_origin/worker_function`（新增 `info_with` 便于测试）。
- `harness.rs`：`Command::RelocatePersonal { working_dir, request_id }`、`Update::PersonalRelocated { session, previous_session_id }`（jcode 桥返回 `CommandFailed` 说明不可用）。
- `../jcode/crates/jcode-harness-api/src/events.rs`：`SessionInfo` 新增 4 个 `Option<String>` 字段（serde default/skip）。
  - **jcode 目录在本机不是 git 仓库**（无 `.git`），改动只在磁盘上，无法按 AGENTS 在 Jcode 仓库提交；整合时请确认如何落库。
  - 为让 jcode 自身继续编译，给 jcode 里 60+ 处 `SessionInfo { .. }` 字面量补了 4 个 `None` 字段（含 jcode-tui/serverless/import-core/sdk 测试），全部是机械添加。

## 2. 与契约/其他 Agent 的差异与缺口

1. **`prompts.rs` 实际签名与契约 §7 不同（以 B 的实现为准）**：
   `PromptProfile` 是枚举（`Personal|ProjectLead|Worker(String)`），`static_system(&PromptProfile) -> Result<(String,String), String>`，
   `prompt_version(&profile) -> String`，`prompt_hash(&profile) -> String`，`render_task(template, &Value) -> Result<String, String>`。
   A 的调用点已按 B 的实际签名接好（`subagents.rs::base_options` / `render_worker_brief` / `project_send`）。
2. **`memory.rs` 的 `Caller` 与 §7 一致**（`role/session_id/project_id/root`）；A 已转发 `memory_search/save/update/forget/read` 与
   `memory_candidates/promote/reject/feedback/demote`（后者把 RPC 名放进 `action` 字段，供 B 的 `promote_candidates` 分派）。
   `test_integrity` 审计走 B 的 `memory::audit_test_integrity_at(&ctx.audit_dir, entry)`（单写者）。
3. **`Update::PersonalRelocated` 需要 C 在 `workspace.rs` 的 `match update` 加分支**（当前 UI crate 因此编译失败，是预期的 A→C 交接点）。
4. **`SessionInfo` 4 个新字段已加**；pi-gui 内 40 处 `SessionInfo { .. }` 字面量（含 C owner 的 `workspace*.rs` / `sidebar_*.rs` 测试）已机械补 `role/project_id/project_origin/worker_function: None`，请 C 保留。
5. **`needs_user` 语义**：A 的 `report` 对 project 的 question/blocked 只置项目 `waiting_agent` 并写 QuestionRecord；`awaiting_user` / 项目 `waiting_user` 只由 `ask_user`（或 `question_answer` 之后的 answer）触发。
6. **`project_create` 的 `origin`**：Personal 或项目总管通过 `project_create` 创建的项目一律 `origin="agent"`；用户手动注册（其他入口/旧记录）为 `user`/空（旧记录 `origin=""` 时 C 可视为 user）。
7. **`project_dispatch` 的 `allowed_paths`**：MVP 里 dispatch 声明的跨项目 grant 的 `allowed_paths` 为空（=整个目标 root），因为 `project_dispatch` 参数契约没有 paths 字段；`memory_topics` 落到 `memory_access.topics`。需要更细粒度路径时可由 `request_cross_project_access(paths)` 发起。
8. **高风险独立验证豁免字段**：契约只说「且无豁免说明」；A 用 `report` 参数 `verification_exemption: "<非空说明>"` 作为豁免声明（写审计）。如契约要别的字段名请告知。
9. **`clarify_rounds` 配置**：`AgentsConfig.clarify_rounds` 可配 1..=3，但 QuestionStore 的硬上限固定为契约的 3 轮（`CLARIFY_ROUND_MAX`）；配置只用于提示/扩展，Bridge 硬上限仍是 3。
10. **relocate 未做真实 pi 集成测试**：`relocate_personal` 依赖真实 `pi --fork`（本环境无 pi 二进制/模型）；单测覆盖了 `reparent_children`/`move_pending` 与 `--fork` 参数构造（`rpc.rs`），完整 fork 链路由 e2e（`#[ignore]`）或手工验证。
11. **Personal 会话启动创建**：`ensure_personal_session` 在桥的 catalog 线程里运行；没有 pi 二进制时只记录 stderr 并跳过（不会阻塞其他会话）。cwd 取 `personal.json` 记录的 cwd，否则 `home_dir()`。
12. **未做**：`e2e_tests.rs` 新增 live 链路（`#[ignore]` 的真实模型链路）没有新增；`project_status(detail="grants")` 已实现；`memory_*` 的 caller=root（非 agent 角色）返回 `E_SCOPE_DENIED`。

## 3. 自测

- `cargo test -p copie-desktop-harness`：227 passed / 0 failed / 7 ignored（lib），doc-tests 0。
  新增单测覆盖：项目注册表/幂等/root 解析与穿越拒绝、QuestionStore 状态机/澄清上限/24h 合并/卡片上限/超时/提醒一次、
  Message 策略（去重/合并/唤醒 kind/冷却/每日上限/开关）、测试真实性校验正反例 + 审计、
  GrantStore（路径/ops 边界、task 生命周期、24h 空闲、7d 上限、once、任务/会话/归档失效、child 收窄与级联、重启恢复、E_SCOPE_AUTH_REQUIRED 载荷）、
  角色上限与活跃判定、validate_spawn_parent、project RPC 权限与幂等/回滚、project question → waiting_agent、clarify 3 轮上限与跨项目拒绝、
  ask_user/question_answer、project_answer 关闭问题、dispatch grant + revoke 级联、cross_project 请求与通知、worker result 证据校验拒绝与审计、
  项目 result 更新注册表 + 任务 grant 失效、base_options 角色环境与静态提示词、agent_settled 项目自动回报/显式去重/Personal 提醒一次。

## 4. Jcode SDK 改动（需要同步到 Jcode 仓库）

本机 `../jcode` 目录没有 `.git`，改动只在磁盘上；`crates/copie-desktop-harness/Cargo.toml` 通过
`jcode-sdk = { path = "../../../jcode/crates/jcode-sdk", features = ["local-bridge"] }` 依赖它。
上游 Jcode 仓库需落地 `crates/jcode-harness-api/src/events.rs` 中 `SessionInfo` 的这 4 个字段，
并给 jcode 内所有 `SessionInfo { .. }` 字面量补 `None`（本机已补 60+ 处）：

```rust
/// Agent role of this session (`personal`, `project`, or `worker`).
#[serde(default, skip_serializing_if = "Option::is_none")]
pub role: Option<String>,
/// Project this session belongs to (a Project Lead or its worker).
#[serde(default, skip_serializing_if = "Option::is_none")]
pub project_id: Option<String>,
/// Who registered the project: `user` or `agent`.
#[serde(default, skip_serializing_if = "Option::is_none")]
pub project_origin: Option<String>,
/// Worker function (`dev`, `verify`, `review`, `research`, `docs`, `general`).
#[serde(default, skip_serializing_if = "Option::is_none")]
pub worker_function: Option<String>,
```
