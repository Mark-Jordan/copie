# Personal Agent 实施笔记 — 子任务 B（提示词体系 / 记忆 / 扩展工具运行时）

> 契约已落地：`docs/personal-agent-contract.md`（commit c8f811d）。B 已按契约 §4/§7 对齐签名。
> Owner（B）：`crates/copie-desktop-harness/src/pi_backend/{prompts,memory}.rs`（新增）、
> `crates/copie-desktop-harness/assets/prompts/**`、`crates/copie-desktop-harness/assets/copie-subagents.js`（+ 对应测试）。

## 1. 已对齐的契约签名（A 直接调用）

### 1.1 `prompts.rs`（契约 §7）

```rust
pub enum PromptProfile { Personal, ProjectLead, Worker(String) } // worker_function 或 "general"
pub fn static_system(profile: &PromptProfile) -> Result<(String, String), String>; // (text, "<version>#<hash>")
pub fn prompt_version_hash(profile: &PromptProfile) -> Result<(String, String), String>; // (version, hash)
pub fn render_task(template: &str /* project_dispatch|worker_brief|reviewer_brief */, vars: &Value)
    -> Result<String, String>; // 缺必填/未知占位符/超预算 → Err
pub fn estimate_tokens(text: &str) -> usize;
```

补充导出（同文件，供 A 接线）：
- `static_system_text(&PromptProfile) -> Result<String, PromptError>`；`static_system_text_lossy(&PromptProfile) -> String`（不可失败版本，未知 function 回退 general）
- `prompt_version(&PromptProfile) -> String`、`prompt_hash(&PromptProfile) -> String`（不可失败，便于写 `SubagentRecord`）
- `render_task_rendered(TaskTemplate, &Value) -> Result<RenderedTask, PromptError>`，`RenderedTask { text, tokens, truncated, truncated_fields, template_version, prompt_hash }`
- `render_task` 第一参数接受 `TaskTemplate` 或 `&str`（`IntoTaskTemplate`），返回 `Result<String, String>`（契约 §7）
- `dynamic_budget_tokens(&PromptProfile) -> Result<usize, PromptError>`、`total_budget_tokens`、`task_version`、`task_hash`、`parse_task_template`、`PromptProfile::parse(role, worker_function)`、`WorkerFunction::parse`、`PromptError`

A 接线示例（对齐 A 在 `subagents.rs` 的调用点，按契约 §7）：
```rust
let profile = prompts::PromptProfile::worker(prompts::WorkerFunction::parse(fn_name).unwrap_or(prompts::WorkerFunction::General));
let (text, version_hash) = prompts::static_system(&profile)?;      // text 作为 append_system_prompt；version_hash = "<version>#<hash>"
let (version, hash) = prompts::prompt_version_hash(&profile)?;      // 或直接用 prompts::prompt_version(&profile) / prompts::prompt_hash(&profile)
let rendered = prompts::render_task_rendered(prompts::TaskTemplate::WorkerBrief, task_brief)?; // rendered.text / rendered.prompt_hash
```
（注意：`static_system` 返回 `Result<(String, String), String>`、`render_task` 返回 `Result<String, String>`——与契约 §7 一致；A 当前 `subagents.rs` 草稿里把 `static_system(profile)` 当 `String`、`render_task(template, brief).map(|r| r.text)` 当 `RenderedTask` 使用，需按上面改成 `render_task_rendered` / 取 `.0`。）

- 错误字符串：`PromptError::to_string()`；`render_task` 对未知模板返回 `E_INVALID: unknown task template: ...`。
- 静态资产：`common v2 / personal v8 / project_lead v7 / worker_base v4 / worker_functions v2 / tasks v1`，预算与 hash 黄金测试见 `prompts.rs` 测试区。
- `static_system` 返回第二项 `"<version>#<hash>"`（`prompt_version_hash` 返回分开的 `(version, hash)`；`RenderedTask` 也带 `template_version`/`prompt_hash`）。
- 任务段注入：二选一（不要重复注入）：(a) A 把 `render_task(...)` 的文本作为子会话首条用户消息（推荐，A 现有 spawn 已发 task）；或 (b) A 通过环境变量 `COPIE_TASK_SEGMENT` / `COPIE_TASK_SEGMENT_FILE` 传给子进程，扩展在首个 `before_agent_start` 注入为任务上下文消息（`copie-task-brief`）。

