# 多代理并行防冲突机制调研（jcode → copie）

状态：阶段 1 已实现（`pi_backend/coordination.rs` + `file_check`/`file_touch` + `copie_parallel` + 扩展 `tool_call`/`tool_result` hooks）；阶段 2/3 仍未实现。以下保留原始调研与分阶段方案。

调研对象：

- jcode：`D:\workspace\pi-gui\jcode`
- copie（pi-gui）：`D:\workspace\pi-gui\pi-gui`，底座是 pi（`pi --mode rpc`），不是 jcode daemon

---

## 0. 结论摘要

1. **jcode 默认不做工作区隔离**。同一个仓库里的多个会话/worker 共享同一个工作目录，靠的是「乐观并发 + 文件触达追踪 + 互相通知 + 提示词里的协作规则」，不是锁。
2. **真正的冲突防线是文件触达（FileTouch）事件流**：`edit` / `write` / `apply_patch` 工具在改动文件后往全局 Bus 发 `FileTouch`；服务器 `monitor_bus` 维护 `path -> [FileAccess]` 和 `session -> paths` 两个索引，发现「同 swarm 的另一个 session 之前改过这个文件」时，**同时通知改动方和被改动方**，把一条短消息以软中断（soft interrupt）注入到对方正在跑的回合里（工具边界处注入，不打断当前工具）。
3. **提示词层面**：基础 system prompt 里**没有**关于并行会话/冲突的固定章节。相关引导来自三处：
   - `swarm` 工具描述里拼接的 `swarm_prompt.md`（项目/用户可覆盖）；
   - swarm 模式下每条用户消息末尾追加 `Use swarms to get things done in parallel.`；
   - 运行中由服务器注入的文件活动通知（格式固定为一行：`agent edited path +A-R Lx-y overlap: intent`）。
4. **隔离是可选能力**：worktree 由 SDK 的 `worktrees::create/list` 提供（只做创建/列表，不自动合并、不自动清理），桌面端在侧栏按 checkout 分组会话；swarm 设计里「worktree manager」负责集成，但只是角色约定，代码里没有自动 merge。
5. **提交/合并**：没有自动提交/合并。jcode 的 `/merge` 是把一段严格的操作规程作为提示词交给 agent 执行（要求工作树干净、检查另一 worktree 是否占用目标分支、冲突即停、不自动 stash/commit）。
6. **turn ownership 解决的不是文件冲突**，而是「同一个 session 不能被两个客户端/两个回合同时驱动」：`SessionManager` 的 reservation + `TurnLease` + `TurnIdentity` 保证每个 runtime 同一时刻只有一个被接受的回合、陈旧事件不能完成新回合。这和文件级并发是两件事，但 copie 也需要类似的「一个 session 一个写者」保证。
7. **copie 的落地点**：copie 的 Bridge 是单进程、每个 session 一个 pi 子进程，天然具备「统一协调者」位置，而且已经有：
   - 内置 pi 扩展机制（`assets/copie-subagents.js`，通过 `--extension` 加载，可拦截 `tool_call` / `tool_result` / `before_agent_start` 等 hook）；
   - 子会话/群组（`subagent` / `swarm` 工具）、共享任务板、子会话回传和待注入队列（`SubagentStore::push_pending/take_pending`）；
   - 会话目录（`pi_backend/sessions.rs` 从 pi JSONL header 读 `cwd`）；
   - worktree 视图（`sidebar_worktrees.rs` + `jcode_sdk::worktrees`）。
   所以最低成本的方案不需要照搬 jcode 的 daemon 结构：**在 copie 的 harness 进程里加一个按项目根目录分桶的文件触达表 + 通过 pi 扩展 hook 上报/注入即可**。

---

## 1. jcode 机制拆解

### 1.1 隔离方式：共享目录为默认，worktree 为可选

- 一个 jcode daemon 管理多个 session，每个 session 有自己的 `working_dir`，**同一仓库的多个 session 默认指向同一份工作树**。
- worktree 能力在 SDK：`crates/jcode-sdk/src/worktrees.rs`
  - `list(working_dir)`：`git worktree list --porcelain -z`；
  - `create(working_dir, branch)`：从当前 HEAD 建新分支，检出到 `<repo>-worktrees/<编码后的分支名>`；拒绝复用已有分支/目录，无 force/reset；失败不自动清理。
- 桌面端文档：`docs/worktrees.md`（copie 仓库内同名文档沿用自 jcode-desktop）。侧栏在 Swarm / Worktrees 两个视图间切换，切换不会移动会话或改分支；关闭会话不删 worktree；没有自动 merge/cleanup。
- 进程内并发写保护：`crates/jcode-app-core/src/tool/file_lock.rs` 按规范化路径加内存异步锁，`edit`/`write`/`apply_patch` 的读-改-写全程持锁；`lock_all` 按排序后的路径加锁防死锁。注意这只保护**同一 daemon 进程内**的并发写，不防外部进程。
- 每个 session 有独立的编辑计数（`crates/jcode-app-core/src/tool/edit_stats.rs` 测试注释："Another session sharing the worktree has its own counter"），用于 UI 归属展示。

结论：jcode 的隔离是**可选的、按需的**（大重构/高风险才开 worktree），不是默认前提。

### 1.2 冲突检测与协调：文件触达（FileTouch）事件流

这是核心机制，链路如下：

1. **产生事件**：工具改完文件后向全局 Bus 发 `BusEvent::FileTouch(FileTouch { session_id, path, op, intent, summary, detail, added, removed })`
   - `crates/jcode-app-core/src/tool/edit.rs:217`、`:241`（单条/多条编辑，`summary` 带 `edited lines A-B`）
   - `crates/jcode-app-core/src/tool/write.rs:100`（新建/覆盖）
   - `crates/jcode-app-core/src/tool/apply_patch.rs:424`
   - `crates/jcode-app-core/src/tool/read.rs:234`（读也记录，但只用于上下文/列表，不触发告警）
   - 工具参数有可选 `intent`（一句话说明这次改动想做什么），会进通知。
