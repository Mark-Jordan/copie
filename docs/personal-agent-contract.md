# Personal Agent 阶段 0：冻结接口契约与文件 ownership

> 来源：`docs/personal-agent-design.md`（v19，8.5.1 + 5.x/6.x/7.10）、`docs/personal-agent-memory.md`（3.2/4.5/5.10）。
> 本文件只冻结契约，不改功能代码。三方可并行依赖；发现缺口先记录在此，由整合者裁决，**不各自改对方文件、不各自复制数据模型/常量/项目根逻辑**。

## 0. 仓库实际路径（与设计文档的差异）

- Harness 目录：`crates/copie-desktop-harness/src/pi_backend/`，现有 `mod.rs`、`rpc.rs`、`sessions.rs`、`subagents.rs`、`launch.rs`、`e2e_tests.rs`。**新增** `projects.rs`、`questions.rs`、`messages.rs`、`grants.rs`（A）、`prompts.rs`、`memory.rs`（B）。
- 扩展资产：`crates/copie-desktop-harness/assets/copie-subagents.js`、`copie-bash.js`。**新增** `crates/copie-desktop-harness/assets/prompts/`（B）。
- `Command` / `Update` 枚举在 `crates/copie-desktop-harness/src/harness.rs`（不在 `pi_backend/`）——归 A。
- 并行代理方案的 `coordination.rs` 与 canonical root 函数**当前不存在**（只有调研文档）。A 需在 `pi_backend/projects.rs` 提供共享 `canonical_root()`，B/C 复用，不另写。
- `SessionInfo` 定义在相邻 Jcode 仓库 `../jcode/crates/jcode-harness-api/src/events.rs`（外部 crate `jcode-sdk`）。按 AGENTS.md，SDK 改动归 A 在 Jcode 仓库做（见 §6）。
- 现有上限常量在 `subagents.rs`：`MAX_CHILDREN_PER_PARENT = 4`、`MAX_CHILDREN_GLOBAL = 6`、`SWARM_MAX_TASKS = 4`。现有 `handle_rpc` 方法：`config/spawn/swarm/send/status/abort/report/swarm_post`。现有 `AgentsConfig { subagents, swarm }` 在 `crates/copie-desktop-ui-core/src/config.rs`。

## 1. 数据结构（字段名/类型/序列化）

所有新结构 `#[derive(Clone, Debug, Default, Serialize, Deserialize)] #[serde(default)]`，时间字段为 `i64` 毫秒（`*_at_ms`），新增字段一律 `Option<T>` + `serde(default)` 兼容旧文件。Bridge 是唯一写者（文件锁 + 原子写）。

### 1.1 ProjectRecord — `~/.copie/projects/<project_id>.json`

```rust
struct ProjectRecord {
    project_id: String,              // proj-<8hex>，稳定，重命名不变
    name: String,
    goal: String,
    root: String,                    // canonical root（git toplevel，失败用规范化 cwd；Windows 小写盘符+统一分隔符）
    origin: String,                  // "user" | "agent"（旧记录/用户手动项目="user"）
    created_dir: bool,               // project_create 自动建目录
    created_by_session_id: Option<String>, // 创建者会话（Personal 或项目总管）
    agent_session_id: String,        // 项目总管 pi 会话 id
    agent_session_file: Option<String>,
    status: String,                  // starting|idle|working|blocked|waiting_agent|waiting_user|done|failed|archived
    last_summary: String,            // 最近回报摘要
    model: Option<String>,
    worker_limit: Option<u32>,       // 覆盖默认 3，合法 1..=4
    created_at_ms: i64,
    updated_at_ms: i64,
    archived: bool,
}
```

- `project_id` 与 canonical root 唯一映射；同 root `project_create` 幂等返回已有项目。
- `waiting_agent`（等项目总管被 Personal 处理）≠ `waiting_user`（等用户）；`needs_user=true` 不得直接置 `waiting_user`。

### 1.2 PersonalRecord — `~/.copie/personal.json`

```rust
struct PersonalRecord {
    session_id: String,
    session_file: Option<String>,
    cwd: String,                      // 默认 sessions::home_dir()
    previous_session_ids: Vec<String>, // fork 替换掉的旧会话，旧会话保留不隐藏
    created_at_ms: i64,
    updated_at_ms: i64,
}
```

### 1.3 QuestionRecord — `~/.copie/questions/<question_id>.json`

```json
{
  "question_id": "q-...",
  "project_id": "proj-...",
  "source_msg_id": "msg-...",
  "state": "open | clarifying | awaiting_user | answered | closed | timed_out",
  "round": 0,
  "needs_user": false,
  "background": "...", "question": "...",
  "options": [{"label": "A", "meaning": "...", "pros": "...", "cons": "...", "reversible": true, "impact": "..."}],
  "recommendation": "...",
  "analysis": "...",
  "basis": "memory:<id> | user_message:<session>:<msg> | conversation_context | inference | rule:<name> | coordination | project_decision",
  "answer": "...", "source": "personal | user",
  "created_at_ms": 0, "updated_at_ms": 0, "expires_at_ms": 0
}
```

状态机（Bridge 校验）：`open → clarifying → open → awaiting_user → answered → closed`；超时 `timed_out`。硬规则：
- 每个 `question_id` 最多 **3** 轮 `clarify`（第 4 次 Bridge 拒绝）；一条 `clarify` ≤4 问且每条带 `q/why/impact`。
- 未 `ask_user` 不得置 `awaiting_user` / 项目 `waiting_user`。
- 同项目同主题 24h 内已有 open → 合并到已有 `question_id`；同 `msg_id` 不重复处理。
- 默认值：`clarify_round_max=3`、每轮 ≤4 问、`clarify`/`clarify_answer` ≤400 字、`ask_user` 卡片 ≤600 字/≤3 问、每回合最多 4 个待决问题、同一时间 1 个待用户卡片、`clarify` 10min 提醒 / 30min 保守处理。

### 1.4 Message 信封（策略引擎 `messages.rs`）