### 1.2 `memory.rs`（契约 §7）

```rust
pub struct Caller { pub role: String, pub session_id: String, pub project_id: Option<String>, pub root: Option<String> }
pub fn inject_block(caller: &Caller) -> String;                 // copie_memory 动态段，空串=不加 section
pub fn search(caller: &Caller, query: &Value) -> Result<Value, String>; // {hits:[...]}
pub fn save(caller: &Caller, args: &Value) -> Result<Value, String>;    // {id, scope, file, heading, candidate_id?}
pub fn update(caller: &Caller, args: &Value) -> Result<Value, String>;  // {ok:true}
pub fn forget(caller: &Caller, args: &Value) -> Result<Value, String>;  // {ok:true}
pub fn read(caller: &Caller, args: &Value) -> Result<Value, String>;    // {file, heading, text, tokens, truncated, next_offset}
pub fn promote_candidates(caller: &Caller, args: &Value) -> Result<Value, String>; // 见下
pub fn archive_before_compact(caller: &Caller, payload: &Value) -> Result<(), String>;
pub fn write_compact_summary(caller: &Caller, payload: &Value) -> Result<(), String>;
pub fn audit_test_integrity(entry: &Value);                     // ~/.copie/audit/test_integrity.jsonl（≤5MB/10k 行滚动）
```

- 错误字符串格式：`"<E_CODE>: <JSON 载荷>"`（JSON 含 `error`/`message`/`hint` 字段，如 `required`/`how_to_authorize`/`request_tool`）。
- `promote_candidates` 按 `args.action`（或 `args.op`）分发：`candidates | promote | reject | feedback | demote`；
  缺 `action` 时按参数形状回退（无 id→candidates；`signal`→feedback；`entry_id`→demote；`candidate_id`+`reason`→reject；否则 promote）。
  A 也可直接调用 `MemoryStore` 强类型方法（`save/update/forget/search/read/topics/injection/archive_compaction/record_summary/candidates/promote/reject/feedback/demote`）。
- **契约缺口（需 A 配合）**：跨项目只读记忆 grant。契约 §7 写 "search 含 grant_id 校验"，但 grant 存储归 A（`grants.rs`）。
  当前 B 的实现：`args.grant` 传 A 解析后的只读 grant 对象（`{grant_id, from_project_id, target_project_id, active, include[], topics?, include_sessions?, include_daily?}`）；
  只传 `grant_id` 而无 `grant` 对象时返回 `E_SCOPE_AUTH_REQUIRED`（提示由 Bridge 解析 grant）。请 A 在 `handle_rpc` 的 `memory_search`/`memory_read` 分支先解析 `grant_id` 再转发。
- 记忆根目录：`MemoryStore::default_root()` = `$COPIE_MEMORY_DIR` → `$XDG_STATE_HOME/copie/memory` → `~/.copie/memory`；审计目录 `$COPIE_AUDIT_DIR` → `~/.copie/audit`。
- 每回合 `memory_save` ≤5 次、每回合 search/read 次数上限（memory 3.9）由 A 的 RPC 层计数强制（B 的 store 无会话状态）。

### 1.3 扩展 JS 依赖（契约 §2）

- 环境变量：`COPIE_AGENT_ROLE`、`COPIE_PROJECT_ID`、`COPIE_WORKER_FUNCTION`（A 在 spawn/resume 设置）。
- `control("config")` 返回 `{subagents, swarm, personal, background_wake, project_workers}`。
- RPC：`project_list`、`project_create`、`project_send`（`project_dispatch`→kind=dispatch，`project_answer`→kind=answer）、`project_clarify`、`project_status`、`ask_user`、`question_answer`、`request_cross_project_access`、`cross_project_grants`、`cross_project_revoke`、`memory_save/update/forget/search/read/topics/candidates/promote/reject/feedback/demote`、`memory_archive`、`memory_summary`、`prompt_dynamic`（动态段 `{sections:{copie_projects?,copie_memory?,copie_budget?}}`）。
- 扩展 `control()` 失败 fail-open（不注入、不阻断工具）；错误载荷按契约 §2.3 透传（`E_*` 前缀字符串）。