2. **维护索引**：`crates/jcode-app-core/src/server/file_touch_service.rs:26` `FileTouchService`
   - 正向 `path -> Vec<FileAccess>`（按时间追加），反向 `session_id -> Set<path>`；
   - `expire_older_than(30min)` 由 `monitor_bus` 每 5 分钟清理；`clear_session` 在会话断开/重连时清掉。
3. **检测冲突**：`crates/jcode-app-core/src/server.rs:1597` `monitor_bus` 消费 Bus 事件
   - 只在 `op.is_modification()`（edit/write/patch）时检查；
   - 取同一 swarm 内其它 session 的最近一次修改：`server/state.rs:109` `latest_peer_touches`（按 peer 去重、排除只读记录、只看同 swarm）；
   - 用 `summary` 里的行号判断是否行级重叠：`server/file_activity.rs:78` `file_activity_scope_label` → `overlapping lines` / `same file, non-overlapping lines` / `same file`。
4. **双向通知**：
   - 给**当前改动方**发一条「之前谁改过这个文件」（只在其第一次改该文件时发，避免重复）；
   - 给**之前的改动方**发一条「谁刚改了这个文件」；
   - 同时发 UI 通知 `NotificationType::FileConflict`（`crates/jcode-base/src/protocol/notifications.rs:8`）。
5. **投递方式**：`server/file_activity.rs:228` `deliver_file_activity_notice`
   - 以 `SoftInterruptSource::FileActivity` 入软中断队列，模型可见、UI 有独立显示角色；
   - 同一收件人的连续通知会**折叠合并**（`merge_file_activity_entry`，同一 agent+path 合并计数/行范围/overlap，最多 12 条一行）；
   - 模型侧格式：`moss edited src/parser.rs +3-1 L45-60 overlap: fix the parser`（不含 diff 正文，`earlier` 表示早于收件人自己的首次编辑）；
   - 注入时机在回合循环的安全点（`agent/interrupts.rs` 的软中断队列，工具执行间隙注入，不打断工具本身）。
6. **过期与清理**：30 分钟 TTL；会话断开 `clear_session`。

注意：告警**不阻止写入**，只是让双方知道并自行沟通（文档明确 "No Locks" / optimistic）。

### 1.3 swarm 协作模型（jcode 原版）

文档：`docs/SWARM_ARCHITECTURE.md`；类型：`crates/jcode-swarm-core/src/lib.rs`（`SwarmRole`、`SwarmLifecycleStatus`、`SwarmMember` 等纯数据类型）；服务端逻辑主要在 `crates/jcode-app-core/src/server/*` 与 `tool/communicate.rs`。

- **只有 root 能 spawn**（单层 fan-out），父子关系用 `report_back_to_session_id` 记录；worker 完成回合后服务器自动把输出尾部（约 1000 token，上限 4000 字符）回传给 owner，不需要 worker 主动调用汇报工具。
- **角色**：coordinator（拥有共享 plan、分配 scope、决定是否开 worktree；不做合并）、worktree manager（拥有一个 worktree scope、负责该 scope 的集成）、agent（执行任务、可直接 DM 其它 agent）。
- **计划与任务**：共享 `VersionedPlan` 按 `swarm_id` 存服务端（不写进仓库文件）；worker 启动时预填自己的 todo lane（lane 是事实来源），prompt 只是额外上下文；`assign_task` 等 plan 操作仅 root 可调用，避免并发改 plan。
- **通信**：DM（首选）、子树广播、频道（不鼓励）、共享 context key（不鼓励）、跨 swarm 只能 DM（`to_swarm`）。所有 agent 间消息都是通知，作为软中断在安全点注入，**空闲 agent 不会自动恢复**，要由 coordinator 显式 assign/wake/resume。
- **提醒注入**：root 在有 `swarm` 工具且活跃 worker < 2、本回合已跑 5 分钟时，会在下一个工具边界收到一次性提示（`agent/interrupts.rs:18` `SwarmNudge`），询问是否适合并行，不自动开 worker。
- **stop 权限**：只能停自己子树内的 agent，子树外要 `force=true`；中间节点离开时子节点 reparent 到祖父/协调者。

### 1.4 提示词 / 系统提示怎么告诉 agent 有别的 agent

- 基础系统提示 `crates/jcode-base/src/prompt/system_prompt.md` 里**没有** swarm/并行/冲突章节（grep 确认）。
- `swarm` 工具描述：`crates/jcode-app-core/src/tool/communicate.rs:484` 构造 `BASE_DESCRIPTION + "\n\nSwarm prompt:\n" + swarm_prompt`，其中 `swarm_prompt.md` 可被 `./.jcode/swarm-prompt.md` 或 `~/.jcode/swarm-prompt.md` 覆盖（`crates/jcode-base/src/prompt.rs:70`），默认内容见 `crates/jcode-base/src/prompt/swarm_prompt.md`：何时 spawn、lane 是事实来源、root 负责集成、worker 不嵌套等。
- swarm 模式（effort 哨兵 `swarm`）下每条用户消息追加 `Use swarms to get things done in parallel.`（`prompt.rs:102/124`，`agent/turn_execution.rs:375` 调用）。
- Jarvis root 专用提示 `agent/jarvis_coordinator.md`：root 只协调不实现、不重复活跃 lane、不改别的 worker 的 lane 状态。
- 文件冲突引导来自**运行时通知**（见 1.2），而不是静态提示。文档里的冲突处理原则："Conflicts should prompt the involved agents to communicate directly. Coordination happens via DM or channel, not through the coordinator."
- 另有 `docs/AGENT_NATIVE_VCS_CORE_BEHAVIOR.md` 是**未实现的草案**（lane / draft patch / maintenance packet 的「agent-native VCS」构想），不在现有代码路径里，不要当作已实现能力。