```rust
struct Message {
    msg_id: String,                  // msg-<uuid8>，幂等去重键
    kind: String,                    // task|answer|result|progress|question|blocked|clarify|clarify_answer|notice
    from_session_id: String,
    to_session_id: String,
    project_id: Option<String>,
    question_id: Option<String>,
    reply_to: Option<String>,
    clarify_round: Option<u32>,
    needs_user: Option<bool>,        // 仅建议
    summary: String,                 // ≤800 字（progress/clarify/clarify_answer ≤400 字）
    body: Option<String>,
    options: Option<Vec<QuestionOption>>,
    recommendation: Option<String>,
    basis: Option<String>,
    urgency: Option<String>,         // blocking|non_blocking
    // 7.10 结果字段（见 §3）
    verification_level: Option<String>,
    test_evidence: Option<Vec<TestEvidence>>,
    test_changes: Option<Vec<TestChange>>,
    test_integrity: Option<TestIntegrity>,
    acceptance_evidence: Option<Vec<AcceptanceEvidence>>,
    independent_verification: Option<IndependentVerification>,
    created_at_ms: i64,
}
```

- `error` 不单列 kind：失败作为 `kind=result` + `body`/错误字段（5.7「失败带错误」）。`kind` 枚举固定为上面 9 个。
- 投递策略默认值：progress 合并 30s 只留最新、result 5s 批合并、`msg_id` 去重、唤醒仅 `result/blocked/question/clarify/clarify_answer`、冷却 60s、每日上限 50、`background_wake` 默认开；`progress`/`notice` 只入 pending 不唤醒；`clarify` 不唤醒用户。

### 1.5 CrossProjectGrant — `~/.copie/grants/cross_project.json`

```json
{ "version": 1, "grants": [{
  "grant_id": "grant-<uuid8>",
  "from_project_id": "proj-a", "target_project_id": "proj-b", "target_root": "/canonical/root/b",
  "allowed_paths": ["src/api", "contracts/"],
  "ops": ["read", "write", "exec"],
  "memory_access": {"scope": "project:proj-b", "mode": "read_only",
                    "include": ["MEMORY.md", "topics/", "archive/"], "topics": ["interfaces"]},
  "granted_by": "personal|user|user_confirm|project_link",
  "evidence": {"message_id": "...", "question_id": "...", "quote": "..."},
  "task_id": "...", "session_id": "...",
  "parent_grant_id": null,
  "expiry_mode": "task|once|session|long_term",
  "stale_ttl_ms": 86400000, "max_lifetime_ms": 604800000,
  "last_used_at": "...", "created_at": "...", "expires_at": null,
  "expired_reason": null,
  "status": "active|used|expired|revoked", "revoked_by": null
}]}
```

- 默认 `expiry_mode=task`（**不默认 2h TTL**）、`stale_ttl=24h` 空闲滑动、`max_lifetime=7d`；`long_term` 仅用户显式。失效原因：`task_end|session_end|once_used|stale|max_lifetime|revoked|archive|root_changed|expired`。
- worker child grant：范围/ops ≤ 父、同 expiry、`parent_grant_id` 指向父、父撤销级联。
- 审计 `~/.copie/audit/cross_project.jsonl`（append-only，滚动上限）：`{ts, grant_id?, actor_role, actor_session_id, from_project_id, target_project_id?, target_path, op, tool, task_id?, message_id?, granted_by?, decision: allow|deny|request|approve|revoke|expire, reason?, evidence?}`。
- 永远拒绝写对方项目记忆（即使 grant 含写目录）；不把对方记忆复制进己方。

### 1.6 SubagentRecord 扩展（`pi_backend/subagents.rs`）

在现有字段后追加（全部 `#[serde(default)]`）：

```rust
role: Option<String>,             // "personal"|"project"|"worker"；None 视为 worker（旧记录）
project_id: Option<String>,
worker_function: Option<String>,  // dev|verify|review|research|docs|general；默认 general
needs_user: Option<bool>,
question_id: Option<String>,
prompt_version: Option<String>,   // 如 "common:v2,personal:v11"
prompt_hash: Option<String>,
task_brief: Option<String>,       // 渲染后的任务段（IntentBrief/TaskBrief 产物）
task_role: Option<String>,        // 派发者临时撰写的任务角色覆盖（追加在固定角色提示后）
skills: Option<Vec<String>>,      // 派发者为该 worker 选的 skills 白名单（仅名字）
```

- `status` 增加 `waiting_agent`、`waiting_user`。
- 上限：Personal → 活跃任务负责人默认无限制（`[agents] task_leads_per_personal`，0=无限制，可选 4/8/16/32，最大 32）；任务负责人 → 活跃 worker 默认 3（`[agents] project_workers`，1..=4，硬上限 4）；Personal → 直属 worker 默认 4（`[agents] direct_workers_per_personal`，1..=4）；全局 worker 硬上限 12；root 会话子会话 8；**活跃判定只算 `running`/`starting`**。层级命名：用户可见名称是「任务负责人 / Task Lead」，代码内部 role/key 仍为 `project`/`project_id`/`project_dispatch`（不改名以兼容已有会话与配置）。
- `validate_spawn_parent`：root 或 `role=project` 可派生；`role=worker` 不可派生；`role=personal` 不能调用 `spawn`/`swarm`（personal 用 `project_create` 派项目总管、用 `task_dispatch` 派直属 worker）。
- 新增 store 方法：`reparent_children(old, new)`、`move_pending(old, new)`。

### 1.7 IntentBrief / TaskBrief

`IntentBrief`（7.3.3，随 `project_dispatch` 传；MVP 不落独立文件，存 `task_brief` + 项目总管 `active-work.md`）：

```json
{ "intent_id": "intent-<uuid8>", "source": "user_message|session|project_dispatch",
  "user_quote": "≤300 字", "intent_level": "L0|L1|L2|L3",
  "goal": "≤120 字", "user_scenario": "...", "expected_outcome": "...",
  "scope_in": ["≤5"], "scope_out": ["≤5"],
  "assumptions": [{"text":"...","basis":"repo|memory|convention|inference","confidence":"high|medium|low","reversible":true,"confirmed_by":"assumed|personal|user"}],
  "acceptance_criteria": [{"id":"AC1","criterion":"...","verify":"test|command|manual","weight":1}],
  "risks": ["≤3"], "open_questions": ["..."],
  "refs": ["file:line","project:<id>/topics/...","session:..."],
  "budget": {"soft": "optional", "hard": "optional"} }
```

