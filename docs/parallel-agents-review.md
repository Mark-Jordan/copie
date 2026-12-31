# 多代理并行防冲突调研评审（docs/parallel-agents-research.md）

评审对象：`docs/parallel-agents-research.md`（copie 多会话并行改同一项目的发现与防冲突方案）
评审方式：只读核查。抽查了本仓库 copie 代码与 `pi` 1.12.0 安装包源码/文档，以及 `D:\workspace\pi-gui\jcode` 对应实现。
评审结论：**需修改后通过（有条件通过）**。方向（项目级会话发现 + 文件触达 + 提示注入）可保留，但方案存在若干必须先修的 P0 问题；同时缺少产品负责人要求的**项目边界/权限策略**，且对「共享工作区」的默认接受与产品立场冲突，阶段划分需要调整。

---

## 0. 结论摘要

1. **事实核查大体准确**：报告对 jcode 的文件触达链路、30 分钟 TTL、swarm 过滤、双向通知、worktree 原语、`/merge` 提示词规程等关键论断与代码一致（抽查均属实，仅有少量行号/措辞偏差）。对 copie 既有接缝（`copie-subagents.js`、`handle_rpc`、`Inject`、`push_pending/take_pending`、`sessions.rs` 读 `cwd`、`sidebar_worktrees.rs`）的描述基本成立。
2. **但有三处关键事实/机制误判**：
   - 通知投递方案「空闲走 `push_pending`、运行中走 `Inject(Steer)`」与现有代码不符，且 `Inject` 会**覆盖 `run_trigger`**，在 subagent/swarm worker 上注入通知会**吞掉子会话完成回传**（P0，见 §1.3 / §4.3）。
   - copie **不是严格单实例**：支持 `--new-process`、命名实例与热重载重启（`src/main.rs:685`、`workspace_restart.rs:31/621`），内存注册表只覆盖当前 host 进程；报告用「单实例可接受」轻描淡写。
   - `Inject { display: true }` 在 UI 里渲染成**用户输入消息**（`PeerUserMessage` → `panel.rs:3003 receive_live_input`），不是报告说的「对应 jcode FileActivity 显示角色」。
3. **阶段 1 不能真正解决「互相踩文件」**：只有事后通知、不阻断、不覆盖 `bash`/脚本写入，存在明显漏报；`write` 盲覆盖、`edit` 有 fuzzy 匹配兜底，并发下仍会丢更新。阶段 1 至少要有**写前检查**，并把「并行写任务用 worktree 隔离」提前。
4. **权限边界是缺失的一等公民**：pi 没有内置路径限制/权限系统（`docs/security.md:19,33` 明确说明工作目录和 project trust 都不是安全边界），copie 目前也没有路径策略。产品负责人要求的「默认项目 scope + 声明式跨项目授权」只能在扩展 `tool_call` hook + 显式 allowlist/项目组 + 审计日志层面做成**软约束**；真正的硬边界只能靠 OS 沙箱/容器。worktree 是并发/集成隔离，不是权限边界，两者要分开讲。
5. **对产品负责人立场的回应**：**同意「默认项目 scope + 显式授权跨项目」的软边界产品策略**；**部分纠正**：hook 拦截不是安全边界（bash/符号链接/`..`/TOCTOU 都能绕），不能对外宣称「锁死」；**同时补充**：对并行写入者，worktree 隔离是并发正确性的主要手段，不应只放在阶段 3。

---

## 1. 事实正确性核查

### 1.1 核实为真的关键论断

| 报告论断 | 核查结果 |
|---|---|
| jcode `edit`/`write`/`apply_patch`/`read` 改文件后发 `FileTouch` | 属实：`tool/edit.rs:217,241`、`tool/write.rs:100`、`tool/apply_patch.rs:424`、`tool/read.rs:234` |
| `FileTouchService` 维护正向/反向索引、30min TTL、5min 清理 | 属实：`server/file_touch_service.rs`；`server.rs:1615` `TOUCH_EXPIRY=30min`、`CLEANUP_INTERVAL=5min` |
| `latest_peer_touches` 只看同 swarm、只看修改、按 peer 去重 | 属实：`server/state.rs:109-134`（过滤 `op.is_modification()` + `swarm_session_ids`） |
| 双向通知、只对当前改动方首次改该文件发「earlier」 | 属实：`server.rs:1736-1835`（`first_own_modification`） |
| 通知折叠合并、单条最多 12 项 | 属实：`server/file_activity.rs`（`FILE_ACTIVITY_NOTICE_MAX_ENTRIES = 12`）；报告「最多 12 条一行」措辞略含糊，应为「一条通知最多合并 12 个条目」 |
| 基础 system prompt 无 swarm/并行/冲突章节；swarm 模式追加 `Use swarms to get things done in parallel.` | 属实：`prompt/system_prompt.md` grep 无命中；`prompt.rs:102` |
| `/merge` 是提示词规程，不自动 stash/commit | 属实：`jcode-tui/src/tui/app/commands.rs:1979` |
| worktree 只有 create/list，不自动合并清理 | 属实：`jcode-sdk/src/worktrees.rs` |
| copie 的 pi 扩展经 `--extension` 加载、`EXTENSION_SOURCE` 嵌入 | 属实：`subagents.rs:22,110`、`rpc.rs:76-82` |
| pi 支持 `tool_call`（可 block/改 input）、`tool_result`、`before_agent_start`（可改 `systemPromptOptions.sections`）、`pi.sendMessage({deliverAs})` | 属实：pi 1.12.0 `docs/extensions.md:363-369,615-659,973-1060,1627-1650`；类型见 `dist/core/extensions/types.d.ts` |
| pi `edit` 参数为 `path` + `edits:[{oldText,newText}]`，兼容旧 `oldText/newText` | 属实：`dist/core/tools/edit.js:64` 有 legacy 转换；`edit.d.ts:7-9` |
| copie 会话目录从 pi JSONL header 读 `cwd` | 属实：`pi_backend/sessions.rs:43,221` |
| `SubagentStore::push_pending/take_pending`（`subagents.rs:612/624`），worker 启动时消费（`mod.rs:1664`） | 属实 |
| `handle_rpc`（`subagents.rs:1134` 起）加方法、token 鉴权 | 属实；但报告未强调必须用 token 绑定的 `caller_session_id`（见 §1.3） |
| `spawn_child` 已接受 `cwd` | 属实：`subagents.rs:1253` |
| copie 已有 worktree 视图 | 属实：`crates/copie-desktop-ui/src/sidebar_worktrees.rs`、`docs/worktrees.md` |

