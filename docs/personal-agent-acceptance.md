# Personal Agent 阶段 1 MVP 整合验收报告（8.5.3）

日期：2026-12-31 · 分支：`main` · 验收范围：`1bf7e37..HEAD`（A/B/C 三个并行子任务 + 整合修补）

## 1. 验收结论

**可合入。** 所有 MVP 验收项有真实测试/代码证据，无 P0/P1。整合中发现并修复了 4 个接线/契约缺口（见 §4），
修复后受影响包与 workspace 全量（一次）结果与已知预先存在的无关失败一致。

## 2. 合并 / 冲突 / ownership 检查

- `git status`：工作区无未解决冲突，仅预先存在的未跟踪 `dist/`（未提交）。
- 提交顺序 A → B → C：`6a785a4e`/`f57e3456`/`c4304e21`/`23da8a5e`/`99293231`/`e8c79ca2`/`5134c4a0`/`82ba9bb7`/`dce68d59`/`792a529d`。
- Ownership：B 只改 `prompts.rs`/`memory.rs`/`assets/prompts/**`/`copie-subagents.js`（+测试）与 B 笔记；
  C 只改 `config.rs`/`workspace.rs`/`workspace_personal.rs`/`sidebar_*`/`workspace_settings.rs`/`docs/personal-agent.md`/`CHANGELOG.md`/`scripts/screenshot.py`；
  A 只改 `pi_backend/{projects,questions,messages,grants,subagents,mod,rpc,sessions}.rs` + `harness.rs`。
  **唯一跨 owner 项（已核对，合规）**：A 在 `99293231` 为新增的 `SessionInfo` 4 字段给 UI 侧 15 个文件补了机械的
  `role/project_id/project_origin/worker_function: None`（纯字段补齐，无逻辑改动）；`harness.rs` 的
  `Command::RelocatePersonal`/`Update::PersonalRelocated` 由 A 按契约 §8.1 统一添加，C 只消费。
- 无重复实现/重复常量：`AgentsConfig` 仅 `ui-core/config.rs` 与 `subagents.rs` 各自一份（跨 crate，字段/默认值/夹取范围一致，
  `agent_settings_round_trip_through_the_config_file` + `agent_limits_clamp_when_loaded_or_saved` 锁定）；
  canonical root 只在 `projects.rs` 定义；prompt 静态段只在 `base_options` 注入一次，任务段只走首条消息（不重复注入）。
- 测试真实性 diff 检查：无新增 `#[ignore]`、无删除测试、无放宽断言；仅 `subagents.rs` 旧「每父 4/全局 6」上限测试
  按设计改为角色上限（3/4/8/12，覆盖更严），旧 `validate_root_parent` 断言迁移为 `validate_spawn_parent` 并新增角色拒绝断言。

## 3. 验收标准 → 证据