`TaskBrief`（项目总管 → worker，`subagent`/`swarm`/`subagent_send` 传；渲染进 `task_brief`）：

```rust
struct TaskBrief {
    goal: String, scope_in: Vec<String>, scope_out: Vec<String>,
    assumptions: Vec<Assumption>, acceptance_criteria: Vec<AcceptanceCriterion>,
    dod: Option<String>, refs: Vec<String>, constraints: Vec<String>,
    allowed_paths: Option<Vec<String>>, ops: Option<Vec<String>>,
    budget: Option<String>, output_contract: Option<String>,
    risk_level: Option<String>,     // low|medium|high
    test_commands: Vec<String>,     // verification commands
    diff_refs: Vec<String>,         // reviewer/verify diff references
}
```

必填校验由渲染器/Bridge 拒绝并返回缺项；字段上限见 §4。

### 1.8 记忆相关（B 拥有 `memory.rs`，这里只冻结对外形状）

- 索引条目 `index.json`（每 scope 独立）：`{id, scope, project_id?, kind, file, heading, line, summary(≤200字), tags[], importance(1-3), pinned, visibility?(private|shared), source_project?, source_session, updated_at_ms, last_used_at_ms, use_count, source_projects[], promoted_from?, confidence(0-1), status?(active|probation|deprecated|superseded), expires_at?, evidence_count, confirmed_by?(user|personal|auto)}`。
- 晋升候选 `~/.copie/memory/promotion/candidates.json`：见 memory 5.10（`candidate_id, kind, normalized_key, title, body, tags, source_projects, source_entries, trigger, recurrence_count, distinct_projects_count, confidence, risk, status: pending|needs_user|approved|rejected|merged|conflict|expired, conflict_with, promoted_entry_id, created_at, updated_at, reviewed_by, reviewed_at`）。
- 全局条目内联元数据：`## 标题` 下一行 `<!-- copie-meta: {"id","kind","source_projects","evidence","confidence","status","confirmed_by","created_at","updated_at","expires_at","use_count","last_used_at"} -->`。
- 目录布局：`~/.copie/memory/{MEMORY.md,USER.md,RULES.md,index.json,topics/,playbooks/,daily/,promotion/,sessions/<sid>/,projects/<project_id>/{MEMORY.md,topics/,daily/,sessions/<sid>/,archive/,index.json},backups/}`。
- 注入预算常量：Personal ≤3.5k（core 1.5k + USER 0.8k + active-work 0.5k + recall 0.8k + index 0.2k）、项目总管 ≤1.8k（项目 MEMORY ≤1k + USER 子集 ≤0.5k + 台账 ≤0.3k）、worker 0；单次 read ≤1.5k；检索上限 Personal ≤3 search + ≤2 read/回合。

## 2. RPC / 工具契约

扩展通过现有 `control(method, params)`（token 绑定 caller 会话）调用 Bridge `handle_rpc`；caller 身份由 Bridge 从会话记录/环境变量绑定（`role`/`project_id`/`cwd`/`root`），**不接受模型参数伪造**。环境变量：`COPIE_AGENT_ROLE=personal|project|worker`、`COPIE_PROJECT_ID`、`COPIE_WORKER_FUNCTION`。

### 2.1 新增/扩展 control RPC（`handle_rpc`）

| method | 参数 | 返回 |
|---|---|---|
| `project_list` | `{}` | `{projects:[{project_id,name,root,status,last_summary,agent_session_id,updated_at_ms}]}` |
| `project_create` | `{name, root?, goal?}` | `{project_id, agent_session_id, status, created_dir}`；同 canonical root 幂等；缺省 root = `<personal cwd>/<slug>`（允许自动建目录，拒绝 `..`/符号链接穿越，已存在非空目录直接登记，失败回滚条目） |
| `project_send` | `{project_id, kind:"dispatch"\|"answer", task?, intent, mode?:"auto"\|"steer"\|"follow_up", answer?, question_id?, basis?, involved_projects?, allowed_roots?, ops?, memory_topics?, expiry_mode?, stale_ttl?, max_lifetime?}` | dispatch: `{accepted, delivery, grant_ids?}`；answer: `{accepted, delivery, question_id?}`（`project_dispatch`/`project_answer` 工具共用此 RPC，按 `kind` 区分）；dispatch 必须带结构化 `intent`（IntentBrief），Bridge 自动补 `task_id` 并渲染任务段，缺必填字段（`goal`/`scope_in`/`scope_out`/`acceptance_criteria`/`refs`）返回 `E_INVALID` |
| `project_clarify` | `{project_id, question_id, questions:[{q,why,impact,expected?}]}` | `{accepted, clarify_round}`；≤4 问、≤3 轮、≤400 字，超限拒绝 |
| `project_status` | `{project_id?, detail?:"summary"\|"full"\|"grants"}` | `{projects:[...]}`；默认不含 worker |
| `ask_user` | `{background, question, options?, recommendation?, project_id?, question_id?, urgency?}` | `{question_id, state}`；写 QuestionRecord、置项目 `waiting_user`；卡片 ≤600 字/≤3 问 |
| `question_answer` | `{question_id, answer, source?:"personal"\|"user"}` | `{ok, project_id, delivery}`；关闭 QuestionRecord、`project_answer` 给项目 |
| `request_cross_project_access` | `{target_project_id?, target_root?, ops, reason, paths?, topics?, expiry_mode?}` | `{grant_id?|pending_id, status}`；已覆盖则自动批准（`granted_by=user`，记证据），否则 pending 并通知 Personal |
| `cross_project_grants` | `{project_id?, grant_id?}` | `{grants:[...]}`（Personal 看全部；项目总管只看 own 相关） |
| `cross_project_revoke` | `{grant_id}` | `{revoked:[grant_id...]}`（子 grant 级联，立即生效，写审计） |
| `personal_relocate` | `{working_dir}` | 与 `Command::RelocatePersonal` 同处理：fork 新 Personal 会话、更新 `personal.json`、`reparent_children`/`move_pending`，发 `Update::PersonalRelocated { session, previous_session_id }` |