### 1.2 报告遗漏的既有事实

1. **pi 自身已有进程内文件写串行化**：`dist/core/tools/file-mutation-queue.js` 用 `realpath` + 平台大小写键（`getPathComparisonKey`）对同一文件的 mutation 排队。它只保护**单个 pi 进程内**（一个 session 一个 pi 进程，跨 session 无效），但这说明：路径规范化可直接对齐 pi 的 key 语义；同时报告「copie 无任何并发写保护」的隐含前提不完整。
2. **copie 没有 pi 弹窗通道**：`rpc.rs:4,46,354` 明确说明 RPC reader 会对 `select/confirm/input/editor` 自动回「取消」，桌面端目前没有弹窗表面。任何依赖 `ctx.ui.confirm()` 做「越界确认」的方案在 copie 里会直接失败，必须先补桌面端对话框转发或改用配置/预授权。
3. **copie 实际是多进程可并存的**：`src/main.rs:685` 支持 `--new-process` 隔离 single-panel 窗口；`src/host/instance.rs` 支持命名实例；热重载/重启也会换进程。Bridge 只是当前 host 进程内的线程（`harness.rs:651`）。报告把「多 copie 实例」列为可接受风险并称「README 说明 copie 单实例」，与代码不符。
4. **copie 的 bash 工具被 `copie-bash.js` 覆写**（含后台/keep_running 分支），文件写入经 bash 的路径更多（重定向、`sed -i`、脚本、formatter、`git checkout`），扩展侧 hook 若只看 `edit/write` 会漏掉大量写入。
5. **pi 内置工具没有 `apply_patch`**（只有 bash/read/write/edit/find/grep/ls/powershell），阶段 1 文件清单不必考虑 apply_patch。

### 1.3 报告不准确或需要修正的点

