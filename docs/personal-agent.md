# Personal Agent（默认会话窗口）— 用户可见行为

> 设计定稿：`docs/personal-agent-design.md`（v21）。接口/数据契约：`docs/personal-agent-contract.md`。
> 记忆系统：`docs/personal-agent-memory.md`。本文只写桌面端用户能看到、能操作的部分。

## 1. 启动与固定会话

- 打开 copie 时，如果 `[agents] personal = true`（默认开启）且本机已经有 Personal Agent 会话，
  启动草稿会被它替换并自动打开；没有任何 Personal 会话时保持原来的启动草稿行为。
- Personal Agent 会话的标题是 `Personal Agent`，角色为 `personal`，目录默认是家目录（`~`）。
  它在 pi 会话文件里的 `cwd` 永不改写：切换目录是通过 `pi --fork` 在新目录建一个新会话，
  旧会话原样保留在侧栏历史里，不再置顶。
- 设置里关掉 **Personal Agent** 后，启动不再自动打开它，侧栏也不再置顶显示。

## 2. 侧栏（v16）

- **Personal Agent 独立置顶**：左侧会话栏最上方单独一行，底纹与标题用 Personal 角色色，
  右侧有文字 pill `Personal`。它下面不挂任何子会话、不属于任何项目组、切换目录也不会移动。
- **每个项目总管都是自己项目组里的 root**：Personal 派发的 Project Lead 用自己的项目根
  （cwd）归入项目组，行上带角色色、底纹和文字 pill `Project Lead`，标题是项目名。
  它不再嵌套在 Personal 行下；回报/归属关系（控制元数据）不变。
- **worker 嵌套在项目总管下方**：用缩进（不使用左侧竖线、树轨或装饰性状态点），
  按 `worker_function` 上色并带文字 pill：`dev`→`Dev`、`verify`→`Verify`、
  `research`→`Research`、`review`→`Review`、`docs`→`Docs`、`general`→`General`
  （pill 文本走 i18n，英文为默认；中文翻译可在 i18n 表补充）。
  同一功能多个 worker 同色系，靠标题与 pill 文字区分。折叠项目时只显示项目总管行。
- **Personal 直属 worker（`task_dispatch`）**：不挂 Project Lead 的中等散活 worker，按工作目录归入对应项目组
  （不挂在 Personal 行下）；角色 pill 显示其 worker function。与项目总管派出的 worker 同级可见，
  受同一全局 worker 上限与文件租约约束；完成/阻塞报告回流 Personal。
- **Agent 创建的项目 vs 用户项目**：`project_create` 由 Agent 创建的项目（`origin=agent`）
  组头带不同底纹/标题色和文字 pill `Agent created`；用户手动创建的项目保持默认标题样式。
- **状态**：`waiting_agent`（等 Personal）与 `waiting_user`（等用户）在侧栏按「需要处理」
  显示，不显示为活跃工作；`running`/`idle`/`blocked` 沿用原有状态映射。
- 颜色全部从当前主题的语义 token 派生（角色色是主题 accent 的色相偏移，底纹是 6–7% 的
  低饱和叠加；`verify`/`research`/`review` 分别取主题的 OK / WARN / ERROR），
  不硬编码 hex，因此浅色/深色主题各自保持原有对比度；每个角色/功能都带文字 pill，
  不只靠颜色区分。

## 3. 切换 Personal Agent 目录

1. 把鼠标移到侧栏的 Personal 行上，点右侧的文件夹按钮（tooltip `Change Personal Agent directory`）。
2. 在应用内文件夹选择器里选好目录后点 **Move Personal Agent here**（或输入路径回车）。
   选择器标题是 `Personal Agent directory`，会说明 Personal 会 fork 到该目录、仍独立置顶于所有项目。
3. 界面发出 `Command::RelocatePersonal { working_dir }`；Bridge 用 `pi --fork` 在新目录建新
   Personal 会话、重挂 Project Lead 的控制归属、迁移 pending 并更新 `~/.copie/personal.json`。