### 1.5 turn ownership / 会话运行时所有权（与文件冲突无关，但值得借鉴）

文档 `docs/SESSION_RUNTIME_OWNERSHIP.md`；代码 `crates/jcode-app-core/src/agent/turn_ownership.rs`。

- 每个 session 只有一个发布的 live runtime（`SessionManager` + `SessionReservation`）；
- 每个 runtime 同一时刻只接受一个回合：不可克隆的 `TurnLease`，含 `TurnIdentity { runtime_uuid, turn_number }`；队列发布用 `TurnPublicationPin` 保证旧回合的排队输出先排空；
- 客户端协商 identity，过期的 runtime/turn 事件不能完成新 UI 工作。
- 目的：多客户端 attach 同一 session、重连、fork/恢复时不会出现两个写者或串台。这是**会话级互斥**，不是文件级协调。

### 1.6 提交 / 合并流程

- 没有自动 commit/merge/stash。
- worktree 创建只从 HEAD 建分支，不复制未提交改动（`jcode-sdk/src/worktrees.rs`）。
- `/merge` 是提示词驱动的规程（`crates/jcode-tui/src/tui/app/commands.rs:1979`）：检查 git 状态/worktree/进行中的 merge；目标分支被另一 worktree 占用就停；验证工作树干净且两端 tip 未变；用普通 `git merge --no-edit`（允许 fast-forward）；冲突就 abort 并回到源分支；不自动提交/stash/推送/删分支。
- 集成责任在角色约定（worktree manager / coordinator），不在工具里自动执行。

### 1.7 关键代码位置速查

| 关注点 | 位置 |
|---|---|
| swarm 设计文档 | `jcode/docs/SWARM_ARCHITECTURE.md` |
| 运行时所有权 | `jcode/docs/SESSION_RUNTIME_OWNERSHIP.md`、`crates/jcode-app-core/src/agent/turn_ownership.rs` |
| 文件触达索引 | `crates/jcode-app-core/src/server/file_touch_service.rs` |
| 冲突检测/双向通知 | `crates/jcode-app-core/src/server.rs:1597`（`monitor_bus`） |
| 通知格式/合并/投递 | `crates/jcode-app-core/src/server/file_activity.rs` |
| peer 最近改动 | `crates/jcode-app-core/src/server/state.rs:96-137` |
| 工具发 FileTouch | `tool/edit.rs:217,241`、`tool/write.rs:100`、`tool/apply_patch.rs:424`、`tool/read.rs:234` |
| 进程内文件锁 | `tool/file_lock.rs` |
| swarm 工具与描述 | `tool/communicate.rs:484-520` |
| 提示词 | `crates/jcode-base/src/prompt.rs:70-130`、`prompt/swarm_prompt.md`、`prompt/system_prompt.md` |
| 5 分钟并行提醒 | `agent/interrupts.rs:18`（`SwarmNudge`） |
| worktree 原语 | `crates/jcode-sdk/src/worktrees.rs` |
| `/merge` 规程 | `crates/jcode-tui/src/tui/app/commands.rs:1979` |
| 桌面 worktree 视图 | `pi-gui/docs/worktrees.md`、`pi-gui/crates/copie-desktop-ui/src/sidebar_worktrees.rs` |

---

## 2. 哪些能搬到 copie，哪些不能

### 2.1 可以直接借鉴/搬的

| jcode 机制 | copie 现状 | 迁移判断 |
|---|---|---|
| 文件触达表（path→访问、session→paths、TTL、按项目/群组过滤） | 无 | **直接搬思路**。copie Bridge 是单进程，放内存 `Arc<Mutex<..>>` 即可，不需要 daemon/Bus |
| 同文件修改互相通知（含合并折叠、只对修改告警、读不告警、行范围 overlap） | 无 | **直接搬**。纯逻辑（合并/格式化/overlap 判定）可写成无 GPUI 的 Rust 模块并带单测 |
| 通知走「模型可见但不打断工具」的注入 | pi 有 `steer` / `followUp` 和扩展 `pi.sendMessage`；copie 已有 `PiSessionCommand::Inject` 与 `push_pending/take_pending` | **改造搬**：运行中走 `steer`（pi 在当前助手回合的工具调用结束后送达，等价于 jcode 的工具边界软中断）；空闲会话进 pending，下次被唤醒/启动时注入 |
| 工具参数带 `intent` 便于通知可读 | pi 内置工具无 `intent` 参数 | 可选：阶段 1 不要求，通知里用工具名 + 路径 + 行数即可 |
| 协作规则写进工具描述/提示词 | copie 已有 `subagent`/`swarm` 工具描述与 `promptGuidelines` | 扩展描述 + 在 `before_agent_start` 动态注入「同项目其它活跃会话」清单 |
| worktree 创建/列表 | copie 已用 `jcode_sdk::worktrees`（`sidebar_worktrees.rs`） | 直接复用，不用新写 |
| `/merge` 式的保守合并规程 | copie 无 | 阶段 3 需要时以提示词/命令形式加，不自动合并 |

### 2.2 不能直接搬的