| 位置 | 问题 | 证据 |
|---|---|---|
| §2.3 / §3.1d | 「有活跃 worker 就 `Inject(Steer)`；空闲/不在跑就 `push_pending`」——copie 现有 `BridgeContext.workers` 只暴露 `Sender<PiSessionCommand>`，**没有 idle/streaming 状态**；且 `Inject` 在 pi 空闲时会直接发 `prompt` **开启新回合**（`mod.rs:800-824`；pi `rpc-commands.md`），并非静默入队。空闲 worker 还会在 30 分钟后被回收（`mod.rs:312`），`take_pending` 只在 worker 启动时消费一次（`mod.rs:1664`），不是「每次 Send 之前」。 | `mod.rs:312,800-824,1664`、`subagents.rs:1911-1928` |
| §3.1d | **P0 交互缺陷**：`PiSessionCommand::Inject` 会 `self.run_trigger = trigger`（`mod.rs:817`）；subagent/swarm worker 只有在 `run_trigger == RunTrigger::Task` 时才在 `agent_settled` 自动回传结果（`mod.rs:1279`）。若协调通知以 `ParentMessage` 注入正在跑的 worker，会**覆盖 Task 标记、吞掉完成回传**。 | `mod.rs:817,1279` |
| §3.1d | 「`display: true` 让用户看到，对应 jcode 的 FileActivity 显示角色」——copie 收到 `PeerUserMessage` 会当作用户输入 `receive_live_input`（`panel.rs:3003`），在 transcript 里显示成用户消息，不是独立文件活动角色；也会进入 history 对账（`harness_history.rs:117`）。 | `panel.rs:3003`、`harness_history.rs:117` |
| §1.7 | 行号小偏差：`tool_execution_end` 在 `mod.rs:1193`（报告写 :1187）；`EXTENSION_SOURCE` 在 `subagents.rs:22`（报告写 :21）。 | 代码 |
| §2.3 / §3.1c | 新 RPC `file_check`/`file_touch` 由 JS 传 `session_id`——现有 RPC 安全模型是以 token 绑定 `caller_session_id` 并校验 params 一致性（`subagents.rs:1078-1112,1149-1168`）。新方法必须忽略/拒绝伪造的 `session_id`，路径也要校验属于该会话项目，否则可跨会话伪造触达/探测。 | `subagents.rs:1078-1168` |
| §3.1c | `tool_call` 对未知工具或非法参数会被跳过；被 block/abort 的调用不会触发 `tool_result`，但一定会触发 `tool_execution_end`（带错误结果）。上报应挂 `tool_execution_end`/`tool_result` 并用 `isError` 判定，而不是只靠 `tool_result`。 | pi `docs/extensions.md:369` |
| §3.1c | `control()` 现有 60s 超时且 `tool_call` 里 `await` 会阻塞工具执行；需要短超时（如 2s）+ fail-open，且只对写工具、只在有 peer 时查询。 | `copie-subagents.js:26-59` |
| §3.1e | 动态 section 含「peers 状态/最近编辑」等易变数据，会导致 pi 每次变化追加一条 system patch；pi 文档说明部分模型会因此整体重放 prompt（一次 cache miss）。应只放稳定信息，或改为按需查询。 | pi `docs/extensions.md:657` |
| §3.1h | 「`edit` 用 `oldText` 找行号」需考虑 pi 的 fuzzy 匹配与换行/BOM 归一化（`edit-diff.js`），失败留空即可；行号仅用于提示，不必强求。 | `dist/core/tools/edit-diff.js` |
| §1.2 | 「通知在工具边界注入」应更准确表述为：pi 的 `steer` 在**当前 assistant 消息的所有工具调用执行完后**、下一次 LLM 调用前送达；同一 assistant 消息里的并行工具调用会先全部执行完（`docs/rpc-commands.md:26`）。因此单条消息里连续改多个文件时，通知来得更晚。 | pi `docs/rpc-commands.md:26`、`docs/extensions.md:979` |
| §2.1 | 「Bridge 单进程，`Arc<Mutex>` 即可」——同一进程内仍有多 worker 线程 + control server 每请求一线程（`subagents.rs:1015-1024`）并发读写；需要明确锁边界与「持锁期间不做投递」规则（见 §4）。 | `subagents.rs:1007-1030` |
| §3.1g | 缺一条验证：并发场景下两个会话同时改同一文件的行为（edit 精确匹配失败 vs write 盲覆盖）；以及子会话完成回传不被通知破坏的回归测试。 | — |

---

## 2. 方案合理性评估

### 2.1 阶段拆分

- **阶段 1 方向合理，但范围选错了优先级**：把「项目边界/权限策略」放到阶段 0 的一句约定、把隔离放到阶段 3，与产品负责人要求相悖，也不符合风险顺序（越权风险 > 并行覆盖风险）。建议把「默认项目 scope + 越界拒绝/显式授权」并入阶段 1，把「并行写任务 worktree 隔离」提前到阶段 2（或阶段 1 的 swarm 子会话默认项）。
- **阶段 1 的组件拆分（coordination.rs 注册表 + 文件触达表 + hook 上报/检查 + 提示注入 + 通知）基本齐全**，但各组件职责需要调整：
  - 注册表：应由 Rust 在 `spawn_create/start_resume/spawn_child` 时写入并记录 `cwd`、`project_root`、父子/群组关系；不要依赖 JS `session_start` 上报（冗余且 `session_shutdown` 在进程被杀时不可靠）。
  - 文件触达：只记 `edit/write`（加 `bash` 写入的事后 git 检测可作为阶段 2），读操作不必进入告警链路。
  - 提示注入：静态规则进 `promptGuidelines` 即可；动态 peers 段要稳定、精简，避免 prompt patch 抖动。
  - 通知投递：**不要复用 `PiSessionCommand::Inject`**（会破坏 `run_trigger`、空闲时会开新回合），改由扩展侧 `pi.sendMessage(customType, { deliverAs: "steer" | "nextTurn", triggerTurn: false })`，或新增一个不改变 `run_trigger` 的专用命令 + 带 TTL 的独立通知队列。

### 2.2 阶段 1 真能解决「互相踩文件」吗？

**不能完整解决，只能降低「盲改」概率。** 原因：

1. **事后通知**：jcode 的 FileTouch 是工具执行**之后**才发；两个会话同时改同一文件时，双方都已写入，通知只能让它们事后发现。jcode 自己也是乐观并发（No Locks）。
2. **pi 工具语义差异**：
   - `write` 是全量覆盖，无 CAS，后写者直接覆盖前者；
   - `edit` 用 `oldText` 精确匹配（fuzzy 兜底），同一区域并发时后写者常会失败，但**不重叠区域**可以都成功，且 fuzzy 匹配可能把改动落到已变化的文本上；
   - 同一 assistant 消息里的并行工具调用会并发执行（pi 有进程内 file-mutation-queue 串行同文件，但跨 session 无效）。
3. **覆盖盲区**：`bash`/`powershell` 写入、脚本、formatter、`git checkout/restore`、MCP/自定义工具全部绕过 `edit/write` hook。仅靠 `edit/write` 的触达表漏报率不低。
4. **提示不等于约束**：模型可能忽略提示；提示注入本身还可能引发模型回复通知、两个 agent 来回 ping-pong。