扩展工具名（`copie-subagents.js`，B 实现）：`project_list`、`project_create`、`project_dispatch`、`project_answer`、`project_clarify`、`project_status`、`ask_user`（仅 `role=personal`）；`request_cross_project_access`、`cross_project_grants`、`memory_search/memory_save/memory_update`（`role=project`）；`memory_*` + `memory_candidates/memory_promote/memory_reject/memory_feedback/memory_demote`（仅 `role=personal`）。工具 → RPC 映射固定为：`project_dispatch→project_send(kind=dispatch)`、`project_answer→project_send(kind=answer)`，其余同名。

**角色工具矩阵（v20 修正 + 直属 worker）**：普通 Agent 工具（`read`/`grep`/`find`/`ls`/`edit`/`write`/`bash`/`powershell`/`bash_task`、`codemode`/`tool_search`/`mcp__*`、skills）对所有角色保留；协作协议工具按角色收窄：Personal 用 `project_*`/`ask_user`/`question_answer`/`task_dispatch`，并对 `task_dispatch` 派出的 worker 使用 `subagent_send`/`subagent_status`/`subagent_abort`（没有 `subagent`/`swarm`/`subagent_report`），项目总管用 `subagent`/`swarm`/`subagent_send`/`subagent_status`/`subagent_abort`，worker 只保留 `subagent_report`（swarm worker 加 `swarm_post`）。Personal 的 `/clear`、自做上限（单文件 ≤2 次写、改后不跑构建测试）由扩展 `tool_call` 钩子硬拦截，超过就要求 `task_dispatch`/`project_dispatch`。

### 2.2 现有 RPC 的扩展参数

- `spawn` / `swarm`：新增 `worker_function?`、`task_brief?`（TaskBrief JSON，`swarm` 支持顶层默认值及每个 task 的 `task_brief`，禁用时逐任务渲染后再起进程；`task_id`/`worker_function` 缺省由 Bridge 填充）、`grant_id?`、`cross_project?`、`cwd?`（阶段 1 默认项目根）。返回增加 `prompt_version`/`prompt_hash`。
- `task_dispatch`（Personal 专属，直属 worker，不建 Project Lead）：参数 `{cwd?, project_id?, task?, label?, worker_function?, goal, scope_in, scope_out, acceptance_criteria, refs?, assumptions?, constraints?, budget?, task_prompt?, skills?}`（或嵌套 `task_brief`）；`goal/scope_in/scope_out/acceptance_criteria/refs` 必填，`cwd` 必须是存在的目录或给已注册 `project_id`（其 root 作为 cwd、预算/审计/记忆归属项目）。按 `worker_brief`（verify/review 用 `reviewer_brief`）渲染任务段、注入 `task_id`，`spawn_child_inner` 以 `parent_session_id=Personal` 起 worker；个人助理直属 worker 上限 4、与 8 个项目总管分开计数，仍受全局 12 worker 上限约束；报告经 `report` 回流 Personal（`subagent_send` 可继续指挥）。worker 完成后在侧栏按其工作目录归入对应项目组（不挂在 Personal 行下）。
  - `risk_level?` / `test_commands?`：写入 `worker_brief` v2 的风险级别与验证命令；`task_prompt?`：派发者按“身份 + 本任务要求”现写的任务角色覆盖对象 `{identity, capabilities?, rules?}`，由 `prompts::render_task_role` 校验（`identity` 必填 ≤80 字符、`capabilities` ≤6 项且每项 ≤120 字符、`rules` ≤4 项且每项 ≤140 字符，总预算 `TASK_ROLE_MAX_TOKENS=520`；非法输入在起进程前返回 `E_INVALID`），追加在固定角色提示词之后（`AgentEnv::task_role`，不替换固定角色、不破坏前缀缓存），并存入 `SubagentRecord.task_role` 供恢复重建。
  - `skills?`：技能白名单（名字或关键词，≤8 项，每次最多保留 10 个；显式命中的条目始终保留）。扩展的 `before_agent_start` 按角色/`worker_function` 对 `systemPromptOptions.skills` 做确定性过滤（personal 4、project 6、worker 4–6），只保留目录条目（名称+描述），SKILL.md 正文仍由模型按需 `read`（渐进披露）；名单同时写入 `COPIE_TASK_SKILLS` 与 `SubagentRecord.skills`。`subagent`（项目总管派 worker）同样接受 `task_prompt`/`skills`。
  - 任务角色覆盖与固定提示词分离：`prompts.rs` 现有 golden/预算只约束静态角色提示；临时 overlay 单独限长，避免“按任务生成提示词”导致前缀缓存失效或提示词膨胀。
- `send`：新增 `task_brief?`、`worker_function?`（新任务时渲染新任务段，不重建静态 system）。
- `report`：接受 `kind`（9 枚举）、`needs_user?`、`question_id?`、`reply_to?`、`options?`、`recommendation?`、`summary`、以及 §3 结果字段。`role=project` 的 `question/blocked` → 项目 `waiting_agent`（不直接 `waiting_user`）+ 生成/复用 `question_id` + 唤醒 Personal；`role=worker` 只能报给项目父会话（`require_child_of`）；`role=project` 回报目标固定为注册表/记录里的 Personal 父会话。
- `config`：返回增加 `personal`/`background_wake`/`project_workers`/`compact_percent`/`clarify_rounds`/`clarify_timeout_min`/`project_daily_budget`/`task_token_budget`/`compact_strategy`/`coordination`/三个层级模型字段供扩展 `syncTools` 使用。
- `file_check`：参数 `{session_id, path, op}`；返回 `{notice, path, op, peers}`。只在 `coordination=true` 时返回同项目根其它会话最近 30 分钟对同一文件的修改提示；不阻断。
- `file_touch`：参数 `{session_id, path, op}`；成功修改后调用。记录触达并通知最近改过同一文件的同项目 peer（运行中 steer，空闲 pending）；返回 `{ok, notified, notice, path}`。
- `file_seen`：参数 `{path}`；成功的 `read` 工具调用后上报。记录该会话最近一次读到该文件的时间，用于后续判断“陈旧读”。
- `file_lease`：参数 `{path, op?, wait_ms?}`；`write`/`edit` 的 `tool_call` 在工具执行前调用。按会话 FIFO 授予同一文件的短期独占租约；持有者未释放时请求阻塞等待（上限 `max(wait_ms, 30s)`；默认 10s）。返回 `{granted, lease_id, waited_ms, stale, path, reason?}`；超时返回 `{granted:false, timeout:true, holder?, waiters_ahead, notice}`。`stale=true` 表示本会话上次读之后有其他会话改过该文件，调用方应阻止本次写入并提示先重读。`coordination=false` 时直接放行（`granted:true`）。
- `file_release`：参数 `{lease_id}`；`tool_result`/`tool_execution_end` 释放租约，重复或他人租约 id 被忽略；返回 `{ok, released}`。