## 2. 实现状态

- [x] `assets/prompts/**` + `manifest.json`（common v2 / personal v8 / project_lead v7 / worker_base v4 / worker_functions v2 / tasks v1）
- [x] `prompts.rs`（契约签名 + 拼装/预算/渲染/截断/hash + 16 个测试：黄金/预算/模板/角色边界/缓存前缀）
- [x] `memory.rs`（契约签名 + 四层/项目隔离/注入预算/归档/晋升候选/只读 grant/密钥拒绝 + 9 个测试）
- [x] `assets/copie-subagents.js`（角色工具矩阵/项目与记忆与问答工具/任务段/动态段/压缩归档/测试真实性校验/输出上限）+ `assets/copie-subagents.test.mjs`（10 个 headless 场景，node 本地 HTTP 控制通道 roundtrip；`prompts.rs::extension_headless_roundtrip` 调用）

## 3. 需要别的 Agent 配合的点

- A：
  1. `mod.rs` 注册 `mod memory; mod prompts;`（签名已按契约 §7 实现）。
  2. `handle_rpc` 接入 `memory_*` / `memory_archive` / `memory_summary` / `prompt_dynamic`；`memory_search`/`memory_read` 先把 `grant_id` 解析为 `grant` 对象再转发。
  3. spawn/resume 用 `prompts::static_system` 作为 system prompt（不再拼 `CHILD_SYSTEM_PROMPT`），用 `render_task` 渲染任务段并记录 `prompt_version`/`prompt_hash`。
  4. `handle_rpc` 做测试真实性硬校验（`E_TEST_EVIDENCE_REQUIRED`/`E_TEST_INTEGRITY`）并调 `memory::audit_test_integrity`。
- C：无直接文件依赖；动态段 `copie_memory` 已在 B 侧实现。

## 4. 2026-12-31 调整（称呼 + 提示词体量/成本）

### 4.1 称呼：个人助理（personal v7 → v9）

- `roles/personal.md` 开头改为「你是用户的个人助理，用户默认的对话对象」，不含「调度 / 入口 / Personal Agent」字样。
- `PromptProfile::role_display()` 按界面语言返回：中文「个人助理」、英文「Personal Assistant」；项目总管为「项目总管 / Project Lead」。
- `manifest.json` personal 版本升 `v9`，黄金测试 `common@v2+personal@v9` / hash `33380aca0da25863`；测试 `personal_prompt_identifies_as_personal_assistant` 断言含「个人助理」、不含「调度」「入口」「Personal Agent」，并覆盖中英文 `role_display`。
- 待 A/C 配合（B 不改他人文件）：`mod.rs:510/683` 的 `set_session_name "Personal Agent"`、`workspace_personal.rs:55` 的 `session.title = Some("Personal Agent")`、`workspace.rs:8415` 的设置开关文案、`workspace.rs` 里 `tr("Personal Agent directory")` 等 6 处、`harness.rs:978` 的 `tr("the Personal Agent is not available on this bridge")`、`sidebar_personal.rs:98` 的 `tr("Personal")`（i18n 表无中文条目），都仍是 UI 可见的 Personal Agent/Personal，需要统一成「个人助理 / Personal Assistant」。

### 4.2 实测拆解（`~/.copie/agent/sessions/2026-12-31T01-21-46-526Z_01a2c9b0-...jsonl`，用户只发 `hi`，input=23819 tokens）