4. Bridge 回 `Update::PersonalRelocated` 后，当前 Personal 面板原地换成新会话（保持打开），
   旧会话作为普通历史留在侧栏，不再带 Personal 角色/置顶。
5. 选到当前目录不会发送命令；项目根、项目组、Project Lead 与 worker 的目录都不变。

## 4. 设置开关（Settings → Agents，写入 `config.toml` 的 `[agents]`）

| 设置项 | 配置键 | 默认 | 说明 |
|---|---|---|---|
| Personal Agent | `personal` | `true` | 启动自动打开并置顶 Personal 会话 |
| Built-in subagents | `subagents` | `false` | 原有子会话开关 |
| Swarm mode | `swarm` | `false` | 原有并行 swarm 开关 |
| Background wake | `background_wake` | `true` | 空闲 Project Lead 收到终态/提问/阻塞回报时自动唤醒；关闭后退化为下次打开补投 |
| Workers per project | `project_workers` | `3` | 每个项目总管可同时活跃的 worker 数，范围 1..=4（硬上限 4） |
| Clarify rounds | `clarify_rounds` | `3` | 每个问题的澄清轮数上限，范围 1..=3（Bridge 硬上限仍是 3） |
| Clarify timeout (minutes) | `clarify_timeout_min` | `30` | 等待问题超时时间，范围 5..=240 分钟 |
| Compact at (%) | `compact_percent` | `80` | 扩展触发上下文压缩的阈值，范围 50..=95（Personal 推荐 75） |
| Compaction mode | `compact_strategy` | `summary` | `summary` 由模型生成摘要；`fresh` 不调用模型，写确定性交接摘要并直接开新上下文窗口 |
| Parallel session notices | `coordination` | `true` | 同项目目录并行会话的文件触达提示（只提示、不锁定）：改文件前看到最近谁改过，成功修改后通知对方 |
| Project daily token budget | `project_daily_budget` | `0`（Off） | 每个项目每日 token 预算；0 关闭。80% 在 `copie_budget` 提醒降级，100% 拒绝新的自动派发和新 worker |
| Task token budget | `task_token_budget` | `0`（Off） | 单次派发任务的 token 预算；0 关闭。80% 提醒收敛，100% 拒绝该任务的新 worker 并提示尽快汇总 |
| Personal model | `personal_model` | 空（跟随当前模型） | 个人助理绑定的模型路由 `provider/id`；点开从已启用且已配置的模型中选择 |
| Project Lead model | `project_model` | 空（跟随当前模型） | 项目总管绑定的模型路由；留空继承当前模型 |
| Worker model | `worker_model` | 空（跟随当前模型） | 所有 worker 绑定的模型路由；留空继承当前模型 |

- 所有开关与数值改动立即写入 `[agents]` 并生效（Bridge 每回合读同一份 `config.toml`），
  重启后保持；越界数值在读取和保存时都会被夹到上述范围。
- 投递纪律：progress/notice 永不唤醒空闲父会话（即使父会话进程在线），只进 pending；同一窗口内
  progress 会替换旧 pending，下次打开/发消息时多条 pending 合并成一条提示。终态/问题类回报才按
  冷却和每日上限唤醒父会话。
- 澄清轮数与超时现在真正生效：超时问题转为 `timed_out` 并释放等待中的项目；`compact_percent`
  由扩展每回合从 `control("config")` 读取。
- token 用量按 UTC 日持久化到 `~/.copie/usage/<day>.json`（总量/项目/task/session/角色），
  Personal、项目总管与 worker 每回合收到 `copie_budget` 动态段；项目日预算达到 hard 上限会拒绝
  新的 `project_dispatch` 与 worker spawn（`E_BUDGET`），任务预算达到 hard 上限会拒绝该任务的
  新 worker，已发出的结果/问题仍可送达。`project_send` 的每次 dispatch 都会更新项目的
  `active_task_id`，项目总管与该任务 worker 的用量按任务归属。