### 2.3 错误码

返回沿用 `Result<Value, String>`；错误字符串以 `E_<CODE>: <message>` 开头，结构化载荷放 JSON（`{error, message, required?, how_to_authorize?, request_tool?}`）：

- `E_SCOPE_DENIED` — 越权访问记忆/项目/会话（如写 global、写对方项目记忆、worker 调记忆工具、跨 scope 读）。
- `E_SCOPE_AUTH_REQUIRED` — 跨 root/跨项目无有效 grant；载荷含 `required{target_project_id?, target_root, ops, paths}`、`how_to_authorize[]`、`request_tool="request_cross_project_access"`。
- `E_ROLE_TOOL_DENIED` — 协作协议工具/角色权限禁止（例如 worker 派生或调用 `project_*`、项目总管调用 Personal 专属工具、verify/review 调写）。普通读写/命令/MCP 工具不再因 Personal 或项目总管角色被硬禁。
- `E_TEST_EVIDENCE_REQUIRED` — dev/改代码 result 缺 `test_evidence` 或 `test_integrity`，或声称 pass 无证据。
- `E_TEST_INTEGRITY` — `test_changes` 非空但缺 `reason`/`spec_ref`/`assertions_changed`，或跳过/删除测试未声明理由。
- 其他上限拒绝（clarify 超轮次、卡片超字数、超 worker 上限、消息超限）返回 `E_LIMIT: ...`（A 统一实现；B 只透传，不硬编码别的字符串）。

审计：`~/.copie/audit/test_integrity.jsonl`（拒绝/可疑测试改动/伪造证据/高风险验证结果，滚动上限，不记密钥/完整日志）。

## 3. 结果 / 消息字段（7.10.4）

`kind` 枚举见 §1.4；`summary ≤800 字`；`clarify`/`clarify_answer ≤400 字`；`ask_user` 卡片 ≤600 字/≤3 问。

```rust
verification_level: "low" | "medium" | "high"
test_evidence: Vec<{ command: String, exit_code: i32, result_summary: String,
                    passed: u32, failed: u32, skipped: u32, refs: Vec<String>, log_path: Option<String> }>
test_changes: Vec<{ files: Vec<String>, reason: String, spec_ref: String,
                    assertions_changed: bool, coverage_preserved: bool }>
test_integrity: { no_gaming: bool, skipped_tests_reason: Option<String>,
                  unverified_items: Vec<String>, manual_checks: Vec<String> }
acceptance_evidence: Vec<{ criterion_id: String, result: "pass"|"fail"|"partial",
                           evidence_type: "unit"|"integration"|"e2e"|"manual"|"contract"|"migration"|"screenshot"|"refs",
                           evidence: String }>
independent_verification: Option<{ by_worker_function: "verify"|"review", worker_id: String, result: String, refs: Vec<String> }>
```

校验规则（Bridge，不靠模型自觉）：dev 类 result 缺 `test_evidence`+`test_integrity` → `E_TEST_EVIDENCE_REQUIRED`；`test_changes` 非空但缺说明 → `E_TEST_INTEGRITY`；`verification_level=high` 缺逐项 `acceptance_evidence` 或 `independent_verification`（且无豁免说明）→ 拒绝；跳过/未测项未声明 → 拒绝。项目总管 result 汇总保留这些字段/指针。验证力度字段：`verification_level`（项目总管定，Personal IntentBrief 可建议）、`test_scope`（affected|full）、`max_verify_rounds`（默认 1 轮独立验证 + 1 轮返工）。

## 4. 提示词 profile / manifest（6.11）

| profile key | 组成 | 版本 |
|---|---|---|
| `personal` | common + `roles/personal.md` | common **v3** / personal **v12** |
| `project_lead` | common + `roles/project_lead.md` | common **v3** / project_lead **v10** |
| `worker.dev` / `.verify` / `.review` / `.research` / `.docs` / `.general` | common + `roles/worker_base.md` + `roles/worker_functions/<fn>.md` | common **v3** / worker_base **v5** / worker_functions **v2** |

任务模板：`tasks/project_dispatch.md` **v1**、`tasks/worker_brief.md` **v2**（新增 `risk_level`/`test_commands`）、`tasks/reviewer_brief.md` **v1**。资产目录 `crates/copie-desktop-harness/assets/prompts/{common/base.md, roles/{personal,project_lead,worker_base}.md, roles/worker_functions/{dev,verify,review,research,docs,general}.md, tasks/*.md, manifest.json}`。

`manifest.json` 声明：每段/每模板的 `version`、`hash`、token 预算、必填变量、分段清单、模板清单。`prompt_version`/`prompt_hash` 写入 `SubagentRecord`/任务记录（恢复/重挂按记录版本拼装，不静默换版本）。