| jcode 机制 | 原因 | copie 对应做法 |
|---|---|---|
| daemon 全局 `Bus` / `Server` / `SessionManager` | copie 没有常驻 daemon，是一个 Bridge 进程管理 N 个 `pi --mode rpc` 子进程 | 在 Bridge 进程内建共享注册表（`BridgeContext` 已有 `Arc<...>` 共享状态的先例） |
| `jcode-swarm-core` 的 swarm 类型、`VersionedPlan`、coordinator 槽位、跨 swarm DM | copie 已有自己的 `subagent`/`swarm` 扩展、共享任务板（`SwarmRecord`/`SwarmTask`）和会话嵌套侧栏；pi 是底座，没有 jcode 的会话/plan 协议 | 不引入 jcode swarm-core；在现有 copie swarm 上补「项目级发现」与冲突提示 |
| 软中断队列 + `StoredDisplayRole::FileActivity` + 持久化快照 | pi 的扩展/会话格式不同：pi 用 `pi.sendMessage(customType, display)`、`steer/followUp`、session JSONL 的 `custom_message` | 用 pi 扩展 `pi.sendMessage` 或 Rust 侧 `Inject`；显示角色用 `customType` 区分 |
| `TurnLease` / `TurnIdentity` | copie 每个 session 一个 worker 线程 + 一个 pi 子进程，pi 自身串行处理 prompt | 只需确认「同一 session 不会被两个 copie worker 同时 attach」（`workers` map + `begin_session_start` 已有保护）；不搬完整 lease 机制 |
| jcode 工具的参数名 | pi 工具参数是 `path`、`edits: [{ oldText, newText }]`、`content`；jcode 是 `file_path`、`old_string/new_string` | 冲突记录代码按 pi 的参数名解析（见 3.2） |
| `AGENT_NATIVE_VCS` 的 lane/draft patch | 只是设计草案，无实现 | 不纳入近期范围 |

### 2.3 copie 的既有可用接缝（实现时会用到）

- pi 扩展：`crates/copie-desktop-harness/assets/copie-subagents.js`（随二进制嵌入，`subagents.rs:21 EXTENSION_SOURCE`，`ensure_extensions()` 写到 `state_dir/extensions/`，`base_options()` 通过 `--extension` 传给每个 pi 进程）。可监听：
  - `session_start` / `session_shutdown`（注册/注销活跃会话）
  - `before_agent_start`（动态改 `systemPromptOptions.sections`，pi 会做 section 级 diff 补丁，缓存友好；也可返回 `message`）
  - `tool_call`（**可 block、可改 `event.input`**，在工具执行前）
  - `tool_result`（可改结果）/ `tool_execution_end`
  - `pi.sendMessage({ customType, content, display }, { deliverAs: "steer" | "followUp", triggerTurn })`
- 控制通道：`subagents.rs` 的 loopback HTTP `/rpc`（`serve_control` / `handle_rpc`，`:1078/:1141`），扩展用 `control(method, params)` 调 Rust；新方法（如 `session_register`、`file_touch`、`file_check`）加在这里即可。
- 会话注入：`pi_backend/mod.rs:752 handle_command` 的 `PiSessionCommand::Inject`（`streaming` 时带 `streamingBehavior: steer/followUp`，`display` 控制是否发 `PeerUserMessage` 事件）；空闲时投递走 `SubagentStore::push_pending/take_pending`（`subagents.rs:612/624`，`session_worker` 启动时消费 `:1664`）。
- 会话目录：`pi_backend/sessions.rs` 从 pi JSONL header 读 `cwd`（`SessionMeta.cwd`），`list_sessions()` 可得到全部历史会话的 working_dir；实时活跃会话在 `BridgeContext.workers`（需补 cwd 记录或查 catalog）。
- 编辑观测：Rust 侧 `handle_event` 已收到 `tool_execution_start` 的完整 `args`（`:1141` 起）和 `tool_execution_end` 的 `result/isError`（`:1187` 起）；扩展侧 `tool_call` 也能拿到 `event.input`。
- 配置：`subagents.rs:44 AgentsConfig`（`[agents] subagents/swarm`），可加开关。

---

## 3. copie 落地方案（分阶段）

目标：多个并行 pi 会话在同一项目目录里工作时，**互相知道对方存在**、**改同一文件时能及时收到提示**，先做最低成本有效的一层，再逐步加隔离。

### 阶段 0：范围与约定（0.5 天）

- 只覆盖 **copie 启动的 pi 会话**（含 subagent/swarm 子会话和用户面板）。在 copie 之外直接跑的 pi CLI 会话不在范围内（如以后需要，可加基于 `state_dir/parallel/<project-hash>.json` 的文件注册表，用 PID + TTL 判活）。
- 项目身份：用会话 `cwd` 的规范化 git 根（`git rev-parse --show-toplevel`，失败则用规范化 cwd）；Windows 路径统一小写盘符 + 规范化分隔符。
- 开关：默认开（只发提示、不阻断），可在 `[agents]` 下加 `coordination = true`，与 `subagents`/`swarm` 解耦（用户面板会话即使不开 swarm 也应参与发现与提示）。

### 阶段 1：项目级会话发现 + 提示注入 + 文件修改冲突检测/提示（最低成本有效）

#### 1a. 项目级会话注册表（Rust，Bridge 进程内）

新增模块 `crates/copie-desktop-harness/src/pi_backend/coordination.rs`（纯逻辑，无 GPUI，便于单测）：

```rust
struct ProjectSessions {
    // canonical project root -> session_id -> { label, cwd, status, updated_at }
    // session_id -> canonical root
}
```

- 注册时机：会话 worker 启动/恢复时（`spawn_create`、`start_resume`、`spawn_child`）写入 `session_id`、`cwd`、`label`、是否子会话/父子关系；worker 结束或 `SessionLost` 时移除。
- 查询：`peers_for(session_id) -> Vec<PeerInfo>`（同项目根、排除自己）。
- 保持最小：内存态 + 启动时从 `sessions::list_sessions()` 补齐历史会话的 cwd 映射（活跃集合仍以 `workers` 为准）。不落盘。

#### 1b. 文件触达表（Rust，Bridge 进程内）

同样放在 `coordination.rs`，直接借 jcode 的模型：

