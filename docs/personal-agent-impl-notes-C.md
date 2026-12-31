# Personal Agent 实施笔记 — 子任务 C（桌面 UI / 配置 / 侧栏 / 文档）

> 契约：`docs/personal-agent-contract.md`（阶段 0 冻结）。A 的笔记：`docs/personal-agent-impl-notes-A.md`，
> B 的笔记：`docs/personal-agent-impl-notes-B.md`。用户可见行为文档：`docs/personal-agent.md`。

## 1. 已交付（C owner 文件）

- `crates/jcode-desktop-ui-core/src/config.rs`
  - `AgentsConfig` 新增 `personal`（默认 **true**）、`background_wake`（默认 true）、
    `project_workers`（默认 3，1..=4）、`compact_percent`（默认 80，50..=95）、
    `clarify_rounds`（默认 3，1..=3）、`clarify_timeout_min`（默认 30，5..=240），
    与 A 的 `subagents.rs::AgentsConfig` 同名同类型（u32），读取与保存都夹到合法范围。
  - `set_agents(next: AgentsConfig)` 改为整份配置；`persist_agents_at(path, &next)` 写全部 8 个键
    （`subagents`/`swarm`/`personal`/`background_wake`/`project_workers`/`compact_percent`/
    `clarify_rounds`/`clarify_timeout_min`）；`load_from(path)` 拆出便于测试从磁盘重读。
  - 新增单测：`agent_settings_round_trip_through_the_config_file`（真实写文件 → 二次保存不重复键
    → `parse`/`load_from` 读回一致、不破坏其它 section）、`agent_limits_clamp_when_loaded_or_saved`。
- `crates/jcode-desktop-ui/src/sidebar_personal.rs`（新增）
  - 角色判定（`personal`/`project`/`worker` + `worker_function` 白名单，缺省 `general`）、
    `personal_enabled()`（读 `[agents] personal`）、`is_pinned_personal()`、`is_agent_project()`。
  - 配色/底纹/pill：全部从主题语义 token 派生（角色色 = `theme.ACCENT` 色相偏移；`verify`/`research`/
    `review` 用 `theme.OK`/`WARN`/`ERROR`；`docs`/`general` 用 `theme.TEXT_DIM`；底纹 = 6–7% 低饱和叠加
    到 `PANEL_BG`），每个角色/功能都有文字 pill（`Personal`/`Project Lead`/`Dev`/`Verify`/`Research`/
    `Review`/`Docs`/`General`，Agent 创建项目组头 pill `Agent created`）。
  - 单测：角色映射、所有角色/功能的 pill 与 tint 互不相同且底纹足够淡、`origin` 判定（旧记录空串=user）。
- `crates/jcode-desktop-ui/src/workspace_personal.rs`（新增）
  - 启动打开固定 Personal 会话：`open_personal_on_startup` 把未动过的启动草稿（`startup://draft`）
    原地升级成 Personal 会话（`attach_startup_session` + `Watch`）；`Update::Sessions` 与
    `Update::Connected` 两处调用，开关关闭或无 Personal 会话时保持原草稿行为。
  - 目录切换：`begin_relocate_personal`（复用现有应用内文件夹选择器，进入 relocate 模式）、
    `finish_relocate_personal`（校验目录、与当前目录相同则不发命令、否则发
    `Command::RelocatePersonal { working_dir, request_id: None }`）、
    `apply_personal_relocated`（`Update::PersonalRelocated`：旧面板原地换新会话、
    `Unwatch` 旧 id + `Watch` 新 id、目录里旧会话清掉 `role` 留在历史、新会话入目录）。
  - 离线截图 fixture：`init_personal_fixture`（Personal + Agent 项目组（Project Lead + 6 种 worker 功能）
    + 用户自己的项目）。
  - 单测：启动替换草稿、开关关闭/无会话保留草稿、relocate 后原地换面板与历史保留、
    文件夹选择器只在确认时发 `RelocatePersonal`、选当前目录不发命令。
- `crates/jcode-desktop-ui/src/workspace.rs`
  - 侧栏 v16：Personal 会话抽出置顶（`PERSONAL_GROUP` 哨兵，不进任何项目组、不挂子行）；
    `keep_sessions` 保留 Personal 会话；`sort_sidebar_sessions` Personal 最前；
    `render_sidebar` 记录 `group_agent`（`project_origin=agent`）→ 组头走 Agent 样式；
    行渲染按角色上色/底纹/文字 pill（`sidebar-role-pill-{i}`），组头 Agent 标记
    `sidebar-project-agent-{i}`；Personal 行 hover 动作区新增「更改目录」按钮
    （`sidebar-personal-relocate-{i}`，仅 `role=personal` 行）。
  - `Update::PersonalRelocated` 分支（补上 A 的交接点）；`Update::Connected`/`Update::Sessions`
    启动打开 Personal；`folder_picker_relocates_personal` 状态（含快照/恢复/重置）与选择器文案；
    `render_agent_settings` 重写为 pill 开关行：Personal Agent、Built-in subagents、Swarm mode、
    Background wake、Workers per project、Clarify rounds、Clarify timeout、Compact at (%)
    （debug selector：`settings-personal`/`settings-background-wake`/`settings-project-workers`/
    `settings-clarify-rounds`/`settings-clarify-timeout`/`settings-compact-percent`）。
  - 截图 fixture 入口：`JCODE_DESKTOP_SCREENSHOT_PERSONAL`。