注入边界（四层）：
- **L0+L1 静态**：`base_options` 拼 `common + role (+ function)` 作为 system prompt；跨任务/回合稳定，可缓存；不再拼 `CHILD_SYSTEM_PROMPT`/6.4.10 单体。
- **L2 任务段**：`project_dispatch`/`subagent`/`swarm`/新任务 `subagent_send` 时由 Bridge 用模板渲染，作为**任务首条消息**紧跟 system（不塞进 system 前缀），同时存 `task_brief`。
- **L3 动态**：扩展 `before_agent_start` 注入 `copie_projects`/`copie_memory`/`copie_project_state`（阶段 2 `copie_budget`）；按预算裁剪，不放易变数字到静态段。
- 预算硬上限（不含工具定义/历史/工具输出）：Personal 静态 1.6k + 任务 ≤1.0k + 动态 3.5k；项目总管 1.4k + 1.0k + 1.8k；worker dev 1.4k + 0.8k + 0；verify/review 1.5k + 0.6k + 0。截断优先级（从低到高裁）：背景/示例/历史 refs → 次要 refs/风险 → 假设 → user_quote/场景；**绝不裁**安全/授权/非目标/验收标准/DoD/关键 refs。字段上限：goal ≤120 字、user_quote ≤300 字、scope_in/out 各 ≤5、assumptions ≤3、acceptance_criteria ≤6、risks ≤3、refs ≤8、constraints ≤5。

`prompts.rs` 对外（B 实现，A 调用）：见 §8。

## 5. 元数据与侧栏（5.5）

`SessionInfo`（Jcode SDK `crates/jcode-harness-api/src/events.rs`，A 在 Jcode 仓库改）新增：

```rust
#[serde(default, skip_serializing_if = "Option::is_none")]
pub role: Option<String>,             // personal|project|worker
#[serde(default, skip_serializing_if = "Option::is_none")]
pub project_id: Option<String>,
#[serde(default, skip_serializing_if = "Option::is_none")]
pub project_origin: Option<String>,   // user|agent（来自 ProjectRecord.origin）
#[serde(default, skip_serializing_if = "Option::is_none")]
pub worker_function: Option<String>,  // dev|verify|review|research|docs|general
```

`SessionMeta::info`（`sessions.rs`，A）：存在 `SubagentRecord` 时 `parent_session_id` 优先取记录（回退会话头）；用 `meta_for(id)` 填上述 4 个字段（`project_origin` 从 `ProjectStore` 查）。

侧栏约定（C 消费，不改语义）：
- 分组：Personal 行按 `role=personal` 单独置顶，不挂任何子行、不进项目组；`role=project` 作为自己项目组（`row.project` 用项目根/名）的 root 行，**不嵌套到 Personal 下**；worker 按 `parent_session_id` 嵌套在项目总管下（缩进/间距，不用左竖线/树轨/装饰状态点）。
- 配色（语义 token 派生，带文字 pill）：Personal `accent_personal`；用户项目组默认；Agent 创建项目组（`project_origin=agent`）`accent_agent` + pill「Agent 创建」；项目总管 `accent_lead` + pill「项目总管」；worker `dev`=blue / `verify`=green / `research`=amber / `review`=rose / `docs|general`=slate + 对应文字 pill。浅/深主题各自校验对比度（AA）。旧 Personal 会话保留在历史、不置顶、不挂子行。
- 规模配置（Settings → Agents，Bridge `config` RPC 同步到扩展）：`task_leads_per_personal`（个人助理同时活跃的任务负责人上限，0=无限制，`TASK_LEADS_PER_PERSONAL_CHOICES=[0,4,8,16,32]`）、`direct_workers_per_personal`（个人助理直属 worker，1..=4）、`project_workers`（每个任务负责人的 worker，1..=4），均由 `ensure_spawn_allowed` 执行；全局 worker 12 作为不可配置的硬上限。
- 开关（`[agents]`，C 在 `config.rs` 加，默认值冻结）：`personal = true`（默认开启）、`background_wake = true`、`project_workers = 3`（1..=4）、`compact_percent = 80`（Personal 推荐 75）、可选 `clarify_rounds = 3`、`clarify_timeout_min = 30`。现有 `subagents`/`swarm` 保留。**v21 模型分层**：新增 `personal_model` / `project_model` / `worker_model`（默认空字符串 = 继承当前模型；值格式 `provider/id`）；Bridge 在 `base_options`（新会话/恢复）、`spawn_child_inner`（显式 `model` 参数优先）、`relocate_personal` 与 `apply_tier_model`（运行中会话下一回合）应用；只接受 Providers 中已启用且已配置的模型，失效/禁用时回退当前模型并记录 stderr。**v22 投递与预算接线**：`deliver_to_parent` 仅在 `DeliveryPolicy` 允许 wake 时才向 live 父会话注入，progress/notice 只入 pending；progress 在合并窗口内替换旧 pending，`flush_pending` 将多条 pending 合并为一条提示。`compact_percent`/`clarify_rounds`/`clarify_timeout_min` 从配置读取并生效（问题创建/刷新时写入 `expires_at_ms`，控制 RPC 边界调用 `expire_stale` 并释放等待项目）。新增 `project_daily_budget`（默认 0 = 关闭，u64）：`~/.copie/usage/<day>.json` 持久化每日 token（总量/项目/session/角色），`prompt_dynamic` 注入 `copie_budget`；项目达到 hard 100% 时 `project_send(dispatch)` 与 `spawn_child_inner` 返回 `E_BUDGET`。**v23 并行协调与任务预算**：新增 `coordination`（默认 true，文件触达提示，见 `pi_backend/coordination.rs`）、`compact_strategy`（`summary` 默认 / `fresh` 零 LLM 新窗口压缩，扩展在 `session_before_compact` 返回 `{compaction:{summary,tokensBefore}}` 且不填 `firstKeptEntryId`）、`task_token_budget`（默认 0 关闭）；`usage.rs` 增加 `by_task`，`ProjectRecord.active_task_id` 记录最近一次 dispatch，`SubagentRecord.project_task_id` 继承父任务，`budget_section` 覆盖 project/worker 并注入任务预算，任务 hard 100% 时 `spawn_child_inner`/`swarm_spawn` 返回 `E_BUDGET`；`prompt_dynamic` 新增 `copie_parallel`，worker 也接收 `copie_budget`/`copie_parallel`。