| 来源 | tokens | 占比 |
|---|---|---|
| pi 注入的已安装 skills 列表（`~/.omp/agent/skills` 等 3 个目录） | 14,569 | 61.2% |
| copie 扩展工具 schema（21 个：project_* 6 / 问答 2 / 跨项目 2 / memory_* 11） | 2,320 | 9.7% |
| MCP serena 3 个 direct 工具 schema | 1,593 | 6.7% |
| copie 静态提示词 addendum（common 598 + personal 999） | 1,597 | 6.7% |
| pi 内置工具 schema（read/grep/find/ls/bash_task） | 883 | 3.7% |
| pi 基础段（preamble 32 + tools 列表 442 + rules 233 + docs 318 + model 35 + cwd 9） | 1,069 | 4.5% |
| 用户全局 ponytail 包 section | 722 | 3.0% |
| codemode 工具 460 + tool_search 159 + codemode section 156 | 775 | 3.3% |
| copie 工具 snippets/guidelines（tools/rules 段） | 510 | 2.1% |
| 合计 | ≈23,694（实际 23,819，差值为模板开销） | 100% |

结论：copie 自有静态提示词仅占 6.7%；最大头是 pi 全局已装 skills 列表（61%）和工具 schema（约 26%）。

### 4.3 已实施的裁剪（`copie-subagents.js`）

- personal / project 会话在 `before_agent_start` 置空 `event.systemPromptOptions.skills = []`（不注入 `<skills>` 段，省 14,569 tokens）；worker 保留完整 skills 列表（编码技能对 worker 有效）。
- personal / project 的 `syncTools` 移除 `codemode`、`tool_search`、`mcp__*`（serena 3 个，省 1,593）；personal 另移除 `bash_task`（无 bash，省 106）。
  - 注意：用户 `~/.copie/agent/mcp.json` 里 `rea` 默认 codemode exposure、`serena` deferred，MCP 扩展的 `ensureDiscoveryActive` 会在 copie 扩展之后重新激活 `codemode`/`tool_search`（约 +775）。要彻底去掉，请 A 在 personal/project 的 spawn 参数加 `--no-mcp`（约省 2.2k，个人助理不需要 MCP）。
- 调整后估算：
  - Personal：≈6.3k（+ 动态段上限 3.5k），较 23.8k 降 73%。
  - Project Lead：静态 1,267 + 工具 4,310 + pi 基础 394 + ponytail 722 + 任务段 0.4~0.6k ≈ 7.1~7.3k（+ 动态段上限 1.8k）。
  - Worker（dev/docs/general）：静态 1.2k + 任务段 0.4k + 工具 4.7k + pi 基础 0.4k + ponytail 0.7k + skills 14.6k ≈ 22.0k；verify/review/research ≈ 21.6k（无 edit/write）。worker 成本大头仍是全局 skills（66%），如要降本建议在 `~/.copie/agent/settings.json` 的 `skills` 目录或后续加按 worker function 的白名单。
- 测试：`assets/copie-subagents.test.mjs` 的 personal/project/worker 场景新增 skills 置空/保留、codemode/tool_search/mcp__/bash_task 移除断言；`node copie-subagents.test.mjs` 10/10 通过。

## 5. 2026-12-31 调整：skills 配置瘦身（只改配置，不改代码）

### 5.1 pi `settings.skills` 的单 skill 禁用语法（已读源码 + 实测）

pi 文档 `docs/settings.md` §Resources：资源数组支持 `!pattern`（glob 排除）、`+path`（精确包含）、`-path`（精确排除）；源码 `chunk-I52WLI6L.js` 的 `isEnabledByOverrides` / `applyPatterns` / `matchesAnyExactPattern` 证实：

- `-<path>`：精确排除（匹配 SKILL.md 绝对路径或技能目录；也匹配相对 baseDir 的路径），例：`-C:/Users/Administrator/.agents/skills/agent-browser`（原配置就是这么写的）。
- `+<path>`：精确包含（在排除后重新启用单个 skill 目录）。
- `!<glob>`：glob 排除（如 `!~/.omp/agent/skills/**`）。
- 生效顺序：plain 路径收集全部 → `!` 排除 → `+` 强制包含 → `-` 强制排除。
- 实测：用 pi 自带 `DefaultResourceLoader` 加载真实 `~/.copie/agent/settings.json`；加 `-.../code-review` 后 146→144 条；改成 `!dir/**` + `+path` 白名单后只剩选中的 31 条。