- `crates/jcode-desktop-ui/src/sidebar_swarm.rs`
  - `groups`：Personal 永不带子行（其下会话作为独立根）；`role=project` 永远作为自己项目组的 root
    （不嵌套到 Personal 下）；worker 仍按 `parent_session_id` 嵌套在 Project Lead 下。
  - `status`：`waiting_agent`/`waiting_user` 映射为 `blocked`（需要处理，不显示为活跃）。
  - 单测：Personal 无子行 + Project Lead 独立根 + worker 嵌套；等待状态映射。
- `crates/jcode-desktop-ui/src/sidebar_projects.rs`
  - `render_project_header` 增加 `agent_created` 参数：Agent 创建的项目组用 Agent 底纹/标题色 +
    文字 pill `Agent created`（`sidebar-project-agent-{index}`）；用户项目保持默认。
- `crates/jcode-desktop-ui/src/workspace_settings.rs`
  - 设置可达性测试补充新 Agents 行的 selector。
- `docs/personal-agent.md`（新增，用户可见行为）、`CHANGELOG.md`（Unreleased 一条）、
  `scripts/screenshot.py`（`--personal` → `JCODE_DESKTOP_SCREENSHOT_PERSONAL`）。

## 2. 与契约/其他 Agent 的差异与缺口

1. **pill 文本走 `crate::i18n::tr`**，新增英文串（`Personal`/`Project Lead`/`Agent created`/`Dev`/`Verify`/
   `Research`/`Review`/`Docs`/`General` 等）目前没有 `zh_hans` 翻译，中文界面下回退英文。
   `crates/jcode-desktop-i18n` 不在 C 的 owner 列表，未改；需要时由 i18n owner 补中文条目。
2. **面板头部目录徽标点击切换未做**：`crates/jcode-desktop-ui/src/panel.rs` 不在 C 的 owner 列表
   （契约 §6 未列）。当前切换目录入口是侧栏 Personal 行 hover 动作区的文件夹按钮（复用现有
   应用内文件夹选择器，与设计 5.9 的「两处入口」之一一致）。
3. **选择器里的「该目录是项目 X 的根目录」提示未做**：UI 没有项目注册表（注册表在 Bridge 的
   `~/.copie/projects/`，未通过事件下发）；选择器里改为提示「Personal 会 fork 到该目录、仍独立置顶于
   所有项目，项目保留自己的目录」。如需精确提示，需要 A 在 catalog/事件里透出项目根列表。
4. **`[agents] personal = false` 的行为**：UI 侧不置顶/不上色（`is_pinned_personal` 读开关），
   已有 Personal 会话按普通会话留在历史；启动不自动打开。A 的 `ensure_personal_session` 负责
   是否创建，两侧语义一致。
5. **设置开关的持久化测试**：UI 测试构建下 `set_agents` 按仓库既有约定不写真实用户 config
   （`#[cfg(not(any(test, feature = "test-support")))]`），所以持久化用
   `persist_agents_at` + `load_from` 对临时文件做真实读写往返测试；`set_agents` 本身只在
   非测试构建落盘（与既有 `set_voice` 一致）。未做点击设置行改全局 `AGENTS` 静态的测试，
   避免并行测试互相污染。
6. **截图验证**：本机是 Windows（MINGW64），`scripts/screenshot.py` 需要 Linux 的 Xvfb
   （报 `missing Xvfb`），WSL Ubuntu 处于 Stopped 且启动失败（`Wsl/Service/CreateInstance/E_FAIL`），
   因此本会话无法产出 PNG。已提供 `--personal` fixture，并用 GPUI 渲染测试
   （`debug_bounds` 断言 Personal 置顶无子行、Project Lead 独立组、Agent 项目组标记、
   所有角色 pill）覆盖视觉结构；有 Linux/Xvfb 环境时运行
   `python3 scripts/screenshot.py target/ui-review.png --personal` 复核配色。
7. **已知无关测试 flake**：`sidebar_swarm_metadata_refresh_keeps_showcase_absent_and_rows_compact`
   在 `-- sidebar`（~130 个测试并行）下偶发 1–2px 行高差（24 vs 23/25.5px，取决于并行字体状态），
   单独跑 `-- sidebar_swarm` 通过；该断言只比较无角色行的前后高度，与本子任务的改动无关。
8. **未做**：Personal transcript 的项目总览/回报卡片、交互式问题卡片、问题中心、`@项目名` 等快捷方式、
   每项目预算/模型 UI（均阶段 2/3，设计明确不在 MVP）。

## 3. 自测（本机 Windows，cargo）

- `cargo test -p jcode-desktop-ui-core`：97 passed / 0 failed / 1 ignored（含新增
  `agent_settings_round_trip_through_the_config_file`、`agent_limits_clamp_when_loaded_or_saved`）。
- `cargo test -p jcode-desktop-ui --lib -- personal`：13 passed / 0 failed。
- `cargo test -p jcode-desktop-ui --lib -- sidebar_swarm`：10 passed / 0 failed / 1 ignored（手工 benchmark）。
- `cargo test -p jcode-desktop-ui --lib -- sidebar_projects`：12 passed / 0 failed。
- `cargo test -p jcode-desktop-ui --lib -- settings_modal_keeps_every_existing_setting_reachable`：1 passed。
- `cargo test --workspace`：见回报（全量结果）。