```rust
struct FileTouch {
    session_id: String,
    path: PathBuf,        // 规范化绝对路径
    op: TouchOp,          // Read | Edit | Write | Patch
    timestamp: Instant,
    lines: Option<(u64, u64)>, // 可选：能算出来就填
    summary: Option<String>,
}
struct FileTouches {
    forward: HashMap<PathBuf, Vec<FileTouch>>,
    by_session: HashMap<String, HashSet<PathBuf>>,
}
```

- 只保留同一项目根下的路径；`expire_older_than(30min)` 定期清理；会话结束时 `clear_session`。
- 复用 jcode 的纯逻辑（改写为 Rust，不复制 jcode 代码结构）：`latest_peer_touches`（按 peer 去重、只看修改）、`overlap` 判定、通知合并（同 agent+path 折叠）与单行格式化。
- 行范围：阶段 1 可先只做「同文件」级别。pi 的 `edit` 参数是 `edits: [{ oldText, newText }]`，可在 Rust 侧用 `oldText` 在改动前的文件内容里找起始行（若失败就留空），得到 `Lstart-end`；`write` 给出总行数即可。不要为此引入复杂 diff 解析。

#### 1c. 事件上报：扩展侧 hook（`assets/copie-subagents.js`）

在现有扩展里增加最小 hook（不新增工具，不占模型工具位）：

- `pi.on("tool_call")`：对 `read` / `write` / `edit` / `bash`(仅记录，可选) 取 `event.input.path`（相对 `ctx.cwd` 解析成绝对路径），调用 `control("file_check", { session_id, path, op, ... })`：
  - 返回 `{ peers: [{ label, session_id, op, added, removed, lines, when, summary }] }`；
  - **阶段 1 不 block**，把返回的 peer 信息作为一条提示返回给模型有两种做法（择一）：
    - 扩展侧直接 `pi.sendMessage({ customType: "copie-file-activity", content, display: true }, { deliverAs: "steer" })` 在改动前提醒（最接近 jcode 的「首次编辑前告诉你别人改过」）；
    - 或把信息塞进 `tool_result` 文本尾部（不推荐：污染工具结果）。
  - 更简单可靠：`tool_call` 只做 `control("file_touch_pre", ...)` 检查并在 Rust 侧统一决定发给谁；扩展只负责 `tool_result`/`tool_execution_end` 后 `control("file_touch", ...)` 上报完成。
- `pi.on("tool_result")`（或 `tool_execution_end`，失败时不报）：对 `write` / `edit` 上报 `control("file_touch", { session_id, path, op, ok })`。参数从 `event.input` 取，行数从 `event.result` 或文件现状估算（能省则省）。
- 复用现有 `control()` 封装与 `SESSION_TOKEN` 鉴权；`handle_rpc`（`subagents.rs:1141`）加 `file_check` / `file_touch` 两个方法。

> 备选：完全在 Rust 侧做（`handle_event` 里解析 `tool_execution_start` 的 `args` 和 `tool_execution_end` 的 `isError`），少写 JS，但拿不到「执行前拦截」和「同回合内即时 steer」的最佳时机；且 `edit` 的 `args` 在 `tool_execution_start` 里是完整对象，解析可行。建议：**阶段 1 用扩展侧 hook**（`tool_call`/`tool_result` 语义稳定、pi 文档明确支持），Rust 侧只做状态与通知决策；若 JS 侧工作量超预期再退回 Rust 侧解析。

#### 1d. 冲突提示投递（Rust → pi）

- 有 peer 冲突时，Rust 侧生成一行通知（沿用 jcode 风格）：
  `"<peer label> edited src/parser.rs +3-1 L45-60 (earlier)"` / `"<peer label> just edited src/parser.rs +2-0"`
- 投递给对方会话：
  - 该会话有活跃 worker：`route_command(..., PiSessionCommand::Inject { content, mode: InjectMode::Steer, display: true, trigger: RunTrigger::ParentMessage })`（pi 会在当前助手回合的工具调用结束后送达，不打断正在跑的工具）；
  - 会话空闲/不在跑：`SubagentStore::push_pending(session_id, content)`，等它下次启动或被唤醒时由现有 `take_pending` 消费（`mod.rs:1664`）；也可以扩展 `take_pending` 的消费点到每次 `Send` 之前。
- 防风暴：同一对 (recipient, peer, path) 在短窗口（如 60s）内合并；每次通知最多列 12 条；`display: true` 让用户也能在面板看到（对应 jcode 的 FileActivity 显示角色）。

#### 1e. 提示注入：告诉 agent「有别的 agent 在同项目」

两处，都很轻：

1. **动态系统提示段**（扩展 `before_agent_start`）：当同项目存在其它活跃会话时，往 `event.systemPromptOptions.sections` 加一个 `copie_parallel` 段（没有 peers 时不加，避免污染缓存）：

   ```
   # Parallel sessions in this project
   Other pi sessions are working in this repository right now:
   - <label> (session <short id>, running) — last edit: src/foo.rs
   You share the working tree. Before editing a file, check whether another session is working on it.
   If you receive a file-activity notice, read the current file before editing and coordinate with the other session (message the parent session or the user) instead of overwriting.
   ```

   只列同项目、活跃的会话，最多 8 条；会话状态变化时 pi 的 section diff 会自动补丁到后续请求（pi 文档：sections 变化会以 system message 形式打补丁）。
2. **工具描述**：在 `subagent` / `swarm` 工具的 `promptGuidelines` 各加一条：
   - 「并行会话共享同一工作树。给 worker 分配互不重叠的文件/目录；改同一文件前先看文件活动提示。」
   - `swarm` 工具描述里补一句：worker 若收到其它会话的文件修改提示，先读文件再改，必要时用 `subagent_report` 通知父会话。

不新增模型可见工具，不增加工具位；不需要用户配置提示词文件（保持最小，等有需求再加 `./.copie/parallel-prompt.md` 之类覆盖）。