因此建议：
- 阶段 1 就加**写前检查**（`tool_call` 里对 `write/edit` 查 peers，返回提示；可选配置为「冲突时要求重新读取/确认」），至少把「已经知道别人改过」放在写入之前，而不是之后。
- 对**并行写入任务**（swarm 多 worker 同项目），**worktree 隔离才是正确性主手段**：copie 已有 worktree 创建/列表和按 checkout 分组，给 `swarm/subagent` 加可选 `worktree` 参数（`spawn_child` 已支持 `cwd`）成本不高，建议提前到阶段 2 甚至作为 swarm 并行写任务的默认选项。
- 如果只想要「最简有效」：**项目 scope 软边界 + 写前提示 + 并行写任务开 worktree**，比「事后文件触达表 + 双向通知」更直接解决问题；文件触达表作为补充（用于同一文件/目录协作、非并行写场景的提醒）。

---

## 3. 正确性与并发安全

### 3.1 进程内并发

- Bridge 是 host 进程内线程，worker 线程 + control HTTP 线程（每请求 spawn 一个线程）会并发访问注册表/触达表。需要 `Arc<Mutex<...>>`（或 RwLock），并遵守：
  - 临界区内只做内存读写，**不在持锁时 send 命令 / 做 HTTP / 阻塞**；
  - 投递流程：锁内生成快照/收件人列表 → 释放锁 → 逐条投递；
  - 避免与 `workers` 锁嵌套形成锁序反转（现有 `lock_workers` 是 std Mutex，见 `mod.rs:283-298`）。
- `expire_older_than` 建议在每次查询时惰性清理 + 定时清理（避免依赖单独的定时线程）；TTL 30min 合理，但要覆盖 worker 被回收（30min idle，`mod.rs:312`）与会话结束/`SessionLost` 的清理。

### 3.2 多进程与崩溃残留

- 内存注册表在 copie 退出/崩溃后自然消失，无 stale 落盘问题——这是内存方案的优点，但代价是：
  - `--new-process` 单面板窗口、命名实例、热重载/重启期间的其他 copie 进程互相不可见；
  - 需要跨进程发现时再上文件注册表（PID + 心跳 + TTL + 原子写 `tmp+rename` + 锁文件），且要处理 Windows 文件锁与 PID 复用。
- 阶段 1 应明确写「仅同 host 进程内生效」，不要声称单实例。

### 3.3 路径规范化