## 6. 文件 ownership 矩阵（同一文件同一时间只有一个 owner）

| 子任务 | 拥有的文件（实际路径） |
|---|---|
| **A：Harness 核心 / 数据与协议** | `crates/copie-desktop-harness/src/pi_backend/{projects,questions,messages,grants}.rs`（新增）、`pi_backend/{subagents,mod,rpc,sessions,e2e_tests}.rs`、`crates/copie-desktop-harness/src/harness.rs`（`Command::RelocatePersonal`、`Update::PersonalRelocated` 及处理）、`../jcode/crates/jcode-harness-api/src/events.rs`（`SessionInfo` 新字段，Jcode 仓库提交） |
| **B：提示词 / 记忆 / 扩展工具** | `pi_backend/{prompts,memory}.rs`（新增）、`crates/copie-desktop-harness/assets/prompts/**`（新增）、`crates/copie-desktop-harness/assets/copie-subagents.js`（含相关提示词/记忆/扩展测试，可放 `pi_backend/prompts.rs`/`memory.rs` 测试区或 `pi_backend/personal_ext_tests.rs` 新文件） |
| **C：UI / 配置 / 侧栏 / 文档** | `crates/copie-desktop-ui/src/{workspace.rs,workspace_pending.rs,sidebar_projects.rs,sidebar_swarm.rs,workspace_settings.rs}`、`crates/copie-desktop-ui/src/workspace_personal*.rs`/`sidebar_personal*.rs`（新增，如需）、`crates/copie-desktop-ui-core/src/config.rs`、`docs/personal-agent.md`（新增）、`CHANGELOG.md`、`scripts/screenshot.py`（fixture 增量） |

共享/协作规则：
- `mod.rs`/`subagents.rs`/`harness.rs`：**A 是唯一写者**；B 的模块声明（`mod memory; mod prompts;`）与调用点由 A 按 §7 签名接线；B 发现需要改 A 文件时在契约缺口记录，由整合者裁决，不直接改。
- `copie-subagents.js`：**B 唯一 owner**（含与并行代理方案的 hook 协调；当前该文件无 coordination 钩子）。`context` 钩子负责上下文维护：超过阈值（默认 8000 字符，可用 `copie-context.json` 的 `tool_overflow_chars` 覆盖）的 `toolResult` 原文写入 `<state>/tool-overflow/<session>/<toolCallId>.txt`（可用 `COPIE_TOOL_OVERFLOW_DIR` 覆盖根目录），上下文只保留头 600/尾 400 字符与路径；早于最近 4 个助手回合（`tool_summary_keep_turns` 可覆盖）、长度 >300 字符的旧 `toolResult` 替换为确定性摘要（工具名、命令/路径参数、ok/error、字符行数、head/tail 行、退出码与 `full output: <路径>`），原文同样落盘可回读，不调用额外模型。
- `config.rs` / `workspace*.rs`：**C 唯一 owner**；若与其他并行工作流冲突，C 先做文档/配置/独立文件，UI 共享文件等 owner 释放或由整合者串行合并。
- `docs/personal-agent-design.md`、`docs/personal-agent-memory.md`、`docs/parallel-agents-research.md`、`docs/parallel-agents-review.md`、`docs/personal-agent-contract.md`：已冻结，实施期间不改（缺口记在契约文档的追加小节，由整合者改）。
- 禁止：三 Agent 同时改同一文件；各自复制数据模型/常量；另造项目根逻辑或 prompt 注入通道。

## 7. A ↔ B ↔ C 接口边界

**A 注册 B 的模块（`mod.rs`）所需签名（B 必须按此实现）：**

```rust
// pi_backend/prompts.rs
pub enum PromptProfile { Personal, ProjectLead, Worker(String) } // worker_function 或 "general"
pub fn static_system(profile: &PromptProfile) -> Result<(String, String), String>; // (text, "version+hash")
pub fn prompt_version_hash(profile: &PromptProfile) -> Result<(String, String), String>;
pub fn render_task(template: &str /* "project_dispatch"|"worker_brief"|"reviewer_brief" */, vars: &serde_json::Value)
    -> Result<String, String>; // 缺必填/未知占位符/超预算 → Err
pub fn estimate_tokens(text: &str) -> usize;

// pi_backend/memory.rs
pub struct Caller { pub role: String, pub session_id: String, pub project_id: Option<String>, pub root: Option<String> }
pub fn inject_block(caller: &Caller) -> String;                 // before_agent_start 动态段（copie_memory），空串=不加 section
pub fn search(caller: &Caller, query: &serde_json::Value) -> Result<serde_json::Value, String>; // 含 grant_id 校验
pub fn save(caller: &Caller, args: &serde_json::Value) -> Result<serde_json::Value, String>;
pub fn update(caller: &Caller, args: &serde_json::Value) -> Result<serde_json::Value, String>;
pub fn forget(caller: &Caller, args: &serde_json::Value) -> Result<serde_json::Value, String>;
pub fn read(caller: &Caller, args: &serde_json::Value) -> Result<serde_json::Value, String>;
pub fn promote_candidates(caller: &Caller, args: &serde_json::Value) -> Result<serde_json::Value, String>; // candidates/promote/reject/feedback/demote
pub fn archive_before_compact(caller: &Caller, payload: &serde_json::Value) -> Result<(), String>;
pub fn write_compact_summary(caller: &Caller, payload: &serde_json::Value) -> Result<(), String>;
pub fn audit_test_integrity(entry: &serde_json::Value);         // 追加 ~/.copie/audit/test_integrity.jsonl（滚动）
```

A 在 `mod.rs` 的 `BridgeContext` 持有 `ProjectStore`/`QuestionStore`/`GrantStore`/策略引擎，并把 `memory_*`/`memory_candidates|promote|reject|feedback|demote` RPC 分支转发给 B 的 `memory.rs`（caller 由 A 从会话/记录绑定后传入）。A 负责 `E_TEST_*` 字段校验与 `test_integrity.jsonl` 调用（调 B 的 `audit_test_integrity`）。