#### 1f. 阶段 1 改动文件清单

| 文件 | 改动 |
|---|---|
| `crates/copie-desktop-harness/src/pi_backend/coordination.rs`（新增） | `ProjectSessions`、`FileTouches`、`latest_peer_touches`、通知合并与格式化、TTL 清理；纯 Rust 单测 |
| `crates/copie-desktop-harness/src/pi_backend/mod.rs` | `BridgeContext` 持有 `coordination`；`spawn_create`/`start_resume`/`spawn_child` 注册与注销；`session_worker` 结束时清理；`handle_event` 若走 Rust 侧上报则接在这里 |
| `crates/copie-desktop-harness/src/pi_backend/subagents.rs` | `handle_rpc` 增加 `file_check`、`file_touch`、`session_peers` 方法；`AgentsConfig` 加 `coordination` 开关；`base_options` 传 `COPIE_COORDINATION=1`（或复用 config 接口） |
| `crates/copie-desktop-harness/assets/copie-subagents.js` | `tool_call`/`tool_result` 上报；`before_agent_start` 注入并行会话段；`session_start`/`session_shutdown` 注册注销；`subagent`/`swarm` 工具描述加并行协作 guideline |
| 文档 | `docs/parallel-agents.md`（用户可见行为说明），`CHANGELOG.md` 一条（可见行为变化，需按 AGENTS.md 加截图 fixture 或用文字说明为何无原生对照） |

#### 1g. 验证方式

- **纯逻辑单测**（`cargo test -p copie-desktop-harness coordination`）：peer 过滤（同项目、排除自己、只算修改）、TTL 过期、`clear_session`、通知合并折叠、行范围 overlap 判定、路径规范化（Windows 大小写/分隔符）。
- **控制通道单测**：`handle_rpc` 的 `file_check`/`file_touch` 走现有 `subagent_test_context` 模式（参考 `subagents.rs` 测试区，token 鉴权、跨会话隔离）。
- **pi 扩展集成测试**：仿 `pi_backend/e2e_tests.rs` 的 `live_*`（`#[ignore]`）写一条：两个同 cwd 会话，A 改文件，B 的下一回合收到通知（用假 provider 或 `live_swarm_roundtrip` 风格的真实 pi）；至少要有不依赖真实模型的 extension 单测（直接调用 JS 导出的纯函数需拆出可测逻辑，或靠 Rust 侧测试覆盖决策逻辑）。
- **手工/离线**：`python3 scripts/screenshot.py target/ui-review.png` 若 UI 有新增显示再补 fixture；阶段 1 若只在 transcript 里出现一条 custom message，确认渲染不炸即可。
- 跑 `justrust test -p copie-desktop-harness`（不重编 130k 行的 UI crate）。

#### 1h. 阶段 1 风险