| 验收项 | 证据（测试名 / 命令 / 结果） | 结论 |
|---|---|---|
| 测试真实性（无放宽/跳过/删测试/新增 ignore/伪造证据） | 上述 diff 检查；`cargo test -p copie-desktop-harness` 全绿（230 passed） | 通过 |
| `E_TEST_EVIDENCE_REQUIRED` / `E_TEST_INTEGRITY` 实现 + 测试 | `messages.rs`: `code_results_require_evidence_and_integrity`、`gaming_and_unexplained_test_changes_are_rejected`、`high_risk_results_need_acceptance_mapping_and_independent_verification`、`audit_lines_roll_over_and_never_grow_without_bound`；`subagents.rs`: `worker_results_must_carry_test_evidence_and_are_audited`；JS: `scenarioIntegrityChecks`（`extension_headless_roundtrip`） | 通过 |
| 角色工具权限：项目总管无 `edit`/`write` | `copie-subagents.test.mjs` `scenarioProjectTools`（denied: edit/write/ask_user/project_dispatch/...） | 通过 |
| verify/review 只读 | `scenarioWorkerTools`（verify/review/research 无 edit/write，verify/review 保留 bash 做测试/diff） | 通过 |
| Personal 无写/执行 | `scenarioPersonalTools`（denied: bash/edit/write/subagent/swarm/subagent_report） | 通过 |
| worker 不可派生 / 无记忆注入 | `validate_spawn_parent_rejects_workers_and_personal`（`subagents.rs` 内嵌于 `validate_spawn_parent` 测试）、`enforces_role_limits_and_counts_only_running_children`；`scenarioWorkerTools`（无 subagent/swarm/memory_*）；`scenarioDynamicSections`（worker 不调 `prompt_dynamic`、sections 不被改）；`injection_respects_budgets_and_isolates_projects`（worker 注入为空） | 通过 |
| 提示词黄金 / 预算 / 模板 | `prompts.rs`: `golden_static_prompts_are_stable`、`common_base_is_included_once_and_roles_do_not_repeat_it`、`static_prompts_fit_manifest_budgets`、`role_boundaries_and_test_authenticity_rules_are_present`、`task_templates_have_known_placeholders_and_required_vars`、`render_dispatch_full_brief_within_budget`、`extension_headless_roundtrip` | 通过 |
| 跨项目 scope/grant：无授权拒绝 | `memory.rs`: `scope_isolation_blocks_cross_project_access`（无 grant → `E_SCOPE_AUTH_REQUIRED` + hint）、`read_enforces_paths_heading_and_budget`；`grants.rs`: `a_dispatch_grant_authorizes_only_its_paths_and_ops`、`error_payloads_and_paths_are_explicit` | 通过 |
| 跨项目 scope/grant：有授权只读 | `memory.rs`: `read_only_grant_allows_target_memory_only`（topics/archive/MEMORY 只读、sessions/daily 默认排除）；`subagents.rs`: `dispatch_declares_cross_project_grants_and_revoke_cascades`、`memory_rpc_resolves_bridge_grants_and_prompt_dynamic_injects_projects`（Bridge `grant_id` 解析/归属校验/撤销后 `active=false`） | 通过 |
| 跨项目 scope/grant：过期失效 | `grants.rs`: `lifetime_is_bound_to_the_task_with_idle_and_maximum_fallbacks`、`a_once_grant_is_consumed_by_its_first_use`、`task_session_and_archive_events_invalidate_grants`、`worker_child_grants_only_narrow_and_cascade_on_revoke`；`subagents.rs`: `a_project_result_report_updates_the_registry_and_ends_task_grants` | 通过 |
| 数据持久化：项目/Personal | `projects.rs`: `records_round_trip_and_old_files_default_new_fields`、`personal_record_round_trips_and_needs_a_session`、`root_lookup_is_idempotent_and_archived_projects_do_not_match` | 通过 |
| 数据持久化：问题 | `questions.rs`: `records_persist_and_state_machine_is_enforced`（重新打开 store 读回）、`same_topic_merges_within_a_day_and_opens_again_after`、`stale_questions_time_out_and_reminders_fire_once` | 通过 |
| 数据持久化：消息/pending | `subagents.rs`: `pending_reports_survive_store_restart`、`swarm_board_persists_worker_posts_and_status_outputs_it`；`messages.rs`: `audit_lines_roll_over_and_never_grow_without_bound`（消息投递策略为纯内存 + pending/审计落盘） | 通过 |
| 数据持久化：授权 | `grants.rs`: `grants_survive_a_restart_and_requests_are_queued` | 通过 |
| 数据持久化：记忆 | `memory.rs`: `memory_survives_a_restart`（整合新增：写 → 重新 `MemoryStore::new` → 搜索读回）、`entry_validation_update_forget_and_topics`、`archive_and_summary_hooks_write_to_own_scope` | 通过 |
| UI/配置：侧栏 Personal 置顶、项目组、配色/pill、目录切换、设置开关 | `cargo test -p copie-desktop-ui --lib -- personal sidebar_swarm sidebar_projects settings_modal_keeps_every_existing_setting_reachable`：35 passed；`-- startup`：31 passed；`cargo test -p copie-desktop-ui-core`：97 passed / 1 ignored（含 `agent_settings_round_trip_through_the_config_file`、`agent_limits_clamp_when_loaded_or_saved`） | 通过 |
| harness ↔ UI 契约接线 | `harness.rs` `Command::RelocatePersonal`/`Update::PersonalRelocated` ↔ `workspace.rs:2591` 分支 ↔ `workspace_personal.rs`；`SessionInfo` 4 字段 ↔ `sessions.rs`/`sidebar_personal.rs`；`mod.rs` 注册 `mod memory/prompts/grants/projects/questions/messages`；`handle_rpc` 接 `memory_*`/`memory_topics`/`memory_archive`/`memory_summary`/`prompt_dynamic`/`project_*`/`ask_user`/`question_answer`/`request_cross_project_access`/`cross_project_*`/`personal_relocate` | 通过 |

## 4. 整合修补（最小改动，修在源头）

1. **`handle_rpc` 缺失 RPC**（`subagents.rs`）：B 的扩展会调 `prompt_dynamic`、`memory_topics`、`memory_archive`、
   `memory_summary`，A 未接，运行时全部返回 `unknown subagent control method`（动态记忆/项目段静默失效、记忆工具报错）。
   已接上：`prompt_dynamic` 返回 `{sections:{copie_projects?,copie_memory?}}`（仅 personal/project，worker 为空）、
   `memory_topics`/`memory_archive`/`memory_summary` 转发 B 的 `memory.rs`（并在 `memory.rs` 补 `topics` 包装）。
2. **`memory_search`/`memory_read` 的 `grant_id` 未解析**（`subagents.rs`）：B 要求 Bridge 先解析只读 grant 对象。
   已加 `resolve_memory_grant`：归属项目/会话校验、`expire()` 兜底、`active` 透传、无 memory_access/目标项目 →
   `E_SCOPE_AUTH_REQUIRED`、越权 → `E_SCOPE_DENIED`；空 `memory_topics` 视为不限制 topic。