### 5.2 最终配置（`~/.copie/agent/settings.json`）

- 保留 `~/.omp/agent/skills` 与 `D:/workspace/eHRDB_scripts/skills` 两条目录入口（eHRDB 的 2 个技能自带 `disable-model-invocation: true`，不进 prompt、不占 token）。
- 加 `!~/.omp/agent/skills/**`、`!~/.agents/skills/**` 全量排除，再用 `+path` 白名单启用核心集（共 28 个可见 + 3 个 hidden = 31 条）：
  - `~/.omp/agent/skills`（16）：`tdd`、`systematic-debugging`、`verification-before-completion`、`code-review`、`writing-plans`、`executing-plans`、`brainstorming`、`codebase-design`、`api-and-interface-design`、`security-and-hardening`、`git-workflow-and-versioning`、`documentation-and-adrs`、`frontend-design`、`research`、`skill-creator`、`caveman`。
  - `~/.agents/skills`（7）：`ponytail`、`caveman-commit`、`caveman-compress`、`caveman-help`、`caveman-review`、`caveman-stats`、`ego-browser`。
  - npm 包 `@dietrichgebert/ponytail`（6，包本身保留）：`ponytail-review/audit/debt/gain/help/task-to-pr`。
- 保留理由：工程闭环核心（TDD/调试/验收/评审/计划/架构/安全/API/Git/文档/设计/研究/技能维护）+ 用户明确要求的 `caveman`、`ponytail` 全家桶 + `ego-browser`（浏览器默认工具，替代已禁的 agent-browser）。
- 禁用理由：
  - 同义重叠：`code-review-and-quality`/`requesting-code-review`/`receiving-code-review`、`test-driven-development`、`planning-and-task-breakdown`/`to-tickets`/`spec-driven-development`/`doubt-driven-development`、`idea-refine`/`interview-me`/`grilling`、`debugging-and-error-recovery`、`code-simplification`、`impeccable`/`design-taste-frontend`/`frontend-ui-engineering`/`redesign-existing-projects`、`performance-optimization`/`performance`/`web-perf`、`skill-creator` 之外的 `writing-skills`/`writing-for-agents`、`browser-testing-with-devtools`/`webapp-testing`（被 ego-browser 覆盖）。
  - 领域/环境不匹配：okx-* 9 个 + earn-hunter/llmquant-crypto（交易）、cloudflare* 6 个 + wrangler/workers-best-practices/durable-objects/agents-sdk/turnstile-spin/better-auth、alma-*/lead/legion/swarm/cavecrew/alma-send-file（多 agent herdr 环境，copie 有自己的 subagent/swarm）、imagegen/image-to-code/brandkit/oil-ui/ui-ux-pro-max/audit-website/expo/vercel-react-native、plan-driven-delivery/quality-loop（noova-ai 专用）。
  - 低频/一次性：`setup-*`、`scaffold-exercises`、`migrate-to-shoehorn`、`prototype`、`shipping-and-launch`、`deprecation-and-migration`、`observability-and-instrumentation`、`resolving-merge-conflicts`、`using-git-worktrees`、`finishing-a-development-branch`、`context-engineering`、`source-driven-development`、`subagent-driven-development`、`dispatching-parallel-agents`、`using-superpowers`/`using-agent-skills`/`ask-matt`/`find-skills`、`writing-beats/fragments/shape`、`theme-factory`、`brand-guidelines`、`canvas-design`、`web-artifacts-builder`、`wizard`、`teach`、`to-spec`/`to-questionnaire`/`triage`/`wayfinder`、`mcp-builder`、`domain-modeling`、`grill-with-docs`、`handoff`/`claude-handoff`。
- Token 变化（同一估算函数）：skills 段 **14,271 → 3,142 tokens（−11,129，−78%）**；可见技能 **108 → 28**。
- 注意：本次只改 `~/.copie/agent/settings.json`（不在仓库），备份在 `target/copie-agent-settings.backup.json`；运行中的 copie/pi 需重开 session 或 `/reload` 才生效。