- **pi 参数名/版本变化**：`edit` 的参数历史上从 `oldText/newText` 变成 `edits[]`（pi 文档自己也提到兼容旧 schema）。解析要同时接受两种形状；拿不到路径就跳过，不报错、不阻断。
- **通知风暴**：两个 agent 互相改同一文件会来回触发；必须合并 + 冷却窗口 + 只在对方首次改该文件时提示「earlier」。
- **缓存前缀**：动态 system 段只在有 peers 时出现，peers 数量/状态变化会触发 pi 的 section 补丁；不要每回合无条件重建整段提示（pi 按 section diff，改动尽量小）。
- **Windows 路径**：`canonicalize` 可能因 8.3 短名/UNC 出差异；用 `dunce` 或小写盘符 + `\` 规范化，单测覆盖。
- **子会话与父会话同项目**：父子都改同一文件同样是冲突，必须把子会话算进 peers（不要排除父子关系，只排除自己）。
- **不阻断写入**：阶段 1 只提示，不解决「已覆盖」；真正的硬保护需要 pi 的 `tool_call` 返回 `{ block: true }` 或 worktree（阶段 2/3）。
- **多 copie 实例 / 外部 pi 会话**：内存注册表看不到它们；README 说明 copie 单实例（socket/mutex），可接受；若需要跨实例，再加文件注册表。

### 阶段 2：从「提示」升级到「协调」（可选，按阶段 1 效果决定）

- **编辑前声明/冲突拦截**：`tool_call` 在检测到「peer 正在同一文件且时间很近（如 60s 内）或行范围重叠」时，返回 `{ block: true, reason: "..." }` 让模型先读文件/先沟通（注意 pi 的 `block` 会跳过工具执行，要给模型可操作的下一步提示，并允许重试；默认仍建议先做「警告后继续」而不是硬 block，避免卡死）。
- **共享任务板联动**：copie 已有 `SwarmRecord`/`SwarmTask`（`subagents.rs`）；可在 `swarm` 分配任务时把「文件范围」写进 task，冲突检测按 task 的 owner 提示（对应 jcode 的 lane/scope 思路，但用现有 copie board，不引入 jcode plan）。
- **5 分钟并行提醒**（对应 jcode `SwarmNudge`）：root 有 `swarm` 工具、活跃 worker < 2 且回合超过 5 分钟时，在工具边界注入一次提醒；成本低，可放到阶段 2 末。
- **跨 copie 实例 / 外部 pi**：`state_dir/parallel/<project-hash>.json` 文件注册表 + 心跳/TTL，只在需要时加。

### 阶段 3：隔离（worktree）与集成流程

- copie 已有 worktree 列表/创建（`sidebar_worktrees.rs` + `jcode_sdk::worktrees`）和按 checkout 分组。需要补的是：
  - 给 `swarm`/`subagent` 增加可选 `worktree` / `branch` 参数，让 worker 的 `cwd` 指向新 worktree（`spawn_child` 已接受 `cwd`，改动在 `subagents.rs` 的 spawn 分支）；
  - 同项目不同 checkout 的会话不算文件冲突（按 worktree 根而不是 git common dir 分桶，或把 worktree 根也当独立项目键）；
  - 合并流程照 jcode `/merge` 的保守规程：只在干净工作树合并、目标分支被别的 worktree 占用就停、冲突即停、不自动 stash/commit/push；
  - worktree 的创建/删除仍交给用户或显式操作，不自动清理。
- 验证：`cargo test -p copie-desktop-harness`（spawn 参数、cwd 解析）、UI 侧 `sidebar_worktrees` 已有测试、worktree 内跑一次双 worker 手工验收。

---

## 4. 待确认问题（请产品负责人拍板）

1. **范围**：只覆盖 copie 内的 pi 会话，还是也要发现 copie 外/CLI 启动的 pi 会话？（后者需要文件注册表，成本 +1 阶段）
2. **强度**：阶段 1 冲突只「提示」不阻断，是否接受？（硬 block 需要处理模型重试与体验）
3. **默认开关**：`coordination` 默认开启还是跟随 `[agents]` 配置？只对 swarm 子会话生效，还是所有用户面板会话都生效？
4. **提示注入位置**：动态 system section（缓存友好、模型每回合可见）还是只在工具结果/通知里出现？我建议两者都要：静态规则进 `promptGuidelines`，动态 peers 清单进 system section，冲突事件走 steer 通知。
5. **worktree 自动化的优先级**：阶段 3 的「worker 自动开 worktree」是否属于本轮范围，还是先只做共享目录下的提示层？

---

## 5. 外部产品调研（2027-01-02，实际抓取官方文档）

调研问题：多个 agent/会话改同一个项目时，市面上靠什么避免互相覆盖，谁做了写锁/等待。

| 系统 | 并发改同一项目时的核心机制 | 是否做文件级排队/等待 |
|---|---|---|
| Claude Code（subagents / agent teams / worktrees / cross-session messaging） | 子代理默认共享工作区；agent teams 明确写「两个 teammate 编辑同一文件会互相覆盖，把工作拆成各自拥有不同文件集」；并行会话用 git worktree（`--worktree`、`EnterWorktree`）；跨会话靠 `SendMessage` 互发消息；共享任务列表带 `dependencies`（未完成前 blocked）与 self-claim | 否。只有任务级 blocked 与消息协调，没有文件锁 |
| Zed Parallel Agents | 每个 thread 独立上下文；文档原话：两个 thread 可能改同一文件时，把其中一个放进新的 git worktree；worktree 用 `git worktree lock` 防止并发清理 | 否 |
| GitHub Copilot coding agent（cloud） | 每个 session 在 cloud sandbox 或 GitHub Actions runner 里执行，产出 branch/PR，冲突/失败用 Agent Merge 事后处理 | 否，靠环境隔离 + PR |
| Devin | cloud session 在自己的 VM 上跑（shell/browser/repo clone）；CLI `--sandbox` 用 OS 级隔离限定可写路径 | 否 |
| OpenHands | 每个 conversation 在 backend sandbox（本地/Docker/VM/Cloud）里执行，文档无跨会话文件锁 | 否 |
| jcode（见本文 §1） | 同一 daemon 进程内 `tool/file_lock.rs` 按真实路径用异步互斥锁串行化 `edit/write/apply_patch` 的读-改-写；跨会话只发 FileTouch 双向通知（工具边界软中断、折叠合并、行范围 overlap 标注），不阻断；可选 worktree；`/merge` 是提示词规程 | 半：进程内串行化有，跨会话不排队 |
| pi | 一个 session 一个 pi 进程；`dist/core/tools/file-mutation-queue.js` 对同文件 mutation 排队，只保护单进程 | 否（进程内） |

来源（2027-01-02 抓取）：
- https://code.claude.com/docs/en/agents.md 、/agent-teams.md（#avoid-file-conflicts）、/worktrees.md 、/cross-session-messaging.md
- https://zed.dev/docs/ai/parallel-agents.md
- https://docs.github.com/en/copilot/concepts/agents/coding-agent/about-coding-agent
- https://docs.devin.ai/cli/cloud.md 、/cli/sandbox.md
- https://docs.openhands.dev/openhands/usage/agent-canvas/overview.md

### 5.1 结论：行业分层，但「文件级等待」确实存在空档

1. **跨会话的文件级锁/FIFO 等待：调研范围内没有一家做**（Claude Code、Zed、Copilot、Devin、OpenHands、jcode 都没有）。主流顺序是：隔离（worktree/容器/VM）> 任务所有权划分（各改各的文件集）> 任务依赖 blocked > 写前/事后通知。
2. **但「写动作本身必须串行」是共识**：jcode 的 `file_lock.rs` 与 pi 的 `file-mutation-queue.js` 都在工具执行期间对同一路径互斥，只是范围仅限本进程。
3. **为什么没人做跨会话排队**：按「整个回合」持锁会跨分钟，等待/死锁成本高，且拦不住 bash/脚本写入。但如果租约只覆盖 `write/edit` 这一次工具执行（毫秒到秒级），等待成本很低、一次工具调用只取一把锁（无死锁环）、TTL 可兜底崩溃——这是把「用户的等待语义」落到可接受成本的关键。
4. **copie 的现状正好缺这一层**：写发生在 pi 子进程，`coordination.rs` 的 Bridge 表拿不到锁区间；而 pi 的 `tool_call` hook 是 `await` 的（`assets/copie-subagents.js:624` 已经在 await `control("file_check")`），工具会等 hook 返回——因此 Bridge 可以在 hook 里做「短租约 + FIFO 等待」，这是唯一能实现真正阻塞的位置，且不需要收回任何子代理权限。
5. **单靠租约不够**：`bash`/脚本/格式化器写入不经过 edit/write 工具，租约管不到；大改并行仍然推荐 worktree（copie 已有 `jcode_sdk::worktrees` + `sidebar_worktrees.rs`）。租约与 worktree 互补，不是替代。

### 5.2 建议的方案（在阶段 1 之上加阶段 2A：短租约）

组合而不是二选一：

1. **保留现有感知层**：`copie_parallel` 段 + `file_check`/`file_touch` 通知（已实现，advisory）。
2. **新增短租约（用户要求的「先到先改、后到等待」）**：
   - `coordination.rs` 加 `FileLeases`：`path_key -> { holder, lease_id, ticket, since }` + FIFO 票号队列；`acquire(session, path, wait_ms) -> Granted | Wait{holder, position} | Timeout`，`release(lease_id)`，`release_all(session)`（worker 结束/`SessionEnd`/崩溃兜底 TTL 如 30s）。
   - `subagents.rs` 的 `handle_rpc` 加 `file_lease` / `file_release`，`caller_session_id` 一律用 token 绑定值（不信任 params）；路径沿用 `normalize_touch_path` 规范到项目根内。
   - 扩展 `assets/copie-subagents.js`：`tool_call` 对 `write/edit` 先 `await control("file_lease", {path, wait_ms: 15000})`，拿到租约再放行工具；`tool_result`/`tool_execution_end` 里 `control("file_release", {lease_id})`。注意 pi 的 `tool_call` 被 block/abort 时不触发 `tool_result`，释放要挂在 `tool_execution_end`/finally 上。
   - 等待期间不静默：`Wait` 时给等待方和持有方各发一条短通知（「正在等待 X 改完 foo.rs」/「Y 在排队等 foo.rs」），让持有方尽快收尾；超时后 fail-open 并给出提示（或按配置 block），避免死锁。
   - **租约只覆盖工具执行期间**，不跨回合；同一时刻一个工具调用只取一个路径的租约 → 无死锁环。
   - `bash`/脚本不参与租约，保持通知层兜底。
3. **并行大改走 worktree**：复用 `sidebar_worktrees`，先给 swarm worker 可选 `worktree`；不同 worktree 是不同项目键，天然不冲突。
4. **任务级所有权**：copie 已有 `SwarmTask.owner` + `dependencies`（`subagents.rs:379`），把「改哪些文件」记进任务，比文件锁更早避免冲突。
5. **验证**：`coordination` 单测（FIFO 顺序、超时 fail-open、TTL 回收、release_all、token 绑定 caller、路径规范化）；harness 集成测试：两会话同时 lease 同一文件 → 第二个等待、第一个释放后获授；pi 扩展集成测试确认 `tool_execution_end` 必释放。

### 5.3 推荐架构 v2：按场景分层的组合（没有单一银弹）

调研里没有一种机制能单独覆盖 copie 的全部并发场景，所以推荐按场景分层；这是对 §5.2 的修订版。

| 场景 | 机制 | 来自哪家实践 |
|---|---|---|
| 任务可以提前划分文件范围（swarm 子任务、项目 lead 派活） | 任务板 `owner` + `dependencies`，任务文本里写明改哪些文件 | Claude Code agent teams、jcode swarm、copie 已有 `SwarmTask`（`subagents.rs:379`） |
| 未知/临时的写重叠（Personal Agent + Project Lead + 用户面板共享同一工作树） | 感知层（已有）+ **短租约 FIFO 等待**（只覆盖 `write/edit` 工具执行期） | 无现成产品做跨会话等待；最接近的是 jcode `file_lock.rs`、pi `file-mutation-queue`（进程内） |
| 大规模并行实现、彼此独立的大改 | git worktree 隔离（`--worktree` 式），不同 worktree 是不同项目键 | Claude Code、Zed、Copilot（sandbox）、Devin/OpenHands（VM/容器） |

短租约在 §5.2 基础上补两条，否则「只锁住写瞬间」仍会丢更新：

- **陈旧读检查**：授予租约时同时返回「自本会话上次读/写/触碰该文件后，是否有其他会话改过」（复用 `peer_touches` 即可）；有则要求先重读再改，`write`（整文件覆盖）尤其必须。
- **失败安全**：等待上限（建议 10-15s）超时 fail-open + 提示；持锁者 session 结束/`SessionEnd`/崩溃由 `release_all` + TTL（建议 30-60s）兜底；等待与授予都给双方发一条短通知（持有方尽快收尾，等待方知道在等谁）。

边界与代价（写进文档，不对外宣称全保护）：`bash`/脚本/格式化器写入不经租约，只能靠通知层与事后 git 检查兜底；跨 copie 进程（`--new-process`/外部 pi CLI）需后续用磁盘租约文件；租约只需在共享树开启，worktree 内会话天然不冲突。

**结论**：§5.2 不是「调研里最好的单一方案」，而是针对 copie 默认共享工作树这一产品形态的最优组合中的关键一层；行业最强的单一方案是 worktree 隔离，但它要求改变用户工作方式且仍有合并成本。

### 5.4 实施状态（2027-01-02）

阶段 2A（短租约 + FIFO 等待 + 陈旧读检查）已落地：

- `coordination.rs`：`FileLeases`（FIFO 票据、10s 默认等待 / 30s 上限、60s TTL、`clear_session`）、`FileTouches::mark_seen` / `stale_peer`。
- `subagents.rs`：`file_seen` / `file_lease` / `file_release` 三个 RPC（身份只用 token 绑定的 caller），`parallel_section` 文案改为说明写入会串行化。
- `assets/copie-subagents.js`：`tool_call` 取租约（陈旧时 block 要求重读），`tool_result` 先 `file_touch` 再 `file_release`，`tool_execution_end` 兜底释放；`read` 成功后 `file_seen`。
- 未做：跨 copie 进程的磁盘租约、worktree 可选参数、`bash` 写入拦截。