必须定义统一的 `ProjectKey` 与 `FileKey`：
- 项目根：`git rev-parse --show-toplevel` 成功则用规范化后的 git toplevel；否则用会话 `cwd`。**worktree 根应各自成独立项目键**（否则同仓库不同 worktree 会被当成冲突）。
- 文件键：
  - 相对路径按该会话 `cwd` 解析为绝对路径（不能信 JS 传来的绝对路径）；
  - 已存在文件：`canonicalize`（Windows 用 `dunce::canonicalize` 去 `\\?\` 前缀；大小写：Windows/macOS 大小写不敏感需 casefold，Linux 保持原样）；
  - 不存在文件：规范化父目录（存在部分）+ 文件名（Windows/macOS casefold）；
  - 符号链接：`canonicalize` 会解析；注意「链接在项目内、目标在项目外」必须按**真实路径**判定越界；
  - 跨平台分隔符与盘符大小写统一；UNC 路径单测。
- 可参考 pi 自己的 `getPathComparisonKey`（`file-mutation-queue.js`）语义保持一致。

### 3.4 性能开销

- 不要每个 `tool_call` 都查：只对 `write/edit`（及后续 `bash` 观察）查询；`read` 不查或只异步记录；无 peers 时快速返回（可在扩展缓存 peer 数或由 Rust 返回空）。
- 控制通道本地 HTTP 每次约 1-5ms，可接受，但必须短超时 + fail-open（失败不阻断工具），且不要在 `tool_call` 里做长时间等待。
- 通知合并：按 (recipient, peer, path) 折叠，冷却窗口 60s；同时限制每会话每回合最多注入条数，避免 pi 默认 `steeringMode: one-at-a-time` 下积压成一长串额外回合。

### 3.5 原子性

- 注册表/触达表操作都是单进程内存操作，用一把锁即可保证原子性；不要尝试用「文件触达表」当锁做互斥（它不是锁，也不持久化）。
- 真正的写互斥只能靠：同进程串行（pi 已有 file-mutation-queue）+ 跨 session 的 worktree 隔离 + VCS 兜底；不要给用户「不会互相覆盖」的错误预期。

---

## 4. 稳定性与风险

### 4.1 误报 / 漏报

- 漏报：`bash`/脚本写入、MCP/自定义工具、`read` 之外的文件操作、跨进程会话、worktree 误分桶。
- 误报：同项目但互不相关目录的会话、父子会话正常分工改同一文件、只读后立即改。建议：
  - 只对修改告警（与 jcode 一致），并区分「同文件」与「行范围重叠」；
  - 提供按目录/scope 声明（swarm task 的文件范围）来降低噪音；
  - 父子/同 swarm 成员默认互告警，但文案区分「同一任务的协作者」与「独立会话」。

### 4.2 提示注入的分心与死循环

- 动态 system section 频繁变化会触发 pi 的 system patch（可能 cache miss），且模型每回合都看到 peers 清单可能过度关注协调。建议：section 只在「peers 集合变化」时更新，内容用稳定标签（不带时间戳/最后编辑路径），或把 peers 信息放进 `subagent_status` 等按需工具结果。
- 通知文案必须明确「仅通知，无需回复；只有确实要改同一文件时才处理」，并冷却/合并，避免两个 agent 互相通知→互相回复→循环。
- 空闲会话绝不能因为通知自动起回合（`triggerTurn: false` / `nextTurn`），否则烧 token 且用户会看到无人操作的新回合。

### 4.3 与现有 subagent / swarm / pending 的交互

- **P0**：`Inject` 覆盖 `run_trigger`（`mod.rs:817`）导致子会话完成回传被吞（`mod.rs:1279`）。通知不能走 `Inject`，或必须新增不改 `run_trigger` 的命令/通知通道。
- `SubagentStore::pending` 是**落盘**的（`write_pending_to`），且与 subagent 回传共用；把协调通知塞进去会在下次启动/隔天恢复时重放陈旧通知。应使用独立内存队列 + TTL，或扩展 `push_pending` 带类型与过期时间。
- 子会话 `spawn_child` 继承父 `cwd`（`subagents.rs:1253-1263`），父子同项目会互相告警；这符合报告「不排除父子」的设定，但要确认 swarm 并行 worker 的分工场景不会因频繁告警而干扰。
- `take_pending` 只在 worker 启动时消费（`mod.rs:1664`），不覆盖「worker 存活但空闲」的情况。

### 4.4 不阻断写入是否等于没解决

不等于「没解决」，但等于「只解决了知情，不解决覆盖」。对 `write` 盲覆盖和并行 `edit`，事后通知太晚。最小补强：写前 `tool_call` 检查 + 对高风险场景（同文件 60s 内有 peer 修改或行范围重叠）可配置为「先读再改」的 block/重试提示；默认不硬 block 以免卡死，但要把开关和风险说清楚。

### 4.5 pi 版本升级兼容

- 扩展依赖 pi 的事件名与字段（`tool_call/tool_result/tool_execution_end/before_agent_start/systemPromptOptions/sendMessage deliverAs`），升级可能变动；`edit` 参数已从 `oldText/newText` 迁到 `edits[]`（`edit.js:64` 兼容层），未来可能再变。
- 建议：启动时读 pi 版本（或探测事件能力），解析两种 edit 形状，任何 hook 失败/超时 fail-open 不阻断工具；把 `copie-subagents.js` 的相关逻辑拆成纯函数便于单测。

---

## 5. 工作区隔离与权限边界（回应产品负责人立场）

### 5.1 共享工作区默认 vs 项目级隔离：三维权衡

| 维度 | 共享工作区 + 乐观并发（jcode 默认） | 项目级 scope 软边界（推荐） | 硬隔离（容器/ACL/独立用户） | worktree 隔离 |
|---|---|---|---|---|
| 安全边界 | 几乎无：agent 可读写整个用户可访问文件系统 | 软约束：拦住文件工具的越界路径，bash 等仍可绕；靠审计/VCS 兜底 | 真边界：OS 限制可访问路径/进程/网络 | **不是**权限边界（同用户同文件系统，agent 仍可 `cd` 出去） |
| 并发正确性 | 差：同文件覆盖/丢更新 | 中：写前提示+通知，减少盲改但不防并发覆盖 | 取决于沙箱内是否共享目录 | 好：各写各的 checkout，冲突延迟到合并阶段显式处理 |
| 使用成本 | 最低 | 低：默认 scope + 配置声明关联项目；无需用户每次确认 | 高：容器/镜像/凭据挂载/性能 | 中：需创建/切换 worktree、合并流程；copie 已有原语 |

结论：**「共享工作区默认」在产品安全上不可接受**（产品负责人判断正确）；但把「硬隔离锁死」当默认也不现实（多仓库协作、跨仓库改接口契约是真实需求）。合理落点是：**默认项目 scope 软边界 + 显式声明的关联项目/项目组授权 + 审计日志 + 可选 OS 沙箱**；并行写入场景叠加 **worktree 隔离**。

### 5.2 copie/pi 能不能把 cwd/工具作用域限定在项目根内？

- **pi 没有现成的路径限制/权限系统**：
  - `pi/docs/security.md:19`：「The working folder controls resource discovery and the default location for tools, but it does not prevent commands from accessing other paths available to the Pi process.」
  - `pi/docs/security.md:33`：「Project trust does not limit what tool calls can access or affect.」
  - `pi/docs/security.md` 明确说「Watching the transcript, using project trust, and reviewing changes do not create a security boundary」，真正边界是 OS/容器/沙箱（`docs/containerization.md`：Docker/OpenShell/Gondolin）。
  - pi 官方示例里的 permission gate 是扩展 `tool_call` 里 `return { block: true, reason }`（`docs/extensions.md:2806-2812`、`examples/extensions/permission-gate.ts`）。
- **copie 现状**：`PiRpc::spawn_with` 只设置 `command.current_dir(cwd)`（`rpc.rs:65-100`），没有路径策略；`AgentsConfig` 只有 `subagents/swarm` 开关（`subagents.rs:44`）。
- **只能在扩展 hook 层做软拦截**：
  - 可拦：内置 `read/write/edit/find/grep/ls` 的 `event.input.path`，以及 `bash/powershell` 的 `event.input.command` 文本（可 block 或改写 input），MCP/自定义工具也能过 `tool_call`（`docs/mcp.md:281`），嵌套 `ctx.executeTool` 也走同一 hook（`docs/extensions.md:2825`）。
  - 绕不过/拦不住：
    - `bash` 任意命令：`cd /other && ...`、`sed -i /abs/path`、重定向 `> /abs`、`python -c`/`node` 脚本、`git -C`、`curl -o`、`xargs`、环境变量拼路径、`find -exec`；命令解析永远有漏网。
    - 相对路径 `..`、符号链接（项目内链接指向外部）、硬链接。
    - 检查与执行之间的 TOCTOU（hook 放行后工具执行前文件系统变化）。
    - 扩展自身、bash 子进程、pi 进程本身仍以用户权限运行。
  - 因此 hook 是**软约束/审计点**，不是安全边界；要硬保证必须加 OS 沙箱（容器/独立用户/ACL/Windows AppContainer/Landlock 等），成本高，适合作为后续可选能力。
- 注意：copie RPC 目前会自动取消 `ctx.ui.confirm/select`（`rpc.rs:4,46,354`），所以「越界时弹窗询问用户」必须先补桌面端对话框转发，否则不可用；阶段 1 只能做「默认拒绝 + 配置文件 allowlist/关联项目声明」或「一次性授权写入 session 状态（需要新 UI）」。

### 5.3 业界成熟做法与适配 copie

1. **默认 scope = 项目根**（workspace root / writable roots）：Codex 类 sandbox 的 `writable_roots`、Claude Code/Cursor 的 workspace trust + 审批模式、OpenHands/Devin 的容器 workspace、MCP 的 roots 概念。共性：默认只允许项目根内写，越界需授权。
2. **显式声明的关联项目 / 项目组（workspace / project group / related projects grant）**：把「前端仓库 + 后端仓库」声明为一个项目组，组内允许跨仓库读写（或按仓库分级 read/write），组外默认拒绝；声明落在用户可审计的配置文件/工作区文件里，而不是模型自行决定。
3. **越界升级流程**：提示确认（once / session / always）→ 记录审计日志（session、路径、操作、时间、授权来源）→ 必要时只读降级。copie 阶段 1 可先做「拒绝并给出可操作错误（提示用户把该目录加入关联项目或切 cwd）」，桌面弹窗授权放阶段 2。
4. **只读 vs 可写分级**：关联项目默认只读，需要写时显式开启写权限；对 `bash` 无法可靠分级，只能整体按项目组允许 + 审计。
5. **硬沙箱**：容器/VM/独立用户/ACL；适合「无人值守/不可信仓库」场景，copie 可后置为可选运行模式（pi 的 containerization 文档已有 Docker/OpenShell 路径）。
6. **VCS 兜底**：自动/半自动 git 检查点或提示提交，事后能发现并回滚越界改动；对非 git 目录要有审计日志兜底。

### 5.4 推荐的最终架构（隔离边界 + 软约束 + 授权 + 与防冲突的关系）

1. **会话项目上下文**：每个会话在 Rust 侧记录 `cwd`、`project_root`（git toplevel 或选定目录）、`allowed_roots`（默认 `[project_root]`，可加关联项目）、`group_id`（可选）。由 Bridge 在 `spawn_create/start_resume/spawn_child` 写入注册表。
2. **软边界策略（扩展 `tool_call` + Rust 决策）**：
   - 文件工具（`read/write/edit/find/grep/ls`）：把 `event.input.path` 解析为真实绝对路径（realpath，符号链接解析后判断），不在 `allowed_roots` 内则：
     - 默认：返回 `{ block: true, reason: "路径 X 超出当前项目范围。当前项目：…；如需访问请把该目录加入关联项目或切换会话项目。" }`；
     - 允许：`allowed_roots` 内正常放行；
     - 审计：记录越界尝试与放行记录（内存/日志）。
   - `bash/powershell`：无法可靠拦截，做**观察 + 启发式告警**（检测明显绝对路径/`cd` 越界），不宣称安全边界；命令文本写入审计日志；事后用 `git status`/文件哈希变化检测项目外改动（可选）。
   - 未来硬边界：可选容器/沙箱运行模式。
3. **跨项目授权机制**：配置文件/工作区声明 `[[projects.groups]]`（名称 + roots），用户手动维护或 UI 添加；会话归属某 group 时 `allowed_roots` = 组内 roots；组外默认拒绝；授权变更写审计日志。模型不能自行扩权（只能请求用户改配置/授权）。
4. **并行防冲突在隔离前提下的定位**：
   - **主要手段**：并行写任务用 worktree 隔离（给 swarm/subagent 增加 `worktree` 选项，默认建议并行写 worker 开启）；项目 scope 软边界防止越权。
   - **补充手段**：文件触达表 + 写前提示 + 通知，只在同一 scope 内做协作提醒（谁改过同文件、行范围是否重叠），不作为互斥或安全保证。
   - **兜底**：审计日志 + git 检查点/提交提示 + 保守合并规程（参考 jcode `/merge` 提示词）。

### 5.5 对产品负责人两版立场的明确回应

- **同意（第一版）**：默认共享整个文件系统、Agent 可随意读写其他项目，是不可接受的越权风险；同一时刻一个项目 Agent 应默认只操作自己项目范围，跨项目需明确声明/授权。
- **部分同意、部分纠正（第二版「软约束」）**：
  - 同意「不硬锁死、默认 scope + 有声明有授权可跨项目」的产品策略，这比硬隔离更符合多仓库协作现实，成本也低。
  - 纠正：**扩展 hook 拦截是软约束，不是安全边界**（`bash`、脚本、符号链接、`..`、TOCTOU 均可绕过；pi 官方 `security.md` 也明确工作目录/project trust 不是安全边界）。若需要真正防止恶意/失控模型越权，必须用 OS 沙箱/容器/ACL，不能只靠 hook。对普通模型误操作，hook + 审计 + git 兜底已能显著降低风险。
  - 补充：**worktree 不是权限边界**（同用户权限，agent 仍可写别处），它是并发/集成隔离；并行写任务应优先用 worktree，与项目 scope 软边界是互补关系。
- 结论：产品负责人「软边界」方向正确且可落地；但不能把它宣传成安全隔离，且需要明确「默认拒绝 + 关联项目声明 + 审计 + 可选沙箱」的组合。

---

## 6. 问题清单（按严重程度）

### P0（必须先修，否则不建议进入实现）

1. **通知投递会破坏 subagent/swarm 完成回传**：`PiSessionCommand::Inject` 在 `mod.rs:817` 覆盖 `run_trigger`，`agent_settled` 仅在 `run_trigger == Task` 时回传（`mod.rs:1279`）。协调通知不能复用 `Inject`；应新增不改 `run_trigger` 的通知通道，或改由扩展 `pi.sendMessage(..., { triggerTurn: false })` 投递。
2. **空闲会话投递语义错误**：`Inject` 在 pi 空闲时会开启新回合（`mod.rs:800-824` + pi `rpc-commands.md`）；worker 30min idle 会被回收（`mod.rs:312`）；`take_pending` 只在 worker 启动消费（`mod.rs:1664`）。报告「空闲走 pending」在现有代码上不成立，必须重新设计（独立内存通知队列 + TTL，或 `nextTurn` 无触发投递）。
3. **缺少项目边界/权限策略**：报告默认共享工作区、把隔离推迟到阶段 3，与产品要求冲突；需在阶段 1 加入默认项目 scope 检查（文件工具 `tool_call` 真实路径越界拒绝 + 关联项目 allowlist + 审计），并明确 hook 不是安全边界、bash 不可靠拦截。
4. **RPC 信任边界**：新增 `file_check`/`file_touch`/`session_peers` 必须使用 token 绑定的 `caller_session_id`（`subagents.rs:1078-1112`），拒绝 params 中不一致的 `session_id`，并校验路径属于该项目，防止跨会话伪造/探测。
5. **只做事后通知无法防止覆盖**：至少加入写前 `tool_call` 检查（提示/可选阻断），并明确覆盖范围不含 bash 写入；并行写任务应优先 worktree 隔离（提前阶段）。
6. **「copie 单实例」论断不成立**：`--new-process`/命名实例/热重载可产生多 host 进程（`src/main.rs:685`、`workspace_restart.rs:31/621`）；内存注册表只覆盖当前 host 进程，必须在范围说明中写明，或上文件注册表。

### P1（实现前应解决）

7. **路径规范化规格不足**：补全已存在/不存在文件、符号链接（按真实路径判越界）、Windows 大小写/盘符/UNC/`\\?\`（dunce）、相对路径按会话 cwd 解析、worktree 独立项目键，并写单测；对齐 pi `getPathComparisonKey`。
8. **hook 生命周期与失败处理**：`tool_call` 对未知工具/非法参数会跳过；blocked/abort 不触发 `tool_result` 但会触发 `tool_execution_end`（`docs/extensions.md:369`）；上报挂 `tool_execution_end` 并检查 `isError`；控制通道短超时 + fail-open，避免阻塞工具（现有 `control()` 60s 超时）。
9. **提示注入稳定性与展示**：动态 peers section 只放稳定信息或按需提供，避免 system patch 抖动/cache miss（`docs/extensions.md:657`）；`display: true` 的 `Inject` 会渲染成用户消息（`panel.rs:3003`），不是独立文件活动角色；通知文案需「仅告知、无需回复」+ 冷却/合并/每回合上限，避免模型分心与 ping-pong。
10. **与 pending/subagent 队列隔离**：`SubagentStore::pending` 落盘（`write_pending_to`）且与子会话回传共用，协调通知混入会陈旧重放；应独立队列 + TTL 或带类型/过期。
11. **覆盖盲区说明**：`bash/powershell`（含 `copie-bash.js` 覆写）、脚本、MCP/自定义工具写入不会产生触达；报告应明确漏报范围，不要把阶段 1 描述成「避免互相踩文件」。
12. **文档事实修正**：单实例论断、`display: true` 角色、`Inject`/pending 流程、`mod.rs:1193`、`subagents.rs:22`、通知「12 条」措辞；补充 pi 进程内 file-mutation-queue 事实。

### P2（建议）

13. **并发实现细节**：明确锁边界（持锁不做投递）、惰性+定时 TTL 清理、worker 结束/回收/`SessionLost` 清理、控制线程并发安全。
14. **性能**：只对写工具查询；无 peer 快速路径；扩展侧缓存 peer 数；限制每会话通知频率。
15. **pi 版本兼容**：探测/记录 pi 版本，兼容两种 edit 参数形状，hook 异常 fail-open；升级回归测试。
16. **验证与文档**：补并发双会话测试（edit 冲突、write 覆盖、子会话完成回传不被通知破坏）、越界路径单测（`..`/symlink/大小写）、`justrust test -p copie-desktop-harness`；按 AGENTS.md 写 `docs/parallel-agents.md` 与 `CHANGELOG.md` 条目（说明是否无原生视觉对照）。

---

## 7. 推荐的第一阶段落地范围（小而有效）

目标：**先立边界，再谈协调**；同 host 进程内、同项目 scope 内做「写前提示」，并行写任务提供 worktree 选项。建议拆分如下（比原阶段 1 多权限边界，少事后通知复杂度）：

1. **项目上下文注册表**（`coordination.rs`，纯 Rust + 单测）
   - 会话 → `cwd`、`project_root`（git toplevel 或 cwd，规范化）、`allowed_roots`（默认项目根 + 配置声明的关联项目）、`group_id`、label、父子/群组关系；
   - 在 `spawn_create/start_resume/spawn_child` 注册，worker 结束/回收/`SessionLost` 注销；单进程内存 + `Arc<Mutex>`；明确仅当前 host 进程有效。
2. **默认项目 scope 软边界**（扩展 `tool_call` + Rust 校验）
   - 文件工具路径解析为真实绝对路径（cwd 解析、realpath、Windows/macOS casefold、符号链接解析）；
   - 越界：默认 `{ block: true, reason: 可操作提示 }`；`allowed_roots` 内放行；记录审计日志（会话、路径、操作、放行/拒绝）；
   - 关联项目声明：配置文件（如 `[agents]` 或工作区文件）维护 project group roots；用户声明后才允许跨仓库；
   - `bash/powershell`：只做观察/审计与启发式告警，明确不保证拦截。
3. **写前检查 + 轻量文件触达表**（同 scope 内）
   - 触达只记 `edit/write`（`tool_execution_end` 且非错误）；`FileTouches` 同项目根分桶、30min TTL、会话结束清理；
   - `tool_call` 写前查 peers：同文件/行范围重叠返回提示（通过工具结果或扩展消息告知模型，不阻断，可配置为要求先读）；冷却/合并；
   - **不使用 `PiSessionCommand::Inject`** 做通知：用扩展侧 `pi.sendMessage(customType, { deliverAs: "steer" | "nextTurn", triggerTurn: false })`，或新增不改 `run_trigger` 的专用通知命令；空闲会话不触发新回合。
4. **静态提示**：`subagent`/`swarm` 工具 `promptGuidelines` 加协作规则（共享 scope 内先看提示、不要改别的项目、越界会拒绝）；动态 peers section 暂缓或只放稳定的会话标签（peers 变化才更新）。
5. **并行写任务 worktree 选项**（建议并入阶段 1 末或阶段 2 开始）：`subagent`/`swarm` 增加可选 `worktree/branch`，复用 `jcode_sdk::worktrees` 和 `spawn_child` 的 `cwd`；worktree 根作为独立项目键。
6. **验证**：
   - 单测：路径规范化/越界（`..`、symlink、大小写、UNC）、scope 拒绝与关联项目放行、TTL/清理、通知合并、`run_trigger` 不被通知改变、子会话完成回传回归；
   - 控制通道单测：token 绑定 caller、跨会话伪造 `session_id` 被拒；
   - 手工/集成：同 cwd 两会话 A 改文件、B 写前收到提示；越界写入被拒并给出可操作错误；并行 swarm worker 开 worktree 后互不干扰。

**明确推迟**：bash 写入追踪、跨 copie 进程文件注册表、桌面弹窗授权（需先补 `ctx.ui.confirm` 转发）、OS 容器沙箱、自动合并（保持提示词规程）。

---

## 8. 评审结论

**需修改后通过（有条件通过）**。

- 调研报告的事实基础总体可靠，jcode 机制拆解与 copie 接缝定位有价值，阶段 2/3 的 worktree/合并方向正确。
- 但按当前文本直接进入实现会引入 P0 缺陷（`Inject` 破坏 subagent 回传/空闲触发新回合）、安全边界缺失（与产品负责人要求冲突）、以及「事后通知=防冲突」的过度承诺。
- 先修正 §6 的 P0 项，并按 §7 收窄第一阶段范围（加入项目 scope 软边界、写前检查、去掉 `Inject` 复用），即可通过进入实现；硬沙箱、跨进程注册表、自动合并留待后续阶段。