- 并行文件协作（阶段 1，仅 copie 内会话）：扩展在 `edit`/`write`/`apply_patch` 前调用
  `file_check`，成功后调用 `file_touch`；Bridge 在 `coordination.rs` 维护按规范化项目根过滤的
  30 分钟文件触达表。改动方在工具执行前收到一条 steer 提示，最近改过该文件的对方在运行中收到
  steer、空闲时进 pending；`prompt_dynamic` 增加 `copie_parallel` 段列出同项目其它会话。
  不阻断、不锁文件；路径解析失败或协调关闭时静默跳过。
- 开关是 pill 行：左边是名称，右边显示 `On` / `Off` 或当前数值；点一下切换（数值按档循环）。
- 模型行点开后列出已启用且已配置的模型路由（加 Default）：选择后只绑定该层级，新绑定在下一回合/新会话生效；清空绑定在会话下次启动或恢复时回到默认模型。默认空值表示所有层级继承同一个当前模型，单模型用户无需改动。只有启用的层级模型会通过 `--model` 或运行中 `set_model` 应用；已失效/禁用的配置会回退到当前模型而不是让会话起不来。

## 5. 事件与命令（桌面 UI ↔ Bridge）

- UI 消费 `SessionInfo` 的 `role` / `project_id` / `project_origin` / `worker_function`：
  侧栏分组与配色只读这些元数据，不推断角色；旧记录缺省（`role=None`、`origin=""`）
  一律当普通会话 / 用户项目处理。
- UI 发送 `Command::RelocatePersonal { working_dir, request_id? }`；
  接收 `Update::PersonalRelocated { session, previous_session_id }`。
- 回报、提问、跨项目授权、记忆等都在 Bridge 与扩展里完成；侧栏只读取会话状态
  （`waiting_agent` / `waiting_user` 等）显示「需要处理」。

## 6. 离线截图 fixture

`python3 scripts/screenshot.py target/ui-review.png --personal`（headless Xvfb，离线数据）会渲染：
置顶的 Personal 行（无子行）、Agent 创建的项目组（Project Lead + 6 种 worker 功能各自的
颜色与 pill）、以及用户自己的项目组。用于检查 v16 侧栏的配色、底纹与分组。

## 7. 工具与职责边界（v20）

- **Personal 是完整 Agent**：保留普通 Agent 的全部工具能力（读/搜/写/改文件、shell、
  后台命令、MCP、skills 等），不再在工具层禁用 `bash`/`edit`/`write`/MCP/skills。
  它可以用这些工具查证仓库/项目事实、补全用户省略的需求、回答问题和完成必要的小事。
- **默认分工是软约束**：Personal 默认优先理解、转译、补全真实意图，再拆分/派发给最合适的
  项目总管，但极小/明确的自包含任务可以直接做完，避免为小事走三层链路；是否亲自做由提示词中的
  效率×成本判断，而不是工具硬限制。项目总管同理：默认把实现交给 worker，但极小且低风险任务可
  自做并给证据；默认只派 1 个 worker，只有独立文件集且并行收益大于启动成本才多开。
- **仅协作协议工具按角色收窄**：Personal 用 `project_*`/`ask_user`/`question_answer` 管理
  项目总管与问题；项目总管用 `subagent`/`swarm` 管理 worker；worker 不可派生、只通过
  `subagent_report` 回报。这些是协作角色定义，不是普通能力阉割。
- **派发必须补全需求**：`project_dispatch` 必须带结构化 `intent`（IntentBrief），至少包含
  `goal`、`scope_in`、`scope_out`、`acceptance_criteria`、`refs`；缺项会被 Bridge 拒绝并
  返回缺项，Personal 应先查证/补全（必要时问用户）再派发，不能把模糊原话直接甩给项目总管。

## 8. MVP 未包含（阶段 2/3）

- Personal transcript 里的项目总览/回报卡片、交互式问题卡片、问题中心、代答记录查看。
- 面板头部的目录徽标点击切换（当前入口在侧栏 Personal 行的悬停动作）。
- 每项目模型/预算设置 UI、用量/成本看板、跨项目授权查看与撤销 UI、记忆管理 UI。
- 项目重命名/归档/删除 UI、`@项目名` 等快捷方式。