**B 的扩展（`copie-subagents.js`）依赖 A 的契约：**
- `control("config")` 返回 `{subagents, swarm, personal, background_wake, project_workers, compact_percent, clarify_rounds, clarify_timeout_min, project_daily_budget, task_token_budget, compact_strategy, coordination, personal_model, project_model, worker_model}`。
- 环境变量 `COPIE_AGENT_ROLE`/`COPIE_PROJECT_ID`/`COPIE_WORKER_FUNCTION`（A 在 spawn/resume 时设置）。
- 所有新增 control RPC 名与参数见 §2；错误载荷见 §2.3。
- 静态 system 由 A 在 `base_options` 用 B 的 `static_system()` 拼；B 只负责资产与 `before_agent_start` 动态段、工具矩阵（`syncTools`）、任务段校验/注入、压缩钩子、跨项目路径策略（工具层检查 + `E_SCOPE_AUTH_REQUIRED` 提示）、测试真实性字段透传。

**C 依赖的冻结项（不依赖 A/B 实现细节）：**
- `SessionInfo` 4 个新字段（§5）、`Command::RelocatePersonal { working_dir, request_id? }`、`Update::PersonalRelocated { session: SessionInfo, previous_session_id: String }`。
- `[agents]` 配置字段与默认值（§5）。
- 侧栏配色/分组语义（§5）；`config.rs` 的 `AgentsConfig` 新增字段 `personal`/`background_wake`/`project_workers`/`compact_percent`/`clarify_rounds`/`clarify_timeout_min`/`project_daily_budget`/`task_token_budget`/`compact_strategy`/`coordination`/`personal_model`/`project_model`/`worker_model`（全部 `#[serde(default)]`，`personal` 默认 true，`project_daily_budget`/`task_token_budget` 默认 0，`compact_strategy` 默认 `summary`，`coordination` 默认 true，三个模型字段默认空字符串）。
- 截图 fixture：`scripts/screenshot.py` 构造带 `role/project_id/project_origin/worker_function` 的离线会话元数据。

## 8. 实施时最容易冲突的点

1. **`harness.rs` 不在 `pi_backend/`**：C 需要 `Command::RelocatePersonal`/`Update::PersonalRelocated`，但枚举归 A。必须 A 先加变体（或 C 只写 UI 调用、由 A 一次性加好），否则两边都改同一文件。
2. **`SessionInfo` 在外部 Jcode 仓库**：A 需跨仓库改 `jcode-harness-api` 并先提交，C 的 UI 才能编译到新字段；顺序上 A 的 SDK 改动要先于 C 的侧栏消费。
3. **`mod.rs`/`subagents.rs` 接线**：A 要注册 B 的 `memory`/`prompts` 并调 §7 签名；B 不得直接改 `mod.rs`/`subagents.rs`，签名不一致时在契约缺口记录，由整合者裁决。
4. **`copie-subagents.js` 单文件多职责**：B 同时改工具矩阵、动态注入、压缩钩子、跨项目路径策略、测试真实性透传，且要与 A 的 RPC 名/错误码/环境变量严格对齐；建议 B 先按 §2 表实现最小透传，再叠策略。
5. **`workspace.rs` 巨大且被其他并行工作流共享**：C 应把新逻辑放进 `workspace_personal*.rs`/`sidebar_personal*.rs`，对 `workspace.rs` 只做最小接入点（启动打开 Personal、渲染置顶行），必要时等 owner 释放后串行合并。
6. **两套「项目根」定义**：并行代理方案的 canonical root 当前不存在，A 在 `projects.rs` 定义一次，B 的扩展路径策略与 C 的侧栏分组都用它，避免各写一份。
7. **`needs_user` 语义**：A 的 QuestionStore/策略引擎不得因 `needs_user=true` 直接置 `waiting_user`；B 的扩展提示/工具描述不得把 `needs_user` 描述成命令；C 的侧栏只读 `status`（`waiting_agent` vs `waiting_user`）。
8. **旧记录兼容**：`SubagentRecord`/`ProjectRecord` 新字段必须 `#[serde(default)]`，`role=None` 视为 worker、`origin` 缺省 `"user"`，否则升级后现有 subagents/项目会话解析失败。
9. **上限语义变更**：`is_active_status` 现把 `idle`/`blocked` 算活跃；改活跃判定（只 `running`/`starting`）必须与角色上限（Personal→项目 8、项目→worker 3）同一次改动上线，否则旧「每父 4」会直接撞线。

## 9. 整合裁决（8.5.3，已落地）

- **`E_LIMIT`**：沿用契约 §2.3 的 `E_LIMIT: ...` 前缀，A 在所有上限拒绝（clarify/卡片/worker 上限/消息/授权参数）统一使用；B 只透传，无需改动。
- **高风险验证豁免字段**：采用 `report` 参数 `verification_exemption: "<非空说明>"`（A 实现并写审计）；契约 §3「且无豁免说明」即指该字段。
- **`allowed_paths`**：MVP 中 `project_dispatch` 创建的 grant `allowed_paths` 为空 = 整个目标 root（`project_dispatch` 参数无 paths 字段）；更细粒度路径走 `request_cross_project_access(paths)`。
- **`memory_search`/`memory_read` 的 `grant_id`**：由 Bridge 在转发前解析为只读 grant 对象（校验 grant 归属当前项目/会话、`ctx.grants.expire()` 后 `active` 透传；无 memory_access 或无目标项目 → `E_SCOPE_AUTH_REQUIRED`；越权/不存在 → `E_SCOPE_DENIED`），B 的 `memory.rs` 只消费解析后的对象。
- **动态/压缩 RPC**：`handle_rpc` 已接 `prompt_dynamic`（`copie_projects`/`copie_memory` 仅 personal/project；`copie_budget`/`copie_parallel` 所有角色）、`file_check`、`file_touch`、`memory_topics`、`memory_archive`、`memory_summary`。
- **worker child grant**：`spawn` 带 `grant_id` 时创建独立新 `grant_id` 的收窄子 grant（`session_id` 绑定子会话，父撤销级联）。