3. **worker child grant 复用父 `grant_id`**（`subagents.rs`）：`spawn` 创建子 grant 时 `..parent.clone()` 带上了父 id，
   `GrantStore::create` 只在 id 为空时生成新 id，导致子 grant 与父同 id 且不可达。已显式 `grant_id: String::new()`。
4. **补测试**：`memory_rpc_resolves_bridge_grants_and_prompt_dynamic_injects_projects`（`subagents.rs`）、
   `memory_survives_a_restart`（`memory.rs`）；契约 §9 记录裁决。

## 5. 测试命令与结果

- `cargo test -p copie-desktop-harness`：**230 passed / 0 failed / 7 ignored**（含新增 2 例；JS headless roundtrip 10 场景全过）。
- `cargo test -p copie-desktop-ui-core`：**97 passed / 0 failed / 1 ignored**。
- `cargo test -p copie-desktop-ui --lib -- personal sidebar_swarm sidebar_projects settings_modal_keeps_every_existing_setting_reachable`：**35 passed / 0 failed / 1 ignored**。
- `cargo test -p copie-desktop-ui --lib -- startup`：**31 passed / 0 failed**。
- `cargo test --workspace --no-fail-fast`（提交前一次）：`EXIT=101`，失败均为已知预先存在/并行 flake：
  - `copie` bin：`diagnostics::tests::log_path_uses_the_platform_state_dir`、`host::resources::tests::saved_setting_drives_the_next_terminal`、`host::reload::tests::staging_is_beside_source_and_sweeps_only_dead_owners`（3 例，已知）。
  - `copie-desktop-ui --lib`：1508 passed / 2 failed：`panel::tail_glide::tests::tool_cards_and_text_after_them_glide_instead_of_jumping`、`workspace::sidebar_projects::tests::focus_marks_only_the_focused_row_and_its_project_header`；单跑 2 例均通过（并行文本度量 flake，已知）。
  - `copie-desktop-ui --test build_version`：11 failed（fixture 无 git 身份，已知）。
  - 其余包全绿：harness 229（当时未加 `memory_survives_a_restart`，加后单包 230）、model 206、ui-core 97、accounts-ui 10、api 17、i18n 6、motion 7、sys 2、updater 18、voice 12。
  - 已知的 `prompt_media` 2 例（C 盘满 StorageFull）本次未复现（通过）。

## 6. 未做项与残余风险

- **i18n 中文 pill 文案缺失**：`Personal`/`Project Lead`/`Agent created`/`Dev`/`Verify`/`Research`/`Review`/`Docs`/`General`
  等走 `tr` 但无 `zh_hans` 翻译，中文界面回退英文（`copie-desktop-i18n` 不在本次 owner 范围）。
- **面板头部目录入口未做**：切换目录入口仅侧栏 Personal 行 hover 的文件夹按钮（复用应用内选择器）；
  `panel.rs` 不在 C owner 列表。
- **选择器「该目录是项目 X 的根目录」提示未做**：UI 无项目注册表下发（需 A 在 catalog/事件透出项目根列表）。
- **`../jcode` 的 `SessionInfo` 4 字段改动只在本机磁盘**：该目录不是 git 仓库，无法按 AGENTS 在 Jcode 仓库提交；
  上游需落地 `crates/jcode-harness-api/src/events.rs` 的 4 个字段及 60+ 处 `SessionInfo { .. }` 字面量补齐（详见 A 笔记 §4）。
- **截图未跑**：本机 Windows 无 Xvfb，`scripts/screenshot.py` 不可用；已提供 `--personal` 离线 fixture 与 GPUI
  渲染测试（`debug_bounds` 断言 Personal 置顶无子行、Project Lead 独立组、Agent 项目组标记、角色 pill）。
  需 Linux/Xvfb 环境复核配色：`python3 scripts/screenshot.py target/ui-review.png --personal`。
- **relocate 真实 fork 链路未做 live 集成测试**：依赖真实 `pi --fork` 与模型；单测覆盖 `reparent_children`/`move_pending`
  与 `--fork` 参数构造，完整链路需 e2e（`#[ignore]`）或手工验证。
- **阶段 2 UI 未做**（按设计不在 MVP）：Personal transcript 项目总览/回报卡片、交互式问题卡片、问题中心、
  `@项目名` 快捷方式、每项目预算/模型 UI、`copie_budget` 动态注入、token 计量/soft-hard 预算、自动召回 top-3、
  跨项目授权查看/撤销 UI、ProjectLink 等。
- **跨项目软边界非 OS 沙箱**：文件/执行跨 root 检查依赖扩展层尽力而为（bash 路径检测非强制），按设计 4.5 继续观察。
- **测试真实性校验是字段/声明级**：不能形式化证明测试语义有效，依赖提示词 + 结果字段 + 独立 verifier/reviewer + 审计抽样。
