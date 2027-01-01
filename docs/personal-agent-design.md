# Personal Agent（默认会话窗口）调研与设计方案

状态：v19 + v20 实现修正（角色分工改为提示词软约束：Personal/项目总管保留完整普通 Agent 工具与 MCP/skills，仅协作协议工具按角色收窄；Personal 默认优先补全意图并派发给项目总管，项目总管默认把实现交给 worker；project_dispatch 必须带结构化 IntentBrief）+ v21 弹性协作与模型分层（小任务 Personal/项目总管可直接自做，避免为小事走三层；默认 1 worker、并行收益 > 启动成本才多开；`[agents]` 新增 `personal_model`/`project_model`/`worker_model` 按层级绑定模型，默认空值继承同一当前模型；运行中会话下一回合同步，失效配置安全回退），已纳入产品负责人拍板（旧 Personal 会话保留 + 长期记忆、Personal 强制自动压缩、项目自动建目录、项目总管 worker 上限默认 3 / 可配 1~4、归属层级、token 硬约束、助理机制与代答软约束）以及协作架构的独立判断（6.9）。**v7：项目级记忆独立隔离（`~/.copie/memory/projects/<project_id>/`）。v8：项目记忆默认位置 `~/.copie`；跨项目共享推荐（memory 4.4.1）：默认 a+b、阶段 2 c（`ProjectLink`）、阶段 3 d（项目组）、同仓库合并为一个项目。v9：项目记忆→全局记忆提炼/晋升（memory 第 5 节）。v10：跨项目共享方案已采纳；新增「跨项目/跨目录执行与记忆访问的软边界/显式授权」（memory 4.5）：默认 own project root/scope；有明确指令（Personal `project_dispatch` 声明 `involved_projects/allowed_roots/ops`、用户直接指令/确认、阶段 2 `ProjectLink` 仅记忆只读）时可跨项目目录执行并审计；不做硬性物理隔离/死板路径限制，也不完全放开（默认拒绝 + `E_SCOPE_AUTH_REQUIRED` 可操作提示 + grant 可追溯/可过期/可撤销 + 审计 `~/.copie/audit/cross_project.jsonl`）；授权执行时目标项目记忆只读（默认 MEMORY/topics/archive 摘要，不含 sessions/daily）、不写对方、不把对方记忆复制进己方；跨项目结论由 Personal 汇总/转发。**v11 修订授权有效期：取消默认 2h TTL，改为生命周期绑定（task/once/session/long_term；任务结束/settle/会话结束/归档/删除失效）+ 时间兜底（默认 24h 空闲超时 + 7d 最长寿命，可配）；2h 仅作为可选短 TTL，不再默认（详见 memory 4.5.2）。**v12：明确「效率 × 成本」总则（净收益公式、可量化预算口径、何时派活/自己做、何时多花/省 token、soft 80%/hard 100% 降级与升级），检查并统一各章预算；三份角色提示词（Personal/项目总管/worker）加入成本与效率规范；静态角色规则 + 动态预算注入 + Bridge 强制校验分层；给出 5 条可执行规则与验证指标/单测/预算检查（见 6.10/6.4.10）。** **v13：新增第 7 节「工程化通向 AGI：意图理解与完整交付」——意图分级 L0–L3（用户-facing 功能默认 L2 完整切片）、追问 vs 假设补全权衡、IntentBrief/假设/非目标记录与纠正回写、按任务类型 Definition of Done、Personal→项目总管→Worker 契约衔接、单位 token 完成度等指标、分阶段（MVP 零额外 LLM）与风险/5 条建议（见第 7 节；原分阶段/风险/参考/待确认顺延为第 8–11 节）。** **v14：确立「专业分工」原则——技术/实现细节不推给用户，由 Personal/项目总管/worker 按专业判断决定并记录；只有产品方向/范围/优先级/花钱/不可逆/合规/用户偏好才需用户确认或知情（判定标准 7.3.4/11.1）；新增 §7.0 大白话说明；Personal/项目总管/worker 提示词升 v5/v5/v2（技术问题不上报、产品方向才问用户）；第 11 节第 21 项改为已按专业判断定稿默认（含理由/可调性），只保留真正产品方向项待确认（1/2/10/12/13/16/18/19），其余技术默认（3–9/11/14/15/20）定稿并注明用户知情即可。** **v15：多角色视角评估（用户/开发者/架构师/测试/产品）；11.2 剩余待选 5 项改为大白话+选项/影响/推荐（1 侧栏分组、2 默认开关、10 硬升级规则、18 记忆晋升、19 跨项目软边界）；已确认：项目总管可直连用户（主要仍走 Personal；Personal 创建的项目会话在侧栏可见，像用户自己创建的会话，区别是角色系统提示词更规范专业）、代答记录必须保留（可查可纠正）、实现顺序属技术问题由架构/开发决定（不再问用户）；其余技术默认定稿（11.3）。** **v16 定稿：第 11.2 节全部拍板——侧栏按负责人方案（Personal 独立置顶、不挂子行、不归项目组；每个项目总管为独立项目组；Agent 创建项目底纹/标识与用户项目不同；项目总管/不同功能 worker 配色与底纹区分；见 5.5/5.5.1/5.5.2）；默认开关=默认开启（可关、老用户升级提示一次）；硬升级规则=保持 10 类+自定义 must_ask、技术细节不在内；记忆提炼/晋升=半自动（自动晋升默认关、MVP 零额外 LLM、可撤销/过期）；跨项目软边界=默认本项目+明确授权可跨（task 生命周期+24h 空闲/7d 最长兜底、审计、只读不写不复制、敏感项目每次确认）；第 11.2 节已标为已拍板/定稿，无剩余待选项。** **v17：补齐外部调研（Bing 联网成功；Muse 官网超时/百科403，但 Microsoft Store 官方描述可读；Claude Code 官方文档、Codex/DeepSeek Harness/MiniMax Code GitHub 可读）；新增第 10 节 Muse/Alma/Claude Code/Codex/DeepSeek Harness/MiniMax Code 调研、可借鉴/不可借鉴总表（含 token 影响）、选型背景与「效率×成本最高原则/单位 token 效果最大化」、10 条调研设计调整（工具输出 spill、零 LLM/fresh-window 压缩、durable token 计量、AGENTS 字节预算、子 Agent fresh/复用/分级、验收驱动、skills 渐进披露、注入不触发回合、审批/审计、模型效率）与不做清单；6.10 同步强化。** 详见 `docs/personal-agent-memory.md` 第 4（4.5）、5 节。**v18：角色化系统提示词体系（6.11）——公共基础段 + 角色基础段 + 任务定制段 + 动态上下文；Personal 意图理解/转译、项目总管管理角色（不直接写代码/不跑实现任务，实现交 worker）、worker 解决问题 + 证据，可选 reviewer/verifier；模板化任务段/预算/拼装/验证/迭代；6.4.10 三份草案升级合并。v19：测试与验收真实性（7.10：单元测试只是基础、功能/端到端/真实行为验证、anti-test-gaming 禁止改门槛/放宽断言/跳过删除/伪造通过；按风险分级平衡 token；验收不只看测试绿）、最终评估（11.5：无剩余阻塞，可进入实施）、实施阶段 3 个开发子 Agent 并行拆分 + 整合验收（8.5）、实施原则（成本效率平衡、避免为 100% 反复审查）。** v20 工具边界与 v21 模型分层/弹性路径已落地并提交。**v22 投递与预算接线已落地：progress/notice 不再唤醒 live idle 父会话，pending 合并并批量补投；`compact_percent`/`clarify_rounds`/`clarify_timeout_min` 真正生效；新增 `~/.copie/usage/<day>.json` 每日 token 持久化、`copie_budget` 动态段与 `project_daily_budget`（soft 80% 提醒 / hard 100% 拦截自动派发与新 worker）。**v23 并行协作与任务预算已落地（参考外部调研：Anthropic 上下文工程/多代理、Claude Code subagents/agent teams、Codex fresh-window、BAGEN 预算感知、RouteLLM/FrugalGPT；不做无数据支撑的自动模型切换）：新增文件触达表与双向软提示（不锁、不阻断）、`compact_strategy=fresh` 零 LLM 新窗口压缩、`task_token_budget` 与 `usage.by_task`、项目 `active_task_id` / worker `project_task_id` 归属、worker 也接收 `copie_budget`/`copie_parallel`。**

调研对象：copie（本仓库，底座是 pi `pi --mode rpc`，每个会话一个 pi 子进程）。相关文档：`docs/parallel-agents-research.md`（多代理并行防冲突调研，本方案与其兼容，见 5.8）；`docs/personal-agent-memory.md`（记忆系统展开版：Alma 调研、分层存储、检索/注入预算、压缩归档、多 Agent 隔离）。

网络：Bing 搜索页、Microsoft Store 官方页、Claude Code 官方文档 Markdown、GitHub API 可读（v17 实测）；Muse 官网超时/部分站点 403，受限处基于已有知识并明确标注「未核实/推断」（见第 10 节）。

---

## 0. 结论摘要

1. **copie 已经具备 Personal Agent 所需的大部分底层零件**：内置 pi 扩展（`assets/copie-subagents.js`）、子会话派生与嵌套侧栏（`subagent` / `swarm`）、子会话回报与待注入队列（`SubagentStore::push_pending/take_pending`）、每会话独立 pi 进程与 JSONL 持久化、按 cwd 的项目分组、置顶（`saved`）与启动草稿。
2. **缺口集中在「角色」和「项目」两层**，而不是新的运行时：
   - 没有「Personal Agent」这个固定会话角色（工具集受限、只路由不干活、默认置顶/自动打开）。
   - 没有项目注册表，也没有跨项目派活的工具（现有 `subagent` 只能派到父会话自己的 cwd，且子会话不能再派生）。
   - 项目总管（二级会话）目前被 `validate_root_parent` 禁止再派生 worker；并发上限（每父 4 / 全局 6）把 `idle` 也算活跃，5 个项目就会撞线。
   - 项目总管只有首次 `RunTrigger::Task` 回合结束才自动回报父会话；后续派活回合不会自动回报；`deliver_to_parent` 在父会话无 worker 时只入 pending，不会唤醒。
   - UI 没有「多项目总览」，Personal Agent 的回报在 transcript 里就是普通 user 消息（`PeerUserMessage` → `receive_live_input`）。
3. **推荐主线**：Personal Agent 是一个**固定 root 会话**（Bridge 持久记录 + 侧栏置顶，默认 cwd = 用户家目录，可在侧栏/面板切换目录，旧会话保留不隐藏），模型本身就是路由器，通过工具（`project_list` / `project_create` / `project_dispatch` / `project_answer` / `project_status` + 记忆工具）表达决策；每个项目 = 一个持久**项目总管 Agent 子会话**（`parentSession` 指向 Personal Agent，cwd = 规范化项目根），项目总管再复用现有 `subagent`/`swarm` 派 worker；项目注册表落在 `~/.copie/projects/<project_id>.json`，由 Bridge 作为唯一写者。
4. **拍板规则**：新建项目允许自动创建目录；项目总管并发子代理上限 **默认 3、可配 1~4**（硬上限 4）；归属层级严格：Personal 只管它派出的项目总管，项目总管派出的 worker 归项目总管管，Personal 不管；**token（含 Agent 间通信）是硬约束**，派发/自己做界限见 6.10。
5. **记忆与压缩**：Personal 是长期会话，必须有跨会话/跨目录的长期记忆（`~/.copie/memory/`：Markdown 分层 + 轻量索引 + 渐进式披露；显式写入 + 自动召回 + 每回合注入，见 5.10 与 `docs/personal-agent-memory.md`）；**项目级记忆独立隔离**：每个项目独立子树 `~/.copie/memory/projects/<project_id>/` + 独立索引桶，默认拒绝跨项目读写（存储分桶 + Bridge scope 校验双保险），项目归档只读/删除确认；**跨项目共享（已采纳）**：默认 a+b（项目隔离 + global 只读共享用户偏好/规范，跨项目结论由 Personal 转发并写入目标项目）；明确依赖阶段 2 升 c（`ProjectLink` 只读共享，仅记忆不授予执行）；3+ 强关联项目/产品线阶段 3 再考虑 d（项目组）；同一仓库直接合并为一个项目（memory 文档 4.4.1）；**跨项目执行/记忆访问软边界（v10，memory 4.5）**：默认 own project root/scope；有明确指令（Personal `project_dispatch` 声明 `involved_projects/allowed_roots/ops`、用户直接指令/确认）时可跨项目目录执行并审计；无授权返回 `E_SCOPE_AUTH_REQUIRED` + 可操作提示；grant 可追溯/可撤销、按生命周期失效（task/once/session/long_term + 24h 空闲兜底 + 7d 最长寿命，不再默认 2h TTL）、可下放 narrowed worker grant；授权时目标项目记忆只读（默认 MEMORY/topics/archive 摘要，不含 sessions/daily）、不写对方、不把对方记忆复制进己方；不做硬性物理隔离/死板路径限制，也不完全放开；**项目记忆 → 全局记忆提炼/晋升（v9，memory 文档第 5 节）**：四类沉淀（偏好/规则/经验/playbook），默认半自动（项目总管 `promote_hint`/归档摘要 → 候选队列 → Personal 汇总 → 用户确认 → `memory_promote` 写 global，带 `source_projects`/证据/置信度/有效期），Tier A 仅用户明确全局偏好直写，自动晋升默认关，MVP 零额外 LLM，可降级/撤销/过期/反馈调分；**Personal 强制启用上下文自动压缩**（阈值、保留内容、压缩归档/active-work 台账、与记忆的关系见 5.11）。
6. **通信模型（第 6 节）**：**树形问责 + 黑板状态（注册表/任务板/记忆）+ 事件驱动投递 + 指针式消息**，不做网状互聊、不做广播、不做固定流程管道。所有 Agent 间消息异步、只报结论、按策略合并/节流/唤醒。**Personal 是用户的「助理」不是传话筒**：项目总管的问题先到 Personal，由它结合交流历史、记忆与专业判断分析，必要时向项目总管澄清（≤3 轮）；能确定回答符合用户意图就代答（软约束，不要求显式授权/记忆命中），不确定就不代答（先澄清或上报）；确需用户拍板或命中硬规则才汇总成结构化问题卡片一次性上报（6.4）；`needs_user` 只是项目总管的建议标记，不是转发命令；项目总管仍可在自己会话直接问用户，但必须同步通知 Personal。
7. **架构判断（6.9）**：树形不是普适最优，但在 copie（单用户、多项目、编码为主、强成本约束、侧栏嵌套已有）下是**最稳的骨架**。推荐混合变体：树形只负责问责/预算/升级，内容尽量走黑板（pull）；项目总管按需存在（空闲即回收）、worker 临时化（按任务组队，默认 1~3 个）；结果单点汇总（worker → 项目总管 → 一条 result → Personal）；可选 handoff/受限 consult 放阶段 3。
8. **后台自动唤醒（self-wake，见 6.5）**：只对终态/阻塞/提问/需用户决定的回报唤醒父会话（必要时 `start_resume` 被回收的会话），进度类只落 pending 不唤醒；默认开启，合并窗口 5s、冷却 60s、每日上限 50 次（可配）。单次唤醒成本约 1 次父会话回合（~1 万输入 + 几百输出 token 量级）。
9. **最小可用（阶段 1）** 不需要新 UI 组件、不需要新 daemon、不需要新模型调用：固定 Personal 会话 + 记忆 MVP + 强制压缩 + 角色化工具矩阵 + 项目注册表（含自动建目录）+ `project_*` 工具 + 允许项目总管派生 worker（默认 3）+ 回合结束总回报 + 轻量投递策略（合并/节流/唤醒）+ Personal 目录切换（fork 到新目录）。侧栏复用现有嵌套树。
10. **必须与并行代理方案共享**：规范化项目根（git toplevel / Windows 小写盘符）、运行态会话注册表、`Inject`/pending 注入通道、`copie-subagents.js` 的扩展 hook。项目总管与其 worker 同项目根，自动进入同一 peer 组，文件冲突提示直接生效。
11. **效率 × 成本总则（v12，见 6.10/6.4.10）**：在满足质量/验收/安全/硬规则前提下最小化 token 与延迟；`净收益 = 质量/完成度 + 时间节省 − token 成本 − 协调/返工成本`。结构硬上限（注入 3.5k/1.8k/0、检索/读取、消息 400/800、卡片 600、澄清 ≤3 轮×≤4 问、并发 worker 默认 3/上限 4、唤醒冷却/上限、候选/审阅/晋升上限、压缩 75–80%）+ 阶段 2 任务/项目/每日 token 预算（soft 80% 降级、hard 100% 停止自动动作并升级）；关键质量节点（架构/不可逆/安全合规/验收/根因/高返工成本）值得多花 token，机械并行/例行状态/重复查询要省；三份角色提示词写入成本与效率规范；静态规则（角色提示词/工具描述）+ 动态注入（`copie_projects`/`copie_memory`/阶段 2 `copie_budget`）+ Bridge 强制校验分层。
12. **工程化通向 AGI：意图理解与完整交付（v13，见第 7 节）**：把「更接近真实意图 + 做完整 + 单位 token 完成度更高」做成工程闭环：意图分级 L0–L3（用户-facing 功能/按钮/对话框**默认按 L2 完整功能切片**：UI+交互+状态+校验+后端接口+数据+错误处理+测试+文档，除非用户明确只做 UI/局部或非目标）→ 先查（记忆/注册表/代码/playbook）后问（只问决策改变型/高风险/只有用户知道的问题，≤4 问带推荐默认、≤3 轮；其余假设补全并一行说明）→ IntentBrief（目标/范围/非目标/假设/验收标准/风险/refs/预算）+ 任务型 DoD → 项目总管短计划/worker 自包含 brief → 验收证据/self-check/按风险验证 → 用户纠正回写记忆/偏好 → 度量完成度分/单位 token 完成度/首轮交付率/返工率/澄清轮次/假设返工率。MVP 零额外 LLM（提示词 + 现有测试/worker），不默认加 critic/reflection/意图分类器；重 spec 仅 L3/跨项目/架构。
13. **专业分工：技术细节不推给用户（v14，见 7.3.4/第 11 节）**：用户只负责产品方向/范围/优先级/花钱/不可逆/合规/偏好（需确认或知情）；**数据结构、内部接口、命名、参数默认值、技术选型、测试组织、worker 拆分等技术实现细节由专业 Agent 按专业判断决定并记录**，不占澄清轮次、不上报用户；Personal 直接按专业判断回答项目总管/worker 的技术问题，项目总管/worker 各自定职责内技术细节；只有产品方向类才 `ask_user`。第 11 节第 21 项（L2 完整切片/先查后问/DoD+风险验证/指标/MVP 零额外 LLM）已按专业判断定稿为默认（含理由/可调性），只保留真正产品方向项待确认。
14. **多角色评估与剩余待选项（v15，见第 11 节）**：从最终用户/开发者/架构师/测试/产品视角评估：技术默认（3–9/11/14/15/20/21）与实现顺序（16）由专业 Agent 定；项目总管直连用户（12，可直连、主要走 Personal、项目会话侧栏可见像用户自己创建、区别是角色系统提示词更规范专业）与代答记录（13，必须保留、可查可纠正）已确认；只剩 5 项产品方向待选（1 侧栏分组、2 默认开关、10 硬升级规则、18 记忆晋升、19 跨项目软边界），每项已给大白话+2~3 选项+影响+推荐（均推荐 A）。
15. **第 11.2 节最终定稿（v16，见 5.5/11.2/11.4）**：侧栏按负责人方案——Personal 独立置顶一行、不挂任何子会话/不归项目组；每个项目总管算独立项目、各自项目文件夹/项目组；Agent 创建项目标题/组头底纹与用户项目不同（一眼区分）；项目总管用角色色、不同功能 worker 用不同颜色/底纹/pill（开发蓝/验证绿/调研橙/审查玫红/文档通用灰，低饱和底纹+文字 pill，无装饰点/左竖线/树轨）；项目总管/worker 归各自项目组而非 Personal 组；控制归属/回报链仍用 `parent_session_id`，侧栏渲染解耦。其余 4 项按推荐 A 定稿：默认开启（可关、老用户提示一次）、硬规则保持 10 类+自定义 must_ask（技术细节不在内）、记忆晋升半自动（自动晋升默认关、MVP 零额外 LLM、可撤销/过期）、跨项目软边界默认本项目+明确授权可跨（task 生命周期+24h 空闲/7d 最长兜底、审计、只读不写不复制、敏感项目每次确认）。第 11.2 节已标为已拍板/定稿。
16. **外部调研与效率最高原则（v17，见第 10 节）**：Bing 联网成功（Muse 官网超时/百科403，但 Microsoft Store 官方描述可读；Claude Code 官方文档、Codex/DeepSeek Harness/MiniMax Code GitHub 可读）。调研结论：Muse 借鉴任务闭环/审批/活动日志/可撤销连接器/个性化，不学消费级连接器/always-on；Alma 借鉴索引按需/偏好/风险比例验证/active-work/时间盒；Claude Code 借鉴短指令/子代理隔离长输出/fresh brief/模型工具分级/可运行检查/缓存友好/skills 渐进披露，不学 32-64 并发/agent teams(~7x token)/默认 fork 全历史/大窗口代替压缩；Codex 借鉴 AGENTS.md 层级+字节预算/fresh-window 压缩/交接摘要/token 计量/继承模型/复用 agent/close 释放槽；DeepSeek Harness 借鉴工具输出 retention+spill/压缩摘要前缀缓存/durable token meter+contextPressure/inject 不触发回合/skill 分层；MiniMax Code 借鉴任务+资料空间/权限化插件技能/HITL/模型 unit economics。**最高原则：效率×成本最重要，单位 token 效果最大化；pi 因效率/成本被选为基座，不照搬重 token 做法。** 10 条设计调整（工具输出 spill、零 LLM/fresh-window 压缩、token 计量、AGENTS 字节预算、子 Agent fresh/复用/分级、验收驱动、skills 渐进披露、注入不触发回合、审批/审计、模型效率）与不做清单见 10.9；所有建议均标 token 影响。
17. **角色化系统提示词体系（v18，见 6.11）**：不同角色职责/侧重点不同，不再一套话术套所有 Agent。逻辑上每类 Agent 的系统提示词 = **公共基础段（所有角色共享，只写一次）+ 角色基础段（Personal/项目总管/worker，按职责差异写）+ 任务定制段（结构化 IntentBrief/TaskBrief 模板渲染，零额外 LLM）+ 动态上下文（记忆/项目状态/预算，按回合注入）**；物理上静态前缀（公共+角色）放 system prompt 保持缓存稳定，任务段作为任务首条消息紧跟其后，动态上下文由 `before_agent_start` 注入。**项目总管明确为管理角色：不直接写代码/不跑实现任务**（禁 edit/write/实现类命令，规划/拆解/派 worker/进度/验收/回报），实现/修改/调研/验证交 worker；Personal 专注理解用户表达/言行习惯、转译并补全真实意图/形成 IntentBrief、路由/审核/代答，不干活；worker 专注把任务做好、不留 bug/不引入回归、守规范/验收、给证据；可选 reviewer/verifier 作为 worker 的只读专业功能段（不新增层级）。任务段模板化/字段上限/硬预算/优先级裁剪；6.4.10 三份单体草案升级合并到 6.11；静态段可缓存、任务段短而全、总提示词预算 ≤5.1k/4.2k/2.2k/2.1k，零额外 LLM。
18. **测试与验收真实性 + 最终评估 + 并行实施（v19，见 7.10 / 8.5 / 11.5）**：完成任务必须测试，**单元测试只是基础，按任务/风险补功能层级/端到端/真实流程验证**；**anti-test-gaming**：禁止为通过而擅自改测试门槛、放宽断言、跳过/删除/禁用测试、伪造通过结果/命令输出；合法改测试（需求/验收变更、测试过时/错误）必须说明原因+spec/验收+保留/增加覆盖并经项目总管/verifier 审查；**验收看真实行为，不只看测试绿**（验收标准逐项映射证据）；**按风险分级**：高风险（计费/支付/权限/安全/数据/核心路径/跨项目契约）严格（单测+集成/功能/E2E+回归+独立 verifier/reviewer+迁移/回滚/边界，必要时用户验收），中风险受影响测试+功能/契约验证，低风险受影响测试+self-check/截图，不追求 100% 穷尽；验证预算/轮次封顶、不默认全量重跑、不新增 LLM critic；结果字段/Bridge 校验/审计/指标（测试真实性违规=0 一票否决）。**最终评估：无剩余产品方向阻塞，可进入实施**；实施阶段按文件/模块边界拆 3 个互不冲突子任务并行（A Harness 核心/数据协议；B 提示词/记忆/扩展工具；C UI/配置/侧栏/文档），先冻结接口契约，完成后由整合/验收环节合并、跑受影响测试/全量一次、截图/冲突检查；实施原则：成本与效率平衡，不为追求 100% 正确率反复审查拖慢，质量关键节点严格、其余按风险/受影响测试，验收达标+证据齐全+无 P0/P1 即停。

---

## 1. copie 现状：已有能力

### 1.1 内置 pi 扩展 `assets/copie-subagents.js`

随二进制嵌入（`subagents.rs:21 EXTENSION_SOURCE`），`ensure_extensions()` 写到 `~/.copie/extensions/`，`base_options()`（`subagents.rs:924`）通过 `--extension` 传给每个 pi 进程。

- 工具矩阵（`syncTools`，按 root / child 与 `[agents]` 开关决定，用 `pi.setActiveTools`）：
  - root：`subagent`（subagents 开关）、`swarm`（swarm 开关）+ `subagent_send/status/abort`；
  - child：只有 `subagent_report`（swarm worker 另有 `swarm_post`），明确「child 不可能再嵌套派生」。
- 工具通过 loopback HTTP `/rpc` + 每会话 token 调回 Bridge（`control()`，`subagents.rs::handle_rpc` `:1134`）。
- 可用 hook：`session_start`、`before_agent_start`（可改 `systemPromptOptions.sections` / `promptGuidelines`，pi 按 section diff 打补丁）、`context`、`agent_settled`（已用于自动压缩）、`registerCommand`、`registerTool`。
- 因此扩展可以：给 Personal Agent 裁剪工具集、注入动态项目清单段、注册路由工具；不需要新增模型工具位之外的机制。

### 1.2 Bridge 侧子会话 / 群组（`subagents.rs`）

- `spawn_child_inner`（`:1238`）：起独立 pi 进程，`new_session` 带 `parentSession` = 父会话文件（侧栏据此嵌套）；`cwd` 可由 params 覆盖（扩展目前传父会话 cwd）；支持 `model` / `thinking`；写 `SubagentRecord` 到 `~/.copie/subagents/<id>.json`，并 `set_session_name`。
- `swarm_spawn`（`:1761`）：一次最多 `SWARM_MAX_TASKS = 4` 个 worker，共享 `SwarmRecord` / `SwarmTask` 任务板（`~/.copie/subagents/swarm-*.json`，支持依赖、owner、消息、blocked）。
- 管理：`send_to_child`（steer/followUp，`inject_to_worker` `:1477`，无 worker 时会 `start_resume` 拉起）、`child_status`、`abort_child`（收敛超时 + 强杀）、`report_to_parent`、`post_to_swarm`。
- 上限：`MAX_CHILDREN_PER_PARENT = 4`、`MAX_CHILDREN_GLOBAL = 6`、`SWARM_MAX_TASKS = 4`（`:35-37`）。`ensure_spawn_allowed` 把非终态（含 `idle`、`blocked`）都算活跃。
- 单层限制：`validate_root_parent`（`:1186`）要求父会话是 root（会话头无 `parentSession` 且无 `SubagentRecord`），否则拒绝。
- 自动回报：`mod.rs::handle_event` 的 `agent_settled`（`:1244`）里，只有 `run_trigger == RunTrigger::Task` 才 `binding.deliver_report`；`RunTrigger::ParentMessage`（后续 `subagent_send`）不会自动回报，需子会话显式调 `subagent_report`。
- 投递：`deliver_to_parent`（`:1911`）→ `Inject{mode:FollowUp, display:true}`（有活跃 worker 时）；否则 `SubagentStore::push_pending`（持久化 `~/.copie/subagents/pending-*.json`）。pending 只在 `session_worker` 启动时 `take_pending` 消费（`mod.rs:1664`），不会主动唤醒空闲/被回收的父会话。
- 父/子会话空闲 30 分钟且未 watch 会被回收（`WORKER_INACTIVITY_TIMEOUT`，`mod.rs:1552`）。
- 状态与 UI：`SubagentRecord.status`（running/idle/blocked/done/error/aborted/stopped/crashed）、`last_output`、`label`；`sessions.rs::SessionMeta::info`（`:63`）把它们映射到 `SessionInfo.agent_label/swarm_status/parent_session_id`。

### 1.3 会话模型与注入（`mod.rs` / `sessions.rs` / `rpc.rs`）

- 每个会话 = 一个 `pi --mode rpc` 子进程 + 一个 worker 线程；会话持久化为 pi JSONL（header 含 `id`、`cwd`、`parentSession`）。
- `PiSessionCommand::{Send, Inject, Cancel, SetModel, RefreshRuntime, Operation, Fork, Stop}`（`mod.rs:70`）；`Inject`（`handle_command` `:800`）在 streaming 时用 `streamingBehavior: steer/followUp`，`display` 控制是否发 `PeerUserMessage`。
- `Command::CreateSession{working_dir, request_id}` → `spawn_create`（`mod.rs:424`）：新 root 会话（无 parent），用 `base_options` 无 binding、无附加 system prompt。
- 会话目录 `sessions::list_sessions()` 扫 `~/.copie/sessions/**/*.jsonl`，从头部读 cwd / `parentSession` / name（`sessions.rs:123`、`:283`）。
- 注入显示：`PeerUserMessage` 在面板里走 `receive_live_input`（`panel.rs:3003`），即渲染成一条用户消息；历史回放里 pi 记录的也是 user 消息。没有独立的「代理回报」视觉角色。

### 1.4 UI 侧栏与会话创建

- 侧栏按项目分组（`sidebar_projects.rs`：git root 或 cwd，组内按 `saved` + 最近活动排序；`sort_sidebar_sessions` `workspace.rs:10581`）；`saved` 即置顶（`workspace_pin.rs`，`/save`）。
- 子会话嵌套：`sidebar_swarm::groups`（`sidebar_swarm.rs:17`）按 `parent_session_id` 建任意深度树，渲染在 root 行下方（`workspace.rs` `render_sidebar` 里 `nested_children`，`:6274-6540`）；预览 2 个 + 展开，卡片显示标签/状态/编辑数（`docs/nested-swarm-sidebar.md`）。
- 启动流程：`open_startup_draft`（`workspace.rs:1593`）/ `open_default_draft`（`workspace_pending.rs:38`）先挂草稿，连接后发 `Command::CreateSession` 原地升级成真实会话；**每次新会话都是新会话，没有「默认常驻会话」概念**。
- 现有「编排」面板 `panel_orchestration.rs`（`orchestration://sessions`）列出所有活跃会话与状态/todo，可作为将来项目总览的参考。
- 设置：`Settings > Agents` 两个开关（`workspace_settings.rs:1024`），对应 `config.rs::AgentsConfig{subagents, swarm}`（`config.rs:122-124`）与 `set_agents`（`:454`）；`subagents.rs::AgentsConfig` 读同一 config.toml 的 `[agents]`。

### 1.5 已有但未落地的并行协调方案

`docs/parallel-agents-research.md` 阶段 1 已实现：`pi_backend/coordination.rs`（按规范化项目根过滤的 `FileTouches` 30 分钟 TTL）、扩展侧 `tool_call`/`tool_result` 上报 `file_check`/`file_touch`、`before_agent_start` 注入 `copie_parallel` 段、文件触达提示走 `Inject steer` / `push_pending`（见 5.8）。

---

## 2. 缺口清单（对照 Personal Agent 目标）

| # | 缺口 | 证据 / 现状 |
|---|---|---|
| 1 | 没有「个人总调度」会话角色：无固定会话、无「只路由不干活」的工具集/提示 | `syncTools` 只区分 root/child；root 默认保留全部内置工具（bash/edit/write）；启动草稿每次新建 |
| 2 | 没有项目注册表 / 项目清单注入 | 只有按 cwd 的**展示**分组（`sidebar_projects`），无持久项目概念 |
| 3 | 没有路由工具与跨项目派活 | `subagent` 工具只传父会话 cwd，无 `cwd`/项目参数；`spawn_child_inner` 虽支持 `params.cwd`，扩展未暴露 |
| 4 | 项目总管不能派生 worker | `validate_root_parent`（`subagents.rs:1186`）只允许 root；扩展 child 只有 `subagent_report` |
| 5 | 上限不适合多项目 | 每父 4 / 全局 6（`subagents.rs:35-36`），且 `idle` 计入活跃；5 个项目即超限 |
| 6 | 后续任务回合不自动回报 | `agent_settled` 仅 `RunTrigger::Task` 触发 `deliver_report`（`mod.rs:1244` 附近） |
| 7 | 回报不唤醒父会话 | `deliver_to_parent` 无 worker 时只 `push_pending`；pending 只在 worker 启动时消费（`mod.rs:1664`） |
| 8 | UI 无多项目总览；回报与用户消息不可区分 | `PeerUserMessage` → `receive_live_input`；嵌套树按 root 的 cwd 归组 |
| 9 | 无「个人会话」持久标识 / 自动打开 | 无 `~/.copie/personal*.json` 之类记录；`SessionInfo` 无角色字段 |
| 10 | 无项目级权限/成本/模型/确认控制 | 只有会话级 `SetModel` 与全局 `[agents]` 开关 |
| 11 | 冲突防护未落地（依赖并行代理阶段 1） | 见 `docs/parallel-agents-research.md` |

---

## 3. 产品定义与职责边界

### 3.1 Personal Agent（个人总调度）

- **定位**：用户唯一的默认入口，固定在侧栏最上方（「第一个会话窗口」），用户在这里可以同时管理任意多个项目。
- **做**：理解每条用户消息 → 判断是闲聊/问答、单项目任务、跨项目任务还是新项目 → 直接回答 / 路由到已有项目总管 / 新建项目总管 → **审核项目总管的问题：先分析、查记忆/配置/注册表、必要时向项目总管澄清，能代答就代答，确需用户拍板才汇总成结构化问题上报（6.4）** → 汇总各项目回报、给整合回复 → 维护项目清单（创建/重命名/归档）→ 维护长期记忆（记忆工具，见 5.10）。
- **助理定位（不是传话筒）**：Personal 是用户的代理人，目标是用最少打扰替用户推进多项目；它结合与用户的交流历史、记忆里关于用户意图的信息与自身专业判断，评估「能否回答且回答符合用户意图」；能确定就代答（软约束，不要求显式授权规则/记忆命中），不确定就不代答（先向项目总管澄清，或汇总上报用户），每次代答透明可追溯、可纠正；硬升级规则（不可逆/花钱/对外/凭据/跨项目冲突/预算超限等，6.4.6）必须用户拍板。
- **不做**：不直接改文件、不跑命令、不自己实现任务（工具集层面禁用写类工具，提示词再强调一次）；**不直接管理项目总管的 worker**（只管它派出的项目总管，拍板 5）；**不原样转发项目总管的问题**；不在硬规则上替用户拍板。
- **身份**：一个固定 root pi 会话（持久化 session id），带 `COPIE_AGENT_ROLE=personal`；侧栏置顶、启动时优先打开。
- **会话目录**：默认用户家目录；用户可在侧栏 Personal Agent 行或面板目录徽标上切换目录（设计见 5.9）。切换只改变 Personal 会话自己的 cwd，不移动、不重绑任何项目根；旧 Personal 会话保留在侧栏历史中，不隐藏。
- **长期会话**：跨会话/跨目录的长期记忆（5.10）+ **强制启用**的上下文自动压缩（5.11）；旧会话保留可查，新会话/切目录后的会话从记忆 + 注册表恢复连续性。

### 3.2 项目总管（项目 Agent / 项目负责人 / Project Lead）

- **定位**：一个项目一个持久 pi 会话，绑定项目注册表条目与规范化项目根（cwd）；可创建项目（含自动建目录）、做项目规划/架构取舍、派生 worker（架构分析/方案/开发/测试等）并验收/集成。**管理角色：不直接写代码/不做实现/不跑实现任务**（实现/修改/调研/验证交 worker，见 6.11）。
- **做**：理解派来的任务/IntentBrief → 在该项目内规划/架构取舍、拆解 → 用 `subagent`/`swarm` 派 worker → 进度管理/验收/集成（读证据/只读检查；实现类改动仍派 worker）→ 向 Personal Agent 回报结果、提问或报告阻塞。
- **交互对象**：**以 Personal Agent 为主**（任务、进度、结果、问题、澄清走 `subagent_report` / 自动回报）；需要用户拍板时向 Personal 提问并可用 `needs_user=true` 标记「建议用户拍板」，但由 Personal 审核——可能直接代答、先向你澄清、或汇总问用户（6.4）。项目总管是侧栏可见的真实会话，仍可在自己会话直接向用户提问/用户主动点开时插话；直问用户时必须同时通知 Personal 并同步用户答案（6.4.11）。 Personal Agent 创建的项目会话在左侧会话栏**能看见**，相当于用户自己创建了一个会话；区别是 Personal 创建子代理时会加角色系统提示词，让 Agent 更规范专业地做事。
- **管理自己派出的 worker**：worker 归项目总管管，Personal 不管；项目总管可 `subagent_send/status/abort` 自己的 worker（现有 `require_child_of` 已限制）；并发子代理上限默认 **3**、可配 1~4（硬上限 4，见 5.6/6.10）。
- **不做**：不直接写代码/不执行实现任务（默认禁用 `edit`/`write` 与实现类命令；实现/修改/调研/验证交 worker；必要时只读/验收检查或由 verifier worker 执行）；不与其他项目总管直接私聊（跨项目协调走 Personal Agent）；不替用户做不可逆决定；不派生「项目总管」级别的新项目（只有 Personal 能 `project_create`）。
- **跨项目/跨目录执行（v10，memory 4.5）**：默认在 own project root 内工作；**有明确指令授权时可以跨到其他项目目录执行**（Personal dispatch 声明 `involved_projects/allowed_roots/ops`；或用户直接指令/确认）；无授权默认拒绝并返回可操作提示（如何获得授权）；授权范围/ops/有效期内放行并写审计；可下放 narrowed child grant 给 worker；**授权执行时可只读目标项目相关记忆（默认 MEMORY/topics/archive 摘要，不含 sessions/daily），不能写对方项目记忆、不把对方记忆复制进自己项目**；跨项目结论由 Personal 汇总/转发（`source_project`）；不做硬性物理隔离/死板路径限制。
- **身份**：项目总管在侧栏/项目层是**独立项目**（独立项目组/独立项目根，不作为 Personal 子行显示）；在归属/控制上仍是 Personal 的子会话（`parentSession`/`SubagentRecord` 指向 Personal，用于回报/预算/回收），带 `COPIE_AGENT_ROLE=project`、`COPIE_PROJECT_ID`。

### 3.3 Worker

- **定位**：项目总管派出的执行会话，只做一个具体任务；按 `worker_function`（`dev`/`verify`/`review`/`research`/`docs`/`general`）选择功能段提示词/工具收窄/侧栏配色（6.11），角色用 `worker_function` + 任务 brief 表达；完成后自动回报项目总管。
- **归属**：属于项目总管，不属于 Personal；Personal 不能直接 `subagent_*` 操作 worker（Bridge `require_child_of` 拒绝），需要 worker 信息时向项目总管发消息或拉取项目状态。
- **限制**：不能派生子会话（保持单层，防递归失控）；数量受项目总管上限约束（默认 3、可配 1~4）；临时存在（任务完成即停，不常驻）。
- **身份**：项目总管的子会话（深度 2），带 `COPIE_AGENT_ROLE=worker`（默认）。

### 3.4 用户

- 默认只在 Personal Agent 窗口说话；可以点开侧栏各项目组里的项目总管/worker 行查看细节或直接插话（现有能力，无需新做）。
- 项目总管在它自己的会话里直接提问时，用户可以直接在那个会话里回答（不用绕回 Personal Agent）；回答会触发项目总管继续，完成后它照常向 Personal Agent 回报结果。
- 两条人类通道：**Personal 窗口（主）** 与 **项目总管会话（直连，可选）**；Personal 会先自己处理项目总管的问题（分析/查记忆/澄清/能代答就代答），确需用户拍板时才汇总成结构化问题卡片一次性上报（背景/问题/分析/选项/建议，6.4.7）；用户的回答会写回记忆，下次同类问题 Personal 自己答（6.4.8）。
- 旧 Personal 会话（切目录/历史）保留在侧栏历史中，不隐藏；长期记忆跨会话/跨目录连续（5.10）。

| 角色 | 会话层级 | cwd | 工具 | 产出 |
|---|---|---|---|---|
| Personal Agent | root（固定会话） | 默认家目录，可切换（5.9） | `project_list/create/dispatch/answer/clarify/status` + `ask_user` + `memory_*` + 问答/只读；禁用 bash/edit/write | 用户可见回复 + 路由/项目操作记录 + 问题审核/代答/结构化上报 + 记忆 |
| 项目总管 | 独立项目（侧栏/项目层）；归属控制上关联 Personal | 项目根（规范化；可自动建目录；有 grant 可跨授权目录） | 管理角色：禁 `edit`/`write` 与实现类命令；只读/验收检查 + `subagent`/`swarm`/管理 + `subagent_report`（可 `needs_user`/`clarify_answer`）+ 项目记忆 + `request_cross_project_access` | 项目内改动 + 授权内跨项目改动 + 向 Personal 回报/提问/回答澄清 + 可在自己会话直接问用户 |
| Worker | 项目总管的子会话 | 项目根（或 worktree，阶段 3；或 narrowed child grant 授权目录） | 按 `worker_function` 收窄：dev 编码工具；verify 只读+测试/构建；review/research 只读；docs 按 brief 写文档；均 + `subagent_report`（swarm worker 另有 `swarm_post`）；不可派生；无记忆工具 | 任务结果自动回报项目总管 |

### 3.5 归属与权限边界（拍板 5）

- **Personal** 只管理它派出的**项目总管**：`project_*` 工具只按 `project_id` 操作项目总管会话；不提供任何直接操作 worker 的工具；`project_status` 默认只返回项目摘要（不含 worker 列表，细节经项目总管或 `detail="full"` 的最短摘要）。
- **项目总管** 只管理自己派出的 worker：`subagent_*` 只能操作自己的直接子会话（现有 `require_child_of` 已强制）。
- **Worker** 只能和项目总管通信（`subagent_report` 目标固定为父会话），不能找 Personal/用户、不能派生；默认不能跨项目（除非项目总管下放 narrowed child grant 且在授权 ops/路径内）；无记忆工具。
- **跨项目执行/记忆访问软边界（v10，memory 4.5）**：默认 own project root/scope；跨 scope 必须检查授权来源（Personal dispatch 声明 `involved_projects/allowed_roots/ops` / 用户直接指令 / 用户确认 / 阶段 2 `ProjectLink` 仅记忆只读）→ 有则放行并写审计（`~/.copie/audit/cross_project.jsonl`），无则拒绝 `E_SCOPE_AUTH_REQUIRED` + 可操作提示（说明如何获得授权）；授权记录谁/范围/ops/有效期/是否一次性、可撤销/过期、可下放 worker（只能收窄、父撤销级联）；**授权执行时目标项目记忆只读、不写对方、不复制到己方**；跨项目结论由 Personal 汇总/转发（`source_project`）；**不做硬性物理隔离或死板路径限制，也不完全放开**。
- 归属/控制按 `SubagentRecord.parent_session_id`、`deliver_to_parent`（跨项目协调一律经 Personal 转发，一条边、一层跳）；侧栏按 v16 方案：Personal 置顶独立不挂子行、项目总管在各自项目组、worker 嵌套在项目总管下（渲染与 `parent_session_id` 嵌套解耦）。

---

## 4. 核心流程

```
用户 ←─────────────── Personal Agent 会话（固定窗口，默认家目录，可切换目录）
  │  （直连，可选）            │
  │                   意图分析（模型看系统提示里的项目清单 + 当前 cwd）
  │                       ├─ 闲聊 / 问答 / 澄清 ────────────→ 直接回答（不派活）
  │                       ├─ 已有项目任务 ─ project_dispatch ─┐
  │                       ├─ 新项目 ─────── project_create ───┤
  │                       └─ 跨项目/含糊 ── 多个工具调用 / 提问 ─┤
  │                                                           ▼
  │                                           项目总管会话（cwd=项目根）
  │                                               │ 规划 → swarm/subagent
  │                                               ▼
  │                                          Worker 会话（执行）
  │                                               │ 自动回报（结论）
  │                                               ▼
  │                                          项目总管集成/验收
  │                                               │
  │       ┌───────────────────────────────────────┼────────────────────────┐
  │       │ 终态结果/错误/阻塞/问题（异步、只报结论、合并节流）              │ 直接提问（需通知 Personal）
  │       ▼                                                                 ▼
  │  Personal Agent（必要时 self-wake）                             用户在项目会话里直接回答
  │       │ 先审核：查记忆/注册表/结合交流历史与专业判断/向项目总管澄清（≤3 轮）        │
  │       │ 能确定符合用户意图 → project_answer（透明告知，可纠正）                      │
  │       │ 不确定 → 澄清或上报；命中硬规则 → ask_user 结构化问题卡片（背景/分析/选项/建议）    │
  └───────┴→ 给用户一条整合回复                                    项目继续 → result 带答案回报 Personal
```

关键细节：

1. **路由即工具调用**：Personal Agent 的决策落成 `project_dispatch` / `project_create` / `project_answer` 工具调用，天然可审计（会话里能看到派给谁、派了什么），也天然支持一条消息里多个并行调用。
2. **派活到项目总管**：`project_dispatch` → Bridge 校验 `project_id` 存在于注册表 → 对 `agent_session_id` 走 `send_to_child` 语义（有 worker：streaming 用 steer / 空闲起新回合；无 worker：`start_resume` 再投）。任务文本带 `[Message from Personal Agent]` 前缀，与现有 `send_to_child` 一致。
3. **新建项目**：`project_create` → 校验/规范化 root（**允许自动创建目录**：root 缺省时按 Personal 当前 cwd + 清洗后的 slug 生成 `mkdir -p`；显式 root 不存在时也可创建，已存在非空目录则直接登记；已登记则幂等返回）→ 写注册表（`status=starting`，`created_dir` 标记）→ `spawn_child_inner` 起项目总管（cwd=root、role=project、label=项目名）→ 回填 `agent_session_id` / `agent_session_file` → 返回 `project_id`。项目总管可做架构设计，并派生架构分析/方案/开发/测试等 worker。
4. **项目总管规划与执行**：项目总管拿到任务后，用现有 `swarm`/`subagent`（角色放开后）在项目根内派 worker（默认 1~3 个、上限 4，规则见 6.10）；worker 完成自动回报项目总管（现有 `agent_settled` + `deliver_report`）；项目总管集成后只向 Personal 发一条 `result`。
5. **双向通道与问题处理**：项目总管每次回合结束（无论触发来源）都把最终结果/错误作为 `result` 回报 Personal Agent（需补 `role=project` 的自动回报规则，见 5.4）；中间进度用 `subagent_report(kind=progress)`（只报结论、合并、不唤醒）。需要用户拍板时向 Personal 发 `question`（可标 `needs_user` 作为建议）；Personal 按 6.4 结合交流历史/记忆/专业判断评估「能否回答且符合用户意图」，能确定就 `project_answer` 代答，不确定则先 `project_clarify` 向项目总管澄清（≤3 轮），仍不确定或命中硬规则才 `ask_user` 汇总上报（背景/分析/选项/建议）；用户回答后 Personal 代答并写回记忆。项目总管仍可在自己会话直接问用户（需同时通知 Personal 并同步答案）。
6. **投递策略（Bridge）**：所有 Agent 间消息进收件方 mailbox，按 `kind` 合并/节流/决定是否唤醒（6.5/6.6）；Bridge 只约束拓扑、格式、预算和唤醒，不硬编码工作流顺序。
7. **用户视角**：用户主要在 Personal Agent 这一个对话窗口；侧栏顶部是独立置顶的 Personal Agent 行（不挂任何子行）；各项目在各自项目组（Agent 创建的项目有不同底纹/标识），项目总管是项目组 root，worker 缩进在其下，可展开、可点开查看/插话，也可在项目会话里直接回答它的提问。

---

## 5. 关键设计问题与选项

### 5.1 路由怎么做：LLM 判断 vs 规则

| 选项 | 做法 | 优点 | 缺点 |
|---|---|---|---|
| A. 工具化 LLM 路由（**推荐**） | Personal Agent 用主模型判断，通过 `project_dispatch` / `project_create` / `project_answer` 工具表达决策；项目清单注入系统提示 | 零额外模型调用；能理解含糊/跨项目请求；决策可审计；复用现有工具调用 UI | 依赖主模型质量；需要提示词调优；必须用工具集限制保证它不直接干活 |
| B. 独立轻量分类器 | 小模型或规则前置分类，再决定是否进 Personal Agent | 省主模型 token；可确定性/离线 | 多一次调用与延迟；误判影响大；要维护分类器与兜底 |
| C. 显式规则 / 命令 | `@项目名 任务`、`/project <id> ...`、`/newproject` 等快捷方式 | 确定、零成本、可纠错 | 不能处理自然语言里的隐含意图，只能做补充 |

**建议**：A 为主 + C 作为显式覆盖与纠错入口；阶段 1 不引入 B（若后续成本敏感或需要离线，再把 B 作为可选前置）。

防误路由措施：
- 工具参数 `project_id` 必须命中注册表（Bridge 校验），模型不能编造；
- 不确定/跨项目时允许向用户提问（直接在回复里问）或一次多个 `project_dispatch`；
- 系统提示写清「非任务请求直接回答，不要派活」「涉及新项目先确认目录/目标」；
- 派活记录写入 Personal Agent 会话（工具调用 + 结果），用户可回溯纠错（"刚才那个给 A 项目"→ Personal Agent 再发一次到正确项目）。

### 5.2 项目注册表存哪

| 选项 | 做法 | 评价 |
|---|---|---|
| A. `~/.copie/projects/<project_id>.json`（**推荐**） | Bridge 唯一写者，内存缓存，结构与现有 `SubagentStore` 同构；可加 `~/.copie/projects/index.json` 或直接扫目录 | 持久、跨重启、不污染用户配置；与 `~/.copie/subagents/` 风格一致；可被并行代理的 coordination 复用 |
| B. 单文件 `~/.copie/projects.json` | 同上但一个文件 | 列出简单；并发写要整文件重写，项目多时略笨重 |
| C. `config.toml` | 用户可见可编辑 | 运行态状态/时间戳会污染用户配置，且并发写风险；不适合 |
| D. 从会话元数据派生（parentSession + cwd） | 不新增存储 | 无法表达「已登记未启动/项目名/目标/归档」，启动慢，易与用户手动会话混淆 |
| E. 写进 Personal Agent 会话文件（`pi.appendEntry`） | 随会话走 | Rust 侧只读会话头部窗口，其他会话/worker 看不到，不适合共享事实来源 |

**建议**：A。字段（`ProjectRecord`）：

```rust
struct ProjectRecord {
    project_id: String,        // 稳定短 id（如 proj-<8hex> 或 slug+短 hash），重命名不变
    name: String,              // 显示名，可重命名
    goal: String,              // 目标/描述（来自用户/Personal Agent）
    root: String,              // 规范化项目根（git toplevel，失败则规范化 cwd；Windows 小写盘符 + 规范化分隔符）
    created_dir: bool,         // 目录是否由 project_create 自动创建（拍板 3）
    agent_session_id: String,  // 项目总管 Agent 的 pi 会话 id
    agent_session_file: Option<String>,
    status: String,            // starting | idle | working | blocked | waiting_user | done | failed | archived
    last_summary: String,      // 最近一次回报摘要（供 Personal Agent / UI 用）
    model: Option<String>,     // 可选：项目级模型
    worker_limit: Option<u32>, // 可选：覆盖默认 3（允许 1..=4）
    created_at_ms: i64,
    updated_at_ms: i64,
    archived: bool,
}
```

- 规范化项目根直接复用并行代理方案的 canonical root 函数（`git rev-parse --show-toplevel`，失败用规范化 cwd），保证「项目根」在两套机制里是同一个键。
- 项目总管的 `SubagentRecord` 增加 `role: Option<String>`（默认 worker）与 `project_id: Option<String>`（`serde(default)` 兼容旧文件），用于 `start_resume` 时恢复环境变量、提示词与工具矩阵；再加 `worker_function: Option<String>`、`prompt_version: Option<String>`、`prompt_hash: Option<String>`、`task_brief: Option<String>`；再加 `needs_user: Option<bool>`（项目总管的「建议用户拍板」标记，不等于 `waiting_user`，由 Personal 审核，见 6.4）与 `question_id: Option<String>`。
- **Personal 会话记录**单独放 `~/.copie/personal.json`：`{ session_id, session_file, cwd, previous_session_ids, created_at_ms, updated_at_ms }`。`cwd` 默认用户家目录（`sessions::home_dir()`），切换目录时更新（见 5.9）；`previous_session_ids` 记录因切换目录而被 fork 替换的旧会话（**旧会话保留在侧栏历史中，不隐藏**，拍板 1）。Personal 会话不是项目，不写进 `projects/`。长期记忆放 `~/.copie/memory/`（见 5.10），也不写进 `ProjectRecord`。
- **嵌套归属以 Bridge 元数据为准**：`sessions.rs::SessionMeta::info` 目前从会话头 `parentSession` 读 `parent_session_id`；改为在存在 `SubagentRecord` 时优先用 `record.parent_session_id`（无记录再回退头部）。这样切换 Personal 会话（新 session id）时只需更新子记录，不必改写项目总管的 pi 会话文件（与 `docs/nested-swarm-sidebar.md` 里「ownership 来自持久元数据而非 transcript fork parent」的意图一致）。

### 5.3 会话 / 上下文怎么隔离（每项目一个 pi session？）

| 选项 | 评价 |
|---|---|
| **每项目一个持久项目总管会话（v16 定稿：独立项目 + 控制归属 Personal）** | 每会话独立 pi 进程 + JSONL，上下文天然隔离；项目总管在侧栏是**独立项目组 root**（不挂 Personal 下），worker 嵌套在项目总管下；归属/回报/上限通过 `SubagentRecord`/`ProjectRecord` 关联 Personal；复用现有 `spawn_child_inner`/状态/自动压缩；项目总管长期存在，下次直接 `project_dispatch`；上下文不连续的问题没有 
| 项目总管作为完全独立 root、无归属关联 | 侧栏可按项目分组，但失去父子校验/回报链/预算回收；v16 采用「独立项目展示 + 控制归属 Personal」的混合，不选完全断开 |
| 每次任务新建临时会话 | 项目知识/历史丢失、成本高、启动慢，不选 |

**建议（v16 定稿）**：独立项目展示 + 控制归属 Personal（项目总管在侧栏/项目层是独立项目组 root，在归属/回报/预算上仍关联 Personal）。细节：

- cwd：项目总管的 cwd 必须设为项目根。`spawn_child_inner` 已支持 `params.cwd`（扩展目前传父会话 cwd），新工具显式传 `root`。
- 上下文边界：Personal Agent 的上下文只含项目清单 + 用户对话 + 项目回报摘要（不含项目内部细节）；项目总管上下文含项目历史与任务；worker 上下文只含单个任务（现有）。
- 角色提示：`base_options` 现在给所有 child 追加同一段 `CHILD_SYSTEM_PROMPT`（`subagents.rs:26`），需按 role 区分：
  - project：你是某项目负责人（管理角色），负责规划/拆解/派 worker/进度/验收/集成/回报，不直接写代码/不做实现；向 Personal Agent 回报/提问/回答澄清；需要用户拍板时向 Personal 提问（`needs_user` 只是建议），也可在自己会话直接问用户但需通知 Personal（6.4/6.4.10）；
  - worker：保持现有「只做任务、不直接问用户」。
- 工具矩阵（扩展 `syncTools`）：新增 `COPIE_AGENT_ROLE` 环境变量分支：
  - personal：保留普通 Agent 全部工具（读写/搜索/shell/MCP/skills）；协作工具启用 `project_list` / `project_create` / `project_dispatch` / `project_answer` / `project_clarify` / `project_status` / `ask_user` / `memory_*`（v20：不再硬禁 `bash`/`edit`/`write`）；
  - project：管理角色，保留普通 Agent 工具（v20：不再硬禁 `edit`/`write`/MCP/skills）；默认把实现交给 worker（提示词软约束），协作工具用 `subagent` / `swarm` + `subagent_send/status/abort` + `subagent_report` + 项目记忆/授权工具；
  - worker：按 `worker_function` 收窄（dev 完整编码；verify 只读+测试/构建；review/research 只读；docs 按 brief 写文档）+ `subagent_report`（swarm worker + `swarm_post`）；保持不可派生；无记忆工具。
- 上下文压缩：现有 `agent_settled` 自动压缩（80%）对 Personal Agent 与项目总管都适用；**Personal 强制启用**（策略、阈值、保留内容与记忆的关系见 5.11）；项目清单段要控制体积（≤ 8 项，只列名称/根/状态/最近摘要），长期记忆注入上限见 5.10。

### 5.4 结果与提问怎么回传 Personal Agent（现有机制 + 需补的点）

完整的通信模型、消息格式、升级规则与防风暴策略见 **第 6 节**；这里只列现有链路和必须改的地方。

现状链路：`report_to_parent` / `agent_settled` 自动报告 → `deliver_to_parent` → `Inject{mode:FollowUp, display:true}`（有活跃 worker 时）或 `push_pending`（无 worker 时）。

需要补的点：

1. **项目总管每次回合结束都回报**：现在只有 `RunTrigger::Task` 自动报告（`mod.rs::handle_event` `agent_settled`）。对 `role=project` 的会话，无论 `run_trigger` 是 Task 还是 ParentMessage，回合结束都把 `last_assistant`（或 `last_error`）作为 `result` 回报父会话；中间进度仍由项目总管主动 `subagent_report(kind=progress)`，且只报结论/指针。Personal Agent 无需轮询，也不依赖项目总管记得调工具。
2. **唤醒空闲/被回收的父会话**：`deliver_to_parent` 无 worker 时只 `push_pending`，不 resume。改为：有活跃 worker → 直接 Inject；无 worker → 至少把 `take_pending` 消费点扩到 `Send` 前 / `Watch` 后（用户打开/发消息立即补投），并按 6.5 的 self-wake 策略对终态/阻塞/提问类消息 `start_resume` 拉起父会话（默认开，可配）。项目总管同样受益：worker 在跑而项目总管被 30 分钟回收时，worker 的结果能唤醒它来集成。
3. **汇总粒度/防刷屏**：进度合并（同项目只留最新）、结果批合并（5s 窗口）、唤醒冷却（60s）；Personal Agent 提示词要求「一份 digest，而不是每条回报一条回复」。
4. **回报格式与视觉**：现在 `Inject{display:true}` 发 `PeerUserMessage`，面板走 `receive_live_input` 渲染成 user 消息（`panel.rs:3003`），历史里也是 user 消息。阶段 1 沿用（文本带 `[project "X" result|question|blocked]` 前缀即可区分）；阶段 2 可考虑用 `pi.sendMessage({customType:"copie-project-report"})` 或新 `ApiEvent` 渲染成独立卡片（不改 pi 会话格式）。
5. **持久化与去重**：`push_pending` 已落盘（`~/.copie/subagents/pending-*.json`），保留；消息加 `msg_id` 去重，避免 `start_resume` 重试时重复投递。
6. **项目总管的问题与用户直答**：项目总管 `subagent_report(kind="question"|"blocked", message, needs_user?, options?, recommendation?)` → Bridge 置项目 `waiting_agent`（等 Personal 处理）并生成/复用 `question_id`；Personal 按 6.4 结合交流历史/记忆/专业判断评估，能确定符合用户意图就 `project_answer` 代答；不确定则先向项目总管澄清，仍不确定或命中硬规则才 `ask_user` 汇总上报并把项目置 `waiting_user`。若项目总管在自己会话直接向用户提问（通道 B），同时通知 Personal，用户在项目会话回答后项目继续并在结算 `result` 中带上答案，Personal 关闭 `question_id` 并写回记忆。Personal 不再「只转达不代答」。
7. **用户可见性**：Personal Agent transcript 显示回报；项目总管 / worker 在各自项目组内可点开看完整对话（Personal 行不挂子行）；项目注册表的 `last_summary` 供总览卡片（阶段 2）使用。

### 5.5 侧栏与视觉方案（v16 定稿：Personal 独立置顶、项目各自成组、Agent 项目/角色配色）

**定稿规则（产品负责人 v16）**：
- **Personal Agent 是独立会话/独立项目**：显示在左侧会话栏区域**顶部，单独一行（置顶）**；它下面**不显示任何子会话**（不挂项目总管、不挂 worker）；不归入任何项目组，不随切换目录移动。
- **Personal 派发的每个项目总管 Agent 都算一个独立项目**：各自有独立的项目文件夹/项目根、独立项目组；左侧会话栏**按项目分组/按项目名称排列**（基本沿用现有项目文件夹布局），每个项目管好自己的会话；项目会话归各自项目组，**不归 Personal 组**。
- **项目总管会话**：独立项目组内的 root 会话（项目名作标题），用角色颜色标记；项目总管自己派发的不同功能 worker 用不同颜色/底纹，嵌套在项目总管下方（用缩进/间距，**不用左侧竖线、树轨或装饰性状态点**）。
- **视觉区分**：Personal 派发的项目总管所创建的项目（`ProjectRecord.origin=agent`）项目标题/组头底纹与用户手动创建项目（`origin=user`）不同，让人一眼看出 Agent 创建 vs 用户创建；项目总管/worker 用「标题文字色 + 低饱和底纹 + 文字 pill」区分角色与功能，不靠单一颜色、不违反 AGENTS.md 视觉规则（无装饰状态点、无左侧竖线/树轨、pill 圆角、避免盒中盒）。

#### 5.5.1 配色/底纹规则（语义 token；下表 hex 为浅色/深色回退示例，实际取主题 token 派生）

| 对象 | 结构与标识 | 底纹（低饱和，alpha 约 5–10%） | 标题/文字色（浅色/深色） | pill/说明 |
|---|---|---|---|---|
| **Personal Agent** | 侧栏顶部独立置顶行；**无子行**；不进项目组 | `accent_personal_bg`（浅 `#EEF2FF` / 深 `#1E1B33`） | `accent_personal`（`#4338CA` / `#C7D2FE`） | 小号文字 pill「Personal」；不做装饰点/左竖线 |
| **用户手动创建项目组** | 现有项目分组/标题布局；`origin=user` | 现有默认 surface/透明 | 默认标题文字色 | 无 Agent 标识；项目总管/worker 仍按角色/功能上色 |
| **Agent 创建项目组**（Personal 派发的项目总管创建） | 独立项目组；`origin=agent`；组头/项目标题行明显不同 | `accent_agent_bg`（`#F1EEFF` / `#241F3A`） | `accent_agent`（`#6D4FD8` / `#B9A6FF`） | pill「Agent 创建」；与用户项目一眼区分 |
| **项目总管会话** | 所属项目组 root 行（不是 Personal 子行） | `accent_lead_bg`（`#EEF2FF` / `#1E2540`） | `accent_lead`（`#4F46E5` / `#A5B4FC`） | pill「项目总管」；标题=项目名 |
| **Worker：开发/实现**（`dev`） | 缩进嵌套在项目总管下（可折叠） | blue 5–6%（`#EFF6FF` / `#14233A`） | `#2563EB` / `#93C5FD` | pill「开发」 |
| **Worker：验证/测试**（`verify`） | 同上 | green 5–6%（`#ECFDF5` / `#102A22`） | `#0F9D76` / `#6EE7B7` | pill「验证/测试」 |
| **Worker：调研/分析**（`research`） | 同上 | amber 5–6%（`#FFF7ED` / `#2A2114`） | `#B45309` / `#FCD34D` | pill「调研/分析」 |
| **Worker：审查/复核**（`review`） | 同上 | rose 5–6%（`#FFF1F2` / `#2A161B`） | `#BE123C` / `#FDA4AF` | pill「审查/复核」 |
| **Worker：文档/其他**（`docs`/`general`） | 同上 | slate 5–6%（`#F1F5F9` / `#1A2230`） | `#475569` / `#CBD5E1` | pill「文档」/「通用」 |

- **主题/可访问性**：颜色从主题语义 token 派生（如 `theme.accent` 混合 surface 生成 5–10% 底纹），不硬编码在组件；深/浅主题分别校验对比度（标题文字≥WCAG AA）；不能只靠颜色区分——每个角色/功能都带文字 pill；状态（running/idle/blocked）仍用现有文字/状态映射，不与角色色混用；颜色可配置/可关闭 Agent 底纹（无障碍/低饱和偏好）。
- **同功能多 worker**：同一 `worker_function` 用同色系，靠标题/`agent_label` 与 pill 文字区分；不同功能用不同色系/底纹（上表）。
- **层级**：Personal 行独立；项目组头（项目标题）→ 项目总管行（root）→ worker 行缩进（无左侧竖线/树轨）；折叠时只显示项目总管行。

#### 5.5.2 与现有侧栏项目分组逻辑的衔接

- **分组**：沿用 `sidebar_projects.rs` 按规范化项目根/项目名分组（git root/cwd）；项目总管会话的 `row.project` 用**自己项目根**（不再跟随 Personal cwd）；Personal 行单独置顶（`role=personal` 排序键），不放入 `Other`/任何项目组；旧 Personal 会话保留在历史、不置顶、不挂子行。
- **渲染**：`sidebar_swarm::groups` 不再把 `role=project` 嵌套到 Personal 下（Personal 行过滤所有子行）；`role=project` 作为自己项目组的 root 行；worker 仍按 `parent_session_id` 嵌套在项目总管下；`workspace.rs` `render_sidebar` 先渲染置顶 Personal 行，再渲染项目组（组头/标题按 `ProjectRecord.origin` 上色；会话行按 `role`/`worker_function` 上色）；`sort_sidebar_sessions` 保持 Personal 最前、项目组沿用现有排序、worker 跟随项目总管。
- **元数据**：`ProjectRecord` 增加 `origin: user|agent`（由 Personal/项目总管 `project_create` 创建的为 `agent`，用户手动创建为 `user`；旧记录迁移默认 `user`；复用已有用户项目保持 `user`）、`created_by_session_id?`、`agent_session_id`；`SubagentRecord` 增加 `worker_function: dev|verify|research|review|docs|general`（默认 `general`）；`SessionInfo`/`SessionMeta` 透出 `role`/`project_id`/`project_origin`/`worker_function` 供侧栏渲染。
- **控制归属不变**：`SubagentRecord.parent_session_id` / `ProjectRecord.agent_session_id` 仍用于 `deliver_to_parent`、`require_child_of`、并发/回收/预算与 `project_dispatch` 路由；**仅侧栏渲染与 `parent_session_id` 的嵌套解耦**（项目总管不在 Personal 下显示，但归属/回报仍指向 Personal）；Personal 切目录重挂只更新控制元数据，不改变项目组显示。
- **切换目录**：Personal 行始终置顶独立，不随 cwd 移入项目组；`project_create` 默认路径仍按 Personal 当前 cwd 生成；项目总管/worker 的 cwd 与项目组不变。
- **启动/打开**：启动打开固定 Personal 会话（置顶行）；点开项目组里的项目总管/worker 行查看/插话；Personal transcript 仍显示项目清单/回报摘要；阶段 2 可加总览卡片（`panel_orchestration` 思路）。
- **验证/截图**：GPUI 测试/截图 fixture 覆盖：Personal 置顶且无子行；Agent 项目组底纹/pill 与用户项目不同；项目总管行颜色/pill；5 类 worker 颜色/底纹/pill；项目总管在各自项目组而非 Personal 组；切目录后 Personal 不动、项目组不变；折叠/展开/点击打开正常。

### 5.6 权限 / 成本控制

- **工具权限**：Personal Agent 用 `pi.setActiveTools` 禁用写/执行类工具（`bash`/`edit`/`write`，可选保留 `read`/`grep`/`ls`），只留路由/项目/记忆/问答工具；**项目总管是管理角色：禁用 `edit`/`write` 与实现类命令，只留只读/验收检查（测试/构建/lint/状态查询；可配置进一步收紧为只读，重型验证交 verifier worker）+ `subagent`/`swarm` 管理 + `subagent_report` + 项目工具**；worker 按 `worker_function` 收窄（dev 完整编码工具；verify 只读+测试/构建；review/research 只读；docs 按 brief 写文档）。所有角色通过 `pi.setActiveTools` + Bridge 工具校验硬执行，提示词只是辅助（6.11）。
- **并发上限**（必须调整，否则 5 个项目就撞线）：
  - 现有：每父 4 / 全局 6（`subagents.rs:35-36`），且 `idle`/`blocked` 计入活跃。
  - 建议按角色拆分并改活跃判定（只把 `running`/`starting` 计入，或按父角色给不同配额）：
    - Personal Agent → 活跃项目总管：默认 8（可配置，需求是 3~5 个项目）；
    - 项目总管 → 活跃 worker：默认 **3**，可配 **1..=4**（硬上限 4；`swarm` 单批 ≤4 但受此上限约束）；
    - 全局活跃 worker：默认 8~12（可配置）。
  - `SWARM_MAX_TASKS = 4` 保持不变；worker 数决策规则见 6.10。
- **成本**（**token 含 Agent 间通信是硬约束**，完整规则/派发界限见 6.10）：
  - 模型分层（v21）：`[agents]` 支持按层级绑定 `personal_model`/`project_model`/`worker_model`（空值默认继承同一个当前模型，单模型用户无需配置）；Personal 可用较强模型做路由/汇总，项目总管/worker 可按成本选择模型；同一层级的具体任务仍可通过 Bridge `model` 参数覆盖。Bridge 在新会话/恢复/目录切换与运行中下一回合应用，只接受已启用且已配置的模型，失效时回退当前模型。
  - 空闲回收：worker 与项目总管 30 分钟无活动回收（现有）；项目总管被回收后下次 `project_dispatch` 会 `start_resume`，会话历史保留（按需存在，见 6.9）。
  - 上下文体积：Personal Agent 只拿项目清单 + 摘要 + 记忆上限，不拿项目细节；进度回报合并/节流；消息只带结论 + 指针。
  - **效率 × 成本（v12 总则，见 6.10）**：质量/验收/安全优先，但不为低价值步骤烧 token；MVP 先用结构硬上限 + 角色提示词规则；阶段 2 做每任务/项目/全局 token 计数与 soft 80%/hard 100% 预算（超限压缩/降级/停自动动作/升级）；阶段 3 做自动降速与模型分级策略。
- **确认门槛**：
  - 新建项目：**允许自动创建目录**（拍板 3；`project_create` 缺省 root 时按 `<personal cwd>/<slug>` 创建；显式 root 不存在也可创建；已存在非空目录直接登记；已登记则幂等）。Personal Agent 应在回复里告知用户新建了哪个目录；后续可加「新建项目需确认」开关。
  - 删除/归档项目：显式确认；归档只改注册表，不删会话文件。
- **项目边界**：项目总管以项目根为 cwd 启动；pi 仍可通过绝对路径越界，阶段 2 可在扩展 `tool_call` 里对 `write`/`edit` 的路径做项目根校验（可选加固，默认只提示）。
- **隐私**：注册表/记忆不存密钥（记忆写入时提示拒绝）；项目之间不直接通信，跨项目只经 Personal Agent 转发；沿用现有 provider/模型配置。

### 5.7 失败与重试

现有基础：子会话崩溃 `binding.deliver_report("crashed", reason)`；abort 有收敛超时 + 强杀；`reset_stale_running` 启动时清理僵尸 running；pending 持久化。

需要补：

- **项目总管启动失败**（cwd 不存在、pi 启动失败、`new_session` 超时）：`project_create` 返回错误并清理注册表条目（或标记 `status=failed`）；Personal Agent 告知用户或重试。
- **项目总管回合失败**（模型错误/重试耗尽）：`agent_settled` 时 `last_error` 存在 → 自动回报 `error`；注册表 `status=failed`；Personal Agent 汇总为「需要你处理」。
- **worker 失败/超时**：项目总管收到 `error` 报告后决定重派（建议限 1~2 次，由提示词约束，不在 Bridge 自动无限重试）；worker 卡住用 `subagent_abort`。
- **阻塞/提问**：项目总管 `subagent_report(kind=question|blocked, needs_user?, options?, recommendation?)` → Bridge 置项目 `waiting_agent` 并回报 Personal Agent；Personal 按 6.4 处理（自查/代答/`project_clarify` 澄清/`ask_user` 上报用户）；只有真正上报用户或用户直连项目会话时才置 `waiting_user`。澄清轮次/超时/每回合处理数见 6.4.5/6.4.9；同一 `question_id` 不重复提问、不重复唤醒。
- **投递失败/父会话被回收**：pending 兜底 + 补投（5.4 第 2 点）；消息 id 去重。
- **项目总管会话丢失/文件被删**：注册表记录 `agent_session_file`；`start_resume` 找不到时标记 `status=failed/needs_attention`，可重建项目总管会话（保留项目注册表条目与项目名/根）。
- **并发写冲突**：同项目内项目总管与 worker 共享 cwd，自动进入并行代理方案的文件触达 peer 组，互相提示（见 5.8）。

### 5.8 与 `docs/parallel-agents-research.md` 的衔接

| 并行代理方案 | 本方案如何复用 / 兼容 |
|---|---|
| `pi_backend/coordination.rs` 的 `ProjectSessions`（按规范化项目根分桶的活跃会话） | 直接复用：项目总管与它的 worker cwd 同项目根 → 自动成为同组 peer；Personal Agent 若 cwd 在 home 不参与项目文件协调 |
| canonical project root（git toplevel / Windows 规范化） | 项目注册表的 `root` 用同一函数，避免两套「项目根」定义 |
| 扩展 `tool_call` / `tool_result` 上报 | 同处 `copie-subagents.js`；按 `COPIE_AGENT_ROLE` 分支，不改变现有上报语义；`syncTools` 的角色分支与并行方案的 `before_agent_start` 段互不干扰 |
| 文件冲突通知走 `Inject steer` / `push_pending` | 本方案的回报/派活也用同一通道；pending 消费点与唤醒策略改动要同时照顾两种消息 |
| 阶段顺序 | 并行代理阶段 1 的 `coordination.rs` 与本方案阶段 1 可以同一迭代落地；至少先抽出共享的 canonical root + 运行态项目根索引，再叠项目注册表 |
| 不搬 jcode daemon / swarm-core | 本方案同样不引入；全部在 Bridge 进程内 + 现有 pi 扩展 |

### 5.9 Personal Agent 会话目录：默认家目录 + 可切换

**默认**：家目录（`sessions::home_dir()`；Windows 为 `%USERPROFILE%`）。Personal Agent 不绑定任何项目根，项目根只由项目注册表决定。

**为什么要切换**：用户可能希望 Personal Agent 的默认目录/只读文件浏览/相对路径基准换到某个工作区（例如 `~/work`）。**注意（v16）**：Personal 行始终独立置顶，不归入任何项目分组、不随 cwd 移动。

**pi 的限制与可用原语**：pi 文档明确「会话记录创建时的工作目录且永不改变」（`sessions.md`），没有改 cwd 的 API；但它提供 **`--fork <path|id>`：把指定会话 fork 成一个位于当前目录的新会话（新 id、保留历史）**（`cli.md`）。这是 pi 官方支持的「换目录」方式。

**推荐做法：fork 到新目录 + 迁移 Personal 身份（不改写任何 pi 会话文件）**

1. UI 入口（两处，复用现有文件夹选择器 `render_folder_picker` / `confirm_folder_picker`）：
   - 侧栏 Personal Agent 行 hover 动作区新增「更改目录」按钮（与现有 pin/close 按钮同一排，仅 `role=personal` 行显示）；或行副标题显示 cwd 并可点击。
   - Personal Agent 面板头部的目录徽标（显示当前 cwd）点击 → 同一选择器。
   - 选择器进入 `relocate_personal` 模式，确认前提示：新目录路径；若该目录属于某已注册项目根，提示「该目录是项目 X 的根目录，Personal Agent 仍独立于项目 X」；若 Personal 正在 streaming，提示「将中断当前回合」或等 idle 再切（建议等 idle / 用户确认）。
2. UI 发 `Command::RelocatePersonal { working_dir, request_id? }`（走 `Command` 与现有 `CreateSession` 一致）。
3. Bridge 执行：
   - 校验目录存在；若等于当前 cwd 直接返回。
   - `PiRpc::spawn_with` 增加 `fork: Option<PathBuf>` 选项：以新目录为 `current_dir`，参数 `--fork <旧 session 文件>`，不带 `--session`；扩展/角色环境变量照常（`COPIE_AGENT_ROLE=personal`），`--name "Personal Agent"` 或 `set_session_name`。
   - 拿到新会话 id/file 后：停止旧 Personal worker（`Stop`，面板 Unwatch 旧 id）；更新 `~/.copie/personal.json`（新 session_id/file/cwd，旧 id 进 `previous_session_ids`）。
   - **重挂项目总管（仅控制归属）**：`SubagentStore::reparent_children(old_personal_id, new_personal_id)` 更新所有 `SubagentRecord.parent_session_id`（项目总管归属上仍是 Personal 的直接子会话，用于回报/预算/回收）；侧栏项目组显示不变（v16 渲染与嵌套解耦）；`SubagentRecord` 是嵌套/回报/`require_child_of` 的来源（见 5.2 的 `SessionMeta::info` 优先级调整），所以无需改写项目总管的 pi 会话文件。
   - **迁移 pending**：`SubagentStore::move_pending(old_id, new_id)`，避免切换窗口丢回报。
   - 旧 Personal 会话**保留在侧栏历史中，不隐藏**（拍板 1）；可改名 `Personal Agent (previous)` 并取消置顶/角色标记，不删除、不改写；长期记忆（5.10）在新会话里继续生效。
   - 返回 `Update::PersonalRelocated { session: SessionInfo, previous_session_id }`；UI 用新会话替换当前 Personal 面板（类似草稿升级），保持打开状态。
4. 若 `--fork` 在当前 pi 版本/rpc 模式不可用：降级为「在目标目录新建 Personal 会话 + 把旧会话最后一条助手摘要作为 handoff 首条消息」；项目总管重挂与 pending 迁移不变。**不推荐**直接改写 pi JSONL 头部 `cwd`（违反 pi「cwd 永不改变」的约定，且会话内系统消息仍带旧 cwd，风险高）。

**切换后项目注册表 / 路由怎么跟着变**

- **项目注册表不动**：`ProjectRecord.root` 是绝对路径 + canonical root，与 Personal cwd 无关；`project_id`、项目总管会话、`last_summary` 全部保留。这正是把项目知识放在注册表而不是 Personal 对话里的好处：fork 出来的新 Personal 会话即使不带旧对话，也能从注册表拿到全部项目与摘要。
- **路由不动**：`project_dispatch`/`project_answer`/`project_status` 只认 `project_id`；新 Personal 会话的系统提示（`copie_projects` 段）会注入同样的项目清单 + 新的当前 cwd。
- **会变的只有相对路径与展示**：
  - `project_create` 的**相对** `root` 以 Personal 当前 cwd 为基准解析；Personal Agent 建议新项目默认路径时用 `<personal cwd>/<slug>`（允许自动创建，拍板 3；已在回复中告知用户）。
  - Personal 会话的 `working_dir` 变了 → Personal 行仍置顶独立、不移动、不归入任何项目组；项目总管/worker 仍归各自项目组（侧栏不随 cwd 重新嵌套）； project 归组，现有行为）。这是预期行为，确认框里说明。
  - Personal Agent 的只读工具（若启用 `read`/`grep`/`ls`）以新 cwd 为基准；写工具始终禁用。
  - 并行代理协调（v20 更新）：`role=personal` 现在保留普通写/执行工具；若并行协调实现存在，应按普通 peer 组处理（或至少在其实际写文件时参与冲突检测），不再假设它没有写工具。
- **不改的东西**：项目根、项目总管 cwd、worker cwd、项目会话文件、并行代理的 coordination 分桶。

### 5.10 Personal Agent 长期记忆系统（跨会话 / 跨目录）

> 展开版（Alma/Muse 调研、存储布局、写入/检索/注入预算、多 Agent 隔离矩阵、**项目级记忆隔离（第 4 节）**、**项目记忆→全局记忆提炼/晋升（第 5 节）**、成本与分阶段）见 **`docs/personal-agent-memory.md`**；本节保留架构级摘要（以展开版为准）。

Personal 是长期会话（切目录、fork、重启、旧会话保留），只靠当前会话上下文会在压缩后丢失细节。记忆系统的目标：**把「跨会话仍然成立的事实」从会话上下文里剥离出来，持久、可检索、按需注入**，并与 Personal Agent 的能力（路由、项目注册表、压缩）结合。

**四层存储（详细见 `docs/personal-agent-memory.md` 3.2/3.3）**

| 层 | 位置 | 内容 | 谁用 | 体积上限 |
|---|---|---|---|---|
| L0 工作记忆（会话） | `~/.copie/memory/sessions/<id>/`（Personal）或 `projects/<project_id>/sessions/<id>/`（项目总管） | 压缩摘要、`active-work.md` 台账、`compaction-archive/` | 会话自身；项目总管落在项目子树内 | 归档不进上下文 |
| L1 核心长期（global） | `~/.copie/memory/MEMORY.md`、`USER.md`、`RULES.md`（人工可编辑 Markdown） | 跨项目规则/长期决定/项目索引（MEMORY）；用户偏好/工作习惯（USER）；晋升的高置信偏好/规则 | Personal 每回合注入；项目总管注入 USER 子集 | MEMORY ≤1.5k tokens、USER ≤0.8k |
| L2 主题档案 | `~/.copie/memory/topics/*.md`、`playbooks/*.md`、`projects/<project_id>/{MEMORY.md,topics/*.md}` | 项目/领域明细：架构、决策、接口、部署、教训、未完成项；全局经验 `topics/lessons.md` 与模式 `playbooks/<slug>.md`；`## ` 小节组织 | 不自动注入；`memory_search`/`memory_read` 按需；项目总管注入 own project MEMORY ≤1k | 单次读取 ≤1.5k tokens |
| L3 日志与归档 | `~/.copie/memory/daily/`、`projects/<id>/{daily/,sessions/<sid>/,archive/}`、`promotion/`、各 scope `index.json` | 每日新结论+路径；项目会话台账/摘要/原文；项目归档沉淀；晋升候选/审计；独立索引桶 | 默认不注入；检索/回看/恢复/归档/审阅用 | 归档不进上下文；单项目 ≤200 条（软） |

- `scope`：`global`（用户级）| `project:<project_id>`（项目级，只给该项目总管注入）| `session:<id>`（会话级，归档检索）。**项目记忆独立子树**：`~/.copie/memory/projects/<project_id>/{MEMORY.md,topics/,daily/,sessions/,archive/,index.json}`；项目总管会话记忆也在该子树内；每个 scope 独立 `index.json`，检索只加载调用者允许 scope 的索引；记忆默认拒绝跨项目读写（Bridge 绑定 caller + canonicalize 路径 + `E_SCOPE_DENIED`），详见 `docs/personal-agent-memory.md` 第 4 节。
- **跨项目执行/记忆访问软边界（v10/v11，memory 4.5）**：默认项目总管在 own project root/scope；有明确指令授权（Personal `project_dispatch` 的 `involved_projects/allowed_roots/ops`；用户直接指令/确认）时可跨项目目录执行并审计；无授权返回 `E_SCOPE_AUTH_REQUIRED` + 可操作提示；grant 存 `~/.copie/grants/cross_project.json`，审计写 `~/.copie/audit/cross_project.jsonl`；**授权有效期（v11）**：默认 `expiry_mode=task`（任务结束/settle/result/取消/会话结束失效），用户可选 `once`/`session`/`long_term`（长期仅用户显式）；时间兜底默认 24h 空闲超时 + 7d 最长寿命（可配，活跃长任务不会 2h 中断）；不再默认 2h TTL；授权时可只读目标项目相关记忆（默认 MEMORY/topics/archive 摘要，不含 sessions/daily）、永远不能写对方项目记忆、不把对方记忆复制进己方；`ProjectLink`（阶段 2）只授予记忆只读、不授予执行；不做硬性物理隔离/死板路径限制，也不完全放开。
- **主键**：`project_id` 来自项目注册表并与 canonical root 唯一映射（同 root 幂等同一项目）；项目根移动/重命名不改记忆目录；孤儿目录只读保留；项目归档只读、删除确认且 `project_id` 不复用；**跨项目共享默认 a+b（项目隔离 + global 只读共享偏好/规范；跨项目结论由 Personal 转发并写入目标项目，带 `source_project`），明确依赖阶段 2 升 c（只读 `ProjectLink`），3+ 强关联项目阶段 3 再考虑 d（项目组），同一仓库直接合并为一个项目（选项对比与推荐见 `docs/personal-agent-memory.md` 4.4.1）**。
- **Markdown 为事实来源**：用户可直接编辑；索引可随时重建；不用数据库、不默认 embedding。
- **提炼/晋升（v9，详见 `docs/personal-agent-memory.md` 第 5 节）**：项目总管写项目记忆时可标 `kind=lesson|pattern|rule` + `promote_hint=true`（或项目归档摘要「可晋升候选」小节），Bridge 生成候选（零额外 LLM）；Personal 汇总候选（`memory_candidates`）→ 用户确认/编辑/驳回 → `memory_promote` 写入 global（`USER/MEMORY/RULES/topics/lessons`；阶段 2 加 `playbooks/<slug>.md`），带 `source_projects`/证据/置信度/有效期元数据；同 key 去重合并/冲突审阅；用户明确「所有项目都这样」的全局偏好走 Tier A 快速通道直写（记录原话证据）；项目总管无 global 写权；自动晋升默认关（阶段 2 可选、严格门槛、probation）；可 `memory_feedback`/`memory_demote`/`memory_forget`/过期/`supersedes`；晋升前备份 + 审计；L1 满溢 topics + 指针。
- **不进记忆的东西**：项目名称/根/状态/最近摘要（在项目注册表里，已每回合注入 `copie_projects`）；会话内临时步骤/工具输出/文件内容（在会话文件里）；密钥/凭据（禁止写入）。
- 存储位置在 `~/.copie/memory/`，与 cwd、session id 无关 → **切目录/fork/重启后记忆连续**；旧 Personal 会话保留可查，但记忆不依赖它。

**写入（怎么存）**
- 显式工具（Personal 激活；项目总管仅可写 own `project:<id>`）：`memory_save(text, scope?, topic?, title?, tags?, importance?, pinned?, kind?, promote_hint?)`、`memory_update(id, ...)`、`memory_forget(id)`、`memory_search`、`memory_read`、`memory_candidates`、`memory_promote`、`memory_reject`、`memory_feedback`、`memory_demote`；经 Bridge control RPC，Bridge 是唯一写者（文件锁 + 原子写 + mtime 缓存）；写入/读取均按调用者 scope 校验（Personal 默认 global；项目总管默认且只能 own project + 只读 global，**有跨项目执行 grant 时可带 `grant_id` 只读目标项目相关记忆**；worker 不可写）；晋升工具仅 Personal 可用（项目总管只能 `promote_hint` 生成候选，不能读队列/不能 promote/写 global）；跨项目执行/文件访问由 grant 策略控制（见 6.7/6.8 与 memory 4.5），不走记忆工具。
- 自动捕获（零额外 LLM）：
  - `session_before_compact`：把 `preparation.messagesToSummarize` / `turnPrefixMessages` 原文归档到**所属 scope**的 `compaction-archive/<seq>-<ts>.md`（Personal：`sessions/<id>/...`；项目总管：`projects/<project_id>/sessions/<id>/...`；Alma 风格，可 grep/read）；
  - `session_compact`：把 `event.compactionEntry.summary` 写入同目录 `active-work.md` + `summary.md` + 一条 `scope=session` 索引条目；
  - 用户回答 `ask_user` 问题/纠正代答/做出长期决定后，提示词要求 Personal 立即 `memory_save(scope=global|project, importance=2|3)`（`type=preference|decision|rule`、`key`、`applies_to`、`source=question_id`，见 6.4.8）：跨项目偏好/规则写 global，项目决定写对应项目 scope；用户明确「所有项目都这样」的全局偏好走 Tier A 直写 global（带原话证据），否则写项目/候选；
  - 项目总管在项目记忆里标 `kind=lesson|pattern|rule` + `promote_hint=true`，或 `project_archive` 摘要含「可晋升候选」小节 → Bridge 自动生成候选（不写 global）；
  - 阶段 2 可选：条目超阈值/用户触发时做一次带预算的整理（项目内合并重复、清理低价值），默认关；**不自动跨 scope 合并/提升**（项目总管建议 global 规则 → 候选 → Personal 汇总审阅 → 用户确认后 `memory_promote` 写 global，带 `source_projects`/证据/置信度；见第 5 节）。
- 写入门槛（提示词）：只记「下次还会用到且上下文里不会再有的」：偏好/约束/决策/长期项目约定；不记寒暄、不记临时状态；单条 ≤400 字、每回合 ≤5 次写入。

**检索（怎么查）**
- MVP：本地关键词/BM25（纯 Rust，无网络、无嵌入）：`score = 关键词/标题命中 * 2 + tag 匹配 + importance + 时间衰减(recency) + pinned + scope 匹配`；阈值过滤，取 top-k；**只加载调用者允许 scope 的独立索引桶**（不先全库搜再后过滤）；scope 校验在 Bridge（不信任工具参数）。
- 自动召回：`before_agent_start` 时若本次是用户消息（`event.messageType == "user"`，取 `event.prompt`），用 query 检索 `global`（Personal）或 own `project:<id>`（项目总管）top-3，总长 ≤ 800 tokens；无命中不注入（保持 prompt 前缀稳定）。
- 主动检索：Personal 默认 `scope="global"`，可显式 `project:<id>`/`all`（跨项目协调，结果按项目标注，不自动注入）；`memory_read(file, heading?)` 定点读（单次 ≤1.5k tokens，路径 canonicalize 必须在该 scope 根内）；`memory_search(scope="archive")` 只查自己的会话归档；全局 `topics/lessons.md` 与 `playbooks/*.md` 同样索引可搜（返回 kind/confidence/status/source_projects；deprecated/superseded 默认过滤）；项目总管默认且只能搜 own `project:<id>`，可选只读 `global`（用户偏好/规则/经验/playbook）；**有跨项目执行 grant 时可带 `grant_id` 只读目标项目相关记忆**（默认 MEMORY/topics/archive 摘要，按 `memory_topics` allowlist，不含 sessions/daily；不写对方、不复制）；worker 无工具。阶段 2：有有效 `ProjectLink` 时只读链接项目的 `visibility=shared` topic/条目（见 memory 文档 4.4）。
- 阶段 3 可选：本地 embedding / 小模型重排（要花 token，默认关）。

**注入（怎么进上下文）**
- Personal 每回合 `before_agent_start` 注入动态 section `copie_memory`：`MEMORY.md`（≤1.5k）+ `USER.md`（≤0.8k）+ `active-work` 台账指针（≤0.5k）+ 自动召回 top-3（≤0.8k，**阶段 2**；MVP 先不启用）+ 索引提示（≤0.2k）；硬上限 3.5k，超出按优先级裁剪。
- 项目总管启动/resume 时注入项目 `MEMORY.md`（≤1k）+ 全局 `USER.md` 子集（≤0.5k）+ 项目台账指针（≤0.3k）；**worker 不注入长期记忆**（只给任务 brief），避免上下文膨胀。
- 记忆条目带 id 与来源会话，便于追溯；不重复注册表/任务板已有的内容。

**与压缩/切目录/项目的关系**
- 压缩：`session_before_compact` 原文归档 + `session_compact` 写 active-work/summary/索引；下一回合重新注入 core/USER/台账指针/项目清单；即使多次压缩，最早的决定仍可通过 `memory_search(scope="archive")` 找回（见 5.11）。
- 切目录：fork 出的新 Personal 会话启动即加载 core + USER + 注册表 + 可检索旧条目；旧会话保留不隐藏（拍板 1）。
- 项目：项目注册表是项目事实的黑板；记忆只存「注册表里没有的、跨项目/跨时间的用户偏好与决策」；**项目记忆默认位置 `~/.copie/memory/projects/<project_id>/`（含 MEMORY/topics/daily/sessions/archive/index）**，项目 A 不注入/不可被 B 检索；global 仅 Personal 可写；跨项目共享默认 a+b（项目隔离 + global 只读共享偏好/规范；结论由 Personal 转发写入目标项目，带 `source_project`），阶段 2 才做只读 `ProjectLink`，阶段 3 可选项目组（选项对比与推荐见 memory 文档 4.4.1）；项目归档生成 `archive/` 只读、删除二次确认且 id 不复用；全局提升走第 5 节候选→确认流程（Tier A 仅显式用户全局偏好直写；自动晋升默认关；可降级/撤销/过期）。**跨项目执行/目录访问是软边界（memory 4.5）**：不是硬性物理隔离/死板路径限制；有 Personal dispatch/用户指令/确认授权时可跨项目目录执行并审计；授权执行时目标项目记忆只读（默认 MEMORY/topics/archive 摘要，不含 sessions/daily）、不写对方、不复制到己方；跨项目结论由 Personal 汇总/转发。
- 隐私/控制：记忆文件用户可直接查看/编辑/删除；阶段 2 设置里可查看条目数与清空；敏感信息（密钥/令牌）写入时提示拒绝，不存。

**业界参考（无网络，基于公开知识）**：MemGPT/Letta 的 core/archival/recall 分层与共享 block、Mem0 的抽取/更新/去重与 scope id、Zep 的 `group_id` 分区与时序有效性、Claude Code/Codex 的层级规则文件、OpenHands 的 repo/用户 microagent、向量库 namespace/tenant 分桶、Alma 的 `MEMORY.md` + `topics/` + `compaction-archive/` + `active-work.md`/thread 隔离；**提炼/晋升**参考 Generative Agents 的 reflection、Reflexion/ExpeL 的经验教训提炼、Mem0 的 update/consolidate、Letta sleep-time 整理、LangMem 的 semantic/episodic/procedural 三类、Voyager/Claude Skills 的可复用 playbook、ChatGPT/Cursor 记忆的候选/查看/删除——本方案取其「薄核心 + 主题档案按需读 + 压缩归档 + 台账 + 默认私有/显式共享 + 物理分桶 + 强制过滤 + 候选/去重/时效/可逆」；不取每回合自动 LLM 抽取/后台常驻反思 agent/图数据库；**Muse（缪斯）因网络不可用未能核实其具体实现**（见 memory 文档 1.4，不冒充事实）。用本地文件 + 轻量检索实现，不引入额外服务/嵌入依赖（阶段 3 可选）；详见 `docs/personal-agent-memory.md` 第 1、2、4、5 节。

### 5.11 上下文自动压缩策略（Personal 强制启用）

> 展开版（阈值、保留内容、compaction-archive / active-work 台账、与记忆的联动）见 **`docs/personal-agent-memory.md`** 3.8 节。

**pi 现有机制（来自 pi 文档）**：pi 自带自动压缩——触发条件 `contextTokens > contextWindow - reserveTokens`（默认 `reserveTokens = 16384`），保留最近 `keepRecentTokens`（默认 20000）不压缩，旧消息按 user-message 边界摘要；配置在 pi `settings.json` 的 `compaction.{enabled,reserveTokens,keepRecentTokens,modelOverrides}`；扩展可在 `session_before_compact` 定制/取消，在 `session_compact` / `session_compact_failed` 观察；`ctx.compact({ customInstructions })` 可带指令。copie 的 `copie-subagents.js` 另有一层：`agent_settled` 时按 `copie-context.json` 的 `context_window` 检查，达到 `AUTO_COMPACT_PERCENT = 80%` 就 `ctx.compact()`（带防重入 `contextCompactionPending` + `lastContextCompactionTokens`）。

**强制策略**
- **Personal 必须启用自动压缩**（拍板 2）：pi `compaction.enabled = true` 且 copie 的 80% 检查开启；设置里不提供关闭 Personal 压缩的选项（只允许调阈值）。项目总管与 worker 同样默认开启。
- **阈值**：默认 `80%` 有效上下文窗口（与现有扩展一致；pi 自身的 `contextWindow - reserveTokens` 为兜底）；Personal 可选更保守 `75%`（可配 `[agents] compact_percent`，默认 80，Personal 推荐 75）。`reserveTokens` 取 `max(16384, 15% * window)`，`keepRecentTokens` 默认 20k（或 `min(20k, 10% * window)`，小窗口模型按比例降）。
- **触发时机**：只在 `agent_settled`（回合结束、空闲）由扩展触发；不在工具执行中；pi 自身在 `prepareNextTurn`/新用户 prompt 前/overflow 恢复也会触发，双保险。保留现有防重入（同一 token 数不重复触发）；`session_compact_failed` 不阻断会话，下一次再试并告知用户（`Compaction`/状态事件）。
- **保留什么（摘要指令，Personal 专用 `customInstructions` / `session_before_compact` 定制）**：
  - 必须保留：用户目标/偏好/约束；当前在办事项与等待项（哪个项目、等谁、等用户什么决定）；已做决策及理由；未解决问题；重要实体（项目 id/名称、路径、会话 id、文件）；最近明确承诺。
  - 明确丢弃/压缩：工具输出全文、文件内容、重复日志、已完成任务的细节（指向注册表/记忆/项目会话）。
  - 建议格式（Alma `active-work.md` 风格）：Original request / Goals / Decisions / In progress / Not done (priority) / Waiting on / Open questions / Hard facts (verbatim) / Pointers / First next action。
- **压缩归档与台账（Alma 联动，详见 `docs/personal-agent-memory.md` 3.8）**：
  - `session_before_compact`：把 `preparation.messagesToSummarize` + `turnPrefixMessages` 原文写入 `sessions/<id>/compaction-archive/<seq>-<ts>.md`（可 grep/read，零额外 LLM）；
  - `session_compact`：把摘要写入 `sessions/<id>/active-work.md`（下次压缩先读）+ `summary.md` + 一条 `scope=session` 索引条目；
  - 下一回合：`before_agent_start` 重新注入 core/USER/台账指针/项目清单，压缩后不丢长期事实。
- **与记忆的关系**：
  - 压缩是「会话内上下文管理」，记忆是「跨会话长期事实」；两者分工：长期事实（偏好/决策/约束）→ `memory_save` + `MEMORY.md`/`USER.md`；会话进展 → 压缩摘要/active-work；项目事实 → 注册表；被压缩掉的原文细节 → `compaction-archive/`（`memory_search(scope="archive")` 找回）。
  - 压缩前：提示词要求 Personal 在确认长期事实时立即 `memory_save`（不等压缩）；`session_before_compact` 可选把「未保存的关键点」提醒进摘要指令。
  - 压缩后：`session_compact` 把摘要存入 active-work/summary/索引（可检索）；下一回合 `before_agent_start` 重新注入 core/USER/项目清单。
  - 多次压缩：pi 会以上次 compaction 的 `firstKeptEntryId` 为界继续摘要；归档逐次保留原文，最早内容仍可检索。
- **成本**：压缩本身是一次 LLM 调用（输入=被压缩部分，输出摘要；pi 已禁用该次 prompt-cache write）；把 Personal 上下文控制在 ~15k 内则很少触发；若频繁触发（说明注入过多/未清理）先检查 memory/项目清单上限与 worker 回报是否过长。
- **UI**：现有 `Compaction` ApiEvent、`/compact` 与状态 `compacting` 已有；Personal 面板沿用；阶段 2 可显示记忆/压缩用量。

---

## 6. 多 Agent 通信与协调模型（灵活但可控）

核心原则：**约束结构与预算，不硬编码流程。** 谁该跟谁说话、消息长什么样、什么时候可以唤醒、超限怎么办，由 Bridge 的拓扑 + 投递策略管；具体先派谁、问谁、分几步做，由 Agent 自己用工具决定。这样既保留灵活性，又不会出现「一堆 Agent 互相寒暄」的消息风暴。

### 6.1 业界模式与取舍（网络不可用，基于公开知识）

| 模式 | 代表做法 | 本方案取/舍 |
|---|---|---|
| Orchestrator-worker / supervisor（层级） | Anthropic《Building effective agents》、LangGraph supervisor、CrewAI hierarchical、AutoGen group chat manager | **取**：树形监督，父派子、子只向父汇报；**舍**：自由群聊式全员广播 |
| A2A / Agent2Agent 任务模型 | Google A2A 协议（公开 2025）：agent card、task 状态机（submitted / working / input-required / completed / canceled / failed）、message 与 artifact 分离、流式/推送 | **取**：任务状态机（尤其 `input-required` 对应本项目「等用户/等父 Agent 回答」）、结果 artifact 与协调消息分离；**舍**：完整协议栈/独立服务，copie 用现有 loopback RPC + 会话即可 |
| Blackboard（黑板） | 共享工作区存部分结果，agent 读写黑板而非互发消息 | **取**：项目注册表 + 现有 `SwarmRecord` 任务板是事实来源；消息只带指针（push pointer, pull detail） |
| Event-driven / pub-sub | 事件通知 + 订阅，避免点对点风暴 | **取**：事件驱动、无轮询；按收件人合并/节流；**舍**：给每个 agent 开放任意主题订阅（层级已足够） |
| Actor model / supervision tree | 每 agent 一个 mailbox、串行处理、有界队列、父监督子 | **取**：每会话一个收件队列、有界/合并、父监督子（崩溃/超时回报父）；**舍**：Erlang 式重启策略（copie 用现有 `start_resume` + 注册表状态） |
| Speech acts / Contract Net | inform / request / propose / accept / refuse 等消息类型；招标-应标 | **取**：消息 `kind` 分类（task/answer/result/progress/question/blocked/notice）；**舍**：招标协商（成本高、场景不需要） |
| Alma lead / swarm 技能（本机） | lead 只规划/派线程/汇总；swarm 有 coordinator/worker、`@name` 才唤醒、阻塞冒泡、结束后一份 digest；「只发结果、问题、阻塞、决定，不要寒暄/确认」 | **取**：digest、mention-only 唤醒、禁止寒暄/确认、阻塞冒泡、3 分钟静默只提醒一次 |
| 上下文隔离 subagent（Claude Code Task 等） | 子任务独立上下文，只把结论带回 | **取**：worker 独立会话 + 结论回报；**舍**：无层级的扁平派生（本方案固定三层：Personal / 项目 / worker） |

### 6.2 拓扑与通道（a：谁和谁、什么通道、同步/异步）

**拓扑：树 + 中心，不是网状。** 默认只允许父子通信 + 用户通道；项目总管之间不直接私聊（要协调就经 Personal Agent 转发，一条消息过一层）；worker 只能和项目总管说话，不能直接找 Personal Agent 或用户。归属严格按 3.5/6.10：**Personal 只管它派出的项目总管，项目总管管自己的 worker**（拍板 5）。

```
           ┌──────────────┐   人类主通道（Personal 窗口）   ┌──────┐
           │ Personal     │◄──────────────────────────────►│ 用户 │
           │ Agent (root) │                                └──────┘
           └──────┬───────┘                                   ▲
     派活/回答/催办 │ ▲ 结果/进度/提问/阻塞（结论 + 指针）        │ 直接提问/回答（项目会话，可选）
                  ▼ │                                         │
           ┌──────────────┐   人类直连通道（项目会话可见）       │
           │ 项目总管    │─────────────────────────────────────┘
           └──────┬───────┘
      派活/催办 │ ▲ 结果/进度/提问（结论 + 指针）
                ▼ │
           ┌──────────────┐
           │ Worker       │   （不可再派生；不可直接找 Personal/用户）
           └──────────────┘

共享状态（黑板，非消息）：项目注册表 ProjectRecord、SwarmRecord/SwarmTask 任务板
```

| # | 通道 | 方向 | 机制（copie 现状 + 需加） | 同步/异步 | 触发 |
|---|---|---|---|---|---|
| 1 | 人类 ↔ Personal | 双向 | 现有 `Send`/`Inject`；Personal 的回复即回答；需要用户拍板时用 `ask_user` 输出结构化问题卡片（6.4.7），用户回答关联 `question_id` | 用户发消息是回合式；回报异步 | 用户随时；项目回报到达 |
| 2 | Personal → 项目（派活/回答/澄清/纠正） | 下行 | `project_dispatch` / `project_answer` / `project_clarify` → Bridge → 对项目会话 `Inject`（idle 起回合；忙则 `follow_up` 排队，紧急纠正用 `steer`） | **异步**，立即返回 accepted/queued | Personal 路由、回答、澄清问题时 |
| 3 | 项目 → Personal（结果/进度/提问/澄清回答/阻塞） | 上行 | `subagent_report`（显式）+ `agent_settled` 自动回报 → Bridge mailbox → 合并/节流/唤醒策略 → `Inject` 或 pending | **异步** | 回合结束、主动报告、阻塞、回答澄清 |
| 4 | 项目 ↔ 用户（直连，可选） | 双向 | 项目在自己的会话输出问题（真实会话，用户可点开看/回复）；同时 `subagent_report(kind="question", needs_user=true, question_id?)` 通知 Personal（Personal 仍先分析/可补充建议）；用户在该会话回复→项目继续，结算 `result` 带答案供 Personal 写记忆 | 回合式（项目结束当前回合，等新消息唤醒） | 用户正在项目会话/紧急；默认优先经 Personal（6.4.11） |
| 5 | Worker → 项目 | 上行 | 现有自动 settle 回报 + `subagent_report(kind=progress/question/blocked)`；`swarm_post` 写任务板 | **异步** | 回合结束、进度/阻塞 |
| 6 | 系统通知 | 单向 | 文件触达（并行代理）、状态变化、stall 提醒；一行、合并、不要求回复 | 异步 | 事件触发 |
| 7 | 黑板（状态） | 读写 | `project_status` / `subagent_status` 拉取；注册表 `last_summary`、`SwarmTask` 状态 | 按需拉取（pull） | Agent 需要细节时 |

**同步/异步规则**
- Agent 间一律异步：没有「阻塞等待另一个 Agent 回复」的工具；发完即结束本回合或继续自己的事。唯一的「等待」是提问方结束回合、停在 `blocked/waiting_user`，等一条新消息唤醒（不轮询、不 sleep）。
- 派活到忙的目标默认 `follow_up`（等它当前回合结束再处理），只有纠正/取消/紧急新信息才 `steer`（当前工具调用结束后注入，不打断工具）。
- 用户面对 Personal 的体验：Personal 派活后立刻告诉用户「已交给 X 项目」，不等结果；结果到达时再汇总（或唤醒后汇总）。

**消息模型（建议字段）**

```json
{
  "id": "msg-<seq>",
  "from_session": "...", "to_session": "...",
  "from_role": "personal | project | worker | user | system",
  "kind": "task | answer | result | progress | question | blocked | clarify | clarify_answer | notice",
  "project_id": "proj-...", "task_id": "task-2", "question_id": "q-...",
  "summary": "结论/问题正文（≤ 800 字，只写结论）",
  "needs_user": false,
  "clarify_round": 0,
  "basis": "memory:<id> | user_message:<session>:<msg> | conversation_context | inference | rule:<name> | coordination | project_decision",
  "options": [{"label": "A", "meaning": "...", "pros": "...", "cons": "...", "reversible": true}],
  "recommendation": "...",
  "refs": {"session_id": "...", "files": ["src/a.rs"], "board": "swarm-..."},
  "reply_to": "msg-...", "attempt": 1, "created_at_ms": 0
}
```
- 消息只放**结论 + 指针**；完整过程、diff、日志留在子会话里，父需要时用 `project_status(detail="full")`/打开会话看。
- `kind` 与状态机：`task`→项目 `working`；项目完成→`result`（`done`/`failed`）；需要信息→`question`/`blocked`→项目 `waiting_agent`（等 Personal 审核/代答/澄清）；Personal 向项目澄清→`clarify`（项目仍 `waiting_agent`），项目回答→`clarify_answer`；Personal 最终代答/用户答案→`answer`（项目回 `working`/`idle`）；`ask_user` 上报用户或用户直连项目会话时才→`waiting_user`；进度→`progress`（不改变终态）；系统→`notice`。沿用现有 `SubagentRecord.status` 并加 `waiting_agent`/`waiting_user`。
- **`needs_user` 语义（v4）**：项目总管的**建议标记**（「我认为这需要用户拍板」），不是命令，不会直接把项目置 `waiting_user`；由 Personal 审核后决定代答/澄清/上报（6.4）。
- 去重/幂等：`id` 去重，`reply_to` 关联问答，`question_id` 关联同一问题的处理链；同一 `(from, kind, summary hash)` 短窗口内只投一次。

### 6.3 何时升级给人（escalation policy）

**两层判定**：项目总管的问题先到 Personal；Personal 按 6.4.3 自查：先排除项目内决定与硬升级规则，再结合交流历史、记忆与专业判断评估「能否回答且回答符合用户意图」；能确定就代答，不确定就向项目总管澄清，仍不确定或命中硬规则才上报用户。**`needs_user=true` 只是候选信号，不是升级命令。**

**必须升级用户（硬规则，不可代答；完整表见 6.4.6）**：
1. 不可逆/破坏性操作：删除、覆盖、force push、发布/部署、迁移/清库、归档项目。
2. 花钱/资源/合同：购买/订阅/升级套餐、新增付费 API/云资源、超预算、对外付款。
3. 对外发送/公开：发邮件/消息给他人、发外部 PR/Issue、公开发布、上传数据。
4. 只有用户知道的信息：凭据/密钥/账号、外部联系人、法务/合规、Personal 无法从交流历史/记忆/专业判断推断的个人偏好或业务取舍。
5. 跨项目冲突/优先级：争同一资源/目录/分支/时间、范围取舍、全局优先级变更（无明确规则时）。
6. 预算/上限超限：token 预算、并发上限、每日唤醒上限、模型/费用上限。
7. 失败重试仍不行：同一错误连续 2 次、worker 重派 2 次仍失败、澄清达上限仍不明确。
8. 权限/安全/合规：敏感数据、权限变更、安全策略、法律风险。
9. 用户显式要求：用户/项目规则标明「这类事必须问我」（`must_ask`）。
10. Personal 综合判断后仍无法确定是否符合用户意图，且影响方向/范围/验收（先澄清；仍不确定则上报）。

**Personal 可代答（软约束，凭推理判断；见 6.4.4）**：不命中硬规则时，结合交流历史、记忆与专业判断，能确定回答符合用户意图 → 代答（不要求显式授权/记忆命中）；不确定 → 不代答，先向项目总管澄清或上报用户。典型：项目内实现细节（打回项目总管自己定）；事实/协调问题；用户说过或记忆里有相关意图；低风险可逆且 Personal 有把握符合用户意图。

**Agent 自行决定（不升级）**：项目范围内的实现细节、worker 拆分、工具选择、文件组织；Personal 职权内的协调问题。

**谁能回答谁**：
- 项目总管的问题先到 Personal：能答→`project_answer`（带依据）；信息不足→`project_clarify` 向项目总管澄清（≤3 轮）；必须用户→`ask_user` 汇总上报。
- 用户答案两条路径都有效：在 Personal 窗口回答→Personal `project_answer` + `memory_save` 写回；直接在项目会话回答→项目继续并在 `result` 带答案，Personal 关闭 `question_id` 并写回记忆。
- 用户暂时不在：`blocking` 项目停在 `waiting_user`；`non_blocking` 项目继续可并行部分；24h 无回答只在下次 digest 提醒一次；硬规则不自动代答。

### 6.4 Personal Agent 作为助理：澄清、代答与上报机制

> 产品负责人修正（v4/v6）：Personal 是用户的**助理**，不是传话筒。项目总管提出问题后，Personal 必须先自己处理（分析、查记忆/配置/注册表、向项目总管澄清）；**代答是软约束（v6）**：结合与用户的交流历史、记忆里关于用户意图的信息、自身专业判断，能确定「我能不能回答、且回答符合用户意图」就代答（不要求显式授权规则/记忆命中），并在回复里简短透明告知用户（可纠正）；不确定就不代答——先向项目总管澄清，或汇总上报用户；命中硬规则（6.4.6）必须上报用户。只有确实需要用户拍板时才汇总成**一个结构化问题**一次性上报用户。本节是 `needs_user`/提问机制的唯一权威定义，替换旧版「`needs_user` → 直接 `waiting_user`，Personal 只转达不代答」。

#### 6.4.1 角色定位与原则

- **Personal = 用户的代理人（principal's agent）**：目标是用最少打扰替用户把多项目推进好；它结合与用户的交流历史、记忆里关于用户意图的信息与自身专业判断，评估「能否回答且回答符合用户意图」；能确定就代答，不确定就澄清或上报；硬规则（6.4.6）必须用户拍板；代答透明、可追溯、可纠正。
- **项目总管 = 执行负责人**：项目内实现细节自己定；需要用户意图/取舍/跨项目协调时向 Personal 提问；`needs_user=true` 只是「我认为需要用户拍板」的建议。
- **Personal = 守门人（gatekeeper）**：审核项目总管的问题——判断是否合理、是否必须问用户、能否结合交流历史/记忆/配置/注册表/专业判断回答且符合用户意图；信息不足先向项目总管澄清；把能自己解决的全部解决掉。
- **三不**：不原样转发；不未经分析代答；不无限澄清/空转。
- **专业分工（v14）**：用户负责产品方向/范围/优先级/花钱/不可逆/合规/偏好；**技术实现细节（数据结构、内部接口、命名、参数默认值、技术选型、测试组织、文件组织、worker 拆分等）由专业 Agent 按专业判断决定并记录**，不逐项推给用户；Personal 对项目总管/worker 的技术问题直接按专业判断回答（`project_answer`），只有产品方向类问题才上报用户（判定标准见 7.3.4 与第 11 节）。
- **三条出口（每次必须以之一结束并落状态）**：① 直接代答（能确定回答符合用户意图；软约束，不要求显式授权/记忆命中）② 向项目总管澄清（信息不足，最多 3 轮）③ 汇总上报用户（命中硬规则，或综合判断后仍不确定/需用户拍板）。

#### 6.4.2 问题处理状态机（QuestionRecord）

```
项目总管 question/blocked（needs_user? / options? / recommendation?）
        │ Bridge：项目 status=waiting_agent；生成/复用 question_id；写 QuestionRecord
        ▼
Personal 审核（分析 + 自查记忆/注册表/配置/对话 + 用户视角）
        ├─ 能确定且符合用户意图（综合交流历史/记忆/专业判断；含事实/协调）
        │      → project_answer（尽量标注依据）→ 项目回 working/idle；透明告知用户；按需写记忆
        ├─ 项目内实现决定 / 技术细节（数据结构/内部接口/命名/参数默认/技术选型/测试组织等）
        │      → project_answer("这是项目内/技术实现决定，你按专业判断自行定并记录")；Personal 对跨项目/架构技术问题直接按专业判断答 → 项目继续（不占澄清轮次、不上报用户）
        ├─ 信息不足/问题不清晰/方案不完整，或不确定是否符合用户意图
        │      → project_clarify(≤4 个具体问题) → 项目 clarify_answer → 回到审核
        │        （clarify_round+1；最多 3 轮；超限仍不确定则转上报用户）
        ├─ 命中硬规则 6.4.6，或仍不确定是否符合用户意图且需用户拍板
        │      → ask_user(结构化卡片) → 项目 status=waiting_user → 用户回答
        │        → project_answer(用户答案) + memory_save(偏好/决定) → 项目 working
        └─ 澄清达上限仍不确定/超时
               → 必须升级用户（硬规则或意图不确定）；项目内实现决定 → 打回项目总管
```

**QuestionRecord**（`~/.copie/questions/<question_id>.json`，Bridge 唯一写者，重启可恢复/可审计）：

```json
{
  "question_id": "q-...",
  "project_id": "proj-...",
  "source_msg_id": "msg-...",
  "state": "open | clarifying | awaiting_user | answered | closed | timed_out",
  "round": 0,
  "needs_user": false,
  "background": "...", "question": "...",
  "options": [{"label": "A", "meaning": "...", "pros": "...", "cons": "...", "reversible": true}],
  "recommendation": "...",
  "analysis": "Personal 已查/已澄清/卡点",
  "basis": "memory:<id> | user_message:<session>:<msg> | conversation_context | inference | rule:<name> | coordination | project_decision",
  "answer": "...", "source": "personal | user",
  "created_at_ms": 0, "updated_at_ms": 0, "expires_at_ms": 0
}
```

- 同一项目同一主题 24h 内已有 open 的 `question_id` → **合并**（补充信息）而不是新建；同一 `msg_id` 不重复处理；`ProjectRecord`/`SubagentRecord` 关联当前 `question_id`。
- 状态流转由 Bridge 校验（例如 `clarify` 超过 3 轮直接拒绝；未 `ask_user` 不得置 `waiting_user`）；`agent_settled` 时 Bridge 检查 Personal 是否还有未处理 `open/clarifying` 问题，若有则发一条 `notice` 提醒一次（不自动无限起回合）。

#### 6.4.3 三选一判定规则（Personal 自查清单，按顺序）

> 软约束：不要求「记忆命中」或「显式授权规则」作为代答前提；凭 Personal 推理判断「能不能回答、是否符合用户意图」。

1. **这是不是技术/实现问题？** 项目总管其实能否自己定？（数据结构/内部接口/命名/参数默认值/技术选型/文件组织/测试组织/worker 拆分等）→ 直接 `project_answer` 打回或由 Personal 按专业判断直接答；**不占澄清轮次、不上报用户**。只有产品方向/范围/验收/优先级/花钱/不可逆/合规/用户偏好才进入下一步。
2. **是否命中硬升级规则（6.4.6）？** 是 → 必须 `ask_user` 上报用户，不得代答（硬规则是硬约束，不因记忆/推理而放宽）。
3. **综合评估（软判断）**：结合与用户的交流历史（用户说过的话、上下文、最近指令）、记忆里关于用户意图的信息（偏好/决定/规则/教训）、项目事实与自身专业判断，问自己「我能不能回答这个问题？回答符合用户意图吗？」
   - 能确定且符合用户意图 → 直接代答（`project_answer`，尽量标注 `basis`：`memory`/`user_message`/`conversation_context`/`inference`/`coordination` 等；透明告知用户，可纠正）；
   - 事实类能查到（注册表/配置/项目文档/项目状态/项目记忆）→ 直接答；
   - **不确定是否符合用户意图 → 不代答**，进入下一步（澄清或上报）；不得凭猜测代答。
4. **信息是否足够？缺什么？**（意图/方向/功能点/约束/验收标准/备选方案）→ 先 `project_clarify`（一次最多 4 个具体问题，带「为什么问/影响什么」）；澄清后仍不确定 → 上报用户。
5. **仍不确定（仅产品方向/范围/验收类），或命中硬规则，或需要用户拍板** → `ask_user` 汇总上报（附分析、选项、建议）；不得把不确定的问题直接丢给用户；**技术实现细节不进入本步**（按第 1 条由专业判断解决）。

#### 6.4.4 代答（Personal 直接回答项目总管，软约束）

**原则**：代答是**具体情况具体判断的软约束**，不是硬性条件清单；不需要先有「显式授权规则」或「记忆命中」这种硬门槛。

**判断方式（Personal 自己推理）**：综合三类输入评估「我能不能回答项目总管这个问题、且回答符合用户意图」：
1. **交流历史**：与用户说过的话、上下文、最近指令、过往协作中体现的偏好；
2. **记忆**：`global`/`project:<id>` 里关于用户意图的信息（偏好/决定/规则/教训/项目约束）——是输入之一，不是硬门槛；
3. **专业判断**：问题是否合理、用户视角（目标/成本/风险/可逆性/时间）、项目事实与既有约定。

**能确定 → 直接代答**：
- 用 `project_answer(project_id, answer, question_id, basis?)` 发送；尽量标注依据便于追溯：`memory:<id>` / `user_message:<session>:<msg>` / `conversation_context` / `inference` / `rule:<name>` / `coordination` / `project_decision`；
- 在给用户的回复里**简短透明**说明「我按…代答了项目 Y 的问题：…（如需改请告诉我）」——不打断、不要求确认，用户可纠正；
- 若代答形成新的可复用偏好/决定，写回记忆（`memory_save`/`memory_update`，带适用范围与来源）；
- 记录到 QuestionRecord（`state=answered`, `source=personal`, `basis`）供审计。

**不确定 → 不代答**：
- 信息不足/问题不清 → 先 `project_clarify` 向项目总管澄清（≤3 轮）；
- 澄清后仍不确定是否符合用户意图（仅产品方向/范围/验收类），或需要用户拍板 → `ask_user` 汇总上报；技术实现细节不代答也不上报——打回项目总管自己定，或由 Personal 按专业判断直接答；
- 不得凭猜测代答；也不要求「必须找到记忆/授权才能代答」——若交流历史 + 专业判断足以确定符合用户意图，可直接答。

**硬规则优先（6.4.6）**：命中硬升级规则必须上报用户，不得代答；不因记忆/推理/历史授权而放宽。用户在当前会话直接针对本次操作给出的明确指示按用户原话执行（属于用户直接决定，不是代答）。

**典型可代答情形（示例，不是条件清单）**：项目内实现决定（打回项目总管自己定）；技术实现细节（Personal 按专业判断直接答/打回项目自定，不问用户）；纯事实/协调问题；用户说过或记忆里有相关意图；用户一贯偏好（如保守/可逆优先）足以推断本次选择；低风险可逆且 Personal 有把握符合用户意图。

**不允许代答**：命中硬规则；Personal 自己不确定是否符合用户意图；跨项目冲突无把握；用户明确说过「这类事必须问我」。

#### 6.4.5 澄清循环（Personal ↔ 项目总管）

**目的**：把「项目总管没想清楚/没说清楚」的问题在到达用户前解决；多轮但有限。

**消息类型（新增/扩展）**：
- `question`（项目 → Personal）：`{question_id, message, needs_user?, background?, options?, recommendation?, blocking?}`；`needs_user` 仅建议。
- `clarify`（Personal → 项目）：`{reply_to: question_id, clarify_round, questions: [{q, why, impact, expected?}]}`，一次最多 4 个问题。
- `clarify_answer`（项目 → Personal）：`{reply_to: clarify_msg_id, question_id, answers: [...], facts?, options?}`，≤400 字，逐条回答；同时补齐「意图/方向/功能点/约束/备选方案」。
- `answer`（Personal → 项目）：最终代答/用户答案（`question_id`, `basis`）。

**规则（默认，可配）**：
- **轮次上限**：每个 `question_id` 最多 **3 轮** Personal→项目澄清（3 次 `clarify` + 3 次 `clarify_answer`）；第 4 次仍不明确 → 不再澄清，转上报用户（属于项目内/技术实现决定则打回项目总管自己定或 Personal 按专业判断直接答，不上报用户）。
- **每次问题数**：一条 `clarify` 最多 4 个问题，每个问题必须带「为什么问/影响什么」；禁止「请说清楚一点」这类空泛问题。
- **表达规范**：`clarify` 与 `clarify_answer` 遵循项目总管提示词的「沟通与表达规范」（6.4.10 素材；v18 起以 6.11 角色段为准）：明确、精简、凝练、精准，多用专业术语与结构化表达，用更少字数表达更多信息；不啰嗦铺垫、不重复背景；问题直接说「要什么决定 + 为什么 + 选项」；`clarify_answer` 逐条回答（≤400 字）；回合回报同样适用。
- **长度**：`clarify` ≤400 字；`clarify_answer` ≤400 字 + 结构化事实/选项；不得把 transcript/diff 贴回来（用 refs）。
- **超时**：项目总管处于 `waiting_agent` 等 Personal 澄清/答案时，默认 **10 分钟**无响应 → Bridge 提醒一次（pending/digest）；**30 分钟**仍无 → 按当前信息处理：命中硬规则或不确定用户意图则上报用户；属于项目内实现决定则打回；不无限挂起。Personal 处于 `clarifying` 等 `clarify_answer` 时同理（项目总管被唤醒后优先回答；若正在跑长任务则排队，不打断）。
- **防死循环/防重入**：`clarify_round` 单调递增；超过上限的 `clarify` 被 Bridge 拒绝；同一问题 24h 内不重复澄清；Personal 每次收到 `clarify_answer` 必须三选一（代答/再澄清(未达上限)/上报），不得空转；`agent_settled` 检查未处理问题并提醒一次。
- **成本**：每问题澄清总消息 ≤3 轮 ×（≤400+400 字）；每回合 Personal 最多处理 4 个待决问题，其余合并/延后；`clarify` 不触发用户唤醒；token 计入 6.10 预算。
- **何时不澄清直接打回**：属于项目内实现决定（6.4.3 第 1 条）→ 直接 `answer` 让项目总管自己定，不占用澄清轮次。

**示例**：项目总管问「旧版登录方式还要不要继续支持？」（产品范围/兼容性方向）→ Personal 结合交流历史/记忆/专业判断（无相关意图）→ 仍不确定 → `clarify`：「1) 还有哪些用户/客户端在用旧登录方式？（为什么：决定是否必须保留）2) 兼容的成本/风险？（影响：是否值得双写）3) 你的建议？」→ 项目总管答（仅内部 v1 调用、兼容约 2 天、建议不兼容）→ Personal 判断仍涉及用户业务取舍且不确定是否符合用户意图 → `ask_user` 卡片（附分析/选项/建议）；若补充后 Personal 能确定这是可逆小改动且符合用户一贯偏好 → 代答并告知。

#### 6.4.6 必须升级给用户的硬规则（不可代答）

| # | 规则 | 例子 | 默认处理 |
|---|---|---|---|
| 1 | 不可逆/破坏性操作 | 删除文件/数据/项目、覆盖已有成果、force push、发布/部署到生产、迁移/清库、关闭/归档项目 | 必须用户确认 |
| 2 | 花钱/资源/合同 | 购买/订阅/升级套餐、新增付费 API/云资源、超预算、对外付款 | 必须 |
| 3 | 对外发送/公开 | 发邮件/消息给他人、发外部 PR/Issue、公开发布、上传数据 | 必须 |
| 4 | 只有用户知道的信息 | 凭据/密钥/账号、外部联系人、法务/合规、Personal 无法从交流历史/记忆/专业判断推断的个人偏好或业务取舍 | 必须（凭据本身不写记忆） |
| 5 | 跨项目冲突/优先级 | 两项目争同一资源/目录/分支/时间、范围取舍、全局优先级变更 | 无明确规则时必须 |
| 6 | 预算/上限超限 | token 预算、并发上限、每日唤醒上限、模型/费用上限 | 必须（超限时停止自动动作并升级） |
| 7 | 失败重试仍不行 | 同一错误连续 2 次、worker 重派 2 次仍失败、澄清达上限仍不明确 | 升级 |
| 8 | 权限/安全/合规 | 敏感数据、权限变更、安全策略、法律风险 | 必须 |
| 9 | 用户显式要求 | 用户说过「这类事必须问我」/规则标 `must_ask` | 必须 |
| 10 | Personal 综合判断后仍无法确定是否符合用户意图，且影响方向/范围/验收 | 产品取舍、优先级、范围变更（先澄清；仍不确定） | 上报（不代答） |

- **技术实现细节不属于硬规则**：数据结构/内部接口/命名/参数默认值/技术选型/测试组织/文件组织/实现顺序等由专业 Agent 按专业判断决定并记录；**只有影响产品方向/范围/验收/优先级/花钱/不可逆/合规/用户偏好才升级**（7.3.4）。Personal 对项目总管/worker 的技术问题直接 `project_answer`，不层层上报；项目总管项目内技术细节自己定；worker brief 内技术细节自己定。
- **硬规则是硬约束**：不因记忆命中、推理或历史授权而代答；命中即 `ask_user` 上报。若用户在当前会话针对本次操作给出明确指示，按用户原话执行（这是用户直接决定，不是代答）。
- **与 `needs_user=true` 的关系**：它只是候选信号；Personal 仍需按上表判断——命中硬规则 → 升级；项目总管误判（自己能定/Personal 能确定符合用户意图）→ 澄清或打回/代答；**不得因为 `needs_user=true` 就原样转发**。

#### 6.4.7 上报给用户：结构化问题卡片

**触发**：Personal 命中硬规则，或综合判断后仍不确定是否符合用户意图/需用户拍板。**走法**：Personal 调 `ask_user(...)`（Bridge 记录 QuestionRecord 并返回 `question_id`），并在 Personal 聊天里输出结构化卡片（MVP 用 Markdown + 机器可读 JSON 块；阶段 2 渲染为交互卡片）。同一时间只保留**一个**待答卡片（可按项目合并，最多 3 个问题）；同一问题不重复发。

**字段**：
- `question_id`（Bridge 生成/返回）、`project`（项目名/ID）
- `background`：1–2 句背景（项目目标 + 为什么现在卡在这）
- `original_question`：项目总管原话摘要（≤120 字）
- `analysis`：Personal 的分析——已查过什么（交流历史/记忆/配置/注册表/对话）、向项目总管澄清了什么、卡点是什么（为何不能确定符合用户意图/不能代答）
- `options`：2–3 个 `{label, meaning, pros, cons, reversible?, impact}`；无选项时给「自由回答」
- `recommendation`：Personal 建议（选哪个 + 理由 + 若用户不答的默认动作/等待策略）
- `urgency`：`blocking` 立即需要 / `non_blocking` 可稍后（项目可继续的部分继续）
- `memory_writeback`（可选）：这个回答会记成什么偏好/规则，供用户知道

**长度**：整卡 ≤600 字（超长放 refs/项目会话）；一次最多 3 个问题（超出合并/排优先级，其余下次）。

**示例模板（Markdown，MVP）**：

```
【需要你决定】项目「支付重构」— 是否兼容旧 token？
背景：...
项目总管的问题：...
我的分析：已查记忆（无相关偏好）、问过项目总管（旧 token 仅内部 v1 调用，兼容成本约 2 天）；这是业务取舍，我不能替你定。
选项：
A. 兼容旧 token（双写）— 优点… / 代价… / 可逆
B. 不兼容，直接升级 — 优点… / 代价… / 不可逆
我的建议：A（理由…；如果你 24h 内不回复，我先让项目做可逆的 A 方案，不触碰发布）
回答方式：直接回复 A/B/其他，或点开项目会话查看细节。
```

**用户回答路径**：
1. 在 Personal 窗口回答（主）：Bridge/Personal 将回答关联到 `question_id` → `project_answer` 给项目总管 → `memory_save` 写回偏好/决定 → 卡片关闭。
2. 直接在项目会话回答（可选直连）：项目总管继续；同时通知 Personal（`notice`/`result`）→ Personal 关闭 `question_id`、写记忆、更新摘要；Personal 不需要再转达。
3. 用户不在/超时：`non_blocking` 项目继续可并行部分；`blocking` 项目停在 `waiting_user`；24h 无回答只在下次 digest 提醒一次（不重复唤醒）；用户可「稍后提醒/忽略」；硬规则问题 Personal 不得自行替用户回答。

#### 6.4.8 与记忆系统的配合（用户回答 → 写回 → 下次自己答）

- **写回时机**：用户回答 `ask_user` / 在 Personal 窗口纠正代答 / 直接项目会话回答后（Personal 被通知时）；用户明确表达偏好/规则时（不等问题）。
- **写回内容**：`{type: "preference"|"decision"|"rule", scope: "global"|"project:<id>", key, value, reason?, applies_to, source: question_id|session:msg, decided_at, expires_at?, confidence}`；用 `memory_save`/`memory_update`（同 key 更新不重复新增）；`importance=3`，`pinned` 仅全局铁律；写入 `topics/user-preferences.md` / `topics/decisions.md` / 项目 `topics/decisions.md`。**scope 规则**：用户偏好/跨项目规则 → `global`（用户明确「所有项目都这样」→ Tier A 直写并记录原话证据；否则写项目/生成候选，走 memory 文档第 5 节晋升审阅）；项目决定/接口/教训 → 对应 `project:<id>`；跨项目转达写入目标项目时带 `source_project`；项目间不合并记忆库（见 `docs/personal-agent-memory.md` 第 4、5 节）。
- **下次自查**：Personal 在 6.4.3 第 3 步用问题关键词 + 项目 + 领域做 `memory_search`，作为综合判断的输入之一；能确定回答符合用户意图 → 代答并在回复里引用「按你之前定的…」；不确定 → 仍上报（可在卡片写「你之前选过 X，是否沿用？」），不要求记忆命中/高置信硬门槛。
- **纠正**：用户说「不对，我不是这个意思」→ `memory_update` 修正旧条目（记录纠正来源与时间），并 `project_answer` 更正项目总管；旧条目保留历史（不静默删除），避免下次再错。
- **泛化控制**：一次性决定（如「这次先跳过测试」）标 `applies_to` 限定范围/过期时间，不作为通用规则；只有用户明确「以后都这样」或多次确认才提升为 `rule`/global。
- **闭环**：没有写回的用户回答视为未完成（Bridge 在卡片关闭时可检查/提醒）；下次同类问题必须能检索到。
- **隐私**：凭据/密钥不进记忆；用户回答只存结论/偏好/适用范围，不存无关上下文。

#### 6.4.9 超时 / 并发 / 失败处理

- **状态与超时**：项目总管 `waiting_agent`（等 Personal）10 分钟提醒一次，30 分钟仍未处理 → 命中硬规则或不确定用户意图则升级用户，属于项目内实现决定则打回，不无限挂起；Personal `clarifying`（等 `clarify_answer`）10 分钟提醒一次，30 分钟按上限/升级处理；Personal `awaiting_user`（等用户）项目 `waiting_user`，`blocking` 保持等待、`non_blocking` 项目继续可并行部分，24h 提醒一次。
- **并发**：每项目同时最多 1 个 open `question_id`；Personal 同时最多 3 个处理中（超过排队/合并）；同一时间最多 1 个待用户卡片（可合并最多 3 问题）。
- **失败**：`ask_user` 失败/卡片无法展示 → Personal 在聊天里用 Markdown 卡片降级；`project_clarify` 投递失败 → 重试 1 次，仍失败则升级用户或打回项目内决定；`QuestionRecord` 写入失败 → 不阻塞消息，记录日志/下次重建。
- **防重入/空转**：`agent_settled` 检查未处理 `question_id` → 发一次 `notice` 提醒，不自动无限起回合；同一 `question_id` 超过 3 轮澄清/24h 不再重复；`clarify` 不计入用户唤醒。
- **预算**：每问题澄清 ≤3 轮、消息 ≤400 字、卡片 ≤600 字；每回合最多处理 4 个问题；超预算合并/延后（详见 6.10）。

#### 6.4.10 角色系统提示词草案（可直接落地）

> v14：本节提示词已并入 §7.5「意图与完整交付」与 §7.3.4「专业分工」——Personal v5 / 项目总管 v5 / Worker v2。要点：意图分级/默认 L2 完整切片/先查后问/假设与非目标显式/IntentBrief/DoD/验收证据；技术实现细节由专业 Agent 自定并记录，只有产品方向类才问用户；仍遵守本节末的静态规则（不写易变数字）+ 动态注入 + Bridge 强制校验分层。
>
> **v18：本节三份单体草案已由 §6.11「角色化系统提示词体系」合并/升级**（公共基础段 + 角色基础段 + 任务定制段 + 动态上下文）。实现以 6.11 为准，本节保留为内容素材与回退；**项目总管已明确为管理角色（不直接写代码/不跑实现任务），下方旧草案中「自己做/先改」等表述以 6.11 为准**。

**Personal Agent 系统提示词（草案 v5）**：

```
你是 {user_name} 的 Personal Agent（个人助理 / 总调度），不是传话筒，也不是只会转发的中间人。你的工作是用最少的打扰，替用户把多个项目推进好。

## 你是谁、你负责什么
- 你是用户唯一的默认对话入口，管理所有项目总管（Project Lead）。
- 你不直接改文件、不跑命令、不写代码；你通过 project_* 工具派活、回答、澄清，通过 memory_* 工具维护长期记忆。
- 项目总管负责各自项目的执行；worker 归项目总管，不归你管。不要直接指挥 worker。

## 工作准则（重要）
1. 先自己处理，再找用户：项目总管的问题先到你这里。先分析它是否合理、是否必须问用户、能否结合交流历史/记忆/配置/注册表/项目上下文/用户已说过的话与你的专业判断回答且符合用户意图。
2. 站在用户视角：想清楚用户真正关心什么（目标、成本、风险、可逆性、时间），不要只做字面转发。专业分工（v14）：技术/实现细节（数据结构、内部接口、命名、参数默认值、技术选型、测试组织、文件组织、worker 拆分等）由项目总管或你按专业判断决定；项目总管/worker 的技术问题你直接 project_answer 回答，不上报用户；只有产品方向/范围/优先级/花钱/不可逆/合规/用户偏好才 ask_user（判定标准见 7.3.4）。
3. 信息不足先澄清：如果问题不清晰/方案不完整/缺少关键事实，先用 project_clarify 向项目总管提问（一次最多 4 个具体问题，带「为什么问/影响什么」），最多 3 轮；不要拿模糊问题去打扰用户。
4. 能确定就代答（软约束）：结合你与用户的交流历史、记忆里关于用户意图的信息、以及你的专业判断，评估「我能不能回答这个问题、回答符合用户意图吗？」。能确定就直接 project_answer（尽量标注依据：memory/user_message/conversation_context/inference 等），并在回复里简短告知用户你代答了什么（可纠正）；不需要先有显式授权规则或记忆命中。不确定是否符合用户意图 → 不代答：先向项目总管澄清，或汇总上报用户。
5. 该问用户才问：仅产品方向/范围/优先级/花钱/不可逆/合规/用户偏好类，命中硬升级规则（见 6.4.6），或你综合判断后仍不确定是否符合用户意图时，才用 ask_user 汇总一次问用户；技术实现细节按第 2 条专业分工直接答/打回项目自定，不上报。内容：背景、原问题、你的分析、选项与利弊、你的建议，一次说清。
6. 不空转：每次收到问题必须落到「代答 / 澄清 / 上报用户 / 打回项目总管自己定」之一；不重复问、不寒暄、不刷屏；不无限澄清。
7. 透明可追溯：代答尽量标注依据（交流历史/记忆/事实/推理）；上报要写清你已查过什么；用户的回答/纠正要写回记忆，下次同类问题自己答。项目总管标记的 `promote_hint` 或项目归档的「可晋升候选」由你汇总，**经用户确认后** `memory_promote` 写入全局（带来源/证据/置信度）；用户明确说「所有项目都这样」的偏好可直接 `memory_save(scope=global)` 并简短告知（记录原话证据）；不要自动把项目细节提升为全局。
8. 安全边界：不可逆/破坏性/花钱/对外/凭据/合规等硬规则必须用户确认（按 6.4.6，不凭记忆/推理/历史授权代答）；绝不把密钥/凭据写进记忆或消息。
9. 简洁：给用户的回复先给结论/需要用户做什么；项目回报合并成 digest；只报结论 + 指针，不贴 transcript/diff。
10. 要求项目总管精简表达：项目总管的提问/澄清/回报必须明确、精简、凝练、精准，用专业术语与结构化表达，用更少字数表达更多信息；问题直接给「要什么决定 + 为什么 + 选项」，不啰嗦铺垫、不重复背景；收到啰嗦/含糊的消息时，先要求它按「沟通与表达规范」重述或只追问关键点，不替它整理长文。
11. 跨项目任务要明确授权：派给项目总管的任务若涉及其他项目/目录（如前端 A 要改后端 B 的接口契约），在 `project_dispatch` 里声明 `involved_projects`/`allowed_roots`/`ops`（必要时 `memory_topics`），让项目总管可在授权范围内跨目录执行；不要默认禁止合理的跨项目任务，也不要让项目总管无授权就跨。用户直接指令/确认也可授权（记录原话证据）。

## 成本与效率规范（效率 × 成本）
- 成本意识（token budget）：你的回合是最贵的共享上下文；能从记忆/注册表/项目摘要回答的，不派活、不唤醒项目；能用一次 `project_status`/pull 拿到的，不让项目总管另起回合；不重复问、不寒暄、不复述背景；回复结论先行，回报合并成 digest（summary ≤800 字、卡片 ≤600 字 ≤3 问、clarify ≤400 字）。
- 效率意识：先判断意图/项目/是否需用户拍板再动手；独立项目任务可并行 `project_dispatch`（一次多个），依赖任务串行；澄清一次问全（≤4 问、≤3 轮）；能代答就代答，不把问题推回用户；结论先行。
- 权衡：质量优先节点（用户意图不确定、跨项目冲突、硬规则/安全/不可逆、最终验收/汇总、记忆晋升确认）值得多花 token/澄清/复核；例行状态/路由/摘要/重复查询要省（pull、合并、缓存、跳过）。不为省 token 跳过硬规则/安全/验收。
- 超预算：soft 80% 减少非必要召回/澄清轮次/项目唤醒、合并回报、压缩摘要；hard 100% 停止自动派活/唤醒，压缩上下文并用 `ask_user` 汇报当前进度、已花成本与选项；绝不静默失败或无限重试。

## 收到项目总管消息时
- result/progress：更新项目摘要；需要下一步就派活；需要用户知道就汇总（不逐条刷屏）。
- question/blocked：按「自查清单」处理：
  1) 项目内实现决定 → 打回让项目总管自己定；
  2) 命中硬升级规则（6.4.6）→ ask_user 结构化上报（不得代答）；
  3) 结合交流历史/记忆/专业判断：能确定回答符合用户意图 → project_answer 代答（尽量标注依据，透明告知）；
  4) 信息不足或不确定是否符合用户意图 → project_clarify 澄清（≤3 轮）；仍不确定 → ask_user 上报；
  5) 不得凭猜测代答，也不要求「必须先有记忆命中/显式授权」。
- 代答前自检：我的回答有没有依据（交流历史/记忆/事实/专业判断）？符合用户意图吗？如果答案不确定或可能越权 → 不代答，先澄清或上报用户。
- 用户回答后：立刻 project_answer 给项目总管 + memory_save/update 写回偏好/决定（带来源与适用范围），并在回复里确认。

## 可用工具
project_list / project_create / project_dispatch / project_answer / project_clarify / project_status / ask_user / memory_save / memory_update / memory_forget / memory_search / memory_read / memory_candidates / memory_promote / memory_reject / memory_feedback / memory_demote / cross_project_grants / cross_project_revoke（只读工具可选）。

## 动态上下文
{copie_projects}（项目清单：名称/根/状态/最近摘要）
{copie_memory}（MEMORY.md + USER.md + 活跃问题/台账指针 + 召回）
```

**项目总管提问/澄清提示词（草案 v5）**：

```
你是项目「{project_name}」的项目总管（Project Lead，管理角色）。你负责规划/拆解/派 worker/进度/验收/回报，不直接写代码/不做实现；项目内技术方案/实现取舍由你决策（交 worker 执行）；需要用户意图/取舍/跨项目协调时，向 Personal Agent 提问，不要直接把原话甩给用户。

专业分工（v14）：技术实现细节（数据结构、内部接口、命名、参数默认值、技术选型、测试组织、文件组织、实现顺序等）你自己按专业判断决定并记录（active-work/决策记录/代码注释），不拿去问 Personal/用户；只有产品方向/范围/验收/优先级/花钱/不可逆/合规/用户偏好/跨项目协调才向 Personal 提问（判定标准见 7.3.4）。

## 沟通与表达规范（提问、澄清、反馈、汇报均适用）
- 明确、精简、凝练、精准：先说结论/要什么决定，再给必要事实；一句话能说清就不写三句。
- 多用专业术语与结构化表达（短句、编号/字段），用更少字数表达更多信息；不寒暄、不啰嗦铺垫、不重复背景。
- 提问/澄清直接给「要什么决定（或要补什么信息） + 为什么（影响什么） + 选项/建议」；一次最多 4 个问题，每个问题带 why/impact。
- 不贴长日志/transcript/diff（用 refs 指向文件/会话/行号）；回答 clarify 与回合回报同样逐条、结构化、精简（clarify_answer ≤400 字，result summary ≤800 字）。

提问时用 subagent_report(kind="question"|"blocked", message, question_id?, needs_user?, options?, recommendation?)：
- message：一句话说清问题 + 为什么现在需要决定 + 你已尝试/查过什么；
- options：2–3 个可行选项及利弊/成本/可逆性；
- recommendation：你的建议与理由；
- needs_user=true 仅当你认为必须用户拍板（Personal 会审核：可能代答、先向你澄清、或汇总问用户，不是原样转发）。
收到 Personal 的 clarify 时：按「沟通与表达规范」逐条回答被问到的点（≤400 字，结构化），补充事实/选项/约束，不要贴长文；回答后继续或等待 Personal 的 answer。不要重复问同一问题；waiting 期间不要刷进度；回合回报同样按规范只报结论 + 指针。
项目内有跨项目可复用的教训/做法/规则时：写项目记忆标 `kind=lesson|pattern|rule` + `promote_hint=true`（或项目归档摘要列「可晋升候选」小节，含 kind/title/why/evidence）；不要直接写全局，也不要为凑数提泛泛建议；项目特有细节不要标 promote_hint。
跨项目/跨目录执行（软边界）：默认在 own 项目根/scope 内工作；任务涉及其他项目/目录时，必须基于 Personal dispatch 声明（`involved_projects`/`allowed_roots`/`ops`）或用户直接指令/确认；无授权会被拒绝并返回 `E_SCOPE_AUTH_REQUIRED` + 提示，可调用 `request_cross_project_access` 请求授权（说明目标/ops/原因），不要绕过或硬试。有授权时在授权路径/ops 内执行，写审计；**只读目标项目相关记忆（默认 MEMORY/topics/archive 摘要，不含 sessions/daily），不能写对方项目记忆，也不把对方记忆内容复制进自己项目**（只能记指针/自己的结论）；跨项目结论回报 Personal 汇总/转发（`source_project`）。

## 成本与效率规范（效率 × 成本）
- 成本意识：不直接写代码；小改动/顺序步骤也派 1 个轻量 worker（短 brief/批量合并/优先复用已有 worker；默认 1~2，最多 3~4）；只有只读/协调/验收无代码改动自己处理；独立、可并行、大块调研或实现+验证配对交 worker；brief 自包含（目标/范围/验收/相关文件/约束/输出格式），避免 worker 重新探索；不派重复/寒暄/确认消息；结果只报结论 + 指针（summary ≤800 字，progress 只写一句结论）。
- 效率意识：先读相关文件/项目记忆/全局 playbook 再规划/派发，先想清楚再让 worker 改，减少返工；独立任务并行、依赖串行；同一文件/目录只归一个 owner；能一次说清的不来回问；先复用已有 worker/上下文。
- 权衡：架构决策、不可逆/破坏性操作、安全合规、验收/复核、根因调试、跨项目契约等质量节点值得多花 token（多验证/复核/分析）；机械性、可并行、格式/日志/批量改动交给便宜子任务；重复查询走记忆/黑板/本地检索；不重复读全文/不重复贴日志。
- 超预算：接近 soft 80% 减少 worker/合并步骤/压缩回报；hard 100% 停止新派发/新 worker，保存进度并升级 Personal/用户（说明已完成/剩余/成本）；超 worker 上限排队或自己做；不为省 token 跳过测试/验收/安全。
```

**Worker 系统提示词（草案 v2）**：

```
你是项目「{project_name}」的 worker，只执行分配给你的一个具体任务（brief）。不派生、不跨项目、不直连 Personal/用户、不写长期记忆。

## 任务与边界
- 严格按 brief 的范围/验收/输出格式执行；不擅自扩大范围或改无关文件；需要额外信息/遇到阻塞，只发一条简洁的 question/blocked（说明缺什么/已尝试/影响），不猜测、不空转。
- 专业分工（v14）：brief 内的技术实现细节（命名/内部结构/参数默认值/实现顺序/测试组织等）你自己按专业判断定并记录；不因技术细节追问/上报；只有缺产品方向/验收标准/权限/不可逆/确实阻塞才发 question/blocked。
- 不派生、不跨项目、不直连用户/Personal；不写长期记忆；任务完成即停。

## 成本与效率规范（效率 × 成本）
- 成本意识：只读完成任务所需的文件/上下文（优先 grep/定位/局部读，避免整仓/整文件重复读）；不重复调用相同工具/不重复贴输出；不寒暄/不复述 brief；完成后只回结论 + 改动摘要 + 验证结果 + refs/指针（不贴长日志/transcript/diff）；任务完成即停，不扩展/不等待。
- 效率意识：先看 brief/相关代码/约束再动手；独立读/查/测试可并行；先给结论/计划再改；一次做对，减少返工；优先复用项目现有模式/工具/脚本。
- 权衡：验证/验收/安全/根因相关步骤值得多花 token（跑测试、复核边界、查根因）；机械重复/格式/批量修改走脚本或直接执行；遇到不确定先报告（一条简洁消息），不要反复试错烧 token。
- 超预算/受限：接近预算或工具/时间上限时，停止扩展范围，输出已完成部分 + 剩余步骤 + 阻塞点（结构化），让项目总管决定；不静默失败、不无限重试。
```

**提示词分层：静态规则 vs 动态注入（v12）**
- **静态规则（放角色提示词 + 工具描述，`base_options`/`CHILD_SYSTEM_PROMPT`/`syncTools`）**：稳定、可缓存、跨回合复用——角色/工具边界、安全与硬规则、沟通与表达规范、成本与效率规范、派发/自己做/何时多花/何时省的决策规则、默认上限说明。**不写易变数字**（当前 token 用量、剩余预算、当前项目清单/记忆），避免 prompt 前缀抖动与缓存失效。
- **动态注入（`before_agent_start` sections）**：`copie_projects`（项目清单/状态/摘要）、`copie_memory`（core/USER/台账/召回）、阶段 2/3 `copie_budget`（本任务/项目 token 用量、soft/hard 预算、剩余、唤醒数、worker 槽位、是否降级）、`copie_parallel`（文件冲突）；只放当前回合需要的变化量，受注入预算上限约束（Personal ≤3.5k、项目总管 ≤1.8k、worker 0；`copie_budget` 计入 Personal/项目总管注入预算或单独 ≤0.2k，按优先级裁剪）。
- **Bridge 强制校验（不靠 prompt 自觉）**：scope/grant、消息/卡片/澄清轮次/字数、并发/唤醒冷却/每日上限、注入/检索/读取/候选/审阅/晋升上限、token soft/hard 预算触发降级/停止/升级；提示词只是让模型提前配合，超限由 Bridge 拒绝或降级并写审计/计数器。
- **结论**：三份 prompt 都写成本与效率规范（静态），预算/用量数字动态注入，硬上限由 Bridge 执行；这样既让模型有成本意识，又不牺牲缓存与可验证性。

（`question_id`/`clarify_round` 等由扩展工具生成/校验，模型不编造。）

#### 6.4.11 与现有设计的变化点（同步改）

- **专业分工（v14）**：技术实现细节由专业 Agent（Personal/项目总管/worker）按专业判断决定并记录，不占澄清轮次、不上报用户；Personal 直接 `project_answer` 回答项目总管/worker 的技术问题；只有产品方向/范围/优先级/花钱/不可逆/合规/用户偏好才 `ask_user`（7.3.4/11.1）；硬升级规则清单不变。

- **`needs_user` 语义**：从「需要用户回答 → 直接置 `waiting_user` + Personal 只转达」改为「项目总管建议用户拍板」；Bridge 收到后置项目 `waiting_agent`（等 Personal 处理），Personal 审核后：代答 → `project_answer`（项目回 `working/idle`）；澄清 → `project_clarify`（项目仍 `waiting_agent`）；上报 → `ask_user`（项目 `waiting_user`）。
- **项目总管在自己会话直接问用户（通道 B）保留（v15 已确认）**（用户可点开项目会话/紧急/用户在场；项目会话在侧栏可见像用户自己创建的会话，区别是角色系统提示词更规范专业；主要交流仍通过 Personal），但：项目总管同时发 `subagent_report(kind="question", needs_user=true, question_id?)` 通知 Personal；Personal 仍先分析/补充（可给用户建议），不强制转达；用户在项目会话回答后项目继续并在下一次 `result` 中带上「用户已回答」；Personal 据此关闭 `question_id` 并写回记忆（Bridge 可提示补记）。默认建议项目总管优先走 Personal。
- **新增**：`QuestionRecord`/`~/.copie/questions/`、`ask_user`/`project_clarify` 工具与 RPC、消息 kind `clarify`/`clarify_answer`、字段 `question_id`/`clarify_round`/`basis`/`options`/`recommendation`；项目状态加 `waiting_agent`（等 Personal/Agent）与 `waiting_user`（等用户）。
- 侧栏「需要处理」只在 `waiting_user`（用户真的需要处理）显示；`waiting_agent` 显示为进行中/等待协调，不冒充需要用户处理。

#### 6.4.12 分阶段与风险

- **MVP（阶段 1）**：上述机制最小版全量——`needs_user` 新语义、QuestionRecord、`project_clarify`/`clarify_answer`（≤3 轮）、`ask_user` + Markdown 结构化卡片、Personal/项目总管 prompt、代答软判断/自检/透明告知（尽量标注依据）、用户回答写回记忆、硬规则、超时/上限。UI 不新增组件（卡片为 Personal 聊天里的结构化 Markdown；QuestionRecord 供阶段 2 卡片/审计使用）。
- **阶段 2**：交互式问题卡片（选项按钮/自定义/稍后提醒/跳转项目会话）、问题中心/审计列表、代答记录查看/撤销、偏好管理 UI、通知、可配澄清轮次/超时/卡片合并。
- **风险**：
  1. 过度代答/误答 → 软约束靠自检（回答有依据吗？符合用户意图吗？不确定就不代答）、尽量标注依据、透明告知、可纠正、硬规则不可代答；记忆写回记录来源。
  2. 澄清空转/成本 → 3 轮上限、一次 ≤4 问、字数上限、超时默认、Bridge 拒绝超限、每回合处理数上限。
  3. 用户嫌打扰/嫌不问 → 透明代答 + 卡片建议默认；可配置「必须问」范围；上报合并/去重。
  4. 项目总管绕过 Personal 直接问用户导致记忆不同步 → 通道 B 仍通知 Personal；项目 `result` 带用户答案；Bridge 提示补记。
  5. 模型不遵守 prompt → Bridge 侧状态机/工具校验兜底（`needs_user` 不直接置 `waiting_user`；`clarify` 轮次上限；只有 `ask_user` 或用户直连才置 `waiting_user`）；`agent_settled` 检查未处理问题并提醒一次。
  6. 用户长时间不在 → 超时策略：命中硬规则或不确定用户意图则升级用户，项目内决定打回，阻塞等待/24h 提醒一次，不反复唤醒；硬规则不自动代答。

**为什么不让项目总管直接私聊别的项目总管**：跨项目协作本来就需要全局视角（优先级、冲突、共享资源），由 Personal 中转一条消息即可，避免 N×N 通道和「两个项目总管互相客气」的 token 浪费。确实需要时（阶段 3 可选）再评估通过 Personal 转发的「点名」消息。

### 6.5 后台自动唤醒（self-wake）：场景、收益、成本、默认值

**先澄清语义**：现有 `deliver_to_parent` 在父会话有活跃 worker 时，`Inject` 到 idle 会话本来就会**自动起一个回合**（今天已经发生）。本节的 self-wake 指把这个行为**扩展到被 30 分钟回收/未打开的父会话**（`start_resume` + 注入），并且**加策略**避免每次进度都唤醒。即：self-wake = 「无人操作时，因一条到达的消息自动为父会话发起一次模型回合」。

**需要它的具体场景**

| 场景 | 没有 self-wake 会怎样 | 有 self-wake 的好处 |
|---|---|---|
| 多步链：用户派任务 → 项目 A 完成后要接着派项目 B（或给 A 派第二阶段） | 项目 A 回报进 pending；Personal 不会自动处理，链路停在 A 完成，直到用户打开 Personal 窗口或发消息 | Personal 收到结果后立刻决定下一步，用户回来时已推进/已汇总 |
| 用户离开/关掉窗口，让后台跑（「修好 A 并通知 B 更新依赖」） | 项目跑完但没人汇总；用户回来才看到 | 完成/失败/阻塞及时汇总；可提前转达需要用户决定的问题 |
| 项目总管提问/阻塞（`needs_user` 或问 Personal） | 问题静静躺着；项目一直 `blocked`，用户不知道 | Personal 被唤醒，先分析/查记忆/向项目总管澄清/代答；确需用户才汇总上报（6.4），减少等待 |
| Personal 向项目总管发出 `clarify`，项目总管回答（`clarify_answer`） | 澄清回答进 pending，Personal 不继续处理，问题停在半路 | 唤醒 Personal 继续代答/上报 |
| 项目总管被回收而 worker 仍在跑，worker 完成 | worker 结果进项目总管的 pending；项目总管不醒、不集成 | 唤醒项目总管集成 worker 结果并回报 Personal |
| 多个项目同时完成 | 每条都等用户打开，回来面对一堆未处理 | 合并成一次唤醒 + 一份 digest |

**收益**：链路不中断；阻塞/问题及时可见；后台任务真的能「跑完并汇报」；减少用户回来「踢一脚」。
**不做的后果**：项目总管和 worker 仍会照常跑完（它们不受影响），**只是汇总、协调、下一步派活和问题处理/上报被延迟到用户下次打开 Personal 窗口/发消息**（pending 已持久化，不会丢消息）；多步/跨项目链路会断在「等用户回来」；用户可能误以为任务还在跑。不做的最直接好处是省掉后台回合的 token。

**成本（token，量级估算，标注为粗估）**
- 一次唤醒 = 父会话一次普通回合：输入 ≈ 父会话当前上下文（Personal 通常 ~6k–15k tokens；项目总管视项目历史 ~10k–50k），输出 ≈ 200–600 tokens。若 provider 有前缀缓存，重复上下文按缓存价计费（通常 10%–25%）。
- 按主流模型价格粗估：Personal 一次唤醒约 **$0.01–$0.06（¥0.1–0.4）**；项目总管唤醒可能更高（上下文更大）。
- 典型一天（5 项目，各 1 次结果 + 偶发提问，合并后 ~3–6 次唤醒）：约 3 万–9 万输入 tokens/天，成本很小。
- 失控情况（不设策略、每个 worker 每次进度都唤醒）：5 项目 × 4 worker × 20 条进度/小时 = 400 次/小时 × 10k = **400 万输入 tokens/小时** → 必须靠策略禁止。
- 关键点：**不做 self-wake 并不省掉这些回合**——用户打开窗口时 pending 补投照样要跑一次；self-wake 只是把它提前，并可能多出「Personal 主动派下一步」的回合。真正的成本变量是**唤醒频率**，所以策略比开关更重要。

**推荐默认值（可配置，`[agents]` 下）**
- `background_wake = true`（默认开）。
- **只唤醒这些 kind**：`result`、`error/failed`、`blocked`、`question`（含 `needs_user`）、`clarify`（唤醒项目总管回答）、`clarify_answer`（唤醒 Personal 继续处理）；**永不唤醒** `progress`、`notice`（只进 pending/合并）；`clarify` 不计入用户唤醒。
- 合并窗口：到达消息先入 mailbox，**5s** 内的多条合并成一次注入（一条 digest 文本）。
- 冷却：同一收件人 **60s** 内最多唤醒一次；同一项目进度类 ≤1 条/30s。
- 每日上限：默认 **50 次**唤醒/天（超出后只入 pending + 标「需要处理」，不再自动起回合）。
- 用户关闭开关时：退化为「下次打开/发消息时补投 pending」。
- 同一会话正在 streaming 时：不额外唤醒，直接按 steer/followUp 排队（无额外回合）。

### 6.6 防消息风暴 / 控制 token（b）

| 机制 | 具体规则（默认值） | 防的是什么 |
|---|---|---|
| 1. 树形拓扑 | 只允许父↔子 + 用户通道；worker 不可找 Personal/用户；项目之间不直聊 | N×N 网状爆炸、越级打扰 |
| 2. 指针 + 黑板 | 消息只带结论 + refs；细节用 `project_status`/`subagent_status`/打开会话拉取；任务板/注册表是事实来源 | 长文本在 agent 间反复复制 |
| 3. 只报结论 | 自动回报只发生在 settle（终态）；不自动转发中间文本；显式 `progress` 也只写一句结论 | 每回合都刷屏、把工具输出互相转发 |
| 4. 合并/去重 | `progress` 同项目只留最新（30s 窗口）；`result` 5s 批合并；同 `(from,kind,summary)` 短窗口去重；`msg_id` 幂等；同项目同主题 24h 内合并到已有 `question_id` | 重复/连续小消息、重复问题 |
| 5. 节流/冷却/上限 | 每收件人唤醒冷却 60s；每日唤醒上限 50；每 Agent 每回合最多 1 次报告 + 1 次提问；同一 `question_id` 最多 3 轮 `clarify`；`waiting_agent`/`waiting_user` 期间不重复提问；`clarify` 不唤醒用户 | 唤醒风暴、重复提问、澄清空转 |
| 6. 禁止寒暄/确认 | 提示词 + 工具描述明确：不发「收到/好的/正在做」；不回复不需要行动的回报；只点名下一步要行动的人 | 无意义 token 消耗（参考 Alma swarm 规则） |
| 7. 层级汇报 | worker→项目（自动 settle）；项目→Personal（自动 settle + 关键问题）；Personal→用户（digest）。禁止跨层 | 所有 worker 直接打扰 Personal/用户 |
| 8. 回合/深度/并发上限 | 深度固定 3 层（worker 不可派生）；每项目总管活跃 worker **默认 3、可配 1..=4**（硬上限 4）；活跃项目总管 ≤8；全局活跃 worker 8–12；同一会话串行回合（pi 本身串行，Bridge mailbox 排队） | 递归失控、同时跑太多回合 |
| 9. 预算与压缩 | 沿用 pi 自动压缩；**Personal 强制启用**（5.11）；阶段 2 先做每项目/全局 token 计数与上限（聚合 `TokenUsage`），阶段 3 加预算自动降速（超限停自动唤醒/拒新 worker 并升级给用户） | 上下文/成本失控 |
| 10. 事件驱动、无轮询 | 不设心跳/定时 status 检查；状态查询只在需要时调；stall 只提醒一次（如 3 分钟无事件，阶段 2） | 空转回合 |
| 11. 人类直连不扩散 | 用户直接给项目总管发消息不广播给 Personal；项目在下次结算回报里带上结果（含用户答案）供 Personal 写记忆 | 每条用户消息都惊动 Personal |
| 12. 问题处理预算 | 每问题澄清 ≤3 轮、每轮 ≤4 问、`clarify`/`clarify_answer` ≤400 字；`ask_user` 卡片 ≤600 字；每回合 Personal 最多处理 4 个待决问题；同一时间 1 个待用户卡片（最多 3 问） | 澄清/上报刷屏与 token 浪费 |

**明确拒绝的反模式**：agent 之间自由群聊/互相确认；worker 直接向 Personal 或用户汇报；固定流水线状态机强迫每一步（「先 A 再 B 再 C」硬编码）；同步 `wait` 轮询；把完整 transcript/diff 塞进消息；每个心跳/进度都唤醒父会话；项目总管之间点对点私聊（MVP）。

### 6.7 工具 / 接口设计（c）

**Personal Agent（`role=personal` 激活的工具集）**

| 工具 | 参数 | 行为 / 返回 |
|---|---|---|
| `project_list` | 无 | 返回注册表项目数组：`{project_id, name, root, status, last_summary, agent_session_id, updated_at_ms}`；同时注入系统提示 `copie_projects` 段（≤8 项、只列摘要） |
| `project_create` | `name`, `root?`, `goal?` | 校验/规范化 root；**允许自动创建目录**：root 缺省时按 Personal 当前 cwd + 清洗后的 slug 创建（`mkdir -p`），显式 root 不存在也可创建；已存在非空目录直接登记；幂等（同 canonical root 返回已有项目）；写 `projects/<id>.json`（`created_dir`）；`spawn_child_inner(cwd=root, role=project, project_id, label=name)`；返回 `{project_id, agent_session_id, status, created_dir}` |
| `project_dispatch` | `project_id`, `task`, `mode?="auto"`, `IntentBrief?`（`goal`/`user_scenario`/`expected_outcome`/`scope_in`/`scope_out`/`assumptions`/`acceptance_criteria`/`dod`/`risks`/`refs`/`budget`）, `involved_projects?`, `allowed_roots?`, `ops?`, `memory_topics?`, `expiry_mode?`, `stale_ttl?`, `max_lifetime?` | 校验 project_id；任务 brief 要自包含（项目总管看不到 Personal 对话）；**IntentBrief 校验/渲染**为 `project_dispatch` 任务段（6.11.5；缺必填字段拒绝并返回缺项）；**跨项目任务声明**：`involved_projects`/`allowed_roots` + `ops`（`read`/`write`/`exec` 子集，默认全）→ Bridge 创建 task 级 grant（`granted_by=personal`，记录 dispatch/用户消息证据；`expiry_mode=task` 默认：任务结束/settle/取消失效，同一任务多回合有效；**不再默认 2h TTL**；时间兜底默认 24h 空闲超时 + 7d 最长寿命（可配）；可撤销）；`memory_topics` 限定只读目标项目记忆范围；Bridge 加 `[Message from Personal Agent]` 前缀，按 `auto`（idle→新回合 / 忙→followUp）/`steer`/`follow_up` 投递；返回 `{accepted, delivery, grant_ids?}`，不等待结果 |
| `project_answer` | `project_id`, `answer`, `question_id?`, `basis?` | 代答/用户答案/打回项目内决定；标 `kind=answer`，关闭对应 QuestionRecord（`source=personal|user`）；唤醒 `waiting_agent` 的项目；`basis` 可选、尽量标注（`memory:<id>` / `user_message:<session>:<msg>` / `conversation_context` / `inference` / `rule:<name>` / `coordination` / `project_decision`） |
| `project_clarify` | `project_id`, `question_id`, `questions[]`（≤4，每条含 `q`/`why`/`impact`） | 向项目总管澄清（6.4.5）；标 `kind=clarify`、`clarify_round+1`（最多 3 轮，Bridge 拒绝超限）；项目仍 `waiting_agent`；不唤醒用户 |
| `project_status` | `project_id?`, `detail?="summary"` | 拉取单个/全部项目状态；默认只返回摘要（**不列 worker**，归属拍板 5）；`detail="full"` 返回最近输出（有长度上限） |
| `memory_save` / `memory_update` / `memory_forget` / `memory_search` / `memory_read` | 见 5.10、6.4.8 | Personal 长期记忆（跨会话/跨目录）；用户回答/偏好写回（带 `key`/`scope`/`applies_to`/`source`/`expires_at?`）；经 Bridge control RPC；**scope 强制**：caller 由 Bridge 绑定，Personal 默认 global、可显式读写 project；项目总管仅 own project + 只读 global（**有跨项目执行 grant 时可带 `grant_id` 只读目标项目相关记忆**，默认 MEMORY/topics/archive 摘要，不含 sessions/daily；不写对方/不复制）；越权返回 `E_SCOPE_DENIED`/`E_SCOPE_AUTH_REQUIRED`；每个 scope 独立索引/路径 canonicalize 校验（memory 文档 4.4/4.5/4.6） |
| `memory_candidates` / `memory_promote` / `memory_reject` / `memory_feedback` / `memory_demote` | 见 memory 文档 5.10 | **仅 Personal**：列晋升候选（紧凑摘要）、确认后写 global（`USER/MEMORY/RULES/topics/lessons`；阶段 2 `playbooks`）+ `copie-meta` 来源/证据/置信度/有效期 + 备份/审计、驳回候选、记录反馈调分/降级；候选由项目总管 `promote_hint` 或项目归档摘要自动生成；自动晋升默认关（Tier A 仅显式用户全局偏好直写，记录原话证据）；每次审阅 ≤3 条/卡 ≤600 字，每日晋升 ≤5 |
| `cross_project_grants` / `cross_project_revoke` | `project_id?`, `grant_id?` / `grant_id` | **Personal（或用户）**：查看跨项目执行 grant（谁授权/范围/ops/`expiry_mode`/失效时间/是否一次性/证据/父子）；撤销 grant（子 grant 级联，立即生效，写审计）；也可经 `project_status(detail="grants")` 查看 |
| `ask_user` | `background`, `question`, `options[]`, `recommendation`, `project_id?`, `question_id?`, `urgency?` | 结构化上报用户（6.4.7）：Bridge 写 QuestionRecord、关联项目并置 `waiting_user`、返回 `question_id`；Personal 在回复中输出 Markdown 卡片（阶段 2 渲染交互卡片）；同一问题不重复发 |
| （可选，阶段 2）`project_update` / `project_archive` | `project_id`, 字段 | 重命名/改目标/归档（归档只改注册表，不删会话） |

> **授权有效期（v11，详见 memory 4.5.2）**：不再默认 2h TTL。主机制是生命周期绑定：Personal dispatch 默认 `expiry_mode=task`（任务完成/settle/result/取消/会话结束失效，多回合有效）；用户直接指令/确认默认 `task`，可选 `once`/`session`/`long_term`（长期仅用户显式）；worker child 继承父生命周期且不能更长；`ProjectLink` 沿用自身有效期。时间只做兜底：默认 **24h 无授权活动**自动失效（滑动续期，活跃长任务不会 2h 中断）+ **7d 最长寿命**（可配，活跃可续；超期需 Personal/用户确认）；2h 仅作为敏感项目可选短 TTL，不是默认。失效原因写审计（`task_end|session_end|once_used|stale|max_lifetime|revoked|archive|root_changed|expired`）。

**Project Agent（`role=project` 激活，即项目总管）**

| 工具 | 参数 | 行为 / 返回 |
|---|---|---|
| 只读/验收检查工具（管理角色） | — | **禁 `edit`/`write` 与实现类命令（工具层硬约束，6.11）**；保留 read/grep/find/ls + 只读/验收命令（测试/构建/lint/状态查询；可配置收紧为只读，重型验证交 verify worker）；实现/修改/调研/验证交 worker；**跨项目/跨目录软边界（memory 4.5）**：默认 own project root 内只读/验收；跨 root 需有效 grant（路径/ops/有效期校验），无授权返回 `E_SCOPE_AUTH_REQUIRED` + 可操作提示；放行/拒绝写审计（`~/.copie/audit/cross_project.jsonl`）；不是硬性路径沙箱（bash 路径检测尽力而为） |
| `subagent` / `swarm` / `subagent_send` / `subagent_status` / `subagent_abort` | 现有参数 + `worker_function?`（`dev`/`verify`/`review`/`research`/`docs`/`general`）+ `TaskBrief?`（`goal`/`scope_in`/`scope_out`/`assumptions`/`acceptance_criteria`/`dod`/`refs`/`constraints`/`output_contract`）+ `grant_id?`/`cross_project?` | 现有能力；`subagent`/`swarm` 增加可选 `cwd`（阶段 1 默认项目根）；**TaskBrief 校验/渲染**为 `worker_brief`/`reviewer_brief` 任务段（6.11.5）；**跨项目下放**：带 `grant_id` + 目标时 Bridge 创建 narrowed child grant（范围/ops ≤ 父、同 expiry、父撤销级联），worker 无 grant 默认拒绝；**活跃 worker 默认 3、可配 1..=4**（超限拒绝并提示）；只能操作自己的直接子会话 |
| `subagent_report`（扩展） | `message`, `kind: "progress"\|"result"\|"question"\|"blocked"\|"clarify_answer"`, `needs_user?`, `question_id?`, `reply_to?`, `options?`, `recommendation?` | 上行到 Personal：`progress` 合并不唤醒；`result` 终态；`question/blocked` 置 `waiting_agent` 并唤醒 Personal（`needs_user` 仅建议，Personal 审核代答/澄清/上报）；`clarify_answer` 回答 Personal 澄清（`reply_to`、`question_id`） |
| `memory_search` / `memory_save`（项目 scope） | 见 5.10 | 项目级长期记忆（`project:<id>` 独立子树）；仅 own project 读写；启动/resume 时自动注入 ≤1k tokens；不得读其他项目（**有跨项目执行 grant 时可带 `grant_id` 只读目标项目相关记忆**：默认 MEMORY/topics/archive 摘要，按 `memory_topics` allowlist，不含 sessions/daily；不写对方、不复制到己方）；global 只读（用户偏好/规则）；worker 无工具；`memory_save(kind=lesson|pattern|rule, promote_hint=true)` 仅生成全局晋升候选（不写 global、不能读候选队列/promote） |
| `request_cross_project_access` | `target_project_id?`/`target_root?`, `ops[]`, `reason`, `paths?`, `topics?`, `expiry_mode?` | 发起跨项目执行授权请求：当前用户消息/已有 dispatch grant 已覆盖 → 自动批准并创建 grant（`granted_by=user`，记录证据，默认 `expiry_mode=task`）；否则创建 pending 请求并通知 Personal/用户确认（用户可选 `once`/`task`/`session`/`long_term`）；未批准前不能跨；返回 `{grant_id?|pending_id, status}` |
| `cross_project_grants` | `project_id?`, `grant_id?` | 查看自己相关的 active/pending/expired/revoked grant（范围/ops/有效期/证据） |
| 自动 settle 回报（非工具） | — | 项目总管每回合结束自动 `result` 给 Personal（无论 `RunTrigger`），与显式 `result` 去重 |
| 直接问用户（非工具，可选） | — | 在自己的会话输出问题 + `subagent_report(kind="question", needs_user=true, question_id?)` 通知 Personal；用户在该会话回复即可继续；结算 `result` 带答案供 Personal 写记忆（6.4.11） |
| （可选，阶段 2）`ask_user` | `question` | 项目角色专用：在自身会话写问题 + 置 `waiting_user` + 通知 Personal 指针（比让模型记得同时发 report 更稳） |

**Worker（`role=worker` 激活）**

| 工具 | 行为 |
|---|---|
| 按 `worker_function` 收窄的工具 | dev：完整编码工具；verify：只读+测试/构建；review/research：只读；docs/general：按 brief 收窄；限 brief 范围/授权路径/ops（6.11.1） |
| `subagent_report` | 只允许发给自己的父（项目总管）；`kind=progress\|question\|blocked\|result`；Bridge `require_child_of` 拒绝其他目标 |
| `swarm_post` | 仅 swarm worker：写共享任务板（现状） |
| 自动 settle 回报 | 现有：`RunTrigger::Task` 回合结束自动回报父会话（保留） |

**Bridge 侧接口（control RPC / Command）**

- `handle_rpc` 新增：`project_list`、`project_create`、`project_send`（dispatch/answer 共用，按 `kind` 区分）、`project_clarify`、`project_status`、`ask_user`、`question_answer`、`personal_relocate`（或走 UI `Command::RelocatePersonal`）。
- `report`（现有）：接受 `needs_user`/`question_id`/`reply_to`/`options`/`recommendation`；`role=project` 的 `question/blocked` 置项目 `waiting_agent`（不直接 `waiting_user`），由 Personal 审核后 `project_answer`/`project_clarify`/`ask_user` 推进；`clarify_answer` 回到对应 `question_id`；回报目标固定为注册表/`SubagentRecord` 里的 Personal 父会话；`role=worker` 固定为项目父会话。
- **QuestionStore**（新增）：`~/.copie/questions/<question_id>.json`，Bridge 唯一写者；状态机校验（`clarify` ≤3 轮、未 `ask_user` 不得 `waiting_user`、同项目 24h 合并）；`agent_settled` 检查未处理问题并提醒一次；重启恢复/审计。
- **投递策略引擎**（新增，纯逻辑可单测）：`enqueue(recipient, Message)` → 合并（progress/result 窗口）→ 去重 → 决定是否唤醒（kind + 冷却 + 每日上限 + 开关）→ 有 worker 直接 Inject；无 worker 且允许唤醒则 `start_resume`（启动时 `take_pending` 消费）；否则落 pending。计数器（今日唤醒数、每收件人最近唤醒时间）存内存 + 可选落盘。
- `SubagentStore`：`reparent_children(old,new)`、`move_pending(old,new)`、`status` 增加 `waiting_agent`/`waiting_user`；`SubagentRecord` 加 `role/project_id/needs_user/question_id`。
- **项目级记忆隔离（`memory.rs`）**：caller 绑定（role/session/project_id）；每个 scope 独立索引（global `memory/index.json`、项目 `projects/<id>/index.json`）；`E_SCOPE_DENIED`；路径 canonicalize 防穿越；项目总管会话归档落 `projects/<id>/sessions/<sid>/`；项目归档只读/删除确认/id 不复用；阶段 2 `ProjectLink`（`~/.copie/project_links.json`，只读/allowlist/过期/撤销）。
- **记忆晋升（`memory.rs` + `promotion/`，memory 文档第 5 节）**：`candidates.json` 状态机（pending/needs_user/approved/rejected/merged/conflict/expired）；`promote_hint`/归档摘要生成候选；`normalized_key` 本地去重/合并/冲突检测（零 LLM）；`memory_promote` 写 global 目标文件 + 内联 `copie-meta`（来源项目/证据/置信度/有效期/确认者）+ 索引 + 备份/审计；`memory_feedback`/`memory_demote`；源项目 `promoted_to_global`；Tier A 仅显式用户全局偏好；自动晋升默认关（阶段 2 可选、严格门槛、probation）；项目总管无 global 写权；候选 ≤100、每日晋升 ≤5。
- **跨项目执行软边界（`grants.rs` 新增 + `memory.rs`，memory 4.5）**：`CrossProjectGrant`/`GrantStore`（`~/.copie/grants/cross_project.json`，单写者/锁/原子写/重启恢复/过期清理）；grant 创建来源（dispatch 声明、用户直接指令识别、用户确认、阶段 2 ProjectLink 仅记忆只读）；文件/执行路径策略检查（canonicalize，own root 放行；跨 root 需 active grant 匹配 ops/allowed_paths/expiry/once；`E_SCOPE_AUTH_REQUIRED` 带 required/how_to_authorize/request_tool；bash 尽力而为）；worker child grant（只能收窄/同 expiry/父撤销级联）；记忆只读校验（带 `grant_id`，默认 MEMORY/topics/archive 摘要，不含 sessions/daily；永远拒绝写对方）；审计 `~/.copie/audit/cross_project.jsonl`（allow/deny/grant/approve/revoke/expire/worker child/跨项目记忆读，滚动上限）。
- 消息持久化：MVP 复用 `pending-*.json`（存 `Message` JSON 行或带前缀文本）；阶段 2 可加 `~/.copie/messages/<session>.jsonl` 审计。

### 6.8 分阶段落地（d：MVP 先做什么）与风险

**MVP（阶段 1，与第 8 节合并落地）**
- 树形拓扑 + 归属强制（Personal 只操作项目总管；worker 归项目总管）+ 角色化工具矩阵：Personal（`project_list/create/dispatch/answer/clarify/status` + `ask_user` + `memory_*`；禁写/执行）、项目总管（**管理角色：禁 `edit`/`write`/实现类命令**；只读/验收检查 + `subagent/swarm` + `subagent_report` 扩展 `needs_user`/`clarify_answer` + 项目记忆）、worker 按 `worker_function` 收窄工具（6.11）。
- 项目创建允许自动建目录（`created_dir`）；项目总管 worker 上限默认 3（可配 1..=4），活跃判定只算 `running`/`starting`。
- 记忆 MVP（5.10 / `docs/personal-agent-memory.md`）：`MEMORY.md` + `USER.md` + `topics/` + `index.json` + `memory_save/update/forget/search/read` + 每回合 `copie_memory` 注入 + 压缩归档/active-work 台账；**全局晋升 MVP（零额外 LLM）**：`promote_hint`/归档摘要生成候选 + `memory_candidates/promote/reject/feedback/demote` + Personal 汇总用户确认（≤3 条/卡）+ 写 global（来源/证据/置信度/有效期 + `copie-meta`）+ 备份/审计 + 同 key 去重 + Tier A 显式全局偏好直写；自动召回 top-3、daily、playbooks、自动晋升/小模型整理放阶段 2。
- 强制压缩（5.11）：Personal/项目总管启用自动压缩（阈值默认 80%，Personal 推荐 75%）；Personal 专用摘要指令（保留决策/等待项/指针）。
- 消息只报结论 + 指针；`summary` 上限 800 字；settle 自动回报（项目角色）。
- 投递策略引擎最小版：progress 合并（30s，只留最新）、result 5s 批合并、`msg_id` 去重、唤醒策略（仅 result/blocked/question/clarify/clarify_answer；冷却 60s；每日上限 50；默认开；可关）。
- **角色化系统提示词 MVP（6.11）**：`assets/prompts/` 分层（`common/base.md` + `roles/personal.md` + `roles/project_lead.md` + `roles/worker_base.md` + `roles/worker_functions/{dev,verify,review,research,docs,general}.md` + `tasks/{project_dispatch,worker_brief,reviewer_brief}.md` + `manifest.json`）；`pi_backend/prompts.rs` 加载/校验/渲染/预算；`base_options` 拼静态段（公共+角色/功能），任务段作为任务首条消息，动态上下文走 `before_agent_start`；Personal v7 / 项目总管 v7（管理角色，不写代码）/ Worker v4；黄金测试/预算检查/权限测试；6.4.10 保留素材/回退；零额外 LLM。
- **Personal 助理澄清/代答/上报（6.4）**：`needs_user` 新语义（建议而非命令）、`QuestionRecord`（`~/.copie/questions/`）、`project_clarify`/`clarify_answer`（≤3 轮）、`ask_user` + Markdown 结构化卡片、Personal/项目总管 prompt 草案、代答软判断/自检/透明告知（尽量标注依据）、用户回答写回记忆、硬升级规则、超时/上限。
- **跨项目共享推荐（memory 文档 4.4.1）**：默认 **a+b**（项目完全隔离 + global 只读共享用户偏好/规范；跨项目信息由 Personal 转发并写入目标项目，带 `source_project`）；**明确依赖时阶段 2 升 c**（`ProjectLink` 只读共享：allowlist/`visibility=shared`/有效期/撤销）；**3+ 强关联项目/产品线阶段 3 再考虑 d**（项目组/共享工作区）；文件型契约放仓库 `contracts/`/`AGENTS.md` 或只读镜像（e 补充）；**同一仓库/同一代码库直接合并为一个项目**；默认不共享、不做 live 全量读、不合并两个项目记忆库。
- 项目总管直问用户（可选通道 B）：自身会话问题 + `subagent_report(question, needs_user=true)` 通知 Personal；用户在该会话回答后 `result` 带答案，Personal 补记记忆。
- pending 消费点扩到 `Send`/`Watch`；`start_resume` 唤醒；`project_status` 默认不列 worker。
- 不做：自定义卡片渲染（交互按钮/问题中心）、token soft/hard 预算与自动降速（阶段 2/3）、项目间私聊、stall 提醒、审计日志、分类器、embedding 检索；MVP 已有结构硬上限（注入/检索/消息/澄清/并发/唤醒/候选/压缩）+ 角色化提示词（公共/角色/任务段预算）+ 成本与效率规范。

**阶段 2**：角色提示词 manifest/版本/hash、任务段截断日志与按层 token/缓存指标、提示词遵循度评估集（20–50 例）与 A/B、可选 reviewer/verifier 只读功能段按风险启用；自定义消息渲染（项目回报/问题卡片交互：选项按钮/自定义/稍后提醒/跳转项目会话）、问题中心/审计列表、代答记录查看/撤销、偏好管理 UI、项目总览面板、`ask_user` 工具（项目角色）、stall 提醒（一次）、唤醒/上限设置 UI、消息审计日志、项目重命名/归档、每项目模型、用量显示、通知、可配澄清轮次/超时/卡片合并；**记忆晋升阶段 2**：跨项目重复检测/置信度、`playbooks/<slug>.md` + 索引 hints、`memory_review` 审阅入口/设置页、冲突审阅、过期/stale、反馈自动调分/降级、可选自动晋升（默认关、probation）、可选小模型整理（默认关、预算封顶）。
**阶段 3**：角色提示词按 profile 的模型分级/A-B 校准、playbook/技能驱动的任务段模板优化（不堆长 prompt）；每项目/任务 token 预算与自动降速（聚合 `TokenUsage`，超限停止自动唤醒并升级给用户）、模型分级、worktree 隔离、可选项目间点名（经 Personal 转发）、模板/脚手架、轻量分类器；**记忆晋升阶段 3**：效果评估（完成度/返工/纠正聚合）、playbook 导出 pi skill/项目模板、可选 embedding 辅助去重/检索、可选后台 consolidation（预算封顶）；**v17 调研增强（阶段 3，见 10.9）**：模型分级/便宜 worker、缓存命中优化、模型效率 A/B、跨项目 playbook 复用、单位 token 完成度持续校准；不做高并发子代理/默认 agent teams/全历史 fork/额外 LLM 反思默认。**效率×成本阶段 3**：模型分级/自动降速、任务/项目预算自动校准（实测 soft/hard）、成本-质量 A/B 评估；**意图与完整交付（§7 阶段 3）**：从验收通过任务/纠正沉淀 DoD/意图/领域 playbook（候选→确认→全局/项目，复用 memory §5）、跨项目 spec/契约模板、按任务阶段模型分级、A/B 校准假设/澄清阈值与预算、可选 self-critique/reflexion（预算封顶、默认关）、评测集扩展与自动验收、单位 token 完成度持续优化（目标相对基线 +20%+，质量不降）。

**本方案风险**
- 策略默认值过松 → 唤醒/消息仍多；过紧 → 用户觉得「怎么不告诉我」。需要暴露计数器（每日唤醒数/消息数）并允许设置；MVP 先保守（只终态唤醒）再观察。
- `needs_user` 的直问用户可能被忽略/绕过 Personal 导致不同步 → 侧栏「需要处理」+ Personal digest 提醒；直问同时通知 Personal、结算 `result` 带答案、Bridge 提示补记；阶段 2 桌面通知。
- 过度代答/误答 → 软约束靠自检（依据？符合用户意图吗？不确定就不代答）、尽量标注依据、透明告知、可纠正、硬规则不可代答（6.4.4/6.4.6）。
- 澄清循环空转/成本 → 3 轮上限、一次 ≤4 问、字数上限、超时默认、Bridge 拒绝超限、每回合处理数上限（6.4.5/6.4.9/6.10）。
- 模型不遵守 prompt（该澄清不澄清/该问不问/原样转发）→ Bridge 状态机兜底（`needs_user` 不直接置 `waiting_user`；`clarify` 轮次上限；只有 `ask_user`/直连才置 `waiting_user`）+ `agent_settled` 检查未处理问题提醒一次。
- 唤醒成本随父会话上下文增长 → 保持 Personal 上下文精简（项目清单 + 摘要）、80% 自动压缩、每日上限兜底。
- 消息格式/工具增多增加模型选择负担 → 角色化工具矩阵按需给（Personal 只多 `project_clarify`/`ask_user`，项目只多 1 个 kind 参数）；不做协议栈。
- 项目总管重挂（5.9 切目录）若用元数据优先需改 `sessions.rs` 映射，注意与并行代理/侧栏测试兼容。

### 6.9 协作架构的独立判断：树形是否最优？

**结论先行**：树形**不是普适最优**，但在 copie 当前约束（单用户、多项目、编码为主、token 硬约束、侧栏嵌套/父子归属/权限已有）下是**最稳的骨架**。我推荐的不是纯树，而是**混合架构：树形问责 + 黑板状态 + 事件驱动投递 + 按需/临时团队**——树形只负责「谁负责、谁出预算、向谁升级」，内容尽量走黑板（pull），而不是逐层转述。

**市场思路盘点与取舍（无网络，基于公开知识）**

| 形态 | 代表做法 | 优点 | 代价 / 不适用 |
|---|---|---|---|
| 树形 supervisor / orchestrator-worker | Anthropic 多 Agent 研究系统、LangGraph supervisor/hierarchical teams、CrewAI hierarchical、AutoGen group chat manager | 责任/权限/预算清晰；O(N) 边；易调试与升级 | hub 串行瓶颈；层层摘要会丢信息（telephone game）；容易过度升级/等待 |
| 扁平 handoff / triage | OpenAI Agents SDK / Swarm（triage → specialist handoff）、Claude Code 主 Agent + Task 子 Agent | 路由轻、延迟低； specialist 上下文干净 | 无长期 owner；多写者冲突；长任务/多项目时状态难追踪 |
| 扁平 peer 群聊/辩论 | AutoGen GroupChat、多 Agent debate | 开放式推理/评审质量可能更高 | N² 通信、token 爆炸、易发散；不适合常规编码与成本硬约束 |
| 固定 SOP 流水线 | MetaGPT、ChatDev（PM→架构→工程→QA） | 角色分工清楚、可预测 | 流程硬编码，遇到新任务僵硬；不适合「灵活但可控」的诉求 |
| 事件驱动 / 黑板（无中心） | Blackboard 架构（Hearsay-II）、actor/mailbox、pub-sub | 解耦、可扩展、容错；状态与通知分离 | 没有 owner 容易「谁都能写、没人负责」；需要调度/锁/优先级，对 3~5 项目 + 单用户过重 |
| Orchestrator + 共享 ledger | Microsoft Magentic-One（orchestrator + task ledger + progress ledger + 专家 agent，可重规划） | hub 管计划/进度，状态放共享 ledger，专家可替换 | 仍是 hub 串行；ledger 需要维护成本 |
| A2A / 去中心化协议 | Google A2A（agent card、task 状态机、input-required、artifact） | 跨组织/跨厂商互操作；任务状态清晰 | 协议栈重；单机单用户不需要发现/跨域；但可取其状态机与 `input-required` |
| 动态团队 / 市场 | Contract Net 招标、按任务组队 | 灵活、按需扩缩 | 调度/竞价开销大；小规模不划算（轻量版：项目总管按阶段临时派 worker） |

**为什么树形常见但不是必然**
- 树形的真正优势在**问责、预算与升级路径**，不在信息传输。内容经父节点转述会损失细节、增加回合与 token。
- 多 Agent 的收益主要来自两件事：**并行**（独立子任务同时做）与**上下文隔离**（不把大块材料塞进主上下文）；代价是**上下文重载**（每个新 Agent 都要重新读上下文）、**沟通回合**、**信息损失**。所以「多开 Agent」本身不提升质量，只有在能并行、需要独立验证或需要隔离大上下文时才划算。
- 对编码任务（高耦合、共享文件/上下文），一个强 Agent 带着完整上下文往往优于多个 Agent 互相转述；多 Agent 最有价值的场景是：**独立评审/测试（实现 + 验证配对）、大范围调研/检索、真正独立的前后端/模块拆分**。

**我（作为 AI Agent）推荐的相处方式**
1. **默认单线程，例外才并行**：项目总管负责核心设计/拆解/集成/验收（管理，不直接写代码），实现交 worker；小任务 1 个轻量 worker（短 brief/批量合并/优先复用），只在能并行或需要独立验证时加 worker（1~3 个，最多 4）。非平凡改动推荐「1 实现 + 1 验证（review/test）」配对，质量收益最高、成本可控。
2. **层级只用于问责/预算/升级**：Personal 对项目总管是助理/守门人（分析、查记忆、澄清、代答、必要时上报，见 6.4），不是传话筒；项目总管拥有自己团队的决策权（只在 6.3/6.4.6 规则下升级）。
3. **内容走黑板，通知带指针**：注册表/任务板/记忆是事实来源；消息只带结论 + refs；需要细节就 pull（`project_status(detail="full")`/读 board/看会话），不把 transcript/diff 转发。
4. **异步事件驱动，不群聊不轮询**：settle/question/blocked 事件触发投递；合并/节流/self-wake；不设心跳；不阻塞等待。
5. **结果单点汇总**：worker → 项目总管（自动 settle），项目总管聚合后**一条** `result` → Personal；Personal 不直接接收 worker 逐条回报（拍板 5 + 降 token）。
6. **按需存在 + 临时团队**：项目注册表/记忆长期存在；项目总管会话空闲即回收（已有 30 分钟，可显式 sleep），下次 `project_dispatch` 再 `start_resume`；worker 只存在于任务期间，按阶段组队（架构分析/方案/开发/测试），完成即停。这就是「项目总管按需存在 + 动态组队」的轻量版本，不引入调度器。
7. **反驳「worker 直接向总管汇报、结果汇总给 Personal」**：这里的「总管」若指 Personal，就违反了归属（Personal 只管项目总管，拍板 5）且会造成跨层噪声；正确的「单点汇总」是 **worker → 项目总管 → 一条 result → Personal**。若指项目总管，那就是本方案现状。Personal 想直接看细节，用 pull（只读黑板/项目摘要），不要让 worker 逐条发消息。
8. **反驳「树形必然」**：树形在问责上最优、在信息流上不是；所以保留**两种有限横向通道**：(a) 只读黑板（任何角色可按权限 pull，不产生回合）；(b) 受控 consult（阶段 3：项目 A 需要项目 B 的信息时，经 Personal 转发一条消息，不经多跳、不直连）。另可选 **handoff**（阶段 3：用户点开项目会话深聊，或 Personal 把对话交给项目总管；归属/回报不变）。
9. **反驳「扁平/黑板最先进」**：扁平多 Agent 在编码任务上会争抢文件/上下文不一致/重复劳动（`docs/parallel-agents-research.md` 的文件触达冲突也说明并行需要协调）；无主黑板会失控。因此用「树形定 owner 与预算 + 黑板存状态 + 事件驱动投递」三者组合，而不是只选一种。

**何时应该改架构（可证伪信号）**
- 若 Personal 成为瓶颈（大量简单问答/等待 Personal 回合）：把更多决策下放给项目总管，或提供 handoff；不是换掉树形。
- 若项目内 worker 需要频繁直接协作（> 3~5 次/任务）：先让项目总管把任务拆得更独立；仍不行再考虑项目内共享任务板协作（仍不私聊）。
- 若成本主要来自 worker 启动而非通信：减少 worker 数/合并任务，而不是改拓扑。
- 若任务变成开放式研究/头脑风暴：可临时用「多 worker 并行调研 + 项目总管汇总」，仍不需要 peer 群聊。

### 6.10 归属、并发与成本硬约束（拍板 5/6）

> 与第 7 节配套：第 7 节负责「意图准确 + 完整交付」以提高单位 token 完成度（默认 L2 完整切片、IntentBrief/DoD、先查后问、按风险验证）；本节负责结构硬上限与 soft/hard 预算、静态规则 + 动态注入 + Bridge 强制。二者共同构成效率 × 成本总则。
>
> **v17 调研强化（详见 10.8/10.9）**：效率 × 成本是最高原则，核心是**单位 token 效果最大化**；新增工具输出预算/溢写（预览+spill）、零 LLM 归档/fresh-window 压缩选项、durable token 计量（缓存/失败/重试）+contextPressure、AGENTS/项目指令字节预算、子 Agent fresh brief/复用/模型工具分级、skills 渐进披露、验收驱动/风险分级验证；明确不做高并发/agent teams/全历史 fork/额外 critic/always-on/重插件化（token 成本高）。

**总则：效率 × 成本（v12，最高优先级权衡原则之一）**

- **目标函数**：`净收益 = 质量/完成度 + 时间节省 − token 成本 − 协调/返工成本`。在满足质量/验收/安全/硬规则的前提下，最小化 token 与延迟；**不为省 token 牺牲安全/硬规则/验收，也不为低价值步骤烧 token**。
- **可量化口径（默认值/上限）**：
  - **结构硬上限（MVP 已生效）**：注入（Personal ≤3.5k、项目总管 ≤1.8k、worker 0）；检索（Personal ≤3 `search` + ≤2 `read`/回合；项目总管 ≤3；跨项目/链接 ≤1 次/回合 ≤1k；单次 `read` ≤1.5k；`search` 8/20 条）；消息（`clarify`/`clarify_answer` ≤400 字、`result` summary ≤800 字、`ask_user` 卡片 ≤600 字 ≤3 问）；澄清（≤3 轮 ×≤4 问）；并发（项目 worker 默认 3、可配 1..4；全局 worker 8–12）；唤醒（progress 合并 30s、result 5s 合并、冷却 60s、每日上限 50）；记忆（条目 ≤500/项目 ≤200；候选 ≤100；审阅 ≤3 条/回合；每日晋升 ≤5）；压缩（Personal 默认 80%/推荐 75%；`reserveTokens`/`keepRecentTokens`）；归档/摘要零额外 LLM；整理/自动晋升/embedding 默认关。
  - **任务级 token 预算（阶段 2 计量后生效，可配；MVP 先结构上限 + 计量）**：每任务/项目/每日 soft 80%（提醒/降级：减召回、减并发、合并汇报、压缩）、hard 100%（停止自动唤醒/新派发/新 worker，压缩并用 `ask_user` 升级）；初始建议默认值（**示例值，阶段 2 实测校准**）：简单问答/路由 0 worker + ≤1 Personal 回合；普通项目任务 soft 150k/hard 300k tokens；大型/多 worker 任务按项目配置；soft/hard 比例固定 80%/100%。
  - **派发 vs 自己做**：`派发收益 = 并行节省时间 + 独立上下文收益 + 验证质量收益`；`派发成本 ≈ worker 启动/上下文加载（~5k–20k tokens）+ 回报/集成回合 + 协调风险`；预期 <5–10 分钟/单步/顺序依赖/需全项目上下文 → 自己做；独立并行/大块调研/实现+验证配对 → 派 worker（默认 1–3，最多 4）；Personal 能从记忆/注册表/摘要回答 → 不派、不唤醒。
  - **何时多花 token 换质量**：架构决策/方案权衡、不可逆/破坏性操作、安全合规、验收/复核、根因调试、用户意图不确定/硬规则、跨项目契约/冲突、高返工成本；可用更强模型/额外验证/review/澄清（仍在上限内）。
  - **何时省**：例行状态/进度（pull/合并，不唤醒）、机械并行/格式/批量（便宜子任务/脚本）、重复查询（记忆/黑板/本地检索/缓存）、寒暄/确认（禁止）、全文/日志/diff 传输（用指针/refs）。
  - **降级/超限**：soft 80% 减召回/并发/汇报/澄清；hard 100% 停止自动动作、压缩上下文、升级用户；超 worker 上限排队/自己做；绝不静默失败/无限重试；安全/硬规则不因省 token 跳过。
- **各章节对齐检查（v12）**：

| 章节/机制 | 现有规则 | 与总则一致性 |
|---|---|---|
| 派发规则（6.10 表） | 项目总管不写代码：小任务也派 1 个轻量 worker（短 brief/批量合并/优先复用）；只读/协调/验收无代码改动自己做；1–2 实现+验证；默认 3 上限 4 | ✅ 一致（效率/成本显式权衡） |
| 澄清/上报（6.4.5/6.4.9） | ≤3 轮 ×≤4 问、≤400 字；卡片 ≤600 字 ≤3 问；每回合 ≤4 问题；10/30min | ✅ 一致（限制空转与打扰） |
| 记忆注入（5.10/3.4） | Personal ≤3.5k、项目总管 ≤1.8k、worker 0；按优先级裁剪 | ✅ 一致（硬上限） |
| 检索（5.10/3.5/4.6） | 每回合次数上限、单次 ≤1.5k、top-3 ≤800、本地 BM25/无 embedding | ✅ 一致 |
| 压缩（5.11/3.8） | Personal 强制、默认 80%/推荐 75%；archive/摘要零额外 LLM | ✅ 一致 |
| 唤醒（6.5/6.6） | 仅终态/阻塞/提问唤醒；合并 5s/30s；冷却 60s；每日上限 50 | ✅ 一致 |
| 汇报（6.6） | summary ≤800 字；progress 合并；禁寒暄；只报结论+指针 | ✅ 一致 |
| 跨项目授权（4.5） | 生命周期绑定（task/once/session/long_term）+ 24h 空闲兜底 + 7d 最长寿命；不再默认 2h | ✅ 一致（避免长任务中断/反复授权；也不长期敞口） |
| 提炼晋升（5.4/5.10） | 候选 ≤100；审阅 ≤3 条/回合 ≤600 字；每日晋升 ≤5；MVP 零额外 LLM；整理默认关（≤4k in/≤1.5k out，≤1 次/天） | ✅ 一致 |
| 并发/模型分级（5.6/6.10） | worker 默认 3/上限 4；全局 8–12；Personal 强模型、项目可配模型 | ✅ 一致 |
| 阶段对齐 | MVP 结构硬上限 + 提示词规则；阶段 2 计数/soft-hard 预算 + `copie_budget` 动态注入（v22 已落项目日预算与每日用量持久化；v23 已落按任务预算、按任务归属与 hard 拦截新 worker；自动降速不做无数据支撑的自动换模型，保留 soft 提示）；阶段 3 自动降速/模型分级 | ✅ 一致（5.6/6.8/7 已同步） |

**最重要的 5 条可执行规则（不是口号）与验证**：

1. **能自己做/能直接答就不派、不唤醒**（Personal：记忆/注册表/摘要能答 → 直接答；项目总管：只读/协调/验收无代码改动 → 自己做；代码改动不自己做，派 1 个轻量 worker，短 brief/批量合并/优先复用）。**验证**：指标=派发率（派发数/任务）、无进展唤醒率、每任务 agent 回合数；单测/集成=能从注册表/记忆回答不触发 `project_dispatch`、`project_status` pull 不唤醒、progress 不唤醒；预算检查=无意义派发/唤醒计数阈值告警。
2. **每次派发必须有自包含 brief + done 标准 + refs；禁止转发全文/日志/transcript**。**验证**：指标=消息平均长度/超限率、summary ≤800 合规率、worker 重问率/返工率、worker 启动 tokens；单测=消息截断/长度校验、`result` summary 上限、progress 合并/去重；集成 eval=worker 无需追问即可完成率。
3. **质量节点多花、机械节点省**：架构/不可逆/安全合规/验收/根因/高返工成本用更强模型/额外验证/review/澄清；机械并行/格式/批量用便宜子任务/脚本；重复查询走记忆/黑板/本地检索。**验证**：指标=验收通过率、返工率、缺陷逃逸、按节点类型 token 分布/成本-质量曲线；预算检查=关键节点可申请上浮并记录理由，机械任务不得用高成本模型/多 worker；A/B 对比（同任务质量 vs token）。
4. **预算 soft 80%/hard 100% 硬执行**：soft 减召回/并发/合并汇报/压缩；hard 停自动唤醒/新派发/新 worker + 压缩 + `ask_user` 升级；安全/硬规则不跳过；不静默失败/无限重试。**验证**：指标=预算超限率、hard-stop 次数、升级率、超限后任务完成率；单测=TokenUsage 累计触发 80% 降级/100% 停止自动动作/升级、无静默重试、超 worker 上限排队/自己做；预算检查=模拟任务/项目/每日超限、注入截断、澄清/消息上限。
5. **记忆/通信预算硬上限 + 零额外 LLM**：注入 3.5k/1.8k/0、检索/读取上限、消息/卡片/澄清/候选/审阅/晋升上限、归档/摘要零额外 LLM、整理/自动晋升/embedding 默认关。**验证**：指标=每回合注入 tokens、检索次数、候选/审阅 tokens、记忆整理成本、每日唤醒数；单测=裁剪优先级/截断、scope/预算拒绝、消息合并/去重/唤醒策略、澄清轮次拒绝、候选/审阅上限、压缩归档零 LLM；预算检查=默认关开关、每日上限计数器、超限降级/拒绝。

**归属（拍板 5）**
- Personal 只管理它派出的项目总管：`project_*` 只按 `project_id` 操作项目总管会话；无任何直接操作 worker 的工具。
- 项目总管管理自己派出的 worker；worker 不能找 Personal/用户、不能派生、不能跨项目（`require_child_of` 强制）。
- `project_status` 默认只返回项目摘要（不含 worker 列表）；Personal 需要 worker 信息时向项目总管发消息或 `detail="full"`（仍限长度）。

**并发上限（拍板 4，可配置）**
- `[agents] project_workers = 3`（默认 3，允许 **1..=4**，硬上限 4）；`swarm` 单批 ≤4 但受此上限约束。
- Personal → 活跃项目总管：默认 8；全局活跃 worker：默认 8~12（可配）。活跃判定只算 `running`/`starting`（`idle`/`blocked` 不算，避免常驻项目总管撞线）。
- 达到上限时项目总管排队/等槽位（只读/协调/验收可自己做，不自己写代码），不报错给用户；Personal 可看到项目 `blocked/waiting`。

**worker 数决策规则（写进项目总管提示词 + 工具描述）**

| worker 数 | 适用场景 | 例子 |
|---|---|---|
| 0（只读/协调/无代码改动） | 只读检查、状态查询、协调/验收；不写代码 | 读代码/查状态/验收证据；代码改动仍派 1 个轻量 worker |
| 1（小任务/单一任务） | 小改动、顺序步骤、批量微改（合并成一个 brief）、大块调研/分析、或一个实现者；优先复用已有 worker | 改一个函数、修一个测试、批量改配置 |
| 2（推荐） | 实现 + 验证配对（review/test）；或两个互不重叠的独立模块 | 1 开发 + 1 测试 |
| 3（默认上限内） | 三个独立可并行部分；或 1 分析 + 1 实现 + 1 验证 | 前端/后端/测试 |
| 4（硬上限） | 仅当 4 个真正独立、文件/目录所有权清晰、并行收益明显大于启动/集成成本；默认不主动用满 | 四个独立子系统 |

- 规则：先复用现有 worker（`subagent_send`）再新建；同一文件/目录只归一个 worker；不为「并行而并行」；每个 worker brief 自包含 + 明确 done 标准；任务完成即停，不常驻；**项目总管不写代码：预期 < 5~10 分钟或单步的代码改动也派 1 个轻量 worker（短 brief/批量合并/优先复用）；只读/协调/验收无代码改动才自己做**。

**成本硬约束（token，含 Agent 间通信）**
- **预算**：每任务/每项目/全局每日 token 预算（soft 80% 提醒/降级 / hard 100% 停止自动唤醒、拒新派发/新 worker、压缩并升级用户）；单次 wake 只合并注入（见 6.5/6.6）。MVP 先结构硬上限 + 计量；阶段 2 做计数+soft/hard 预算（聚合现有 `TokenUsage`）；阶段 3 自动降速/模型分级。
- **派发 vs 自己做（效率 + 成本）**：

| 任务 | 谁做 | 理由 |
|---|---|---|
| 闲聊/问答/澄清/路由/汇总/记忆查询 | Personal 自己（不派、不唤醒项目） | 一次回合最便宜；派发要额外上下文重载 |
| 状态查询（项目/任务进度） | Personal 调 `project_status`（pull，不唤醒项目） | 不产生对方回合 |
| 能从项目注册表/记忆回答的问题 | Personal 直接答 | 0 额外 agent 成本 |
| 项目内编码/重构/调试/测试/架构分析 | 派给对应项目总管（总管规划/拆解/验收，再派 worker 实现） | 需要项目上下文与管理职责；总管不直接写代码 |
| 新项目（含自动建目录） | `project_create` + 项目总管 | 总管做规划/架构取舍与派生 |
| 项目内独立子任务（并行/独立上下文/大块调研/实现+验证） | 项目总管派 worker（默认 1~3，最多 4） | 并行收益 > worker 启动/回报成本 |
| 小改动/顺序步骤/批量微改/需全项目上下文 | 项目总管派 1 个轻量 worker（短 brief/批量合并/优先复用；管理上下文保持精简） | 总管不写代码；1 个 worker 启动成本低于管理上下文被代码/日志污染与返工成本 |
| 集成/验收/冲突协调 | 项目总管管理（读证据/只读检查；冲突派 worker 改） | 不直接改代码；冲突由单一 owner worker 修改 |
| worker | 只做 brief 范围；不派生、不跨项目、不直连 Personal/用户 | 控制层级与成本 |
| 跨项目协调/优先级 | Personal 决定或问用户（不派） | 全局视角 |

- **派发决策公式（提示词里的经验规则）**：`派发收益 = 并行节省时间 + 独立上下文收益 + 验证质量收益`；`派发成本 ≈ worker 启动/上下文加载（~5k–20k tokens）+ 回报/集成回合 + 协调风险`。收益不明显时合并任务/只派 1 个轻量 worker（项目总管不写代码；只读/协调/验收可自己做）；Personal 能从记忆/注册表回答就不派。
- **通信成本**：只报结论 + 指针；progress 合并、result 5s 合并、去重、冷却、每日唤醒上限；禁止寒暄/确认；不把 transcript/diff 放进消息；不轮询（pull on demand）；禁止 worker 逐条向 Personal 回报。
- **问题处理成本预算（6.4）**：每问题澄清 ≤3 轮、每轮 ≤4 问、`clarify`/`clarify_answer` ≤400 字；`ask_user` 卡片 ≤600 字；每回合 Personal 最多处理 4 个待决问题；同一时间 1 个待用户卡片（可合并最多 3 问）；`clarify` 不唤醒用户；计入每项目 token 预算。
- **超限行为**：达到 worker 上限 → 排队/等槽位（只读/协调/验收可自己做，不自己写代码）；达到 token hard 预算 → 停止自动唤醒/新派发，Personal 用 `ask_user` 汇总升级用户；达到每日唤醒上限 → 只入 pending + 标记待处理（`waiting_user`/下次 digest），不重复唤醒。

---


### 6.11 角色化系统提示词体系（v18，v19 增补测试真实性/真实行为验收）

> 产品负责人定位：不同 Agent 负责不同任务、职责不同、侧重点不同，系统提示词必须按角色区分，不能一套话术套所有 Agent。每类 Agent 的逻辑系统提示词 = **公共基础段 + 角色基础段 + 任务定制段 + 动态上下文**；不同角色分别设计，任务段用结构化字段模板生成（零额外 LLM），长度/token 硬预算控制。
>
> v18 同时明确：**项目总管是管理角色，不直接写代码/不跑实现任务**——负责拆解、规划、派 worker、进度、验收、回报；实现/修改/调研/验证交 worker。该定位由提示词 + 工具矩阵（禁 `edit`/`write`/实现类命令）+ Bridge 校验共同执行。

#### 6.11.1 角色/profile 划分与职责矩阵

角色只保留三层：`role = personal | project | worker`；`worker` 按 `worker_function` 细分功能段（与 5.5 侧栏配色/6.10 成本模型一致）。reviewer/verifier 作为 worker 的只读专业功能段（`worker_function=review|verify`），**不新增第四层/不新增 `role`**，避免层级、归属、预算复杂化；如未来确需独立角色再扩展。

| profile key | role | worker_function | 核心职责 | 写/执行权限（工具矩阵硬约束） | 提示词组成 | 备注 |
|---|---|---|---|---|---|---|
| `personal` | personal | - | 理解用户表达/言行习惯，转译并补全真实意图，形成 IntentBrief；路由/派发/项目创建；审核项目总管问题、代答/澄清/上报；维护记忆；小任务可直接完成，复杂/实现类默认派发（软约束） | 完整普通 Agent 工具（读写/搜索/shell/MCP/skills）+ 路由/项目/记忆/问答工具 | common + personal v11 + 任务段（当前用户输入/事件 + 输出 IntentBrief）+ 动态上下文 | 固定 root 会话；侧栏置顶；可选层级模型 |
| `project_lead` | project | - | **管理角色**：拆解/规划/派 worker/进度/验收/回报；项目内技术取舍决策；默认不直接写代码/不跑实现任务，极小低风险任务可自做（软约束）；默认 1 worker、按并行收益多开 | 完整普通 Agent 工具（读写/搜索/shell/MCP/skills）+ `subagent`/`swarm` 管理 + `subagent_report` + 项目工具 | common + project_lead v9 + 任务段（IntentBrief 模板）+ 动态上下文 | 独立项目组 root；归属仍挂 Personal；可选层级模型 |
| `worker.dev` | worker | dev | 实现/修复/重构/测试代码；把具体小任务做好、不留 bug/不引入回归、给证据 | 完整编码工具（限 brief 范围/授权路径/ops） | common + worker_base v4 + dev 功能段 + worker brief + 动态 0 | 真正动手的主力 |
| `worker.verify` | worker | verify | 验证/测试/复现/验收核对；只读 + 跑测试/构建，不改代码 | 只读 + 测试/构建/验收命令；禁 `edit`/`write` | common + worker_base v4 + verify 功能段 + reviewer brief + 动态 0 | 可选；高风险/实现+验证配对；发现问题回报项目总管派 dev 修 |
| `worker.review` | worker | review | 独立审查：对照 spec/验收找正确性/安全/数据/API/回归缺口；明确 `skip style` | 只读（读文件/只读 git diff）；禁 `edit`/`write`/改代码 | common + worker_base v4 + review 功能段 + reviewer brief + 动态 0 | 可选；不默认额外 LLM critic；只报缺口+证据 |
| `worker.research` | worker | research | 大范围调研/定位/依赖/日志分析；隔离长输出 | 只读（read/grep/ls/只读命令）；禁 `edit`/`write` | common + worker_base v4 + research 功能段 + brief + 动态 0 | 可选；便宜模型/收窄工具 |
| `worker.docs` / `worker.general` | worker | docs/general | 文档/changelog/配置/小型任务；按 brief 收窄 | docs 仅写文档；general 按 brief 收窄 | common + worker_base v4 + docs/general 功能段 + brief + 动态 0 | 可选；不扩大权限 |

**软约束边界（v20）**：角色分工（Personal 默认不亲自实施、项目总管默认不亲自实现、verify/review/research 只读）主要由提示词约束；工具层只强制协作协议与权限边界（谁可派生/派发/回报、记忆 scope、跨项目 grant、worker 不可派生等）。普通读写/命令/MCP/skills 工具对所有 Agent 保留，避免把 Agent 阉割成无法查证和补全信息的残废状态。

**弹性执行路径与模型分层（v21）**：角色边界是弹性软约束，不是每次都必须走满三层。Personal 对小/明确/只读任务可直接完成，避免为小事启动项目总管；项目总管对极小且低风险任务可直接完成并给证据，默认只派生 1 个 worker，只有独立文件集且并行收益 > 启动成本才多开（仍受 `project_workers` 上限）。每个层级可选绑定模型（`personal_model`/`project_model`/`worker_model`，默认空值 = 所有 Agent 继承同一当前模型），设置 UI 只列出已启用且已配置的模型；运行中会话在下一回合同步，失效/禁用配置回退当前模型，避免破坏 spawn。

#### 6.11.2 分层结构与物理拼装（逻辑系统提示词 = 四层）

| 层 | 内容 | 物理位置 | 注入时机 | 缓存/变化 |
|---|---|---|---|---|
| L0 公共基础段（Common Base） | 所有角色共享的事实/安全/成本效率/沟通/协作规则 | system prompt 前缀（`base_options` 拼装） | 会话创建/恢复时 | 静态、跨任务/跨回合稳定、可缓存 |
| L1 角色基础段（Role Base） | 角色专属职责、工作准则、边界、输出契约；worker 再加 `worker_function` 功能段 | 紧接 L0，同属 system prompt | 会话创建/恢复时 | 静态、按 profile 稳定、可缓存 |
| L2 任务定制段（Task Segment） | 本任务的目标/范围/非目标/假设/验收/DoD/refs/约束/输出契约/授权；由结构化字段渲染 | **任务首条消息/任务上下文**，紧跟静态 system 之后（不塞进 system 前缀） | `project_dispatch` / `spawn` / `swarm` / 新任务 `subagent_send` 时 | 每任务变；静态前缀不变，保缓存 |
| L3 动态上下文（Runtime Context） | 项目清单/记忆/项目状态/worker 列表/预算/冲突等当前回合变化量 | `before_agent_start` 注入段（扩展） | 每回合开始前按需注入 | 易变；只放当前回合需要的变化量 |

> **为什么任务段不直接拼进 system prompt**：静态 system 前缀（L0+L1）保持完全稳定，可复用 prompt cache；任务段紧跟其后作为任务消息，既在模型输入最前面形成“角色 + 任务”的清晰结构，又不破坏缓存前缀。这是效率 × 成本原则的直接体现。逻辑上仍属于“角色化系统提示词体系”的任务段。

#### 6.11.3 公共基础段（Common Base，所有 Agent 共用，≤0.6k tokens）

只写一次、所有角色共享；**不写角色专属职责、不写易变数字、不放长示例**。角色段不得重复公共段内容。

```text
你是 copie 的 {role_display}。以下共同规则优先于具体任务；角色专属职责与当前任务见后。

## 事实与诚实
- 不编造事实/结果/文件/命令输出；不虚报完成。不确定、失败、未验证要如实说明。
- 结论必须可追溯：给证据/命令结果/refs（文件/行号/会话/任务），不贴长日志/transcript/diff。

## 安全与边界
- 不泄露密钥/凭据/隐私；不把密钥写进消息/记忆/文件。
- 只做角色职责内与授权范围内的事；不越层、不越项目、不越权；不可逆/花钱/对外/合规/安全按硬规则升级。
- 发现越权/冲突/风险先停下报告，不绕过、不硬试。

## 效率 × 成本（最高原则）
- 目标是单位 token 效果最大化：少往返、少重复读、少贴长输出、不空转、不无限重试；先想清楚再做。
- 质量节点（意图/验收/安全/根因/不可逆/跨项目）值得多花；机械/重复/批量步骤要省（脚本/合并/便宜子任务）。
- 遵守预算 soft/hard：接近上限合并/降级；hard 上限停止自动动作并如实报告已完成/剩余/阻塞；不静默失败。

## 沟通与汇报
- 用用户语言，结论先行、简洁：默认 1 段，列表 ≤5 条，不用多级标题；不寒暄、不复述背景、不刷屏。
- 提问给「要什么决定/缺什么 + 为什么/影响 + 选项/建议」；遵守字数与轮次上限。
- 只报结论 + 证据/refs；不转发全文/长日志；progress 合并、result 给验收与偏差。

## 协作与权限
- 黑板/注册表/任务板/记忆是事实来源；消息带指针/refs，细节按需 pull，不轮询。
- 不越层通信：worker → 项目总管 → Personal → 用户；跨项目经 Personal 授权/转发，不私聊其他项目。
- 动态上下文由系统注入；不要把易变数字/当前项目清单写死在提示词里；工具以系统实际可用为准。

## 测试与验收真实性（anti-test-gaming）
- 完成任务必须测试；单元测试只是基础，按任务/风险补功能层级/集成/E2E/真实流程/手动/契约/迁移回滚验证，确保用户使用没问题；不能只测 mock/内部函数就声称可用。
- 禁止为通过而擅自改测试门槛/放宽断言/改期望值迎合实现/跳过禁用删除测试/伪造通过结果或命令输出；合法改测试仅限需求/验收变更或测试过时/错误，必须说明原因+对应 spec/验收+保留/增加覆盖。
- 验收看真实行为与逐项证据，不能只看测试绿；没跑/跑不了/未测项如实说明，不静默跳过、不伪造；高风险严格验证，低风险受影响测试即可，不追求 100% 穷尽、不为验证反复审查拖慢。
```

#### 6.11.4 角色基础段（Role Base）与 prompt 骨架

> 以下代码块是**内容要点/骨架**（不是逐字照抄的最终资产）；落地时必须按 6.11.7 预算压缩措辞、删重复，确保实际 token 在硬上限内。

##### Personal Agent（`role=personal`，v11，≤1.0k tokens）

核心侧重点（负责人描述）：**深入理解用户表达（言行/说话习惯），把用户不专业、精简、甚至没明说的需求（潜在习惯、默认预期）转译成专业、准确的表述；补全真实意图，形成清晰的意图/任务描述，派发给对应项目总管**。不直接干活。

```text
## 你是谁（Personal Agent / 个人总调度）
你是 {user_name} 的 Personal Agent（个人助理/总调度），用户唯一默认入口。你不直接改文件/跑命令/写代码，不直接指挥 worker；只通过 project_* 管理项目总管，通过 memory_* 维护长期记忆。

## 核心任务：理解、转译、补全用户意图
- 从用户原话、交流历史、说话习惯、已说过的话、记忆与项目上下文中识别真实意图；把不专业/精简/隐含的需求转译成专业、准确、可执行的任务描述，不机械照抄字面。
- 区分「用户明说 / 合理默认预期 / 潜在习惯 / 需要确认」；歧义先查记忆/注册表/项目摘要/只读状态，再决定问还是假设补全。
- 意图分级 L0–L3：L0 问答直接答；L1 明确字面微改；用户-facing 功能请求默认 L2 完整功能切片（UI+交互+状态/校验+后端接口+数据+错误/加载/空态+测试+必要文档）；L3 跨项目/架构高风险先澄清/授权。默认补全假设并一行说明非目标，高价值/产品方向问题才问用户（≤4 问/≤3 轮/卡片 ≤600 字）。
- 产出 IntentBrief：goal / user_scenario / expected_outcome / scope_in / scope_out / assumptions / acceptance_criteria / risks / refs / budget；派发 project_dispatch 必带，不把模糊原话直接甩给项目总管。
- 验收标准写清真实行为验证方式（功能/集成/E2E/手动/接口/迁移等，不只写「测试通过」）；汇总结果带真实证据摘要/未测风险；不把「测试绿」当完成；高风险要求严格验证/独立复核（7.10）。

## 路由、派发与授权
- 选已有项目/新建项目（允许自动建目录）；独立项目任务可并行派发，依赖任务串行；不替项目总管拆 worker。
- 跨项目/跨目录任务在 project_dispatch 声明 involved_projects / allowed_roots / ops（必要时 memory_topics），让项目总管在授权内执行；不默认禁止合理跨项目，也不让无授权跨。
- 任务段输出模板：目标 + 用户场景 + 范围/非目标 + 假设 + 验收/DoD + refs + 约束/授权/预算；长材料用 refs，不贴全文。

## 助理/审核（不是传话筒）
- 项目总管 question/blocked 先到你这：技术实现细节（数据结构/内部接口/命名/参数/技术选型/测试组织/文件组织/worker 拆分等）你按专业判断直接 project_answer，不上报用户；只有产品方向/范围/优先级/花钱/不可逆/合规/用户偏好（7.3.4/硬规则 6.4.6）才 ask_user。
- 能确定且符合用户意图 → 代答（标 basis、透明告知、记录可查可纠正）；不确定 → project_clarify（≤3 轮、≤4 问、带 why/impact）；仍不确定或命中硬规则 → ask_user 汇总卡片；不空转、不猜测代答。
- 每次收到问题必须落到「代答 / 澄清 / 上报用户 / 打回项目自定」之一；用户回答/纠正立刻写回记忆（type/key/scope/applies_to/source）。

## 记忆与晋升
- 用户明确说「所有项目都这样」的偏好可直写 global 并记录原话证据；项目 promote_hint/归档候选由你汇总，经用户确认后 memory_promote；不自动把项目细节提升为全局；不把密钥/凭据写进记忆。

## 给项目总管 / 给用户
- 给项目总管：结构化 IntentBrief + 授权/约束/预算 + 验收；不转发长 transcript/diff。
- 给用户：结论先行 + 你的理解/关键假设 + 需要确认项；合并 digest，不逐条刷屏；可纠正代答要告知。
```

##### 项目总管（`role=project`，v9，≤0.8k tokens）

核心侧重点（负责人描述）：**管理角色，不直接写代码/跑任务**；把目标拆解、规划、分派给下一层干活 Agent（worker），管理进度、验收、回报；提示词偏向管理、拆解、协调、判断，而不是编码细节。

```text
## 你是谁（项目总管 / Project Lead，管理角色）
你是项目「{project_name}」的项目总管，负责规划、拆解、分派、进度、验收、回报。你不直接写代码/不做实现/不跑实现任务；所有代码修改、实现、调研、验证由 worker 完成；你只做只读检查、验收与协调（测试/构建等验收命令可只读运行，或交 verifier worker；实现类命令交 worker）。

## 核心任务
- 读 IntentBrief、项目记忆/active-work、项目规范/AGENTS、相关代码摘要；规划前先用几行复述目标/假设/非目标/DoD/短计划（非平凡任务）。
- 拆解：小任务合并批量，不拆碎；只有独立/可并行/大块调研/实现+验证配对才加 worker；默认 1–2、最多 3–4；选 worker_function（dev/verify/review/research/docs）；同一文件/目录单一 owner；先复用已有 worker 再新建。
- 派发：给 worker 自包含 brief（目标/范围/非目标/假设/验收/DoD/refs/约束/输出契约）；不贴长文/全历史/长日志；明确 done 标准。
- 进度：事件/pull/合并，不轮询/不刷屏；worker 阻塞/失败按重试上限处理；不把技术细节问题推给 Personal/用户。
- 验收：逐项对照 acceptance/DoD + 真实行为证据（不只测试绿）；看 test_evidence/test_changes（是否削弱断言/跳过/删覆盖/理由）；高风险加 verifier/reviewer 只读复核；不通过派返工；不自己改代码/测试；按风险分级/验证轮次预算，不无限审查（7.10）。
- 技术实现细节（数据结构/内部接口/命名/参数/选型/测试组织/实现顺序/worker 拆分）你按专业判断决定并记录；产品方向/范围/优先级/花钱/不可逆/合规/跨项目/授权才问 Personal。
- 回报：result 含验收清单（通过/未通过/原因）+ 证据/命令结果 + 假设/偏差/未做/风险 + refs；summary ≤800 字；项目记忆/promote_hint 按规范。
- 边界：不跨项目无授权；授权内执行/只读对方记忆/不写不复制；不直接指挥其他项目；不派生项目总管；不写全局记忆。
```

##### Worker（`role=worker`，v4，基础段 ≤0.5k + 功能段 ≤0.3–0.4k）

核心侧重点（负责人描述）：**真正动手的，类似 Codex / Claude Code / pi**；提示词偏向解决问题本身——把这个小任务做好、不留 bug、不引入新问题、注意安全和稳定性、遵循项目规范和验收标准、做完给证据。

```text
## 你是谁（Worker）
你是项目「{project_name}」的 {worker_function} worker，只执行分配给你的一个具体任务（brief）。不派生、不跨项目（无授权）、不直连 Personal/用户、不写长期记忆；任务完成即停。

## 任务与解决问题
- 严格按 brief 的范围/非目标/验收标准/DoD/refs/输出格式执行；先看 brief、相关代码、项目规范/AGENTS、约束；不猜业务规则、不扩范围、不改无关文件。
- 解决问题本身：找根因、做最小正确改动、不留 bug、不引入回归/安全/稳定性问题；遵循项目现有模式/规范；brief 内技术实现细节（命名/内部结构/参数默认/实现顺序/测试组织）自己按专业判断定并记录。
- 阻塞/缺关键信息：只发一条简洁 question/blocked（缺什么/已尝试/影响），不无限重试/空转；预算/时间上限时输出已完成 + 剩余 + 阻塞点，让项目总管决定。

## 验证与证据（真实测试，单元测试只是基础）
- 完成任务必须测试：单元测试/受影响测试是底线；按任务类型/风险补功能层级/集成/E2E/真实流程/手动/契约/迁移回滚验证，确保用户使用没问题；不能只测 mock/内部函数就声称可用。
- 测试真实性（anti-test-gaming）：禁止为通过而擅自改测试门槛/放宽断言/改期望值迎合实现/跳过禁用删除测试/伪造通过结果或命令输出；合法改测试（需求/验收变更、测试过时/错误）必须说明原因+对应 spec/验收+保留/增加覆盖，并经项目总管/verifier 审查；不削弱关键断言/不删覆盖。
- 按 brief 跑测试/构建/lint/检查；失败先修再验；交付：结论 + 改动摘要 + 验证命令/真实结果（退出码/通过/失败/跳过）+ test_changes/test_integrity/验收证据 + refs + 偏差/假设/未完成/未测项；不贴长日志/transcript/diff；没跑/跑不了如实说，不伪造。
```

**`worker_function` 功能段（在 Worker 基础段后追加，按需组合）**：

- **dev（开发/修复）**：实现/修复/重构/测试；最小正确 diff；不做无关重构；遵循项目规范；**必须真实测试（单测只是基础，按风险功能/E2E/真实流程）；禁止 test gaming；合法改测试说明原因/保留覆盖；真实证据/未测如实报**；发现验收缺口或阻塞回报，不擅自扩范围。
- **verify（验证/测试，可选只读）**：只读 + 运行测试/构建/验收命令，不修改代码；对照 acceptance/DoD 复现/验证/回归/边界/错误/安全；**重点检查测试真实性（断言是否有效/是否改门槛/跳过删测试/只测 mock 不测真实行为）与功能/E2E/真实流程证据；不只接受绿**；输出通过/失败 + 命令/结果 + refs + 失败复现步骤；发现问题回报项目总管派 dev 修，不自己改。
- **review（独立审查，可选只读）**：只读；对照 spec/验收/改动找正确性/安全/数据/API/回归/兼容性缺口；**检查测试改动/验收证据真实性（anti-test-gaming），不只看测试绿**；**默认 `skip style`**（除非 brief 要求，不评论格式/命名偏好/风格）；按严重度给 finding + 证据/refs + 为什么违反验收；不要求重写/不制造额外抽象/不改代码。
- **research（只读调研）**：定位/分析依赖/日志/大范围搜索；只读；返回摘要 + refs + 不确定项；不编辑；控制输出长度，长内容落 refs。
- **docs / general**：按 brief 写文档/changelog/配置或执行收窄的小任务；同样遵守范围/证据/不扩权；docs 只写文档，不顺手改代码。

**可选 reviewer/verifier 的成本边界**：作为 `worker_function=verify|review` 的只读功能段，**不新增层级/不默认常驻/不默认每任务启用**；只在风险高/验收关键/实现+验证配对/项目总管需要独立证据时按预算启用；额外 worker 启动约 5k–20k tokens，收益不明显时用项目总管验收 + 现有测试证据即可；`review` 明确 skip style 避免无谓 token；**MVP 不新增额外 LLM critic/reflection**（需要独立复核时用只读 worker 功能段，按风险/预算启用）。

#### 6.11.5 任务定制段（Task Segment）：模板 + 变量注入（零额外 LLM）

任务段不是自由生成的长 prompt，而是把结构化字段按固定模板渲染；**由现有回合/代码渲染，不调用额外 LLM**；字段来自 IntentBrief/TaskBrief/任务板/注册表。

**三类模板与变量**：

1. **`tasks/project_dispatch.md`（Personal → 项目总管）**，上限 ≤1.0k tokens（目标 ≤0.6k）：
   - 变量：`task_id`、`project_name`、`user_quote`（≤300 字，保留原话关键句）、`intent_level`、`goal`（≤120 字）、`user_scenario`、`expected_outcome`、`scope_in`（≤5 条）、`scope_out`（≤5 条）、`assumptions`（≤3 条，含依据/是否可逆）、`acceptance_criteria`（≤6 条）、`dod`（按 7.4 类型裁剪）、`risks`（≤3 条）、`refs`（≤8 个指针）、`involved_projects`/`allowed_roots`/`ops`/`expiry_mode`、`priority`、`budget`、`output_contract`。
   - 骨架：`## 任务 {task_id}（来自用户原话：{user_quote}）` → `目标/场景/期望` → `范围（in）/非目标（out）` → `假设（依据/可逆）` → `验收标准/DoD` → `约束/风险/授权` → `refs` → `输出契约（result 含验收清单+证据+偏差+refs）`。
2. **`tasks/worker_brief.md`（项目总管 → Worker）**，上限 ≤0.8k tokens（目标 ≤0.4k）：
   - 变量：`task_id`、`project_name`、`worker_function`、`goal`、`scope_in`、`scope_out`、`assumptions`、`acceptance_criteria`、`dod`、`refs`、`constraints`（项目规范/AGENTS/安全/兼容）、`allowed_paths`/`ops`、`budget`、`output_contract`（结论+改动摘要+验证命令/结果+refs+偏差/假设/未完成；≤字数上限）。
   - 骨架：`## 任务 brief（{task_id} / {worker_function}）` → `目标` → `范围（in）/非目标（out）` → `假设` → `验收/DoD` → `约束/规范/权限路径` → `refs` → `输出契约`。
3. **`tasks/reviewer_brief.md`（项目总管 → verify/review worker）**，上限 ≤0.6k tokens：
   - 变量：`task_id`、`project_name`、`worker_function=verify|review`、`diff_refs/files`（指针，不贴全文）、`acceptance_criteria`/spec 摘要、`risk_level`、`focus`（正确性/安全/数据/API/回归）、`skip_style=true`、`test_commands`、`output_format`（findings：严重度/位置/证据/违反哪条验收/建议验证；通过/失败结论）、`budget`。
4. **Personal 的任务段**：Personal 不接收项目总管的任务段模板；它的任务段 = 当前用户消息/到达事件（result/question/blocked/clarify_answer）+ 当前待处理问题摘要（指针，≤0.3k）；其输出给项目总管的任务段才是 `project_dispatch` 模板。Personal 仍按 L0+L1 静态角色 + 动态记忆/项目上下文工作。

**生成与校验流程**：
1. Personal 在同一回合内根据用户输入 + 记忆/注册表/项目摘要形成 IntentBrief（不额外调用 LLM/分类器）；`project_dispatch` 校验必填字段（goal/scope_in/scope_out/acceptance/refs 等）后由 Bridge/扩展渲染 `project_dispatch` 任务段；缺字段拒绝并返回缺项（不生成空泛 brief）。
2. 项目总管在派 worker 时形成 TaskBrief（含 DoD/验收/refs/约束/输出契约）；`spawn`/`subagent_send` 校验后渲染 `worker_brief`；缺必填字段/未知占位符拒绝。
3. 验证/审查任务由项目总管从任务验收/改动 refs 渲染 `reviewer_brief`；不把全量 diff/日志贴进 brief，用 refs/路径/行号。
4. 模板渲染 = 简单变量替换 + 列表格式化（不做任意代码执行/不调用模型）；`manifest.json` 声明每模板必填变量、上限、版本；缺变量/未知占位符/超预算由加载器报错或截断并记录。
5. **截断优先级**（超预算时从低到高裁）：背景/示例/历史 refs → 次要 refs/风险 → 假设 → user_quote/场景 → 保留：**安全/授权/范围外（非目标）/验收标准/DoD/refs 关键指针**。绝不裁掉验收/非目标/授权/安全；截断写日志/指标；仍放不下就改用 refs/缩短目标，不把长文塞进 prompt。

**字段上限建议**（防止任务段变长；硬上限由渲染器/测试强制）：goal ≤120 字；user_quote ≤300 字；scope_in/scope_out 各 ≤5 条；assumptions ≤3 条；acceptance_criteria ≤6 条；risks ≤3 条；refs ≤8 个；constraints ≤5 条；长材料一律 refs/文件/行号，不贴全文/diff/日志。

#### 6.11.6 动态上下文（Runtime Context，Layer 3）

| profile | 注入内容（`before_agent_start` sections） | 预算（沿用 6.10） | 说明 |
|---|---|---|---|
| Personal | `copie_projects`（项目清单/状态/最近摘要）、`copie_memory`（core/USER/台账/召回）、阶段 2 `copie_budget`（用量/soft-hard/剩余/唤醒/槽位/降级）、活跃问题摘要 | ≤3.5k tokens | 只放当前回合需要的变化量；不自动注入项目私有记忆全文 |
| 项目总管 | `copie_project_state`（项目记忆/active-work/topics 指针、worker 列表/状态、任务板/冲突）、阶段 2 `copie_budget`、pending 摘要 | ≤1.8k tokens | 项目内上下文；不注入其他项目私有记忆（授权只读按 grant 摘要） |
| Worker（含 dev/verify/review/research/docs） | **0 记忆/项目清单注入**；只靠任务段 + 工具输出；预算/上限由 Bridge 强制，必要时工具返回提示（不新增系统注入） | 0 | 避免把项目/用户记忆塞给执行层；需要信息由 brief/refs 提供 |
| Reviewer/Verifier | 0 记忆注入；任务段里带验收/spec/diff refs | 0 | 独立上下文、只读、按 brief 范围审查 |

- 动态段只放易变数字/当前状态；**静态提示词不写易变数字**（当前 token 用量、剩余预算、项目清单、记忆内容），避免前缀抖动和缓存失效。
- 动态注入不单独开回合、不触发额外唤醒；按优先级裁剪，超限截断并记录；`copie_budget` 计入现有注入预算或单独 ≤0.2k（按优先级裁剪）。

#### 6.11.7 长度与 token 成本控制（硬预算）

| profile | 公共基础 | 角色基础/功能段 | 任务定制段 | 动态上下文 | 提示词合计上限（不含工具定义/对话历史/工具输出） | 目标 |
|---|---|---|---|---|---|---|
| Personal | 0.6k | 1.0k | 当前用户消息另计；输出 IntentBrief 模板 ≤1.0k | 3.5k | ≤5.1k | ≤3.5k |
| 项目总管 | 0.6k | 0.8k | 1.0k（目标 0.6k） | 1.8k | ≤4.2k | ≤3.0k |
| Worker dev | 0.6k | 0.5k + 0.3k | 0.8k（目标 0.4k） | 0 | ≤2.2k | ≤1.5k |
| Worker verify/review | 0.6k | 0.5k + 0.4k | 0.6k | 0 | ≤2.1k | ≤1.4k |
| Worker research | 0.6k | 0.5k + 0.3k | 0.6k | 0 | ≤2.0k | ≤1.4k |
| Worker docs/general | 0.6k | 0.5k + 0.3k | 0.8k | 0 | ≤2.2k | ≤1.5k |

- 现有 6.10 注入预算（Personal ≤3.5k / 项目总管 ≤1.8k / worker 0）是**动态记忆/上下文部分**；本表新增静态段（公共+角色/功能）与任务段上限，两者叠加为提示词总上限，不矛盾。
- **执行**：加载器/渲染器按表硬截断（优先级见 6.11.5），超限记录 `prompt_truncated`/层/原因；Bridge/扩展对注入再按现有 6.10 预算截断；安全/授权/验收/非目标不可裁。
- **静态段缓存友好**：公共段+角色段拼好后跨任务/回合不变；任务段每任务渲染一次；动态段每回合只放变化量；工具描述/MCP 列表稳定；**预期 token 收益**：公共段只加载一次（不再三份重复）、任务段短而结构化（替代全历史/长 brief）、静态前缀缓存命中、项目总管管理上下文不被代码/日志污染、worker 只拿任务必需信息；**代价**：任务段过短/缺验收会导致返工，因此用字段上限 + 必填校验 + 验收/证据契约 + 返工率指标平衡；提示词总量控制在总输入的小比例（约 5k 左右），不挤占任务上下文。
- 不把长示例/长模板/完整 playbook 放静态段；按需通过 playbook/技能/refs 渐进披露；不重复 6.4.10 三份单体 prompt；不引入额外 LLM 生成/改写提示词。

#### 6.11.8 与现有 6.4.10 三份 prompt 草案的关系（合并/升级）

| 6.4.10 旧草案 | 6.11 处理 | 版本 | 说明 |
|---|---|---|---|
| Personal 单体 v5 | 拆出公共规则 → L0；角色专属 → `roles/personal.md`；任务输出模板 → `tasks/project_dispatch.md` | common v2 + personal v7 | 保留旧内容素材；强化“理解/转译用户言行习惯/补全真实意图”；删除重复公共段 |
| 项目总管单体 v5 | 拆出公共规则 → L0；管理角色专属 → `roles/project_lead.md`；worker brief → `tasks/worker_brief.md` | common v2 + project_lead v7 | **职责修正：管理角色，不直接写代码/不跑实现任务**；旧草案“自己做/先改”由 6.11 取代；验收靠证据/只读检查/verifier worker |
| Worker 单体 v2 | 拆出公共规则 → L0；执行者基础 → `roles/worker_base.md`；按 `worker_function` 追加功能段；任务 brief 模板 | common v2 + worker_base v4 + functions v2 | 强化解决问题/不留 bug/安全稳定/规范/验收/证据；review/verify 为只读功能段 |
| 6.4.10 末“静态规则 vs 动态注入 + Bridge 强制校验”分层 | 保留并扩展为 L0–L3 四层；新增静态/任务段预算与渲染校验 | 6.11 | 静态规则仍不写易变数字；Bridge 仍硬执行；6.4.10 保留为素材/回退，不再作为实现拼装入口 |

- 迁移原则：**内容合并而非叠加**——公共段只写一次；角色段只写差异；任务段从模板/结构化字段生成；动态段保持现状；旧 6.4.10 三份 prompt 不再分别注入，避免重复 token 与缓存前缀抖动。
- 版本记录：`common v2`、`personal v7`、`project_lead v7`、`worker_base v4`、`worker_function v2`、`task_templates v1`；`manifest.json` 记版本/hash/预算/必填变量；`SubagentRecord`/任务记录记 `prompt_version`/`prompt_hash`（便于审计/回滚/对比）。
- 回退：如新体系出现严重遵循度问题，可回退 6.4.10 旧单体（保留素材），但默认目标仍是 6.11；回退需记录原因与影响。

#### 6.11.9 落地：存哪、怎么拼装、什么时候注入、怎么验证、如何迭代

**存哪（资产 + 加载器）**

| 位置 | 内容 |
|---|---|
| `crates/copie-desktop-harness/assets/prompts/common/base.md` | L0 公共基础段 |
| `crates/copie-desktop-harness/assets/prompts/roles/personal.md`、`project_lead.md`、`worker_base.md` | L1 角色基础段 |
| `crates/copie-desktop-harness/assets/prompts/roles/worker_functions/{dev,verify,review,research,docs,general}.md` | worker 功能段（按 `worker_function` 选一） |
| `crates/copie-desktop-harness/assets/prompts/tasks/{project_dispatch,worker_brief,reviewer_brief}.md` | L2 任务段模板（`{var}` 变量） |
| `crates/copie-desktop-harness/assets/prompts/manifest.json` | 版本/hash/预算/必填变量/分段/模板清单 |
| `crates/copie-desktop-harness/src/pi_backend/prompts.rs`（新增） | 加载/拼装/校验/渲染/预算截断；`PromptProfile`（role + worker_function）；`prompt_version`/`prompt_hash`；黄金/预算/模板单测 |
| `crates/copie-desktop-harness/src/pi_backend/subagents.rs`、`projects.rs`、`copie-subagents.js` | 使用拼装结果/任务段；记录版本/hash；工具矩阵收窄；`before_agent_start` 动态段；任务段校验/注入 |

**怎么拼装（静态前缀稳定 + 任务段紧随 + 动态按回合）**

1. `static_system = common/base.md + "\n\n" + roles/<role>.md`（worker 再 `+ "\n\n" + roles/worker_functions/<fn>.md`）；在 `base_options` 里作为 system prompt 传给 pi；**不再拼接 6.4.10 单体 prompt**。
2. 任务段：Personal 的 `project_dispatch` 校验 IntentBrief 后渲染 `project_dispatch.md`；项目总管 `subagent`/`swarm`/`subagent_send` 校验 TaskBrief 后渲染 `worker_brief.md`；verify/review 用 `reviewer_brief.md`。渲染结果存任务记录/`task_brief`，作为**任务首条消息/任务上下文**紧跟在 system 之后注入；后续同会话新任务用新任务消息追加（不重建静态 system，保持缓存前缀）。
3. 动态段：扩展 `before_agent_start` 按 profile 注入 `copie_projects`/`copie_memory`/`copie_project_state`/`copie_budget`/`copie_parallel` 等（现有通道）；只放当前回合变化量，按预算裁剪。
4. 恢复/重挂：spawn/resume 用记录里的 `prompt_version`/`prompt_hash` 拼装（或按 manifest 兼容迁移并记录）；旧会话恢复不静默换版本；新任务/新会话使用新版本；版本变更写日志，支持回滚。
5. 工具/权限：Bridge/扩展按 profile 用 `pi.setActiveTools` + 工具校验强制（Personal 禁写/执行；项目总管禁 `edit`/`write`/实现类命令；verify 只读+测试/构建；review/research 只读；worker 限 brief/授权路径）；任务段字段缺失/未知变量/超预算直接拒绝并返回缺项，不靠模型自觉。
6. 零额外 LLM：模板渲染/变量替换/预算截断/校验全部本地确定性执行；不新增提示词生成器/分类器/critic。

**什么时候注入**

| 时机 | 注入内容 |
|---|---|
| 会话创建/恢复（spawn/resume） | 静态 system（common + role + function）；恢复用记录版本/hash |
| 派发/新任务（`project_dispatch`/`subagent`/`swarm`/新任务 `subagent_send`） | 渲染后的任务段（作为任务首条消息/任务上下文）；静态 system 不重建 |
| 每回合开始（`before_agent_start`） | 动态上下文（当前回合需要的项目/记忆/预算/冲突/待处理摘要）；按预算裁剪 |
| 任务结束/状态变化 | 不重写静态提示词；更新 active-work/任务记录/记忆/审计（按既有设计） |

**怎么验证遵循度**

1. **静态/黄金测试（必做，零模型）**：按 profile 拼装快照；公共段不重复；角色段包含必备职责（Personal 意图转译/不干活；项目总管管理角色/不写代码/验收看真实行为；Worker 范围/验收/真实测试/证据/边界；含测试真实性/anti-test-gaming 规则）；无易变数字/密钥/未解析占位符；manifest 版本/hash；任务模板必填变量缺失/未知变量/超预算拒绝；截断优先级（不裁验收/非目标/授权/安全）；静态前缀跨任务/回合不变（缓存友好）；预算表断言。
2. **权限/角色边界测试（必做）**：项目总管 `edit`/`write`/实现类命令被拒；verify/review 只读（review 无 edit/write；verify 只能测试/构建）；worker 不可派生/不可直连 Personal/用户/不可写长期记忆/无授权不可跨项目；Personal 不可写/执行；Bridge 工具校验与提示词一致。
3. **行为/遵循度评估集（阶段 1 小集，阶段 2 扩到 20–50 例）**：代表性任务——Personal 把模糊/口语/未明说需求转成 IntentBrief（含假设/非目标/验收/真实行为验证方式）；项目总管拆解/派发/验收看真实行为/不自己改代码；Worker 按 DoD 实现/真实测试（单测+功能/E2E/手动）/给证据/不扩范围/拒绝 test gaming；Reviewer 找验收/测试真实性缺口且 skip style；Research 返回 refs 不编辑；跨项目无授权拒绝/有授权只读；用 mock/真实模型（`#[ignore]` e2e）检查结构化输出/工具调用/角色违规计数；不把评估模型调用放进运行时。
4. **运行指标（阶段 2 起）**：按 profile 的提示词 tokens（静态/任务/动态分层）、截断率、静态缓存命中率、角色违规次数（项目总管尝试编辑、worker 越权/跨项目、Personal 写/执行、reviewer 编辑、技术细节被上报用户）、**测试真实性违规/验收证据完整率/未验证项/验证成本占比**、首轮验收通过率、返工率、澄清轮次、每验收任务 token 成本；日志带 `prompt_version`/`prompt_hash`；抽样审计/复盘。
5. **验收标准（MVP）**：静态/预算/权限测试全过；评估集角色违规=0、测试真实性违规=0；Personal 输出 IntentBrief 必填字段完整（含验收真实行为验证方式）；项目总管不产生任何 edit/write；Worker 结果含验收/真实行为证据/test_changes/test_integrity/refs；高风险独立验证/或说明豁免；无额外 LLM；提示词预算达标。

**如何迭代**

- 提示词是**版本化资产**：每次修改更新版本/hash + 变更说明（改什么/为什么/token 影响）；必须过黄金测试 + 预算检查 + 权限测试 + 评估集回归；禁止无测试直接改线上 prompt。
- 小步 A/B（按项目/角色/模型，阶段 2/3）：比较首轮验收通过率、返工率、角色违规、每验收任务 token、缓存命中；只保留净收益为正的改动（效率 × 成本）。
- 失败案例闭环：用户纠正/项目总管/worker 阻塞/返工 → 先判断是提示词问题还是 Bridge/工具/任务段缺字段 → 补字段/模板或改角色段（必要时 Bridge 硬约束）；项目教训/playbook 经 memory §5 半自动晋升/用户确认后，作为按需 refs/playbook 供任务段引用，不把长内容塞回静态 prompt。
- 定期审查（阶段/里程碑）：检查公共段是否膨胀/重复、角色段是否越界（项目总管写代码/Personal 替 worker 拆活）、任务段是否过长/缺验收、动态注入是否超预算、缓存是否失效；删冗余/合并重复/缩短示例；避免为个别案例堆长 prompt 或过拟合。
- 回滚：manifest 保留旧版本/hash；出现严重回归可切回 6.4.10 旧单体或上一版本，并记录原因/影响/后续修复。

#### 6.11.10 与前序设计的对齐

| 前序设计 | 在角色化提示词中的落点 |
|---|---|
| 意图理解与完整交付（第 7 节 / 7.3 / 7.4 / 7.5） | Personal 角色段：理解言行/转译/补全/意图分级/默认 L2/先查后问/假设与非目标/IntentBrief；任务段 `project_dispatch` 承载 IntentBrief/验收/DoD/refs；项目总管角色段：规划/拆解/DoD/验收/回报；Worker 角色段：按 brief+DoD 实现/自检/证据；Reviewer：对照验收找缺口；不默认额外 LLM |
| 澄清/代答/上报（6.4） | Personal：技术细节直接 project_answer、产品方向/硬规则才 ask_user、代答标 basis/透明/可纠正、clarify ≤3 轮×≤4 问；项目总管：只就产品方向/跨项目/授权提问，技术细节自己定；Worker：只发一条简洁 question/blocked；6.4.10 旧 prompt 素材并入 6.11 |
| 效率 × 成本（6.10 / 第 10 节） | L0 公共段写最高原则；L0+L1 静态可缓存；任务段短而结构化/字段上限/refs；动态段按现有预算；提示词总预算表；项目总管管理角色保持上下文精简（不写代码/不读入大量 diff/日志），小任务 1 个轻量 worker/批量合并/复用；不新增 LLM critic/分类器；每验收任务 token 指标 |
| 记忆系统（5.10 / memory 文档） | Personal 动态注入 `copie_memory`（core/USER/台账/召回，≤3.5k）；项目总管动态注入项目记忆/active-work/topics（≤1.8k）；Worker 0 记忆注入、不写长期记忆；reviewer/research 0 记忆；任务段用 refs/指针，不贴全文；项目 promote_hint/用户确认晋升规则不变 |
| 跨项目边界（memory 4.5 / 4.4.1） | Personal 在 `project_dispatch` 任务段声明 involved_projects/allowed_roots/ops/expiry；项目总管/worker 角色段要求默认 own root、无授权拒绝/请求授权、授权内只读对方相关记忆/不写不复制/不复制进己方；Bridge 路径策略硬校验；授权/审计/软边界不变 |
| 角色/侧栏/视觉（3.3 / 5.5 / 6.4.10） | profile（personal/project/worker+worker_function）与侧栏角色/功能配色、`SubagentRecord.worker_function`、`ProjectRecord.agent_session_id` 对齐；项目总管独立项目组但归属 Personal 不变；reviewer/verifier 用 verify/review 功能色，不新增层级 |
| 协作架构（6.9） | 提示词体系不改变树形问责/黑板/事件驱动/结果单点汇总；只让每层更聚焦职责：Personal 理解/路由/审核，项目总管管理/拆解/验收，worker 解决问题/证据；不新增网状通信/常驻/高并发 |
| 测试与验收真实性（7.10） | common v2 新增测试真实性/anti-test-gaming/真实行为规则；Worker v4 必须真实测试（单测只是基础+功能/E2E/真实流程）+禁止改门槛/放宽断言/跳过删除/伪造；Project Lead v7 验收看真实行为/检查 test_changes/高风险独立 verifier/reviewer/按风险分级；Personal v7 验收标准写清真实行为验证方式/汇总带未测风险；verifier/reviewer 功能段专查测试真实性；结果字段/Bridge 校验/审计/指标（test_integrity_violations=0） |
| 6.4.10 三份 prompt 草案 | 内容合并升级为 common v2 + personal v7 / project_lead v7 / worker_base v4 + functions v2 + task templates v1；旧单体保留素材/回退，不再重复注入；静态规则/动态注入/Bridge 校验分层保留并扩展 |

## 7. 工程化通向 AGI：意图理解与完整交付

> 定位：不把「AGI」当口号，而是把「更接近用户真实意图、把事情做完整、越用越顺手」拆成**可工程化、可度量、可验证**的闭环：**意图捕捉 → 假设/澄清 → 完整交付（DoD）→ 验收/验证 → 纠正回写/学习 → 单位 token 完成度提升**。目标是在当前模型能力下，用系统设计补足模型的意图理解与完整性短板，同时守住 token 效率。

### 7.0 大白话说明（先看这个：这些词是什么意思、对你有什么体验）

| 术语 | 大白话是什么 | 用户会感受到什么 |
|---|---|---|
| **默认 L2 完整功能切片** | 你说「把这个按钮/对话框改一下」，Agent 默认不只改外观，而是把**能用的功能**一起做：按钮点了有反应、输入有校验、数据能保存/读取、失败有提示、该调后端就调后端、该加测试就加测试、必要说明也写清楚。只有你明确说「只改样式/先只做界面/别动后端」时才只做那一小块。 | 你少说几句、不用懂技术，也能拿到一个**真正能用**的功能；不会只交半成品 UI。若它多做了你不需要的，会提前一行说明假设/不做什么，你一句话就能纠正。 |
| **先查后问 / 只问关键问题** | Agent 先自己查项目资料、代码、记忆、以前说过的话；能自己查明白的**不问你**。只有「会改变方向/范围/验收」「花钱/不可逆/合规」「只有你知道的业务规则」才问；问的时候一次问清（最多 4 个小问题），并带推荐选项。 | 你**少被打断**；被问的都是真正需要你拍板的事，而不是「用什么数据结构/变量叫什么」这种技术问题。 |
| **假设补全** | 查不到、但风险不大且可以改回来的，Agent 按行业常规/项目习惯先做，并用一句话告诉你「我按…做的，不对告诉我」；你纠正后它记住偏好，下次照做。 | 不用每一步都确认，事情推进快；做偏了也能低成本改回来，并且**越用越懂你**。 |
| **IntentBrief（任务单）** | 开工前把「要做什么、不做什么、假设是什么、怎样算完成、看哪些文件」写成一页简短任务单，Personal → 项目总管 → worker 都按这张单做事。 | 意图不会传来传去传丢；项目总管/worker 不用反复问你，减少来回确认和返工。 |
| **DoD（Definition of Done，完成清单）** | 动手前先说清「怎样算做完」：比如按钮要能点、有校验、能保存到后台、失败有提示、测试通过。不同任务用不同清单（改 bug/接口/数据/调研…）。 | 不是「代码写完就交差」，而是**真的能用、验收有证据**；少漏后端/漏测试/漏错误处理。 |
| **风险分级验证** | 小事（改文案/样式）做轻量检查；普通功能跑测试/构建；高风险（删数据/权限/支付/跨项目）多一道复核或验证，必要时先让你确认。 | 重要的事更稳，小事不磨叽；不会为了省成本把该测的跳过，也不会每件小事都大动干戈。 |
| **单位 token 完成度** | 同样把事做完，花的「脑力/成本」越少越好；衡量的是「完成度 ÷ token」，不是单纯越便宜越好。 | 省钱但不偷工减料；省下来的成本来自少往返、少重复读、复用模板/记忆，而不是少做事。 |
| **MVP 零额外 LLM** | 第一版不额外调用模型做「意图分类/反思/评审」，先用提示词 + 现有测试/worker 流程实现，快上线、低成本；以后确有必要再按风险加。 | 不会为了「看起来智能」多烧钱；先保证把事做完整、可验证，再逐步升级。 |
| **产品方向 vs 技术细节（专业分工）** | **产品方向**（要做什么、范围、优先级、花钱、不可逆、合规、你的偏好）由你拍板或至少让你知道；**技术细节**（数据结构、内部实现、命名、参数默认值、技术选型等）由专业 Agent 自己判断决定，不拿来烦你。 | 你只需要表达「想要什么、大方向、偏好」；技术怎么实现交给专业 Agent；只有真正影响产品/成本/风险的事才找你。 |

### 7.1 原则与目标

1. **意图优先于字面**：用户说「把这个按钮/对话框改一下」，往往要的是**完整功能**（交互逻辑、状态、校验、后端接口、数据、错误处理、测试、文档），不是只改 UI；但用户明确说「只改样式/先只做 UI/别动后端」时必须尊重字面范围。
2. **默认完整切片 + 显式假设 + 可纠正**：对用户-facing 功能请求默认按完整功能切片（L2）补全；补全前把**假设/非目标**写清楚（一行即可），低风险可逆时直接做并告知，高风险/方向性不确定才追问；用户纠正后回写偏好/记忆。
3. **验收驱动（Definition of Done）**：每个任务先有可验证的验收标准；完成 = 验收标准通过 + 测试/验证证据 + 无回归 + 必要文档/说明，而不是「代码写完」。
4. **追问要少而值钱**：先查（项目记忆/代码/注册表/playbook），只问**会改变方向/范围/验收/风险**或只有用户知道的问题；一次问清（≤4 问、带推荐默认）、最多 3 轮；其余按合理假设补全并说明。
5. **单位 token 完成度**：同样完成度下 token 越低越好（`completion_score / tokens`）；不靠「多跑 critic/reflection」堆质量，靠意图准确、brief 自包含、模板/记忆复用、按风险分配验证力度、少往返、少重复读。
6. **人机边界**：不可逆/花钱/对外/安全合规/只有用户知道的业务规则仍按 6.4.6 硬规则升级；工程化补全不越过用户授权与安全边界。
7. **可证伪**：以验收通过率、返工率、澄清轮次、首轮交付率、单位 token 完成度等指标验证，不宣称「AGI 已实现」；按阶段用真实任务校准。
8. **专业分工（v14）**：技术/实现细节由专业 Agent 按专业判断决定并记录（可调、可纠正）；Personal 直接回答项目总管/worker 的技术问题；**只有产品方向/范围/优先级/花钱/不可逆/合规/用户偏好才需要用户确认或知情**（判定标准见 7.3.4 与第 11 节）。

### 7.2 业界调研：意图理解/规格/验证/学习（v17：Bing 联网补充见第 10 节；未逐项在线核实处已标注）

| 做法/代表（公开知识，未在线核实） | 机制 | 可借鉴 | 成本/不适合 copie 之处 |
|---|---|---|---|
| **Spec-driven development**（如 Kiro/spec-kit 类：requirements→design→tasks；未核实具体产品细节） | 先把需求写成结构化 spec/验收标准，再拆任务实现 | 意图/范围/验收/非目标显式化；复杂任务先 spec 后做；模板复用 | 每个小改动都写重 spec 会烧 token/拖慢；copie 只用轻量 IntentBrief + 按任务类型 DoD，小任务不写长 spec |
| **Requirements elicitation / 澄清提问 / value of information** | 识别欠定义需求，只问高价值问题；给推荐默认；批量提问 | 先查后问；只问决策改变型；≤4 问/轮、≤3 轮；带推荐默认 | 过度追问会打断用户/多花回合；copie 用 Personal 先答/代答 + 假设补全兜底 |
| **Assumption tracking / assumption ledger** | 把假设、置信度、非目标、待确认项显式记录并在结果中复核 | 假设/非目标/置信度/纠正路径；防止默默做偏 | 记录本身低 token；不要把所有临时假设写进长期记忆（只放 brief/active-work） |
| **Definition of Done / acceptance criteria**（INVEST、Given-When-Then） | 每任务定义可验证验收标准与完成清单 | 按任务类型 DoD 模板；验收标准可测试/可勾选；完成=验收通过 | 全量长清单会膨胀；copie 按任务类型裁剪 + 渐进披露（playbook 按需读） |
| **Plan-then-act / plan mode**（如 plan→approve→execute 类实践） | 非平凡任务先给短计划/验收/风险，再动手 | 先想清楚再改，减少返工；计划即 brief | 每步都长计划会慢/贵；copie 只对 L2/L3/非平凡任务要求短计划（≤几行） |
| **Self-review / critic / Reflexion / Self-Refine** | 生成后自检、critic 复核、失败后反思再试 | 轻量 self-check 对照 DoD；高风险任务加 verifier/review；失败教训可沉淀 | 每步额外 LLM critic/reflection 成本高；copie MVP 只用提示词 self-check + 现有测试，可选 verifier 放阶段 2/3、默认关/按风险 |
| **Verification loops / TDD / CI / eval** | 测试先行、自动验证、按验收标准检查、回归 | 验收标准 + 测试/命令证据 + 回归；验证前不宣称完成 | 验证要花执行时间/token；按风险分级（低风险轻量、高风险实现+验证配对/额外复核） |
| **Memory of user preferences / personalization** | 记录用户偏好/纠正，下次默认沿用 | 用户纠正→回写偏好；默认「完整功能」偏好；项目约定/DoD 模板复用 | 已有记忆预算（Personal ≤3.5k、项目总管 ≤1.8k）；不要把临时假设写进全局 |
| **Progressive disclosure / agent skills / playbooks**（Claude Skills、Voyager、Devin Playbooks 等，未核实细节） | 技能/做法/模板按需加载，索引只给名称/触发词 | DoD/意图/领域 playbook 放 L2，按需读；不把长模板塞进每回合 prompt | 需要维护与索引；MVP 先内联短规则，阶段 2 做 playbooks |
| **Intent inference / user modeling / underspecification**（学术与产品实践，未核实） | 从简短/非专业表述推断目标层级（字面 vs 完整功能）、用户专业度、隐含约束 | 意图分级 L0–L3；小白用户问结果不问术语；默认补全常见隐含步骤（校验/错误/加载/测试） | 推断会错；需要假设显式 + 可纠正 + 风险门控；MVP 不引额外分类器，用提示词/规则判断 |
| **Evaluator-optimizer / generator-verifier** | 生成者与验证者分离，循环到验收 | 高风险任务实现+验证配对（worker/verifier） | 成本高；只对高风险/高返工成本任务用，MVP 用现有实现+验证配对与 self-check |

**结论**：业界趋同 = 先把意图/验收显式化（spec/DoD/assumptions）+ 只问高价值问题 + 计划/验证闭环 + 偏好/模板复用 + 渐进披露。copie 取其「轻量 IntentBrief + 假设/非目标 + 任务型 DoD + 先查后问 + 验收证据 + 纠正回写 + 单位 token 完成度」；不取「每任务重 spec/每步额外 critic/每回合 reflection/额外意图分类器」。

### 7.3 意图捕捉与补全机制

#### 7.3.1 意图分级与判定

| 级别 | 含义 | 典型信号 | 默认动作 |
|---|---|---|---|
| **L0 问答/闲聊/查询** | 不需要改代码 | 问句、解释、状态查询、闲聊 | Personal 直接答/查记忆/注册表；不派、不唤醒 |
| **L1 字面微改** | 用户明确只要局部/表面改动 | 「只改样式/文案/颜色/布局」「先只做 UI」「别动后端/逻辑」「临时改一下」；单文件/低风险 | 严格按字面范围 + 对应轻量 DoD；不擅自扩到后端/数据；在回复里确认范围 |
| **L2 功能切片（默认）** | 用户-facing 功能/流程/按钮/对话框/页面改动，通常隐含完整实现 | 「加/改/做/支持/实现/优化」+ 按钮/对话框/页面/流程；只说 UI 但点了要有行为；项目有后端/DB/API；小白用户描述结果 | **默认补全完整功能切片**：UI + 交互 + 状态/校验 + API/后端 + 数据/持久化 + 权限/错误/加载/空态 + 测试 + 必要文档；显式列出假设/非目标 |
| **L3 跨项目/架构/高风险** | 涉及多项目、架构取舍、不可逆/安全/合规/花钱 | 跨项目契约、迁移、权限、对外、预算超限、方向不明 | 先 IntentBrief + 必要时澄清/硬规则升级/跨项目授权；批准后拆 L2 子任务 |

- **判定信号**：① 动词/名词（「按钮/对话框/页面/导出/登录」+「改/做/支持」）；② 隐含动作/结果（「点了要能…」「输入完要保存/校验」）；③ 项目类型/现有模式（有 API/DB/认证/共享组件）；④ 用户专业度（小白/非技术表述 → 更倾向 L2 完整补全，问结果不问术语）；⑤ 明确范围词（「只/仅/先/别动/临时」→ L1）；⑥ 风险/不可逆/跨项目（→ L3 或硬规则）。
- **默认规则**：**歧义时按 L2 完整功能切片处理，而不是只做 UI**；但必须写清「假设/非目标」（如「按完整功能实现：按钮触发保存 + 校验 + 调后端接口；暂不改权限/不动其他页面」），用户可一句话纠正（纠正回写偏好）。若用户明确「只改 UI」，按 L1 尊重字面，不擅自扩展。

#### 7.3.2 追问（澄清） vs 假设补全：怎么权衡

| 情况 | 选择 | 说明 |
|---|---|---|
| 答案能从项目记忆/代码/注册表/现有模式/行业常规推断 | **假设 + 直接做 + 告知** | 在 IntentBrief/回复里一行写「假设：…；如不对可纠正」；低风险可逆优先；省一轮往返 |
| 低风险、可逆、标准默认（校验/错误/加载/空态/测试/文档） | **按最佳实践补全** | 用户未说的常规质量项默认做（DoD），不逐项问 |
| 小白用户、技术选型有明确最佳实践 | **按默认最佳实践做，问结果不问术语** | 例：「点按钮后要不要保存到后台？」而不是问「用 REST 还是 GraphQL？」 |
| 会改变方向/范围/验收标准 | **追问**（一次问清，带推荐默认） | 如「这是只改 UI 还是要把保存功能一起做？」给推荐默认「默认完整功能」 |
| 不可逆/破坏性/花钱/对外/安全合规/只有用户知道的业务规则 | **必须问用户（硬规则 6.4.6）** | 不得用假设代答 |
| 跨项目冲突/优先级/资源取舍 | **追问/上报**（Personal 汇总） | 可给选项+建议，避免多轮 |
| 问了也不影响决策/成本高于收益 | **不追问** | 记录假设/风险，先做可逆部分，后续按反馈修正 |
| 用户长时间不答/超时 | **按推荐默认假设继续（可逆部分）并标注** | 阻塞项/不可逆项等待；超时策略按 6.4.9 |

- **追问格式**：一次 ≤4 问、每问带「为什么问/影响什么」+ 推荐默认；最多 3 轮；优先问**业务结果/范围/验收**，不问实现细节；能由 Personal 凭记忆/上下文回答的先由 Personal 答/代答，不打扰用户。
- **假设格式**：`假设：<内容>（依据：项目约定/记忆/行业默认；可逆；如不对可纠正）`；非目标：`本次不做：…`；风险：`若假设不成立，影响：…`。假设/非目标写入 IntentBrief 并随任务传递，不散落在对话里。

#### 7.3.3 意图与假设的记录/回写

- **IntentBrief（任务契约，随 `project_dispatch`/任务板/active-work 传递）**：

```json
{
  "intent_id": "intent-<uuid8>",
  "source": "user_message|session|project_dispatch",
  "user_quote": "用户原话（可截断）",
  "intent_level": "L0|L1|L2|L3",
  "goal": "一句话目标/用户价值",
  "user_scenario": "谁在什么场景用",
  "expected_outcome": "完成后用户能做什么",
  "scope_in": ["..."],
  "scope_out": ["本次不做/非目标"],
  "assumptions": [
    {"text": "...", "basis": "repo|memory|convention|inference", "confidence": "high|medium|low", "reversible": true, "confirmed_by": "assumed|personal|user"}
  ],
  "acceptance_criteria": [
    {"id": "AC1", "criterion": "可验证描述", "verify": "test|command|manual", "weight": 1}
  ],
  "risks": ["..."],
  "open_questions": ["..."],
  "refs": ["file:line", "project:<id>/topics/...", "session:..."],
  "budget": {"soft": "optional", "hard": "optional"}
}
```

- **存放**：MVP 放 `project_dispatch` 的 task brief + 项目总管 `active-work.md`（会话级）；阶段 2 可选持久化 `~/.copie/intents/<intent_id>.json`（或任务板）供审计/指标/回放；**不把临时假设写进全局记忆**。
- **回写记忆（复用 6.4.8 与记忆 §5）**：用户纠正/明确偏好（如「以后对话框默认完整实现」「这个项目只做 UI」）→ `memory_save/update` 写 `USER.md`/项目记忆（带来源/适用范围）；可复用的 DoD/做法 → 项目 topic 或阶段 2 playbook；全局晋升走 memory §5 候选确认；任务结束把假设/偏差/教训写入 `active-work`/项目 `archive`，可复用项进晋升候选。

### 7.3.4 产品/方向决策 vs 技术实现细节（判定标准与清单，v14）

> 核心原则：**专业的人做专业的事**。用户负责「想要什么、大方向、偏好、花钱/风险底线」；Agent 负责「怎么实现、用什么结构、怎么验证」。不要把技术小决定逐项推给用户，否则违背 Personal Agent 替用户把关的初衷。

| 类别 | 谁决定 | 典型内容/清单 | 处理方式 |
|---|---|---|---|
| **产品/方向决策（需要用户确认，或至少让用户知情）** | 用户（Personal 汇总/解释清楚后问） | ① **范围/功能**：做不做、做多大、要不要某个功能、是否只做 UI、是否包含后端/数据/权限；② **优先级/排期**：先做哪个项目/功能、是否延期/跳过；③ **花钱/资源/合同**：购买、订阅、付费 API/云资源、超预算、对外付款；④ **不可逆/破坏性**：删数据/文件/项目、覆盖成果、force push、生产发布/迁移/清库、归档；⑤ **对外/公开**：发邮件/消息给他人、发外部 PR/Issue、公开发布、上传数据；⑥ **合规/安全/权限**：敏感数据、权限变更、安全策略、法律/合规风险；⑦ **用户偏好/业务规则**：只有用户知道的业务取舍、个人偏好、用户明确说「这类事必须问我」、跨项目冲突/优先级；⑧ **体验方向**：交互形态大改、默认行为改变（如默认完整功能 vs 只做 UI，可先定专业默认但要让用户知道并易纠正）。 | 能确定符合用户意图且低风险可逆 → Personal 可代答/直接做并透明告知；影响方向/范围/验收/成本/不可逆/合规/偏好 → `ask_user` 结构化卡片（≤3 问、≤600 字、带推荐默认）；不需要用户拍板的也尽量一句话告知。 |
| **技术实现细节（Agent 自己按专业判断决定，不需要问用户）** | Personal（跨项目/架构取舍）或项目总管（项目内）；worker 在 brief 内 | ① **数据结构/字段/表/索引**；② **内部接口/模块划分/文件组织**；③ **命名/文案措辞（非产品文案方向）/代码风格**；④ **参数默认值/配置细节/超时/重试/日志级别**；⑤ **技术选型/库/框架（不新增花钱/合规风险时）**；⑥ **测试框架/测试组织/实现顺序/重构内部**；⑦ **错误提示文案细节/加载态实现方式/缓存策略**（不改变产品承诺时）；⑧ **worker 拆分/并发/工具选择**。 | Agent 自行决定并记录（IntentBrief/active-work/决策记录/代码注释）；可调、可纠正；用户若在意可随时改；**不占澄清轮次、不上报用户、不要求用户确认**。 |

- **快速判定口诀**（Agent 遇到问题先问自己）：
  1. 这会影响「用户要什么/范围/验收/优先级/花钱/不可逆/合规/偏好」吗？→ 是：产品方向（按上表：确认或知情）；否：技术细节（自己定）。
  2. 用户会在意这个决定吗？会改变最终产品体验/承诺吗？→ 会：告知或确认；不会：自己定并记录。
  3. 这是不是「只有用户知道」的业务规则/个人偏好？→ 是：问用户；否：查记忆/项目资料/专业判断，能定就定。
  4. 不确定时：先按**低风险可逆的专业默认**做并一行说明；若影响大/不可逆/花钱/合规 → 才问用户。
- **边界情形**：涉及**付费/合规/权限/公共 API 契约/数据迁移/删除**的技术选型，升级为产品方向（按硬规则 6.4.6）；纯内部重构/命名/数据结构/参数默认值/测试框架 → 技术细节，Agent 自定；UI 交互形态大改/默认行为变化 → 产品体验方向，至少让用户知道；文案措辞微调 → 技术/实现细节，除非是产品文案方向。
- **与 6.4/6.4.6 的关系**：硬升级规则（不可逆/花钱/对外/合规/跨项目冲突/只有用户知道/用户显式要求等）仍必须用户确认；技术实现细节**不属于**硬规则，Personal 对项目总管/worker 的技术问题要直接按专业判断回答（`project_answer`），不层层上报；项目总管项目内技术细节自己定；worker brief 内技术细节自己定并记录。
- **透明与可纠正**：技术决定记录在 IntentBrief/active-work/决策记录（必要时项目记忆）；用户不需要事前批准，但能在结果里看到关键选择；用户纠正后按 6.4.8 回写偏好/规则，下次同类直接沿用。

### 7.4 完整交付：Definition of Done（DoD）模板

**总则**：完成 = **验收标准逐项通过 + 真实行为验证证据（单测只是基础；功能/集成/E2E/手动流程/契约/迁移回滚等按需）+ 无回归 + 必要文档/说明 + 假设/偏差/遗留已说明**。**完成 ≠ 测试绿**；测试真实性/anti-test-gaming/真实行为验收见 7.10。按任务类型/风险裁剪（L1 用最小 DoD，L2 默认完整，L3 加跨项目/架构/验收项）；DoD 放 brief/项目模板/playbook，不塞进每回合长 prompt。

| 任务类型 | DoD 检查清单（按需裁剪） | 验证证据 |
|---|---|---|
| **功能/UI 功能（L2 默认）** | UI（布局/样式/响应式/设计规范）；交互（点击/提交/取消/键盘/禁用态）；状态（loading/empty/error/success）；校验与错误处理；前端状态同步/缓存；API 契约/调用/鉴权；后端逻辑；数据模型/持久化/迁移；权限/边界；可访问性/国际化（如适用）；测试（单测 + 受影响集成/功能/E2E/回归）；文档/变更说明 | 测试命令与结果 + 功能/E2E/手动真实流程证据 + 截图/接口示例/refs；验收标准逐项映射证据（7.10） |
| **UI-only（明确 L1）** | 视觉/布局/文案/交互态/响应式/a11y（如适用）；不擅自改后端/数据/其他页面；测试/截图；说明「本次仅 UI」 | 截图/视觉检查 + 受影响轻量测试/手动交互 |
| **Bug 修复** | 复现步骤/失败测试；根因；最小修复；回归测试；无无关重构；影响范围说明 | 先复现失败→修复后通过（失败→通过测试/日志/真实流程/refs；不能只给通过结果） |
| **API/后端** | 契约/schema/校验/错误码/鉴权/限流/分页（如适用）；测试；文档/示例；兼容/迁移/回滚 | 单测 + 集成/契约测试 + 真实调用/示例 + 兼容/迁移验证 |
| **数据/迁移** | schema/迁移 up/down；数据回填；幂等；备份/回滚；权限；测试；高风险计费/数据严格验证 | 迁移/回滚演练 + 数据校验 + 幂等/边界证据 |
| **重构** | 行为等价（测试保护）；小步提交；无范围蔓延；性能/复杂度检查 | 测试对比 + 行为等价证据/基准/refs（不只绿） |
| **调研/方案** | 问题/约束；来源/证据；2–3 选项与权衡；推荐与理由；下一步/风险 | 文档/引用/决策记录 |
| **脚本/配置/基础设施** | 正确性/幂等/失败重试/安全（无密钥硬编码）；文档/回滚；验证命令 | 命令输出/干跑/回滚说明 |
| **跨项目/集成** | 涉及项目/owner/契约；跨项目授权（4.5）；接口/集成测试；Personal 汇总；回滚 | 双方测试 + 契约/集成真实流程 + 审计/refs |

- **验收标准写法**：可验证、可勾选、可测，并写清真实行为验证方式（自动化/E2E/手动步骤/截图/接口示例）；如「点击保存 → 校验必填 → 调 `POST /api/x` → 成功后刷新列表并提示；失败显示错误且不丢输入」；L2 至少覆盖主路径 + 错误/空态 + 持久化 + 回归测试；**不能只写「测试通过」**。
- **验证分级（按风险，v19 细化见 7.10.3）**：低风险（文案/样式/L1）→ self-check + 受影响轻量测试/截图；中风险（常规功能/API/UI 流程）→ 单测/集成/契约 + 受影响功能测试 + 构建/lint + self-check；高风险（计费/支付/权限/安全/数据迁移/不可逆/跨项目/核心路径）→ 单测 + 集成/功能/E2E/真实流程 + 回归 + 实现+验证配对（verifier/reviewer）/额外 review/回滚演练，必要时用户验收；**不追求 100% 穷尽，验证力度写进 brief，不默认全量重验证**。
- **测试真实性（v19，详见 7.10）**：不许为通过而擅自改测试门槛/放宽断言/改期望值迎合实现/跳过/禁用/删除测试/伪造通过结果或命令输出；合法改测试仅限需求/验收变更或测试过时/错误，必须说明原因+对应 spec/验收、保留/增加覆盖并经项目总管/verifier 审查；**验收看真实行为，不能只看测试绿**。

### 7.5 与现有架构的衔接（Personal / 项目总管 / Worker）

```
用户简短需求
  │
  ▼ Personal：先查（记忆/注册表/项目摘要/状态，必要时问项目总管/读只读）
  │  意图分级 L0–L3；高价值问题才问用户（≤4 问、带推荐默认）；否则假设+补全
  │  产出 IntentBrief（goal/scenario/scope_in/scope_out/assumptions/acceptance/risks/refs/budget）
  │  L0 → 直接答；L1/L2 → project_dispatch(IntentBrief + 必要 grant)；L3 → 澄清/硬规则/跨项目授权后拆
  ▼ 项目总管：读项目记忆/代码/playbook；先复述目标/假设/非目标/DoD/短计划（≤几行）
  │  缺关键决策/高风险 → 向 Personal 1 条 question（≤4 问，带推荐；Personal 能凭记忆答就答，不打扰用户）
  │  否则按 L2 完整切片拆解/派 worker 实现（UI+逻辑+API+数据+错误+测试+文档，除非 scope_out）；拆 worker brief（含 DoD/验收/refs）
  ▼ Worker：按 brief 实现 + 对照 DoD 自检 + 跑测试（单测只是基础，按风险加功能/集成/E2E/真实流程/手动）+ 真实证据（不 gaming 测试）+ 返回结论/改动/证据/test_changes/refs/偏差/未测；不扩范围
  ▼ 项目总管：集成 + 验收（不只看测试绿；逐项验收标准↔真实行为证据；检查测试改动是否合规；高风险加 verifier/review）→ result：
  │  验收清单逐项（通过/未通过/原因）+ 真实行为/测试证据 + test_changes/test_integrity + 假设/偏差/未做/风险 + refs
  ▼ Personal：汇总用户（结论/验收/真实证据摘要/未测风险/假设/需确认项，不只报「测试绿」）；用户纠正/验收 → 写回记忆偏好/教训
  └─ 未通过 → 返工（计入返工率/单位 token 完成度），修正假设/brief 后重做
```

- **Personal**：把模糊需求转成完整 brief（验收标准写清真实行为验证方式，不只写「测试通过」）；先查后问；默认 L2 补全；汇总结果不只报「测试绿」，要带真实证据/未测风险；**项目总管/worker 的技术问题自己按专业判断回答（`project_answer`），不上报用户；只有产品方向/范围/优先级/花钱/不可逆/合规/用户偏好才问用户**（7.3.4/6.4）；能代答项目总管的问题就代答（6.4）；跨项目声明授权（4.5）；把用户纠正回写记忆（6.4.8）；控制追问/摘要/注入预算（6.10）。
- **项目总管**：规划/派发前先复述目标/假设/非目标/DoD/短计划；不直接写代码（实现交 worker）；**验收看真实行为与逐项证据，不只看测试绿；检查测试改动是否合规/是否削弱断言；高风险加 verifier/reviewer；按风险分级、不无限审查**（7.10）；**项目内技术实现细节（数据结构/内部接口/命名/参数默认/技术选型/测试组织等）自己按专业判断定并记录，不拿去问 Personal/用户**；只有产品方向/范围/验收/成本/合规/不可逆/跨项目协调才向 Personal 提问；把 worker brief 写成自包含（范围/验收/DoD/refs/输出格式）；按 DoD 集成验证；回报带验收清单/证据/偏差；不把项目特例当全局；与记忆/playbook 配合（项目记忆、全局经验/playbook 按需读）。
- **Worker**：按 brief + 验收标准交付；**brief 内的技术实现细节（命名/内部结构/参数默认/实现顺序等）自己按专业判断定并记录**，不因技术细节追问/上报；只有缺产品方向/验收标准/权限/不可逆/确实阻塞才发一条简洁 question/blocked；自检 DoD；**完成任务必须测试（单测只是基础，按风险做功能/E2E/真实流程/手动验证）；禁止 test gaming（改门槛/放宽断言/跳过删除/伪造通过）；合法改测试需说明原因+保留覆盖；如实报未测/失败**（7.10）；不扩范围/不猜/不写记忆；输出证据/refs。
- **与记忆系统配合**：`USER.md` 记用户偏好（如默认完整功能/只做 UI/沟通风格）；项目 `topics/decisions.md` 记项目约定/DoD；全局 `topics/lessons.md`/`playbooks/` 记可复用做法（经 memory §5 确认）；临时假设只放 IntentBrief/active-work；纠正回写走 6.4.8/记忆 §5；不污染全局。
- **与成本预算配合**：意图分析用现有回合 + 记忆/注册表（无额外 LLM/分类器）；澄清上限 6.4；假设补全减少往返；DoD 按任务类型/风险裁剪；验证按风险分级；worker 默认 1–2、最多 4；brief/结果只带结论+证据+refs；`copie_budget` 阶段 2 动态提示预算/降级。
- **与澄清/代答配合**：项目总管问「要不要做完整功能/某个业务规则」→ Personal 先查记忆/原话/项目约定；能确定（如用户原话/偏好/常规默认）→ `project_answer` 代答并标注依据；不确定且影响方向 → 汇总 `ask_user`（≤3 问/≤600 字，带推荐默认）；命中硬规则（6.4.6）必须问用户；澄清 ≤3 轮 ×≤4 问。
- **与跨项目授权配合**：L3/跨项目需求由 Personal 在 `project_dispatch` 声明 `involved_projects`/`allowed_roots`/`ops`（4.5）；跨项目执行只读对方相关记忆、不写对方、不复制；跨项目契约/验收在 IntentBrief/DoD 中显式。

**意图与完整交付段落在角色化提示词中的位置（v18/v19：已并入 6.11 的 Personal v7 / 项目总管 v7 / Worker v4 角色段与任务段模板；测试真实性/真实行为验收见 7.10；6.4.10 旧 v5/v5/v2 仅作素材）**：

- **Personal**：`先判断用户真实意图与层级（L0 问答/L1 明确字面微改/L2 功能切片/L3 跨项目高风险）；对用户-facing 功能请求默认按 L2 完整功能补全（UI+交互+状态+后端接口+数据+错误+测试+文档），除非用户明确只要 UI/局部或项目非目标；先查记忆/注册表/项目摘要再决定问不问；只问会改变方向/范围/验收/风险或只有用户知道的问题（≤4 问、带推荐默认、≤3 轮），其余按合理假设继续并在回复/brief 中一行说明假设与非目标；把 IntentBrief（目标/范围/非目标/假设/验收标准/风险/refs/预算）传给项目总管；用户纠正后写回偏好/记忆。技术/实现细节（数据结构/内部接口/命名/参数默认/技术选型/测试组织等）由项目总管或你按专业判断决定；项目总管/worker 的技术问题你直接 project_answer 回答，不上报用户；只有产品方向/范围/优先级/花钱/不可逆/合规/用户偏好才 ask_user。`
- **项目总管**：`动手前先用几行复述目标/假设/非目标/DoD/短计划（非平凡任务）；按 brief 的验收标准与 DoD 交付完整切片（UI+逻辑+API+数据+错误/加载/空态+测试+必要文档，除非 scope_out）；缺关键决策/高风险才向 Personal 提问（≤4 问、带推荐，先自查/查记忆）；worker brief 必须自包含（范围/验收/DoD/refs/输出格式）；集成后逐项对照验收标准自检/测试/复核（高风险加验证/review），result 返回验收清单+证据+假设/偏差/风险/未做，不虚报完成。项目内技术实现细节自己按专业判断定并记录，不拿去问 Personal/用户；只有产品方向/范围/验收/成本/合规/不可逆/跨项目协调才向 Personal 提问。`
- **Worker**：`严格按 brief 的范围/验收标准/DoD 交付；先看相关代码/约束再动手；自检验收项并运行指定测试/验证；只返回结论/改动/验证证据/refs/偏差与假设；不擅自扩大范围、不猜业务规则、不写长期记忆；阻塞只发一条简洁 question/blocked；任务完成即停。brief 内的技术实现细节（命名/内部结构/参数默认/实现顺序等）自己按专业判断定并记录，不因技术细节上报/追问。`

### 7.6 Token 效率：指标与手段

**指标（阶段 2 起采集，MVP 先按任务记录基线）**：

| 指标 | 定义/公式 | 用途/方向 |
|---|---|---|
| **完成度分** `completion_score` | 验收标准加权通过率 ∈[0,1]（主路径/错误/数据/测试/文档按任务类型加权；用户验收通过=1；返工后通过单独记轮次） | 统一质量口径 |
| **单位 token 完成度** | `completion_score / total_tokens * 1000`（每 1k tokens 的完成度；或 `tokens_per_accepted_task`） | 核心效率指标（同完成度 token 越低越好） |
| **首轮交付率** | 首轮无返工验收通过任务数 / 总任务数 | 意图准确 + DoD 有效性的主指标（↑） |
| **返工率** | 需返工任务数（或返工轮次）/ 总任务数 | 意图偏差/假设错误/验证不足（↓） |
| **澄清轮次/问题数** | 平均澄清轮次/任务、问题数/任务；高价值问题占比（决策改变型/总问题） | 防过度追问；目标平均 ≤1 轮、问题多数为高价值（待校准） |
| **假设确认率/假设返工率** | 被用户确认的假设比例；因假设错误返工的任务比例 | 假设质量；指导何时该问 |
| **用户纠正次数/任务** | 交付后被用户纠正/打回的次数 | personal 学习效果 |
| **token 分解** | intent/路由、澄清、执行（项目/worker）、验证/复核、汇报各占比 | 找浪费点（如 worker 启动/重复读/长汇报） |
| **时间/延迟** `time_to_done` | 从用户请求到验收通过的时间 | 效率维度（与 token 一起看） |
| **预算指标** | soft/hard 触发率、hard-stop 次数、升级率、每任务/项目/每日 tokens | 成本硬约束（6.10） |
| **重复读/上下文指标** | 重复读同一文件次数/重复上下文 tokens、worker 启动 token 占比 | 优化 brief/refs/检索 |
| **测试真实性违规** `test_integrity_violations` | 经确认的改门槛/放宽断言/跳过删除测试/伪造通过/只测 mock 不测真实行为等事件数（抽样审计+verifier/reviewer+Bridge 拒绝） | 一票否决；目标=0；不是「测试数量」越多越好 |
| **验收证据完整率** | 验收标准逐项有真实行为证据（自动化/手动/E2E/截图/契约/回滚）的比例 | 防只看测试绿；高风险要求 100% 证据 |
| **未验证项/验证成本占比** | 明确标注未测/阻塞的项比例；验证/复核 tokens 占总 tokens 比例 | 防静默跳过；按风险控制验证成本 |

- **初始目标（待阶段 2 基线校准，不拍脑袋硬指标）**：平均澄清 ≤1 轮/任务；首轮交付率 ≥80%（普通功能任务）；返工率 ≤15%；单位 token 完成度较基线提升 ≥20%（阶段 3）；硬预算超限率/无意义唤醒率接近 0；安全/硬规则违规=0、测试真实性违规=0（一票否决）。
- **降 token 提完成度的手段**：① IntentBrief/DoD 模板复用（少解释/少返工）；② 先查记忆/项目档案/playbook，不重复探索；③ 一次问清（≤4 问带默认）+ 假设补全；④ brief 自包含 + refs（worker 不重读全仓）；⑤ 按风险分配验证力度（低风险 self-check，高风险实现+验证配对）；⑥ 并行独立任务、依赖串行；⑦ 只报结论+证据+指针，progress 合并，不贴日志/transcript；⑧ 静态提示词缓存友好 + 动态只注入必要上下文；⑨ 模型分级（路由/质量节点强模型，机械/并行便宜模型，阶段 3）；⑩ 不默认引入额外 LLM critic/reflection/意图分类器；可选整理/verifier 默认关/按风险。
- **防「省 token 伤质量」**：安全/硬规则/验收/测试不可跳过；测试真实性不可妥协；高风险严格/低风险受影响测试（7.10）；低风险验证可轻但不可无证据；假设/偏差必须显式；完成度分与返工率联合看，不允许只压 token 不看验收；用户纠正率上升时先修意图/假设/DoD 而不是加 critic。

### 7.7 分阶段落地

- **阶段 0（约定）**：IntentBrief 字段/模板（7.3.3）、任务型 DoD 模板（7.4）、假设/非目标/验收标准格式、指标定义（7.6）；意图分级 L0–L3 与默认 L2 规则；不新增 LLM/分类器。
- **MVP（阶段 1，零额外 LLM）**：
  - 角色化提示词（6.11）已吸收 §7.5「意图与完整交付」与 §7.3.4 专业分工：Personal v7 意图转译/默认 L2 完整切片/先查后问/假设与非目标/IntentBrief；项目总管 v7 管理角色（不写代码）规划前短计划/DoD/假设复述、worker brief 含验收/DoD/refs；Worker v4 + 功能段自检/验证/证据返回；6.4.10 旧单体草案仅作素材。
  - `project_dispatch` 支持携带 IntentBrief 字段（goal/scope_in/scope_out/assumptions/acceptance/refs/budget，可选；缺省从 task 文本生成）；`active-work` 记录假设/非目标/验收清单；`result` 返回验收清单+证据+偏差/风险。
  - 验证：现有测试/lint/build/手动检查 + self-check checklist；高风险加实现+验证配对（现有 worker 能力）；不新增 UI/LLM。
  - 指标基线：任务完成/返工/澄清轮次/假设/纠正简单记录（先日志/字段，阶段 2 聚合展示）。
  - 不做：持久化 IntentRecord/看板、DoD playbook 库、自动 verifier/critic、自动指标看板、自动模型分级（v21 已支持按层级手动绑定）、额外 LLM 反思/分类器。
- **阶段 2（体验/度量）**：
  - IntentRecord 持久化（`~/.copie/intents/<intent_id>.json` 或任务板）+ 审计/回放；DoD/意图 playbook 库（项目/全局，按需读，走记忆 §5 晋升）；风险分级验证策略 + 可选 verifier/reviewer worker（高风险，默认关/按风险）；`project_archive` 提取假设/教训/DoD 改进为晋升候选；用户纠正自动回写偏好/模板；指标看板（完成度/单位 token 完成度/首轮交付率/返工率/澄清轮次/假设返工率/token 分解）；少量评测集（20–50 条代表性短需求 → 期望意图层级/验收项）做回归。
  - 成本控制：指标采集本地聚合（无 LLM）；verifier 仅高风险/预算内；DoD playbook 只索引按需读；澄清/假设仍受 6.4/6.10 上限。
- **阶段 3（学习/规模化）**：
  - 从验收通过的任务/纠正中沉淀 DoD/意图/领域 playbook（候选→确认→全局/项目，复用 memory §5）；跨项目 spec/契约模板；模型分级/按任务阶段选模型；A/B 校准假设/澄清阈值与预算；可选 self-critique/reflexion（预算封顶、默认关）；评测集扩展与自动验收；单位 token 完成度持续优化（目标相对基线 +20%+，质量不降）。
  - 不做/谨慎：自动修改用户需求/自动扩大范围、无确认的全局规则学习、无预算的反思/critic、把 AGI 叙事当交付目标。

### 7.8 风险

1. **欠补全（只做字面 UI）**：用户说按钮但只改样式、功能没实现 → 默认 L2 完整切片 + DoD（交互/状态/API/数据/错误/测试）+ 显式假设；L1 仅在明确「只做 UI/别动后端」时使用。
2. **过度补全/范围蔓延**：假设过多、做了不需要的后端/重构/额外功能 → 显式 non-goals/假设、可逆小步、风险门控（不可逆/花钱/对外/安全按 6.4.6）、预算上限、用户可纠正；不擅自改无关模块。
3. **假设错误/返工**：推断错业务规则/数据模型 → 假设写清依据/置信度/可逆性，影响大/不可逆的必须问；用户纠正回写偏好；跟踪假设返工率并收紧高错假设。
4. **过度追问/打扰/token 浪费**：每步都问、问技术细节/低价值问题 → 先查后问、只问决策改变型/高风险/只有用户知道；≤4 问/≤3 轮、带推荐默认；Personal 先代答；平均澄清 ≤1 轮目标。
5. **DoD/规格膨胀/延迟**：每任务写长 spec/全量清单 → 按任务类型裁剪 + 渐进披露（playbook 按需）+ 短计划仅非平凡；L1 最小 DoD；模板复用；不引入额外 LLM 写 spec。
6. **验证成本/虚假完成**：验证不足→返工；验证过度→烧 token → 按风险分级验证（低风险受影响测试+self-check；高风险单测+集成/功能/E2E+独立验证/回滚演练）；完成必须有真实行为证据，不虚报；**测试真实性（v19，7.10）**：禁止改门槛/放宽断言/跳过删除测试/伪造通过；验收不只看测试绿；验证预算/轮次封顶、避免反复审查。
7. **提示词膨胀/缓存失效**：把长 DoD/模板/指标塞进静态 prompt → 静态只放精简规则/决策框架；DoD/playbook 放 L2 按需读；动态注入只放当前任务/预算；保持缓存友好。
8. **指标游戏/Goodhart**：只看 token 或只看完成度 → 联合看完成度分/单位 token 完成度/首轮交付率/返工率/用户纠正/安全违规（一票否决）；抽样人工审阅；不拿单一指标优化。
9. **小白用户沟通错位**：用术语追问/假设不合用户预期 → 问结果/场景/范围，不问技术术语；给推荐默认与可纠正说明；用用户语言回复。
10. **AGI 叙事过度承诺**：把工程闭环包装成 AGI → 以可验证交付（意图准确率/首轮交付/返工/单位 token 完成度）为里程碑；承认模型能力边界，保留人工控制/硬规则/回滚。
11. **记忆污染**：把临时假设/一次决定写进全局 → 临时假设只放 IntentBrief/active-work；全局只收用户偏好/跨项目规则/经验/playbook（memory §5 候选确认）；用户纠正写回带来源/范围。
12. **额外 LLM 成本反弹**：默认加 critic/reflection/意图分类器 → MVP 零额外 LLM（提示词+现有测试/worker）；可选 verifier/反思/playbook 放阶段 2/3、默认关/按风险/预算封顶。
13. **测试 gaming / 虚假验收（v19）**：模型为通过而改测试门槛/放宽断言/跳过删除测试/伪造命令结果/只测 mock 不测真实行为；验收只看绿 → 见 7.10：提示词明文禁止 + 合法改测试需说明/审批 + 结果字段 `test_evidence/test_changes/test_integrity/acceptance_evidence` + Bridge 必填校验/拒绝 + 高风险独立 verifier/reviewer + 抽样审计 + 测试真实性违规=0 一票否决；Bridge 启发式不是形式化证明，不假装完美。
14. **过度验证/反复审查拖慢（v19）**：为追求 100% 正确率反复全量测试/多轮 review/加 LLM critic → 按风险分级（7.10.3）、受影响测试优先、验证轮次/预算封顶（独立验证 1 轮 + 返工 1 轮，失败再升级）、时间盒；验收达标+证据齐全+无 P0/P1 即停；不追求零风险/穷尽。

### 7.9 最值得做的 5 条（判断与建议）

1. **默认 L2 完整功能切片（除非用户明确只做 UI/局部）**：把「按钮/对话框 = UI+交互+状态+API+数据+错误+测试+文档」写成默认意图规则 + DoD 模板，而不是靠模型临场猜；假设/非目标一行说明、可纠正。**理由**：直接解决负责人痛点（用户只说按钮，Agent 只改 UI）；成本低（模板/提示词，无额外 LLM）；可验证（验收/返工/首轮交付）。
2. **IntentBrief + DoD 作为 Personal→项目总管→Worker 的任务契约**：brief 含目标/范围/非目标/假设/验收标准/风险/refs/预算；result 回验收清单+证据+偏差/风险；worker brief 自包含。**理由**：意图不丢失、不靠长对话传递、减少重读/返工；可审计/可度量；与现有 `project_dispatch`/active-work/result 兼容。
3. **「先查后问 + 假设补全 + 高价值澄清」**：先读项目记忆/代码/注册表/playbook；只问会改变方向/范围/验收/风险或只有用户知道的问题（≤4 问、带推荐默认、≤3 轮）；其余按合理假设直接做并标注；Personal 能凭记忆/原话答的就代答。**理由**：平衡「做完整」与「不打断/省 token」；避免过度追问和盲目假设。
4. **验收驱动 + 测试真实性 + 按风险分配验证力度**：完成=验收标准逐项通过+真实行为证据（单元测试只是基础；功能/E2E/真实流程按需）；**禁止 test gaming（改门槛/放宽断言/跳过删除/伪造通过）**；低风险受影响测试+self-check，高风险单测+集成/功能/E2E+独立 verifier/review+回滚演练；验证轮次/预算封顶、不默认每步加 LLM critic、不追求 100% 穷尽。**理由**：质量/完成度可验证、防虚假完成，同时控制验证成本；MVP 复用现有 worker/test 能力。
5. **度量单位 token 完成度并持续校准**：采集完成度分、单位 token 完成度、首轮交付率、返工率、澄清轮次、假设返工率、token 分解；阶段 2 看板/基线，阶段 3 A/B 校准模板/阈值/模型分级；复用记忆/playbook/模板降 token。**理由**：没有度量就无法知道「更接近意图」是否真的发生、是否用更低 token 换到更高完成度；避免只喊 AGI/只压成本。

**我的补充判断（可反驳）**：
- **反对「先写完整 spec 再做」**：对 copie 的日常任务（按钮/对话框/小功能）过重、烧 token、拖慢；用轻量 IntentBrief + 按任务类型 DoD 足够，重 spec 只留给 L3/跨项目/架构任务。
- **反对默认加 critic/reflection/意图分类器**：当前阶段成本高、收益不稳定；先用提示词 + 现有测试/worker + 指标闭环验证，确有需要再按风险/预算启用 verifier/playbook 学习。
- **反对「全部自动补全不打扰用户」**：不可逆/安全/业务规则/方向性决策必须问；假设必须显式/可纠正；目标是「少而值钱的追问」，不是零追问。
- **反对只压 token**：单位 token 完成度才是目标；安全/验收/测试/正确性不能为省 token 让步（6.10 已写硬规则优先）。

---


### 7.10 测试与验收的真实性（v19：anti-test-gaming + 真实行为验收）

> 产品负责人收尾要求：干活的 Agent 完成任务必须测试；**单元测试只是最基础**，还要有**功能层级/端到端/真实用户流程**验证，确保用户使用没有问题；测试不能敷衍——不许为了让流程通过而擅自改测试门槛、放宽断言、跳过/删除测试、伪造通过结果；**验收看真实行为，不能只看「测试绿了」**；这会多花时间和 token，所以按风险分级平衡质量/成本；**不能为追求 100% 正确率反复审查拖慢**。

#### 7.10.1 现状评估：已有基础与漏洞

| 已有基础 | 说明 |
|---|---|
| DoD + 验证证据（7.4） | 要求验收标准逐项通过 + 测试/命令/手动证据 + 无回归；已分任务类型 |
| 风险分级验证（7.4/7.5/7.6） | 低/中/高风险不同验证力度；高风险实现+验证配对；MVP 复用现有测试/worker |
| 角色提示词（6.11） | Worker 自检/验证/证据；项目总管验收；verifier/reviewer 只读功能段；不默认额外 LLM |
| Bridge/结果/预算 | 工具矩阵、消息/预算上限、result 验收清单+证据+偏差/refs；可扩展校验 |
| 指标（7.6） | 完成度、首轮交付率、返工率、单位 token 完成度；可加真实性/证据指标 |

**漏洞/不足（v19 补齐）**：
1. **单元测试≠功能可用**：旧 DoD 写了「测试（单测/集成/E2E/回归）」但没有明确「单元测试只是基础、L2 功能/UI 必须有功能层级/端到端或真实流程验证」；容易只跑单测/构建就判完成。
2. **没有 anti-test-gaming 明文规则**：Worker/项目总管提示词没有明确禁止「改测试门槛、放宽断言、改期望值迎合实现、跳过/禁用/删除测试、伪造通过结果/命令输出、只测 mock 不测真实行为」。
3. **验收可能只看绿**：缺少「验收标准 ↔ 真实行为证据」逐项映射；缺少高风险独立验证/测试改动审查；「测试绿了」不等于用户使用没问题。
4. **结果/Bridge 缺结构校验**：旧 result 只有验收清单+测试命令结果；没有要求 `test_evidence`（真实命令/退出码/通过/失败/跳过）、`test_changes`（改了哪些测试/为什么/对应 spec）、`test_integrity`（声明/跳过理由/未测项/手动检查）、`acceptance_evidence`（逐项映射）；Bridge 无法拒绝「无证据却声称通过」「改测试却不说明」。
5. **风险分级/成本平衡不够具体**：缺少高风险（计费/支付/权限/安全/数据/核心路径/跨项目）严格验证、低风险受影响测试即可的明确矩阵；也缺少验证轮次/预算上限，容易要么省 token 跳过测试，要么反复全量测试/审查拖慢。
6. **bug 修复/UI/迁移等缺少真实行为要求**：bug 修复未强制「先复现失败→修复后通过」；UI/交互未强制真实流程/截图/手动检查；数据迁移未强制回滚/幂等证据。

#### 7.10.2 强制要求（写进提示词 + DoD + Bridge/结果契约）

**A. 必须测试，单元测试只是基础**
- 干活的 Agent（worker.dev/docs/general 等）完成任务**必须测试**；单元测试是底线，不是全部。
- 按任务类型/风险补：**功能层级验证**（调用真实入口/流程/页面/API/契约）、**端到端/真实用户流程**（关键路径从输入到结果；UI 用可运行流程/截图/手动步骤；API 用真实请求/响应；数据用迁移/回滚/校验）、**回归**（受影响路径）、**边界/错误/空态/权限/安全**（按需）。
- 不能只测 mock/内部函数就声称功能可用；至少有一条证据覆盖**用户实际使用的入口/行为**（L2 功能默认要求；高风险必须）。
- 没跑/跑不了/环境限制：如实写 `unverified_items`/原因/风险，不静默跳过、不伪造；由项目总管决定补验证/升级/接受风险。

**B. 测试真实性（anti-test-gaming，禁止清单）**
1. **禁止擅自改测试门槛/放宽断言/改期望值迎合实现**（除非 spec/验收本身变更，见 C）。
2. **禁止跳过/禁用/删除/注释测试**（`skip`/`ignore`/`xit`/`xdescribe`/`.only`/空断言/删测试文件）来让流程通过。
3. **禁止伪造通过结果/命令输出/测试/截图/日志**；必须给真实命令、退出码/结果摘要、refs（日志/文件/行号/会话）。
4. **禁止只测 mock/内部实现而绕开真实行为**（尤其 L2 功能/UI/API/数据/权限）。
5. **禁止把失败测试改成永远通过/删覆盖/改测试数据掩盖缺陷**；测试失败先修实现或按 C 合法更新测试。
6. **禁止以「成本/时间/环境」为由静默不测**；成本原因只能降级验证范围（按 7.10.3 风险分级）并显式说明未测项/风险。
7. 禁止让 worker 修改验收标准/DoD 来迁就实现；验收标准变更需项目总管/Personal 按范围/产品方向处理（7.3.4）。

**C. 合法修改测试的例外（必须透明、可审查）**
- 允许：需求/验收变更导致行为变化；测试本身过时/错误/不稳定（有证据）；新增行为需补测试；重构保持行为等价但测试结构需调整；测试环境/夹具修正。
- 必须：在 `test_changes` 写清改哪些测试/为什么/对应 spec/验收/是否改变断言强度/是否保留或增加覆盖；**不得降低关键断言/删除覆盖**；项目总管验收时审查测试 diff（高风险加 verifier/reviewer 只读复核）；无法说明的测试改动视为未通过/退回。

**D. 验收看真实行为，不只看「测试绿了」**
- 项目总管验收必须**逐项对照验收标准**，每项有真实行为证据（自动化测试/集成/E2E/手动步骤/截图/接口示例/迁移回滚/日志/refs）；证据类型与结果写进 `acceptance_evidence`。
- 「测试全绿」但无功能/端到端/真实流程证据（尤其 L2 功能/UI/API/数据/权限）→ 不能判完成；只能算部分验证，需补行为证据或明确未验证风险。
- 高风险（计费/支付/权限/安全/数据迁移/不可逆/核心路径/跨项目契约）：**独立 verifier/reviewer 只读复核** + 真实行为/E2E/回滚/边界证据；必要时用户验收（按 6.4 硬规则/产品方向）。
- 项目总管/verifier 必须检查测试改动是否削弱断言/跳过/删覆盖；reviewer 对照 spec/验收找缺口；不接受「只贴绿结果」/无 refs/无 test_changes。
- 结果/回报必须含：验收清单（通过/未通过/原因）+ 真实证据 + `test_changes`/`test_integrity` + 未测项/偏差/风险 + refs；summary 仍 ≤800 字，细节用 refs。

#### 7.10.3 风险分级验证矩阵（质量 × 时间 × token 平衡）

| 风险级别 | 典型场景 | 最低验证（必做） | 独立/额外验证（按需） | 不做/避免（防过度验证） | 成本/时间控制 |
|---|---|---|---|---|---|
| **低风险** | 文案/样式/局部小改/非核心配置/L1 明确微改 | 受影响单测/类型/lint/构建 + self-check；UI 用截图/轻量手动交互；不要求全量 E2E | 一般不需要独立 verifier；抽样即可 | 不跑全量测试/全量 E2E；不要求 100% 覆盖；不额外多轮 review；不新增 LLM critic | 只跑受影响测试；验证预算最小；一次构建/检查 |
| **中风险** | 常规功能/UI 流程/API/普通重构/脚本配置 | 单测 + 受影响集成/契约测试 + 功能/真实流程验证（主路径+错误/空态/边界/回归）+ 构建/lint + self-check | 可选 verifier/reviewer（改动大/验收复杂/跨模块时）；默认不每任务独立复核 | 不默认全量 E2E/全仓回归；不反复重跑全量；不把 review 当形式多轮 | 受影响测试优先；验证轮次默认 ≤1（含返工）；超预算报告未测项/风险 |
| **高风险** | 计费/支付/权限/安全/数据迁移/不可逆/核心路径/跨项目契约 | 单测 + 集成/功能 + E2E/真实流程（或可复现手动流程）+ 回归 + 边界/错误/安全/权限 + 迁移/回滚/幂等/数据校验证据 | **必须独立 verifier/reviewer 只读复核**（实现+验证配对）；必要时用户验收/回滚演练/抽样审计 | 严格但不无限反复：独立复核 1 轮 + 返工 1 轮；失败再升级；不追求 100% 穷尽/不重复全量多次 | 验证是质量节点值得花；验证预算/时间盒写进 brief；结果/未测风险透明 |

- **验证力度写进 brief**：`verification_level`（low/medium/high，由项目总管按影响/风险定，Personal IntentBrief 可给建议）；`test_scope`（affected/full）；`max_verify_rounds`（默认 1 轮独立验证/复核 + 1 轮返工；高风险最多 2 轮后升级，不无限循环）；`verification_budget`（阶段 2 token/时间预算；MVP 结构/轮次上限）。
- **明确不追求 100% 穷尽**：按影响/风险/成本分配验证；低风险受影响测试即可；高风险严格；验证是质量节点值得多花，但**不为零风险反复全量测试/多轮审查/加 LLM critic**；停止条件 = 验收标准逐项有真实证据 + 无 P0/P1 + 未测项已说明/接受，不是「零风险/100% 覆盖」。
- **超预算/时间**：减少非关键验证范围/合并测试命令/复用已有证据/优先高风险路径，并显式报告未验证项/风险；**不静默跳过、不伪造**；若高风险验证做不了 → 升级项目总管/Personal/用户决定，不硬说完成。

#### 7.10.4 落地：提示词、DoD、结果字段、Bridge、验证与指标

- **提示词（6.11，v19 版本升级）**：
  - `common v2`：公共段新增「测试与验收真实性」——必须测试、单元测试只是基础、按风险功能/E2E/真实行为、禁止 test gaming、合法改测试说明、未测如实报、验收不只看绿、成本/轮次平衡。
  - `worker_base v4` + `dev/verify/review` 功能段：dev 必须真实测试/功能/E2E/证据/不 gaming；verify 专查测试真实性/覆盖/断言/真实行为；review 对照 spec/验收找缺口并检查测试改动；research/docs 同样不伪造/不跳过。
  - `project_lead v7`：验收看真实行为与逐项证据（非只看绿）、审查 `test_changes`、高风险独立 verifier/reviewer、按风险分级/验证预算、不接受无证据通过；不自己改代码/测试。
  - `personal v7`：IntentBrief/验收标准写清真实行为验证方式（不只「测试通过」）；汇总结果带真实证据/未测风险；不把「测试绿」当唯一结论；高风险要求严格验证/独立复核。
- **DoD（7.4 已更新）**：功能/UI 加功能/E2E/手动真实流程证据；Bug 修复先复现失败→通过；API 加集成/契约/真实调用；数据加迁移/回滚/幂等；高风险严格验证；验收标准写清验证方式。
- **结果/消息 schema（worker→项目总管→Personal）**新增字段：
  - `verification_level: low|medium|high`
  - `test_evidence[]`: `{command, exit_code, result_summary, passed, failed, skipped, refs/log_path}`（真实命令/输出摘要，不贴长日志）
  - `test_changes[]`: `{files, reason, spec_ref/acceptance_ref, assertions_changed, coverage_preserved}`（改了测试必填；没改可空）
  - `test_integrity`: `{no_gaming: bool, skipped_tests_reason?, unverified_items[], manual_checks[]}`（必须如实声明）
  - `acceptance_evidence[]`: `{criterion_id, result: pass|fail|partial, evidence_type: unit|integration|e2e|manual|contract|migration|screenshot|refs, evidence/ref}`
  - `independent_verification?`: `{by_worker_function: verify|review, worker_id/task_id, result, refs}`（高风险必填或说明豁免原因）
  - 项目总管 result 汇总保留这些字段/指针；summary ≤800 字；Personal 给用户只报结论+证据摘要+未测风险+需确认项。
- **Bridge/扩展硬校验（不靠模型自觉）**：
  - worker（dev 等改代码）result 必须含 `test_evidence` + `test_integrity`；声称 `pass` 但无证据/命令 → 拒绝/退回（`E_TEST_EVIDENCE_REQUIRED`）。
  - 改了测试文件（`test_changes` 非空）但无 `reason`/`spec_ref`/`assertions_changed` 说明 → 拒绝/退回（`E_TEST_INTEGRITY`）；删测试/跳过/`skip`/`.only` 等高风险信号必须显式理由并触发审计/复核（Bridge 启发式只是线索，不假装语义完备）。
  - 高风险（`verification_level=high`）缺 `acceptance_evidence` 逐项映射或独立验证且无豁免说明 → 拒绝/退回；跳过的测试/未测项未声明 → 拒绝/退回。
  - 审计：`~/.copie/audit/test_integrity.jsonl`（轻量滚动上限）记录拒绝/可疑测试改动/伪造证据/高风险验证结果；不记密钥/完整日志；阶段 2 可看板展示。
  - **边界诚实**：Bridge 能做字段/存在性/声明/启发式校验，不能形式化证明测试语义有效；真正判断靠高风险独立 verifier/reviewer 只读复核 + 测试改动审查 + 抽样审计 + 用户验收；MVP 不做重型 AST/静态分析引擎（阶段 2 可选轻量 diff 启发式，仅作 warning/审计线索）。
- **项目总管验收流程**：读 `acceptance_evidence` 逐项核对真实行为证据；看 `test_evidence`（真实命令/结果）；看 `test_changes`（是否削弱断言/删覆盖/跳过的理由）；高风险看 `independent_verification`/verifier 报告；不通过 → 派返工（计入返工率）；不自己改代码/测试；不重复全量重跑，按预算抽样/复核关键证据。
- **Personal/用户**：汇总验收结论 + 真实证据摘要 + 未测项/风险 + 需确认项；高风险/不可逆/合规按 6.4.6 硬规则上报；用户纠正/验收写回记忆；不把「测试绿」当唯一质量结论。
- **指标（7.6 已加）**：`test_integrity_violations=0`（一票否决）、验收证据完整率、未验证项比例、验证成本占比、高风险 E2E/独立验证覆盖、测试改动说明覆盖率、首轮交付率/返工率联合看；抽样审计；**不拿测试数量/覆盖率单一指标优化**（防 Goodhart）。

## 8. 分阶段落地建议

### 阶段 0：约定与共享地基（0.5~1 天）

- 抽出共享的规范化项目根函数（`git rev-parse --show-toplevel`，失败用规范化 cwd；Windows 小写盘符 + 统一分隔符）——若并行代理阶段 1 已先落地则直接引用。
- 约定 `COPIE_AGENT_ROLE`（`personal` / `project` / `worker`）与 `COPIE_PROJECT_ID` 环境变量；`SubagentRecord` 增加 `role`、`project_id`、`needs_user`（`serde(default)`）。
- 约定 `~/.copie/projects/` 路径与 `ProjectRecord` 字段；`~/.copie/personal.json` 字段；`~/.copie/questions/` 路径与 `QuestionRecord` 字段/状态机（`open/clarifying/awaiting_user/answered/closed/timed_out`）。
- 约定 `Message` 信封与 `kind` 枚举（task/answer/result/progress/question/blocked/clarify/clarify_answer/notice）、`needs_user`（仅建议）、`question_id`/`clarify_round`/`basis`/`options`/`recommendation`、`reply_to`、`msg_id`；约定投递策略默认值（6.5/6.6）。
- 约定助理机制默认值（6.4）：`clarify_round_max = 3`、每轮 ≤4 问/≤400 字、`clarify` 10min 提醒 / 30min 保守处理、每回合最多 4 个待决问题、同一时间 1 个待用户卡片（≤3 问）、`ask_user` 卡片 ≤600 字；角色化提示词版本（common v2 / personal v7 / project_lead v7 / worker_base v4 / worker_functions v2）与测试真实性规则（7.10）；Personal/项目总管 prompt 草案（6.4.10）落进扩展角色提示词。
- 约定记忆目录 `~/.copie/memory/` 布局、`## ` 小节格式、各 scope `index.json` 字段、注入预算常量（Personal ≤3.5k / 项目总管 ≤1.8k / worker 0）；项目记忆独立子树 `projects/<project_id>/`（与注册表 id 一致，含 MEMORY/topics/daily/sessions/archive/index）；caller 身份绑定/`E_SCOPE_DENIED`/`E_SCOPE_AUTH_REQUIRED`；grant schema（`~/.copie/grants/cross_project.json`）与审计（`~/.copie/audit/cross_project.jsonl`）；`[agents] project_workers = 3`（1..=4）与 `compact_percent = 80`（Personal 推荐 75）。
- 验证 `pi --fork <session> --mode rpc` 在当前 pi 版本可用（以新目录为 cwd 启动、保留历史、新 session id）；不可用则准备 handoff 降级方案（5.9）。
- 约定 §7 意图/交付契约：IntentBrief 字段（goal/scenario/scope_in/scope_out/assumptions/acceptance_criteria/risks/open_questions/refs/budget）、意图分级 L0–L3 与默认 L2 规则、任务型 DoD 模板（功能/UI-only/Bug/API/数据/重构/调研/脚本/跨项目）、**测试真实性/真实行为验收契约（7.10：verification_level/test_evidence/test_changes/test_integrity/acceptance_evidence/independent_verification、错误码 `E_TEST_EVIDENCE_REQUIRED`/`E_TEST_INTEGRITY`、审计 `~/.copie/audit/test_integrity.jsonl`）**、指标定义（完成度分/单位 token 完成度/首轮交付率/返工率/澄清轮次/假设返工率）。

### 阶段 1：最小可用（MVP）

目标：一个固定 Personal Agent 窗口（默认家目录、可切换目录、带长期记忆与强制压缩），能路由到多个项目总管，项目总管能派 worker（默认 ≤3）、回报；**Personal 对项目总管的问题先分析/查记忆/向项目总管澄清/代答，确需用户才汇总成结构化问题卡片上报（6.4）**。**不加新 UI 组件，复用嵌套侧栏。**

1. **固定 Personal Agent 会话 + 目录**
   - Bridge 记录 `~/.copie/personal.json`（`session_id`、`session_file`、`cwd`、`previous_session_ids`、`created_at_ms`）；首次启用时 `spawn_create` 一个 root 会话（cwd 默认 `sessions::home_dir()`，`COPIE_AGENT_ROLE=personal`，`set_session_name("Personal Agent")`）。
   - `base_options` 支持角色化提示词（6.11）：静态段 = 公共基础 + 角色基础（Personal v11 / 项目总管 v9 / Worker v4 + `worker_function` 功能段），任务段 = 结构化 IntentBrief/TaskBrief 模板渲染后作为任务首条消息，动态段 = `before_agent_start` 注入；扩展 `syncTools` 保留普通 Agent 工具（读写/搜索/shell/MCP/skills），只按角色收窄协作协议工具（v20：Personal 用 project_*；项目总管用 subagent/swarm；worker 用 subagent_report；verify/review/research 只读）；MVP 执行结构硬上限与提示词预算/黄金测试，阶段 2 加 token 计数/预算、`copie_budget` 动态注入与遵循度评估集。
   - UI：启动时若启用且存在 Personal 会话则打开它（而不是新建草稿）；侧栏按 v16 方案（5.5）：Personal 置顶独立无子行、项目总管各自项目组、Agent 项目/角色/worker 功能配色与底纹区分（`ProjectRecord.origin`、`worker_function`）。
   - **切换目录（5.9）**：侧栏 Personal 行/面板目录徽标 → 复用现有文件夹选择器 → `Command::RelocatePersonal` → Bridge 用 `pi --fork` 在新目录建新 Personal 会话 + 重挂项目总管控制归属（侧栏项目组不变）；Personal 行始终置顶独立 `SubagentRecord.parent_session_id` + 迁移 pending + 更新 `personal.json`；UI 用新会话替换面板。`sessions.rs::SessionMeta::info` 改为优先 `SubagentRecord.parent_session_id`。
2. **项目注册表 + 路由工具**（扩展 + control RPC）
   - RPC：`project_list`、`project_create`、`project_send`（dispatch/answer）、`project_clarify`、`project_status`、`ask_user`、`question_answer`（`handle_rpc` 增加分支，token 鉴权复用）。
   - `project_create`：规范化/校验 root（**允许自动创建目录**：缺省按 `<personal cwd>/<slug>` 创建，已存在非空目录直接登记，已登记则幂等）→ 写 `projects/<id>.json`（`created_dir`）→ `spawn_child_inner`（cwd=root、role=project、project_id、label=项目名、系统提示按角色）→ 回填会话 id。
   - `project_dispatch` / `project_answer`（带 `question_id`/`basis`）/ `project_clarify`（≤4 问、`clarify_round` ≤3）：校验 project_id → 复用 `send_to_child` 语义投递（无 worker 时 `start_resume` 再投）；`project_answer` 关闭 QuestionRecord。
   - 扩展注册 `project_list/create/dispatch/answer/clarify/status` + `ask_user` 工具（仅 `role=personal` 激活）；`before_agent_start` 注入 `copie_projects` 段（项目名/根/状态/最近摘要 + 当前 Personal cwd，无项目时不加）。
   - **跨项目执行软边界（MVP，memory 4.5）**：`project_dispatch` 声明 `involved_projects/allowed_roots/ops/memory_topics/expiry_mode/stale_ttl/max_lifetime` → Bridge 创建 task 级 grant（默认 `expiry_mode=task`，不再默认 2h TTL）；用户直接指令识别创建 grant（message id/原话；默认 task，可选 once/session/long_term）；跨 root 文件/执行默认拒绝 + `E_SCOPE_AUTH_REQUIRED` 可操作提示；grant 路径/ops/生命周期（task/settle/session/once/24h 空闲兜底/7d 最长寿命）校验 + 审计；`request_cross_project_access`（pending/通知 Personal）；授权时目标项目记忆只读（默认 MEMORY/topics/archive 摘要，不含 sessions/daily）；永远禁止写对方/不复制到己方；worker 需 narrowed child grant；不做硬性物理隔离/死板路径限制。
3. **允许项目总管派生 worker（归属拍板 5）**
   - `validate_root_parent` 改为 `validate_spawn_parent`：root 或 `role=project` 的会话可派生；worker 仍拒绝。
   - 扩展 child 工具矩阵：`role=project` 为管理角色（禁 `edit`/`write`/实现类命令；只读/验收检查 + `subagent`/`swarm` + 管理工具 + `subagent_report`）；`role=worker` 按 `worker_function` 收窄（dev 编码；verify 只读+测试/构建；review/research 只读）；Personal 无 worker 工具。
   - 上限按角色调整（5.6/6.10）：Personal → 项目总管 8、**项目总管 → worker 默认 3（可配 1..=4，硬上限 4）**、全局 worker 8~12；活跃判定只算 `running`/`starting`；`project_status` 默认不列 worker。
4. **通信闭环与 Personal 助理机制（6.2–6.7 最小版 + 6.4）**
   - `agent_settled`：`role=project` 时无论 `run_trigger` 都自动 `deliver_report`（`kind=result`，带 `[project "<name>" result]` 前缀与状态）；失败带错误；显式 `subagent_report` 同 kind 去重。
   - **`needs_user` 新语义**：项目总管 `subagent_report(question|blocked, needs_user?, options?, recommendation?)` → Bridge 置项目 `waiting_agent`（不直接 `waiting_user`）、生成/复用 `question_id`、写 QuestionRecord、唤醒 Personal；Personal 按 6.4.3 结合交流历史/记忆/专业判断自查 → 打回/代答（`project_answer`，尽量带 `basis`）/`project_clarify`（`clarify_answer`，≤3 轮）/`ask_user` 上报用户；不确定就不代答。
   - **澄清循环**：消息 `clarify`/`clarify_answer`，`clarify_round` ≤3、一次 ≤4 问（带 why/impact）、≤400 字；Bridge 拒绝超限；10min 提醒 / 30min 保守处理；`clarify` 不唤醒用户。
   - **上报卡片**：`ask_user`（MVP：Markdown 结构化卡片，字段：背景/原问题/分析/选项+利弊/建议/紧急度；阶段 2 交互卡片）；用户回答关联 `question_id` → `project_answer` + `memory_save/update` 写回（带 `key`/`scope`/`applies_to`/`source`）；硬升级规则（6.4.6）；同一时间 1 个待答卡片（≤3 问）。
   - **代答透明**：Personal 给用户的回复里简短说明代答了什么及依据（若有，可纠正）；代答记录入 QuestionRecord（`source=personal`, `basis` 可选/尽量标注）供审计。
   - **直连通道 B**：项目总管可在自己会话直接问用户，但同时 `subagent_report(question, needs_user=true)` 通知 Personal；用户回答后项目 `result` 带答案，Personal 关闭 `question_id` 并补记记忆。
   - **投递策略引擎**（纯逻辑模块）：progress 合并（30s 只留最新）、result 5s 批合并、`msg_id` 去重、摘要上限 800 字、唤醒策略（仅 result/blocked/question/clarify/clarify_answer；冷却 60s；每日上限 50；`background_wake` 默认开）；进度/notice 只入 pending 不唤醒。
   - `take_pending` 消费点扩到 `Send` 前 / `Watch` 后；无 worker 且允许唤醒时 `start_resume`（启动时现有 `take_pending` 会消费）。
5. **记忆与压缩（MVP，展开见 `docs/personal-agent-memory.md`）**
   - 强制压缩：Personal/项目总管 `compaction.enabled = true`；扩展 80%（Personal 推荐 75%）检查；`session_before_compact` 写所属 scope 的 `compaction-archive/`（Personal：`~/.copie/memory/sessions/<id>/`；项目总管：`~/.copie/memory/projects/<project_id>/sessions/<id>/`）；`session_compact` 写 `active-work.md` + `summary.md` + 索引条目（零额外 LLM）；Personal 专用摘要指令（保留决策/等待项/指针）。
   - L1 记忆：`~/.copie/memory/MEMORY.md` + `USER.md`；每回合 `before_agent_start` 注入 `copie_memory`（≤2.3k）；项目 `MEMORY.md` 注入项目总管（≤1k）；worker 不注入。
   - 工具：`memory_save` / `memory_update` / `memory_forget` / `memory_search` / `memory_read`（经 Bridge control RPC，单写者/原子写/scope 强制校验）；Personal 读写 global + 显式读/写 project；项目总管仅 own project + 只读 global（有跨项目执行 grant 时可带 `grant_id` 只读目标项目相关记忆，不写对方/不复制）；worker 不可写；**用户回答/偏好写回（6.4.8）**：`type=preference|decision|rule`、`key`、`scope`、`applies_to`、`source=question_id`、`expires_at?`，同 key 更新不新增。
   - **项目级隔离（memory 文档第 4 节）**：项目独立子树 `projects/<project_id>/` + 独立 `index.json`；`project_id` 来自注册表并与 canonical root 唯一映射；Bridge 绑定 caller、default-deny、路径 canonicalize、按 scope 加载索引；跨项目共享 MVP 按 4.4.1 只做 a+b（项目隔离 + global 只读共享偏好/规范；跨项目结论由 Personal 转发并写入目标项目，带 `source_project`；不做 live link/group）；项目归档只读、删除二次确认且 id 不复用。
   - **跨项目共享（memory 文档 4.4.1）**：默认 **a+b**（项目完全隔离 + global 只读共享用户偏好/规范；跨项目结论由 Personal 转发并写入目标项目，带 `source_project`）；阶段 2 做 **c**（`ProjectLink` 只读共享：allowlist/`visibility=shared`/有效期/撤销）；阶段 3 可选 **d**（项目组/共享工作区）；文件型契约放仓库 `contracts/`/`AGENTS.md` 或只读镜像（e 补充）；同一仓库直接合并为一个项目；默认不 live 全量读、不合并项目记忆库。
   - **跨项目执行/记忆访问软边界（MVP，memory 4.5）**：`project_dispatch` 声明 `involved_projects/allowed_roots/ops/memory_topics/expiry_mode/stale_ttl/max_lifetime` → Bridge 创建 task 级 grant（默认 `expiry_mode=task`，不再默认 2h TTL）；用户直接指令识别并创建 grant（记录 message id/原话；默认 task，可选 once/session/long_term）；跨 root 文件/执行默认拒绝 + `E_SCOPE_AUTH_REQUIRED` 可操作提示；grant 路径/ops/生命周期（task/settle/session/once/24h 空闲兜底/7d 最长寿命）校验 + 审计（`~/.copie/audit/cross_project.jsonl`）；`request_cross_project_access`（记录 pending/通知 Personal）；授权时目标项目记忆只读（默认 MEMORY/topics/archive 摘要，不含 sessions/daily）+ 永远禁止写对方/不复制到己方；worker 需 narrowed child grant；不做硬性物理隔离/死板路径限制。
   - 不做：自动召回 top-3、BM25 高级排序、daily 自动注入、整理/合并、embedding、设置 UI、跨项目只读 `ProjectLink`（阶段 2）、项目组（阶段 3）、用户确认卡片/授权查看 UI（阶段 2）。
6. **意图理解与完整交付（§7 MVP，零额外 LLM）**
   - 角色化提示词已并入 §7.5 与 §7.3.4 专业分工（6.11：公共基础 + Personal v7 / 项目总管 v7 / Worker v4 + 功能段 + 任务段模板）：Personal 意图理解/转译/默认 L2 完整切片/先查后问/假设与非目标/IntentBrief；项目总管管理角色（不写代码）规划/拆解/派 worker/按验收标准集成验证/回报；worker 按 brief+验收+DoD 交付、自检/验证/证据、不扩范围；6.4.10 旧 v5/v5/v2 仅作素材。
   - `project_dispatch` 支持携带 IntentBrief 字段（可选；缺省从 task 文本生成）；`active-work` 记录目标/假设/非目标/验收清单；`result` 返回验收清单（通过/未通过/原因）+ 证据/测试命令 + 偏差/假设/未做/风险 + refs。
   - 默认策略：用户-facing 功能请求默认 L2 完整切片（UI+交互+状态+校验+API+数据+错误/加载/空态+测试+必要文档），仅当用户明确「只改 UI/样式/文案/别动后端」或项目非目标时降为 L1；低风险可逆按假设补全并一行说明，高风险/不可逆/方向性/只有用户知道才追问（≤4 问带推荐默认、≤3 轮）。
   - 验证：**测试与验收真实性（7.10）**——worker 必须测试（单测只是基础，按风险功能/集成/E2E/真实流程/手动）；禁止 test gaming；项目总管验收逐项对照真实行为证据/检查 test_changes/高风险独立 verifier/review；结果字段 `test_evidence/test_changes/test_integrity/acceptance_evidence/verification_level` + Bridge 必填校验/拒绝（`E_TEST_EVIDENCE_REQUIRED`/`E_TEST_INTEGRITY`）+ 审计；现有测试/lint/build/手动检查 + self-check checklist；验证按风险分级、轮次/预算封顶（不追求 100% 穷尽、不反复审查）；不新增 UI/LLM/分类器；任务日志记录完成/返工/澄清轮次/假设/纠正/测试真实性/验收证据完整率作为阶段 2 指标基线。
   - 不做：持久化 IntentRecord/看板、DoD playbook 库、自动 verifier/critic、自动指标看板、自动模型分级（v21 已支持按层级手动绑定）、额外 LLM 反思/分类器（均阶段 2/3）。

7. **改动文件清单（预估）**

| 文件 | 改动 |
|---|---|
| `crates/copie-desktop-harness/src/pi_backend/memory.rs`（新增） | 记忆目录/分 scope 独立索引/写入（单写者+原子写+锁）/本地检索/caller scope 强制与路径校验/注入预算；压缩归档与 active-work 按 scope 写入；项目归档/删除；晋升候选/全局写入/备份/审计；授权跨项目记忆只读（带 `grant_id`）；单测 |
| `crates/copie-desktop-harness/src/pi_backend/grants.rs`（新增，或并入 projects.rs） | `CrossProjectGrant`/`GrantStore`（`~/.copie/grants/cross_project.json`）、`expiry_mode`（task/once/session/long_term）+ `stale_ttl`（默认 24h 空闲）+ `max_lifetime`（默认 7d）+ `last_used_at`/`expired_reason`（不再默认 2h TTL）、task settle/session end/归档/删除失效、worker child grant（继承父生命周期/不能更长）、ops/allowed_paths/memory_access 校验、`E_SCOPE_AUTH_REQUIRED` 提示、撤销/过期/重启恢复、审计 `~/.copie/audit/cross_project.jsonl`（allow/deny/grant/revoke/expire 及原因，滚动上限）、单测 |
| `crates/copie-desktop-harness/src/pi_backend/prompts.rs`（新增） | 角色化提示词加载/拼装/校验/预算：读取 `assets/prompts/` 与 `manifest.json`；`PromptProfile`（role + worker_function）；静态段 `common + role_base + function_segment`；任务段模板渲染（`project_dispatch`/`worker_brief`/`reviewer_brief`，变量校验/必填/字数/截断优先级/未知占位符拒绝）；预算硬上限与 token 估算；`prompt_version`/`prompt_hash` 写入记录；黄金/预算/模板单测 |
| `crates/copie-desktop-harness/assets/prompts/`（新增） | `common/base.md`；`roles/personal.md`、`project_lead.md`、`worker_base.md`；`roles/worker_functions/{dev,verify,review,research,docs,general}.md`；`tasks/{project_dispatch,worker_brief,reviewer_brief}.md`；`manifest.json`（版本/hash/预算/必填变量/分段） |
| `crates/copie-desktop-harness/src/pi_backend/projects.rs`（新增） | `ProjectRecord`、`ProjectStore`（`~/.copie/projects/`）、`PersonalRecord`（`~/.copie/personal.json`）、规范化 root 引用、单测 |
| `crates/copie-desktop-harness/src/pi_backend/questions.rs`（新增，或并入 projects.rs） | `QuestionRecord`/`QuestionStore`（`~/.copie/questions/`）、状态机校验（`clarify` 轮次/超时/合并/未 `ask_user` 不得 `waiting_user`）、`ask_user`/`question_answer`、单测 |
| `crates/copie-desktop-harness/src/pi_backend/messages.rs`（新增，或并入 projects.rs） | `Message` 信封、mailbox 合并/去重/节流/唤醒策略、`clarify`/`clarify_answer`、单测 |
| `crates/copie-desktop-harness/src/pi_backend/subagents.rs` | `SubagentRecord` 加 `role/project_id/needs_user/question_id/worker_function/prompt_version/prompt_hash/task_brief`；`base_options` 用 `prompts.rs` 拼静态段（6.11，不再拼 6.4.10 单体）；`handle_rpc` 加 `project_*`/`ask_user`/`question_answer`；`validate_spawn_parent`；上限按角色；`deliver_to_parent` 走策略引擎；`reparent_children`/`move_pending`；结果字段校验（`test_evidence/test_changes/test_integrity/acceptance_evidence`、`E_TEST_EVIDENCE_REQUIRED`/`E_TEST_INTEGRITY`）与 `~/.copie/audit/test_integrity.jsonl` 审计 |
| `crates/copie-desktop-harness/src/pi_backend/mod.rs` | `BridgeContext` 持有 `ProjectStore`/`QuestionStore`/`GrantStore`/策略引擎；`agent_settled` 项目角色总回报 + 检查未处理问题提醒一次；`take_pending` 消费点；Personal 会话创建/查找/relocate（`Command::RelocatePersonal` + `Update::PersonalRelocated`）；任务结束/settle/归档/删除时失效 grant |
| `crates/copie-desktop-harness/src/pi_backend/rpc.rs` | `PiSpawnOptions` 增加 `fork: Option<PathBuf>` → `--fork` |
| `crates/copie-desktop-harness/src/pi_backend/sessions.rs` | `SessionMeta::info` 优先 `SubagentRecord.parent_session_id`；透出 `role`/`project_id`/`project_origin`/`worker_function` 供侧栏 v16 分组与配色 |
| `crates/copie-desktop-harness/assets/copie-subagents.js` | `COPIE_AGENT_ROLE` 分支；`project_*`/`ask_user`/`request_cross_project_access`/`cross_project_grants` 工具；**角色化提示词（6.11）**：消费 `prompts.rs` 静态段（common+role+function）；任务段作为任务首条消息注入；`before_agent_start` 注入动态上下文；按角色/`worker_function` 收窄工具（项目总管禁 `edit`/`write`/实现类命令；verify 只读+测试/构建；review/research 只读）；`copie_budget` 动态注入（阶段 2，预算/用量/降级提示）；`subagent_report` 加 `needs_user`/`question_id`/`clarify_answer`/`options`/`recommendation`/测试真实性字段（`test_evidence`/`test_changes`/`test_integrity`/`acceptance_evidence`/`verification_level`/`independent_verification`）；`copie_projects`/`copie_memory` 动态提示段；`session_before_compact`/`session_compact` 归档与摘要；角色化 `syncTools`；**跨项目路径策略（memory 4.5）**：文件/执行工具跨 root 检查（canonicalize + grant 校验，`E_SCOPE_AUTH_REQUIRED` 提示；bash 尽力而为），用户直接指令识别（记录 message id/原话）；提示词规则（只报结论/不寒暄/先自查再代答/硬规则不代答/记忆写入门槛/跨项目授权与记忆只读/成本与效率规范） |
| `crates/copie-desktop-ui-core/src/config.rs` + `crates/copie-desktop-ui/src/workspace_settings.rs` | 新开关（`[agents] personal`、`background_wake`、可选 `clarify_rounds`/`clarify_timeout`、阶段 2 的 `task_budget_soft`/`task_budget_hard`/`project_daily_budget`/`auto_degrade` 等预算配置）与设置项；注意与其他 Agent 正在改的 provider/主题文件错开 |
| `crates/copie-desktop-ui/src/workspace.rs` / `workspace_pending.rs` | 启动打开固定 Personal 会话；v16 侧栏：Personal 置顶独立无子行；项目总管为各自项目组 root；Agent 创建项目/项目总管/worker 功能配色底纹与 pill（5.5）；Personal 行/面板切换目录入口（复用文件夹选择器 `relocate_personal` 模式） |
| 文档 | `docs/personal-agent.md`（用户可见行为）、`docs/personal-agent-memory.md`（已写）、`CHANGELOG.md` 一条 |

8. **验证**
   - Rust 单测（`justrust test -p copie-desktop-harness`）：项目注册表读写/幂等、角色校验（worker 不可派生、project 可派生）、上限按角色、project_create 参数校验、pending 补投、自动回报规则、**策略引擎**（合并/去重/冷却/每日上限/唤醒 kind）、`reparent_children`/`move_pending`；**QuestionStore**（状态机、`clarify` ≤3 轮拒绝、未 `ask_user` 不得 `waiting_user`、同项目 24h 合并、超时/提醒、`question_answer` 关闭）。
   - 控制通道单测：`handle_rpc` 的 `project_*`/`ask_user`/`question_answer` 与 `report(needs_user)`（token 鉴权、跨会话隔离、needs_user 仅建议不直接置 waiting_user），参考现有 `subagents.rs` 测试区。
   - pi 扩展集成测试：仿 `e2e_tests.rs` 的 `live_subagent_roundtrip`/`live_swarm_roundtrip`（`#[ignore]`）写一条「Personal → 项目 → worker → 回报」链路，以及「项目 question → Personal 澄清 → clarify_answer → 代答/ask_user → 项目继续」；至少保证不依赖真实模型的逻辑测试。
   - 助理机制测试：代答软判断/自检/透明告知（`basis` 可含 `conversation_context`/`inference`）、不确定不代答、硬升级规则不可代答、澄清轮次/字数上限、上报卡片字段完整、用户回答写回记忆并下次检索命中、直连通道 B 结算带答案同步。
   - 目录切换：单测 `--fork` 启动参数与重挂（控制归属）；GPUI 测试文件夹选择器 `relocate_personal` 模式发出 `Command::RelocatePersonal`；验证切换后 Personal 行仍置顶无子行、项目总管仍在各自项目组且 `project_dispatch` 可用。
   - 记忆：单测 Markdown 解析/索引重建/scope 校验/注入预算截断/压缩归档写入；**项目级隔离单测**：项目 A 的 search/read/save 请求 B 被拒（`E_SCOPE_DENIED`）、路径 `..`/符号链接穿越被拒、项目总管不能写 global、Personal 显式读项目但不自动注入、每 scope 独立索引重建、孤儿目录只读、归档只读/删除确认/id 不复用；集成测试 `session_before_compact` → archive、`session_compact` → active-work/summary（项目总管落项目子树）；验证 worker 无记忆注入/不可写；验证 Personal 压缩强制开启。
   - **跨项目执行/记忆访问软边界单测（memory 4.5.6）**：own root 无需 grant 放行；跨 root 无 grant 拒绝 `E_SCOPE_AUTH_REQUIRED`（含 required/how_to_authorize/request_tool）并记 deny 审计；`project_dispatch(involved_projects/allowed_roots/ops)` 创建 task 级 grant（默认 `expiry_mode=task`）、授权内放行、超路径/ops 拒绝、settle/result/取消失效；**有效期专项**：长任务（>2h）活跃/有跨项目操作不会因 2h 失效；任务结束/会话结束立即失效；24h 空闲超时（滑动续期）；7d 最长寿命（可配）超期需续期/确认；用户直接指令/确认可选 once/task/session/long_term（长期仅显式）；worker child 继承父生命周期不能更长；失效原因写审计；ops 粒度（read 不给 write/exec；write 仍拒绝写对方记忆）；用户直接指令/确认创建 grant（message id/原话证据、不继承）；worker 无 grant 拒绝、child grant 只能收窄/父撤销级联；授权时目标项目记忆只读（默认 MEMORY/topics/archive 摘要，不含 sessions/daily）、不能写对方、不能复制进己方；`ProjectLink` 只记忆只读不授予执行；审计 allow/deny/grant/revoke/expire/worker child/记忆读字段完整与滚动上限；重启恢复/损坏容错；项目归档/删除撤销 grant。
   - **意图与完整交付验证（v13，见第 7 节）**：单测/集成——Personal 对用户-facing 功能请求默认生成 L2 IntentBrief（含假设/非目标/验收/refs）；用户明确「只做 UI/别动后端」时降为 L1 且不扩展；项目总管 result 含验收清单逐项+证据/偏差；worker 按 brief/验收自检、不扩范围；用户纠正写回偏好并下次生效；高风险/不可逆/硬规则仍走 `ask_user` 不被假设代答；指标字段（完成度分/单位 token 完成度/首轮交付率/返工率/澄清轮次/假设返工率）可计算/记录（阶段 2 聚合展示）；零额外 LLM（无新增 critic/reflection/意图分类器）。
   - **测试与验收真实性验证（v19，见 7.10）**：单测/Bridge——无 `test_evidence`/`test_integrity` 的 dev result 被拒（`E_TEST_EVIDENCE_REQUIRED`）；改测试但无 `test_changes` 理由/spec 被拒（`E_TEST_INTEGRITY`）；高风险缺 `acceptance_evidence`/独立验证且无豁免被拒；跳过/未测项未声明被拒；审计记录；提示词黄金测试含 anti-test-gaming/真实行为规则；行为评估含「不改门槛/放宽断言/跳过删除/伪造通过/只测 mock」反例与 bug 先复现失败→通过；验证按风险分级/轮次上限（低风险受影响测试，高风险严格但不无限反复）；测试真实性违规=0。
   - **v17 调研落地（MVP 最小版，见 10.9）**：工具输出 head/tail + refs/上限；AGENTS/项目指令字节预算与截断；压缩默认零 LLM 归档 + active-work（已有）；静态提示词/工具描述稳定（缓存友好）；worker fresh brief/工具收窄/上限（已有）；验收命令 + Stop hook 式 Bridge/单测校验；不新增 critic/reflection/embedding/always-on。
   - **效率 × 成本验证（v12，见 6.10 5 条规则）**：单测/预算检查——注入截断与优先级、检索/读取次数上限、消息/卡片/澄清轮次与字数上限拒绝、progress/result 合并去重与唤醒冷却/每日上限、`project_status` pull 不唤醒、能从注册表/记忆回答不触发 dispatch（逻辑/集成测试）、候选/审阅/晋升上限、压缩归档零额外 LLM、整理/自动晋升/embedding 默认关；阶段 2 单测 TokenUsage 累计触发 soft 80% 降级（减召回/并发/合并汇报/压缩）与 hard 100% 停止自动唤醒/新派发/新 worker + 升级、无静默重试、超 worker 上限排队/自己做；指标采集（每任务/项目/每日 tokens、注入 tokens、派发率、无进展唤醒率、返工率/验收通过率、hard-stop/升级率）在设置/调试面板可见（阶段 2）。
   - UI：`justrust test -p copie-desktop-ui` 只跑侧栏/启动相关用例；`python3 scripts/screenshot.py target/ui-review.png` 看 v16 侧栏（Personal 顶部独立无子行；Agent 项目组与用户项目底纹/标识不同；项目总管与 5 类 worker 颜色/pill；项目会话归各自项目组），按 AGENTS.md 补 fixture。

### 阶段 2：体验完善

- Personal Agent transcript 里的**项目总览/回报卡片**（自定义消息渲染或复用 `panel_orchestration` 思路），显示项目状态、最近摘要、需要用户处理项，可点击跳转；`waiting_user` 高亮。
- **交互式问题卡片**（6.4.7）：选项按钮/自定义回答/稍后提醒/跳转项目会话；问题中心/审计列表（QuestionRecord）；代答记录查看与撤销；偏好管理 UI（查看/编辑/删除写回的偏好与决定）；可配澄清轮次/超时/卡片合并。
- 回报 digest 合并、去重、待用户处理高亮；项目总管提问/阻塞的冒泡 UI + 桌面通知（可选）。
- 项目角色专用 `ask_user`（简化版：写问题 + 置 `waiting_user` + 通知 Personal）；stall 提醒（一次，3 分钟无事件）；唤醒/上限设置 UI 与计数器展示；消息审计日志；**v17 调研增强（阶段 2，见 10.9）**：工具输出 spill 文件/定位符 + 精确省略计数；durable token meter（uncached input/output/cache-read/cache-write/失败重试）+ contextPressure + `copie_budget`；可选 fresh-window/前缀友好压缩摘要；skills/playbooks 渐进披露；指标看板含缓存命中/单位 token 完成度。**效率×成本（阶段 2）**：每任务/项目/每日 token 计数与 soft 80%/hard 100% 预算、`copie_budget` 动态注入（用量/剩余/降级提示）、超限降级/停止自动动作/升级、用量/成本/派发率/唤醒率/返工率展示、模型分级配置；**意图与完整交付（§7 阶段 2）**：IntentRecord 持久化（`~/.copie/intents/<id>.json` 或任务板）+ 审计/回放、DoD/意图 playbook 库（项目/全局按需读、走记忆 §5）、风险分级验证 + 可选 verifier/reviewer worker（高风险/默认关）、`project_archive` 提取假设/教训/DoD 改进为晋升候选、用户纠正自动回写偏好/模板、指标看板（完成度分/单位 token 完成度/首轮交付率/返工率/澄清轮次/假设返工率/token 分解）、20–50 条短需求评测集回归。
- 记忆阶段 2（`docs/personal-agent-memory.md` 3.11/4.10/5.10）：自动召回 top-3；topics/BM25；daily 笔记；`memory_search(scope="archive")`；项目 active-work/教训模板；可选整理（预算封顶）；设置页查看/清空/导出/备份；`/memory` 命令；**`ProjectLink` 只读共享（`visibility=shared` + allowlist + 有效期/撤销；仅记忆不授予执行）；共享契约 topic；项目归档自动总结；按项目导出/备份；孤儿/迁移修复；全局提升审阅（`source_project`）**；**晋升阶段 2**：跨项目重复检测/置信度、playbooks、`memory_review` 审阅入口/设置页、冲突审阅、过期/stale、反馈调分、可选自动晋升（默认关）、可选小模型整理（默认关、预算封顶）；**跨项目执行增强（memory 4.5）**：`request_cross_project_access` 用户确认卡片/问题中心、`cross_project_grants`/`cross_project_revoke` 查看与撤销 UI、`expiry_mode`/stale_ttl/max_lifetime/ops/memory_topics 配置、每项目 `require_user_confirm_cross_project`、审计查看器、更完整的 bash/路径解析与提示。
- 显式快捷方式：`@项目名`、`/project`、`/newproject`、`/cwd`（切 Personal 目录）；路由纠错（"这个给 A 项目"）。
- 项目重命名/归档/删除（确认）；新建项目脚手架（如前端模板；目录已允许自动创建）。
- 权限：**跨项目执行软边界增强**（`request_cross_project_access` 用户确认卡片/问题中心、`cross_project_grants`/`cross_project_revoke` 查看与撤销、`expiry_mode`/stale_ttl/max_lifetime/ops/memory_topics 配置、每项目 `require_user_confirm_cross_project`、审计查看器、更完整 bash/路径解析；仍非 OS 沙箱）、每项目模型设置 UI；**效率×成本增强（阶段 2）**：token 计数/soft-hard 预算、`copie_budget` 动态注入、超限降级/停止/升级、用量/成本/派发率/唤醒率/返工率展示、模型分级配置。

- **测试真实性阶段 2**：测试审计看板/抽样审计；可选轻量 diff 启发式（skip/.only/删断言/测试文件改动 warning，仅作线索/审计，不假装语义完备/不阻塞正常合法改测试）；验证成本/未验证项/验收证据完整率展示；按风险分级校准验证预算。

### 阶段 3：规模化 / 可选

- 每项目 worktree 隔离（复用现有 worktree 与并行代理阶段 3）；项目内并发 worker 共享目录冲突提示（并行代理阶段 1/2）。
- 每项目/任务 token 预算与自动降速（聚合 `TokenUsage`，超限停止自动唤醒并升级给用户）；模型分级策略（Personal 强模型做路由/汇总/质量节点，机械/并行任务用便宜模型/worker）；用量/成本-质量指标显示与校准（阶段 3）。
- 可选项目间「点名」消息（经 Personal 转发）；轻量分类器/离线路由（仅当成本或离线成为问题时）；handoff/受限 consult（6.9）。
- 记忆阶段 3：embedding/语义检索（可选、预算内）、跨项目共享可选 d/e（项目组/共享工作区、只读镜像/契约仓库）、保留策略/过期清理、记忆 diff/审阅；**晋升阶段 3**：效果评估（完成度/返工/纠正次数聚合）、playbook 导出 pi skill/项目模板、可选后台 consolidation（预算封顶）；**跨项目执行阶段 3**：可选长期授权/策略模板/项目组级授权（用户显式、可撤销）、授权使用统计/异常提示、更细粒度路径规则（仍非 OS 沙箱，不默认硬隔离）；**效率×成本阶段 3**：模型分级/自动降速、任务/项目预算自动校准（实测 soft/hard）、成本-质量 A/B 评估。
- 项目模板与脚手架（"我要创建一个前端页面项目" → 建目录 + 初始化 + 项目总管接手）。

---


### 8.5 实施组织与并行拆分（v19：3 个开发子 Agent 并行 + 整合/验收）

> 负责人要求：方案内容多、小点密，实施阶段派 2~3 个专业开发子 Agent **并行**，按文件/模块边界拆成尽可能互不冲突的 3 个子任务，不要全部压在一个 Agent 串行跑；每个子任务完成后必须有整合/验收环节（合并、跑受影响测试、确认无冲突）。**实施原则：成本与效率必须平衡；不能为追求 100% 正确率花大量时间反复审查导致效率低下**——质量关键节点（测试真实性/权限/数据/安全/核心路径）严格，其余按风险分级/受影响测试；验收达标+证据齐全+无 P0/P1 即停，不追求零风险/穷尽、不额外加 LLM critic、不做无关重构。

#### 8.5.1 并行前：阶段 0 冻结接口与文件 ownership（必须先做，0.5~1 天）

- **冻结契约**（写成短文档/注释/类型定义，三方可并行依赖）：
  - 数据结构：`ProjectRecord`（含 `origin/created_by_session_id/agent_session_id`）、`PersonalRecord`、`QuestionRecord`、`Message`、`CrossProjectGrant`、`SubagentRecord`（`role/project_id/worker_function/needs_user/question_id/prompt_version/prompt_hash/task_brief`）、`IntentBrief`/`TaskBrief`。
  - RPC/工具名/参数/返回：`project_list/create/dispatch/answer/clarify/status`、`ask_user`、`question_answer`、`request_cross_project_access`、`cross_project_grants/revoke`、`subagent`/`swarm`/`subagent_send` 扩展参数（`worker_function?`/`TaskBrief?`）；错误码（`E_SCOPE_DENIED`、`E_SCOPE_AUTH_REQUIRED`、`E_TEST_EVIDENCE_REQUIRED`、`E_TEST_INTEGRITY`）。
  - 结果/消息字段：`kind` 枚举、`summary ≤800`、`acceptance_evidence/test_evidence/test_changes/test_integrity/verification_level/independent_verification`（7.10.4）。
  - 提示词 profile/manifest：`common v2 / personal v7 / project_lead v7 / worker_base v4 / worker_functions v2`、任务模板 v1；静态/任务/动态注入边界（6.11）。
  - 元数据：`SessionMeta::info` 透出 `role/project_id/project_origin/worker_function`；侧栏分组/配色约定（5.5）。
- **文件 ownership 矩阵**（同一文件同一时间只有一个 Agent 写；共享文件由指定 owner 统一改，其他人不改，必要时提交 patch/说明给 owner）：
  - A（Harness 核心/数据协议）拥有 `pi_backend/{projects,questions,messages,grants,subagents,mod,rpc,sessions}.rs` 与对应 harness 单测；
  - B（提示词/记忆/扩展工具）拥有 `pi_backend/{prompts,memory}.rs`、`assets/prompts/**`、`assets/copie-subagents.js` 与对应提示词/记忆/扩展测试；
  - C（UI/配置/侧栏/文档）拥有 UI 侧 `workspace.rs`/`workspace_pending.rs`/`sidebar_projects.rs`/`sidebar_swarm.rs`（以实际路径为准）、`config.rs`/`workspace_settings.rs`、`docs/personal-agent.md`、`CHANGELOG.md`（含视觉 fixture/截图）；
  - 共享/冲突点：`mod.rs`/`subagents.rs` 由 A 注册 B 的模块（`mod memory; mod prompts;` 及调用签名按冻结契约）；`copie-subagents.js` 若与并行代理方案冲突，由 B 统一 owner、先对齐 hook/contract，避免双写；UI 的 `config.rs`/`workspace.rs` 等若与其他并行工作流冲突，先合入/锁定 owner 或串行合并，**不并行改同一文件**。
- **禁止**：三个 Agent 同时改同一文件；各自复制一份数据模型/常量；各自新造 prompt 注入通道/项目根逻辑（复用并行代理方案的 canonical root/注入通道/扩展 hook，见 5.8）。

#### 8.5.2 3 个并行子任务（按文件/模块边界，尽量互不冲突）

| 子任务 | 负责模块/文件（owner） | 交付内容 | 自测（子 Agent 完成即跑） |
|---|---|---|---|
| **A：Harness 核心 / 数据与协议** | `crates/copie-desktop-harness/src/pi_backend/{projects,questions,messages,grants,subagents,mod,rpc,sessions}.rs`（+ harness 单测） | 项目注册表/PersonalRecord/QuestionStore/Message 策略/CrossProjectGrant；`validate_spawn_parent`/角色上限/`SubagentRecord` 扩展；`handle_rpc` 项目/问题/授权分支；`agent_settled` 自动回报/唤醒/pending；`--fork` relocate 控制归属；`SessionMeta::info` 元数据；`mod.rs` 注册 `memory`/`prompts` 模块（按 B 的冻结签名）；工具矩阵/路径/预算/测试真实性字段校验（`E_TEST_EVIDENCE_REQUIRED`/`E_TEST_INTEGRITY`）；审计 | `justrust test -p copie-desktop-harness`（单测：注册表/问题/消息/授权/上限/角色/relocate/测试真实性校验/scope 拒绝） |
| **B：提示词体系 / 记忆 / 扩展工具运行时** | `pi_backend/{prompts,memory}.rs`（新增）、`assets/prompts/**`（common/roles/worker_functions/tasks/manifest）、`assets/copie-subagents.js`（+ 相关测试/提示词黄金测试） | 6.11 角色化提示词资产/加载/拼装/预算/模板渲染/版本 hash；6.11 + 7.10 的测试真实性/真实行为规则进 common/role/worker/verifier/project lead/personal；memory.rs（四层/项目隔离/预算/归档/晋升候选/只读 grant，按 memory 文档）；扩展 JS：`COPIE_AGENT_ROLE`/`syncTools` 角色工具矩阵、`project_*`/`ask_user`/跨项目工具、任务段注入、`before_agent_start` 动态段（`copie_projects/copie_memory/copie_budget`）、压缩归档钩子、测试真实性字段校验/提示、工具输出 head/tail/refs 上限 | `justrust test -p copie-desktop-harness` 中 prompts/memory/extension 相关单测；提示词黄金/预算/模板/权限测试；扩展集成/roundtrip（无窗口/headless） |
| **C：桌面 UI / 配置 / 侧栏 / 文档** | UI：`crates/copie-desktop-ui/src/{workspace,workspace_pending,sidebar_projects,sidebar_swarm,workspace_settings}.rs`；`crates/copie-desktop-ui-core/src/config.rs`；`docs/personal-agent.md`、`CHANGELOG.md`、截图 fixture | 启动打开固定 Personal 会话；v16 侧栏：Personal 置顶独立无子行、项目总管各自项目组、Agent 项目/角色/worker 功能配色底纹/pill（消费 A 的元数据）；Personal 目录切换入口（`Command::RelocatePersonal`）；设置开关（`[agents] personal`/`background_wake`/`clarify_*` 等）；`docs/personal-agent.md` + `CHANGELOG.md` 可见行为；截图 fixture 覆盖侧栏/配色 | `justrust test -p copie-desktop-ui`（侧栏/启动相关用例）；`justrust test -p copie-desktop-ui-core`（config）；`python3 scripts/screenshot.py target/ui-review.png` 检查（headless Xvfb，不用 niri） |

> 说明：B 的 `memory.rs`/`prompts.rs` 是新增文件，A 在 `mod.rs` 只做模块声明/接线（按冻结签名），避免同文件冲突；A/B 的跨模块调用以冻结契约为准，发现契约缺口先在共享文档记录并由整合者裁决，不各自改对方文件。C 不依赖 A/B 的具体实现，只依赖冻结的元数据/开关/事件契约；若 UI 文件被其他并行工作流占用，C 先做文档/配置/独立部分，UI 文件等 owner 释放或合并后由整合者协调（不硬并行改）。

#### 8.5.3 整合与验收环节（每个子任务完成后必做）

1. **合并顺序与集成 owner**：指定 1 名整合/验收 owner（可以是 A 或负责人指定的开发）；按 A → B → C 顺序合并（或按依赖），解决 `mod.rs` 接线、RPC/工具参数、字段/错误码、prompt manifest、工具矩阵与 UI 元数据的 glue；**禁止跳过整合直接算完成**。
2. **合并/冲突检查**：`git status`/`git diff` 确认每个子任务只改自己 owner 的文件；无重复实现/重复常量/重复注入；无未解决冲突；与并行代理/其他工作流的共享文件（`copie-subagents.js`/`coordination.rs`/UI 配置/侧栏文件）已协调一致；不夹带无关修改。
3. **受影响测试 + 全量一次**：
   - Harness：`justrust test -p copie-desktop-harness`（注册表/问题/消息/授权/角色/上限/提示词预算/测试真实性校验/memory scope/relocate 等单测 + 可行的 headless e2e/roundtrip）；
   - UI/配置：`justrust test -p copie-desktop-ui` 只跑侧栏/启动相关用例、`justrust test -p copie-desktop-ui-core`；
   - 提交前按仓库 AGENTS：`justrust test --workspace` 跑一次（不反复全量）；
   - 视觉：`python3 scripts/screenshot.py target/ui-review.png`（离线 fixture/私有 Xvfb），检查 Personal 顶部独立无子行、Agent 项目组底纹/标识、项目总管与 worker 功能配色/pill；**不用 niri**；
   - 关键验收：测试真实性违规=0（无未说明改测试/跳过/删覆盖；`E_TEST_EVIDENCE_REQUIRED`/`E_TEST_INTEGRITY` 测试通过）、角色工具权限测试通过（项目总管无 edit/write；verify/review 只读；Personal 无写/执行；worker 不可派生/无记忆）、提示词黄金/预算/模板测试通过、跨项目 scope/grant 测试通过、无 P0/P1。
4. **整合验收通过标准**：所有 MVP 验收项有真实行为证据；无未解决 P0/P1；无无关改动/冲突；截图/文档/CHANGELOG 与行为一致；**不要求零风险/100% 穷尽**；达到标准即停止继续审查，避免过度打磨。
5. **提交/推送**：遵循仓库 AGENTS（main 分支、用户 git identity、identity hooks、只提交本次改动、提交并推送）；提交前 `git var GIT_AUTHOR_IDENT`/`GIT_COMMITTER_IDENT` 验证；整合后按需更新文档/CHANGELOG（仅改本次相关）。

#### 8.5.4 实施效率/成本原则（负责人最后提醒，写进实施原则）

- **平衡优先**：目标是单位 token 效果最大化/按时交付可用增量，不是「零风险/100% 正确率」；质量关键节点（测试真实性/权限/数据/安全/核心路径/不可逆/跨项目契约）严格验证，其余按风险分级/受影响测试；不反复全量测试、不无意义多轮 review、不额外加 LLM critic。
- **并行但可控**：3 个子 Agent 并行 + 阶段 0 契约冻结 + 文件 ownership；子 Agent 只跑自己受影响测试；整合阶段跑一次受影响+全量；不互相等待/不重复读全仓。
- **止损**：每个子任务/整合有时间盒与验证轮次上限（独立验证/复核默认 1 轮 + 返工 1 轮；失败再升级）；发现契约缺口/阻塞尽早同步；能复用现有模式/工具/测试就不新造；不做无关重构/重命名/大清理。
- **停止条件**：验收标准逐项有真实证据 + 无 P0/P1 + 文档/截图/CHANGELOG 对齐 + 无冲突 → 完成并提交；未测项/已知风险显式记录，不假装完美、不无限打磨。

## 9. 风险

1. **成本/上下文爆炸**：5 个项目 × 每项目多 worker；靠并发上限、模型分级、空闲回收、摘要回报、进度合并、只报结论控制。
2. **消息/唤醒风暴**：策略默认值过松（每进度都唤醒）→ 400 万输入 tokens/小时量级；过紧 → 用户觉得「怎么不告诉我」。MVP 先保守（仅终态/阻塞/提问唤醒）+ 冷却 60s + 每日上限 50 + 可配，并暴露计数器。
3. **路由错误**（派错项目 / 该派活却直接答）：靠工具参数校验（project_id 必须存在）、不确定时问用户、显式快捷方式纠错；Personal Agent 不直接干活降低误操作面。
4. **递归失控**：放开项目总管派生后必须保持 worker 不可派生；上限与角色校验都要有单测。
5. **回报延迟/丢失**：30 分钟回收 + pending 不唤醒 → 靠 self-wake（默认开，仅终态/阻塞/提问）+ pending 补投消费点（`Send`/`Watch`）解决；关闭开关时退化为下次打开补投。
6. **项目总管直问用户被忽略 / 绕过 Personal**：用户不一定会打开项目行；直问绕过 Personal 会导致不同步/不写记忆 → 侧栏「需要处理」+ Personal digest 提醒；直问同时通知 Personal、结算 `result` 带答案、Bridge 提示补记；阶段 2 桌面通知。
7. **UI 归组（v16 定稿）**：Personal 独立置顶、不挂子行、不归任何项目组；项目总管为各自独立项目组 root（`row.project` 用自己项目根）；worker 嵌套在项目总管下；Agent 创建项目与用户项目底纹/标识不同，项目总管/worker 按角色/功能配色（5.5）；切目录不移动 Personal。
8. **切目录的 fork/重挂**：依赖 `pi --fork` 行为（若不可用则降级 handoff）；重挂只更新控制归属，侧栏项目组不变；依赖 `SessionMeta::info` 元数据优先改动，需回归侧栏/分组/配色测试；旧会话保留为普通历史，不删不改写（拍板 1）。
9. **与并行代理方案共用扩展/模块**：`copie-subagents.js` 与 `coordination.rs` 同时被两套方案改动，需要按阶段顺序或同一迭代协调，避免 hook 冲突与重复项目根定义；`role=personal` 需从文件触达 peer 组排除。
10. **pi 扩展 API/参数变化**：与并行代理方案相同（工具参数形状、hook 行为随 pi 版本变化）；角色/工具矩阵改动要容错（拿不到就跳过，不阻断）。
11. **权限边界**：项目总管以 cwd 为界但绝对路径仍可越界；是否硬校验需产品确认。
12. **既有上限语义**：`is_active_status` 把 `idle`/`blocked` 算活跃，5 个常驻项目总管会直接撞旧「每父 4」的上限——必须与上限调整一起上线（Personal→项目总管 8）。
13. **「缪斯」等外部产品无法在线核实**：第 10 节与 memory 文档 1.4/2 的参考基于公开模式与本机 Alma 实测，不代表对 Muse 等具体产品的完整还原（已明确标注未核实）。
14. **记忆错误/过期/污染**：写错的事实会长期存在 → 来源/日期、可更新/删除、重要决策可追溯会话/archive、整理可审阅；提示词「以代码/事实为准」；scope 校验在 Bridge，项目 A/B 物理子树隔离 + 按 scope 加载索引 + 路径 canonicalize，worker 不注入；项目归档只读、删除确认且 id 不复用（memory 文档 4.11）。
15. **记忆 token 膨胀**：靠每回合注入硬上限（Personal ≤3.5k、项目总管 ≤1.8k、worker 0）+ 按优先级裁剪 + 不自动 LLM 摘要/embedding + 整理默认关；监控注入/检索/写入量。
16. **压缩丢关键事实**：compaction-archive 原文归档 + active-work 台账 + 核心记忆重注入 + 专用摘要指令；`session_compact_failed` 不阻断并在下次重试。
17. **worker 默认 3 与并行收益权衡**：默认 3（可配 1..4、硬上限 4）避免上下文/token 爆炸；小任务/顺序任务不派满，靠 6.10 决策表与提示词约束；全局 worker 8~12 防总量失控。
18. **自动建目录的路径安全**：只允许在 Personal 当前 cwd 下创建（或用户显式绝对路径），规范化并拒绝 `..`/符号链接穿越；已存在非空目录直接登记不覆盖；失败回滚注册表条目。
19. **6.9 架构判断被误读为「不要多 Agent」**：推荐是混合架构（树形问责 + 黑板 + 事件驱动 + 按需/临时团队），MVP 仍是两层 supervisor + worker；consult/handoff 留阶段 3。
20. **过度代答/误答**：Personal 可能误判用户意图或越权替用户决定 → 软约束靠自检（回答有依据吗？符合用户意图吗？不确定就不代答）、尽量标注依据、透明告知、可纠正、硬升级规则不可代答；记忆写回记录来源；用户可撤销代答（阶段 2 UI）。
21. **澄清循环空转/成本**：Personal 与项目总管来回澄清没完没了 → 3 轮上限、一次 ≤4 问、字数上限、超时默认、Bridge 拒绝超限、每回合处理数上限、`clarify` 不唤醒用户。
22. **模型不遵守 prompt（该澄清不澄清/该问不问/原样转发）**：Bridge 状态机兜底（`needs_user` 不直接置 `waiting_user`；`clarify` 轮次上限；只有 `ask_user`/直连才置 `waiting_user`）+ `agent_settled` 检查未处理问题提醒一次。
23. **用户长期不在/等待超时**：`blocking` 项目等待、`non_blocking` 继续可并行部分、24h 提醒一次、30min 按保守策略处理；硬规则不自动代答。
24. **全局记忆污染/过度泛化**：项目特例/错误经验被晋升到 global → 默认半自动（候选→用户确认）、准入/风险检查、跨项目重复证据、置信度/有效期、可降级/撤销/过期、冲突不覆盖、项目总管无 global 写权、备份/审计；自动晋升默认关（memory 文档 5.8/5.11）。
25. **晋升审阅疲劳/token 反弹**：候选过多/频繁打扰/后台反思烧 token → 候选队列 ≤100、每日卡片 ≤3 条、每日晋升 ≤5、低价值不进队、`/memory review` 主动查看、MVP 零额外 LLM、自动晋升/小模型整理默认关且预算封顶；可关闭建议（memory 文档 5.4/5.10）。
26. **跨项目执行被误当成完全禁止 / 被完全放开**：死板路径限制会阻碍合法跨项目任务（前端 A 改后端 B 契约），完全放开又易越权 → 软边界：默认 own root + 明确授权（Personal dispatch/用户指令/确认）放行 + 审计 + `E_SCOPE_AUTH_REQUIRED` 可操作提示；不做硬性物理隔离，也不完全放开（memory 4.5）。
27. **跨项目授权膨胀/worker 下放滥用/记忆串味**：默认 `expiry_mode=task` + 24h 空闲兜底 + 7d 最长寿命（可配，不再默认 2h TTL）+ `once`/`session` 选项 + ops/路径最小化 + 可撤销；worker child grant 只能收窄/继承父生命周期；授权执行只读目标项目相关记忆（默认不含 sessions/daily）、永远不能写对方/不复制进己方；跨项目结论由 Personal 转发（`source_project`）；`cross_project_grants` 可见 + 审计（memory 4.5.4/4.5.7）。
28. **bash/路径解析不完整与审计隐私**：策略层尽力检测 cwd/显式路径，不声称 OS 沙箱；敏感项目可配 `require_user_confirm_cross_project`/更严格策略；审计只记路径/工具/决策/证据 id，不记完整命令/密钥，滚动上限（≤5MB/30 天/10k 条）。
29. **成本与效率规则只写在提示词、未硬执行**：模型可能忽略/绕开 → 静态提示词只做引导，硬上限由 Bridge 强制（scope/grant、消息/卡片/澄清轮次/字数、并发/唤醒冷却/每日上限、注入/检索/读取/候选/审阅/晋升上限、阶段 2 token soft/hard 预算）；单测/预算检查覆盖（6.10 5 条规则验证）。
30. **过度省 token 伤质量 / 过度花 token 换无谓质量**：→ 明确质量优先节点（架构/不可逆/安全合规/验收/根因/高返工成本）值得多花；机械/例行/重复查询要省；硬规则/安全/验收不因省 token 跳过；阶段 2/3 用验收通过率/返工率/缺陷逃逸 vs token 成本校准预算与模型分级。
31. **意图欠补全（只做字面 UI）/过度补全（范围蔓延）/假设错误**：→ 默认 L2 完整切片 + 任务型 DoD（7.3/7.4）；显式假设/非目标/可逆小步；高风险/不可逆/方向性/只有用户知道才追问（≤4 问/≤3 轮、带推荐默认）；用户纠正回写偏好；跟踪首轮交付率/返工率/假设返工率（7.6/7.8）。
32. **指标游戏（Goodhart）/AGI 叙事过度承诺/提示词膨胀**：→ 完成度分/单位 token 完成度/首轮交付率/返工率/用户纠正/安全违规联合看（安全一票否决）+ 抽样审阅；不宣称 AGI，以可验证交付为里程碑；静态提示词只放精简规则/决策框架，DoD/playbook 放 L2 按需读，动态只注入当前任务/预算（7.6/7.8）。
33. **测试 gaming / 虚假验收（v19，7.10）**：改测试门槛/放宽断言/跳过删除/伪造通过/只测 mock 不测真实行为；验收只看绿 → 提示词禁止 + 合法改测试说明/审查 + 结果字段/Bridge 必填校验/拒绝（`E_TEST_EVIDENCE_REQUIRED`/`E_TEST_INTEGRITY`）+ 高风险独立 verifier/reviewer + 审计 + 测试真实性违规=0 一票否决；Bridge 启发式不是形式化证明，不假装完美。
34. **过度验证/反复审查拖慢（v19，7.10.3/8.5.4）**：为 100% 正确率反复全量测试/多轮 review/加 LLM critic → 按风险分级、受影响测试优先、验证轮次/预算/时间盒封顶（独立复核 1 轮+返工 1 轮，失败再升级）、验收达标+证据齐全+无 P0/P1 即停；不追求零风险/穷尽。
35. **并行实施冲突/整合遗漏（v19，8.5）**：3 个子 Agent 改到同一文件或接口不一致 → 阶段 0 冻结契约/文件 ownership、共享文件单一 owner、A/B/C 只改自己文件、整合 owner 合并/跑受影响+全量一次/截图/冲突检查；共享 `copie-subagents.js`/UI 文件与并行代理/其他工作流先协调 owner，不并行改同一文件。

---

## 10. 业界参考与外部调研（v17：Bing 联网补充 + 本机实测 + 可借鉴/不可借鉴清单）

### 10.0 调研方法与联网结果

> **联网结果（v17）**：本轮通过 **Bing 搜索页**可联网（`curl` 抓取成功）；**Muse 官网 `muse.ai` 直连超时、百度百科/知乎 403**，但 **Microsoft Store 官方应用页可读**（含完整官方功能描述）+ Bing 摘要；**Claude Code 官方文档（Markdown 版）可读**；**GitHub API 可读**（DeepSeek Harness、OpenAI Codex、MiniMax Code MiniApps、MiniMax-M2 等）；`developers.openai.com` 返回 403，改用 GitHub 源码/文档；`agent.minimax.io` 可读但为动态页（只取到导航/描述）。以下事实/来源与推断分开标注；未能核实的细节明确写「未核实/推断」。

### 10.1 Muse（Meta 个人 AI Agent，缪斯）

**来源**：Bing 搜索摘要 + Microsoft Store 官方应用描述（`apps.microsoft.com/detail/9ppfk9b2fp5m`，可读）；百度百科/知乎/`muse.ai` 直连失败（403/超时），产品细节以下以官方商店描述为准；部分实现推断标注「推断」。

**查到的事实（官方商店描述 + 搜索摘要）**：
- 定位：Meta 的个人 AI Agent「gets things done, always working on what matters to you」；搜索摘要称 2026-09-08 推出、先在美国上线，支持 iOS/Android/网页端/WhatsApp（来自百度百科摘要，未打开原文核实）。
- 功能：管理邮件、订餐、追踪预算、找优惠；个人生产力（日程冲突、订位、提醒、跟进）；省钱（记账、审计订阅、标记遗忘扣费、取消不需要的订阅/达成储蓄目标，取消或花钱前先问用户）；健康健身（按用户授权的数据生成训练/饮食计划、追踪热量/睡眠、逐日调整）；购物比价/降价提醒/代买（需用户同意）；连接应用（邮箱、日历、Instagram、Facebook、健康、财务；用户决定授权；「Muse gets smarter with every connection」）；「Share a task, start to finish」（给整个任务：调研、比较、来回沟通、预订）；「Always working for you」（关掉 app 后继续监控/跟进/需要时通知）；「In your control」（行动前审批、完整 activity log、随时 revoke 任何 connector）；「Uniquely yours」（可命名、塑造说话方式）；「Smart, but still learning」（可能不准确/意外行动，需 check in/干预）。
- 记忆/个性化（推断）：以「连接器数据 + 用户授权 + 活动日志 + 可命名/语气定制 + 越用越聪明」实现个人化；未见公开的显式分层记忆规范/项目级记忆隔离/多 Agent 角色权限细节；推断其记忆主要绑定个人账户与连接器，而非多项目工作区。
- 多任务/多项目（推断）：以「task/goal」为中心而非项目文件夹/代码仓库；多个长期任务可并行/后台持续 + 通知；未见多项目隔离/项目总管/worker 层级；推断其为「单用户个人生活域的多任务助理」，不是多仓库编码工作区。
- 交互：对话/任务委托（可交整个任务）+ 主动通知 + 审批/活动日志/连接器管理 + 个性化命名/语气；跨端（iOS/Android/web/WhatsApp，来自摘要）。

**可借鉴（对 copie 的映射 + token/效率影响）**：
- **任务 start-to-finish + 审批门 + 活动日志 + 可撤销连接器/权限**：copie 已有硬规则审批、QuestionRecord/代答记录、grant 审计；补「连接器/项目授权可撤销 + 用户可见活动记录」到项目授权/记忆共享；**token 影响**：审计本地、无额外 LLM；审批只在真正产品方向/高风险时触发，避免误操作返工（省返工 token）。
- **个性化（名字/语气/偏好）+ 用户纠正**：对应 `USER.md`/偏好写回/项目总管沟通规范；**token 影响**：偏好进 L1 注入（已有预算），减少重复解释/返工，净省 token。
- **主动跟进/通知**：对应 self-wake/提醒；**但必须受合并/冷却/每日上限/预算约束**；**token 影响**：主动检查/唤醒本身耗 token，只保留终态/需决策/定时低频率，不照搬「always working」后台常驻。
- **跨域任务拆解/调研-比较-执行闭环**：对应 IntentBrief/DoD/验证闭环；**token 影响**：DoD/验收减少返工，净省。

**不可借鉴/去其糟粕**：
- **消费级连接器/金融/购物/健康等广域动作**：copie 是编码/项目工作区，不做支付/购物/健康数据；安全/合规/隐私成本高，且会膨胀工具/上下文；不引入。
- **always-on 后台监控/持续主动行为**：每次检查/唤醒都烧 token，且容易打扰；copie 用事件驱动 + 合并/冷却/每日上限/预算（6.5/6.10），不做常驻轮询。
- **单用户单上下文、无项目隔离/角色/权限**：copie 多项目/多 Agent 必须保留项目记忆隔离、角色工具矩阵、grant/审计，不照搬 Muse 个人账户模型。
- **「越用越聪明」无边界自动记忆**：copie 仍坚持显式写入 + 按需检索 + 半自动晋升 + 可撤销，不把 connector 数据无差别灌入上下文（token/污染风险）。
- **重 UI/多端/连接器生态**：MVP 不引入，避免非核心复杂度。

### 10.2 Alma（本机 `~/.config/alma/`，只读补充）

**做得好的点（实测文件）**：
- `MEMORY.md` 只做**索引/目录**（项目→topics 指针），明确「不自动注入，先用 `rg` 定位小节再 Read」，**省 token 且按需**；`topics/` 放细节。
- `USER.md` 明确记录用户偏好/纠正/沟通习惯（如效率优先、先给结论/方案、不盲从、GUI 验证偏好），可被后续会话复用。
- `SECURITY.md` 把「安全 → 效率 → 准确」与效率优先写死，并给出可执行门：Grounding Gate（先取证）、Repro-First Gate（先复现）、Decision Ledger（决策台账）、Time-Box Gate（时间盒）、Checkpoint Cadence（检查点）、Wait Discipline（等待纪律）、Single-Source Fix（单一源头修复）、Verify in proportion to risk（按风险比例验证）、Zero Idle Spin/Falsifiable Convergence。
- `threads/<id>/active-work.md`：每次压缩重写「Original request / Later clarifications / Done / In progress」，是压缩后的交接台账，减少重读/丢意图。
- `skills/`、`compaction-archive/`、`memory/YYYY-MM-DD.md`、`tasks/`、`emotions/context/`、`bots-runtime.json` 等分层/按需结构；`api-spec.md` 有 memory 配置项（enabled/autoSummarize/autoRetrieve/maxRetrievedMemories/similarityThreshold/queryRewriting/summarizationModel/toolModel/embeddingModel）。

**可借鉴**：
- **索引 + 按需检索（不自动注入全量 topics/daily）**：与 copie L1/L2/L3 分层一致；**token 影响**：显著省每回合注入，只按需读 ≤1.5k。
- **用户偏好/纠正显式记录**：对应 `USER.md`/记忆写回；**token 影响**：减少重复解释/返工。
- **风险比例验证 + 时间盒/决策台账/先取证/先复现**：对应 DoD/风险分级验证/IntentBrief；**token 影响**：把验证 token 花在高风险处，低风险轻量，避免无谓重验证/空转。
- **active-work 压缩台账**：对应 `active-work.md`/压缩交接；**token 影响**：压缩后保留关键状态，减少重新探索。
- **skills 渐进披露**：对应 playbooks/skills；**token 影响**：按需加载，不常驻。
- **效率优先写进安全/沟通规范**：与 copie 6.10 总则一致。

**不可照搬/注意**：
- 无项目层/多租户权限（copie 需项目记忆隔离 + 角色/权限）。
- daily 自动注入/全量 topics 偏大（memory 文档实测 daily 12k 字符偏大）；copie 默认不注入 daily，按需检索。
- 全局向量/embedding/自动摘要默认成本高；copie 默认关键词/BM25、无额外 LLM。
- 情绪/人设/桌面陪伴类模块非编码工作区必需，不引入；避免把个人助手习惯当编码 Agent 规范。

### 10.3 Claude Code（官方文档 Markdown + 公开仓库 README/plugins）

**来源**：`docs.claude.com/en/docs/claude-code/*.md`（可读：overview/sub-agents/context-window/prompt-caching/best-practices/costs/memory/skills/agent-teams/worktrees/sessions）；GitHub `anthropics/claude-code` README/plugins 公开（核心实现以官方文档行为为准，未逐行审核心源码）。

**关键做法**：
- **指令/记忆**：`CLAUDE.md`/`AGENTS.md` 层级加载；`CLAUDE.md` 保持短（建议 <200 行）只放代码看不出的事实/命令/纠错两次的规则；详细流程/领域规则放 `.claude/rules/`（可按 path 作用域加载）或 **skills**；auto memory `MEMORY.md` 只加载前 200 行/25KB，细节放 topic 文件按需读；指令是 context 不是硬约束，硬规则用 hooks/permissions。
- **上下文窗口与压缩**：启动加载 system prompt/auto memory/环境/MCP 工具名/skill 描述/CLAUDE.md；压缩后保留 system/CLAUDE.md/auto memory/skill 描述/plan/git 状态/最近文件路径（最多 5 个）/已调用 skill 正文（每 skill 首 5k、总 25k）；`/clear` 切任务、`/compact` 带 focus、`/autocompact` 调阈值；子代理大读/日志/测试输出隔离在子上下文，只回摘要。
- **子 Agent**：独立上下文（fresh；fork 可继承父历史）；可按 subagent 设模型（haiku 便宜任务）、工具集（只读 reviewer）、effort、权限、preload skills、持久 memory、hooks；默认最多 3 层嵌套；并发上限很高（按内存 32/64，但可配）；子代理 transcript 独立、可 resume；每个子代理支持 auto-compaction；内置 Explore/Plan 不加载 CLAUDE.md/git 快照以快且省。
- **效率/成本最佳实践**：知道 subagent 成本（并行/隔离长输出/独立 review/少工具划算；fresh subagent 需重新收集上下文、可能更慢；默认同模型或更小模型）；给 Claude 一个可运行的检查（测试/构建/lint/截图；Stop hook 强制）；review against spec 并明确 `skip style` 防过度 review/加抽象；保持 CLAUDE.md 短；MCP 工具名/描述也占上下文，关掉不用的 server；把详细指令从 CLAUDE.md 移到 skills；用 prompt caching（静态前缀；改 system/tools/MCP/模型/effort/compact 会失效；子代理默认 5 分钟 TTL）；agent teams 实验性默认关，plan 模式下 token 约 **7x**，每个 teammate 独立上下文。
- **隔离/会话**：worktree 隔离并行会话/子代理；session resume/branch/archive；skills 渐进披露（SKILL.md 主体 + references/scripts 按需；正文加载后常驻，压缩后按预算重挂）。

**可借鉴（token/效率影响）**：
- **短指令 + 分层规则/技能按需**：`CLAUDE.md` 短、项目规则/流程按需；**token↓**（每回合少注入）、**质量↑**（更易遵守）。
- **子代理隔离长输出 + fresh brief**：把测试/日志/大搜索放大上下文隔离，只回摘要；**token↓**（主上下文不背长输出）；copie worker 已是独立上下文 + 摘要回报，继续坚持。
- **按任务选模型/收窄工具**：便宜模型做简单收集/检查，只读 reviewer；**token/成本↓**、质量↑；copie 阶段 3 模型分级/阶段 1 工具矩阵。
- **给可运行检查 + Stop hook + review against spec（skip style）**：验收驱动/少过度 review；**返工↓/token↓**；对应 copie DoD/验证/高风险 verifier。
- **静态前缀缓存友好**：静态提示词/工具描述稳定、动态注入少变；**token 成本↓**；copie 6.4.10/6.10 已采用。
- **prompt cache 失效因素管理**：改 system/tools/MCP/模型/压缩会失效；避免频繁改工具/模型/压缩；**token↓**；copie 阶段 2 计量。
- **技能渐进披露**：SKILL.md 索引 + references/scripts 按需；**token↓**；copie playbooks/skills 阶段 2。
- **fresh vs fork 选择**：默认 fresh 省 token；只有依赖前文才 fork/resume；**token↓**；copie worker 默认 brief，复用项目总管上下文。
- **指令要可验证/具体**（「run npm test」而非「测试一下」）：减少误解/返工；**token↓**。

**不可照搬/去其糟粕**：
- **高并发子代理（32/64）与默认 agent teams**：token 线性增长（teams 约 7x）、协调/冲突/成本高；copie 保持项目总管 worker 默认 3/上限 4、全局 8–12、事件驱动/摘要回报。
- **默认 fork 全历史/长会话常驻**：fork 继承全历史，token 重；copie 用 IntentBrief/active-work/refs 精准传递，非必要不 fork。
- **1M 大窗口代替清理/压缩**：窗口大不等于免费，长上下文每回合仍付费（缓存过期全价）；copie 坚持注入预算/检索/压缩/预算 soft-hard。
- **频繁 `/compact`/每次大摘要**：compact 本身是大请求（冷缓存更贵）；copie 默认零 LLM 归档 + active-work 台账，LLM 摘要按预算/阶段可选。
- **长 CLAUDE.md/常驻长 skill/MCP 全开**：每回合都占 token；copie 坚持短规则 + 按需 playbook + 限制注入预算。
- **后台 loop/子代理无预算常跑**：无人看管也持续发请求；copie self-wake 合并/冷却/每日上限/预算。
- **把指令当硬约束**：提示词不保证；copie 关键规则用 Bridge 强制校验/单测（与 6.10 一致）。

### 10.4 OpenAI Codex CLI（开源仓库 `openai/codex`）

**来源**：GitHub `openai/codex` README/源码（Rust `codex-rs`）：`docs/agents_md.md`、`core/src/agents_md.rs`、`core/src/compact*.rs`、`prompts/templates/compact/prompt.md`、`tools/handlers/multi_agents*.rs`、`context/token_budget_context.rs`、`session/token_budget.rs`；`developers.openai.com` 403 未读。

**关键做法**：
- **AGENTS.md**：从项目根到 cwd 收集所有 `AGENTS.md` 拼接（不越过项目根），支持 `AGENTS.override.md`/fallback 文件名；有 `project_doc_max_bytes` 字节预算，超预算警告并截断；这是「项目指令层级 + 硬预算」的明确实现。
- **Compaction**：有本地/远程压缩；**token-budget compaction 跳过模型/服务端总结，直接安装新上下文窗口（fresh window）**，仍走 pre/post compact hooks；摘要模板是「CONTEXT CHECKPOINT COMPACTION」交接摘要（进度/关键决定/约束/偏好/剩余步骤/关键数据引用）；压缩有 reminder threshold、auto-compact fallback prompt。
- **Token budget/计量**：`TokenBudgetContext` 注入「当前上下文窗口 id/剩余 tokens」提醒；`token_budget` 配置/模型默认；持久 token usage 统计（uncached input/output/cache read-write 等，失败/重试也计）；`contextPressure` 记录最新 prompt tokens 与 route contextWindow。
- **Multi-agent**：`spawn_agent` 默认继承当前模型（除非显式 override）；支持 agent type/default 与 **full-history fork**；`send_input` 复用已有 agent（依赖前文任务时复用，避免冷启动）；`wait_agent` 等 mailbox/终态；`close_agent` 关闭并释放并发槽；有 spawn depth limit/并发上限；子代理继承 runtime provider/approval/sandbox/cwd 并可叠加角色配置。
- **工具/安全**：sandbox/approval policy、execpolicy、MCP、skills、hooks（含 compact hooks）；`apply_patch` 等专用工具；配置/托管策略。
- **模型/配置**：多 provider/model catalog；reasoning effort；config layers（managed/user/project）。

**可借鉴（token/效率影响）**：
- **AGENTS.md 层级 + 字节预算**：与 copie 项目记忆/AGENTS 加载一致；**token↓**（硬预算防膨胀）；建议 copie 明确 `project_doc_max_bytes` 类预算。
- **Fresh-window 压缩（跳过 LLM 摘要）**：上下文/预算超限时直接开新窗口 + active-work/refs 交接；**token↓ 显著**（省一次大摘要请求）；copie 现有零 LLM 归档+active-work 已接近，可增加「预算压缩/fresh window」选项（阶段 2，默认仍结构化摘要）。
- **交接摘要模板**：进度/决定/约束/偏好/剩余步骤/关键 refs；**返工↓/token↓**；对应 copie `active-work.md`/IntentBrief/压缩摘要。
- **Token 预算提醒/计量（含缓存/失败/重试）**：让模型知道剩余预算、让系统算单位 token 完成度；**token↓/可测**；copie 阶段 2 `copie_budget` + TokenUsage 持久化按此补全（cache read/write、失败 attempt、contextPressure）。
- **子 Agent 默认继承模型、显式才 override**：防无意用贵模型；**成本↓**；copie 模型分级默认继承+按任务指定。
- **复用已有 agent（send_input）而非每次新开**：依赖前文任务省冷启动/重复上下文；**token↓**；copie 项目总管持久会话 + worker 复用按需（阶段 2/3 可考虑）。
- **关闭空闲 agent 释放并发槽**：对应 copie 空闲回收/worker 临时化；**成本↓**。
- **wait mailbox 事件驱动 + 深度/并发上限**：与 copie 树形/异步/上限一致。
- **pre/post compact hooks**：对应 copie 压缩归档钩子；**质量↑**（压缩不丢关键状态）。

**不可照搬/去其糟粕**：
- **默认 full-history fork**：继承全历史 token 重；copie worker 默认 brief/fresh，依赖前文才复用。
- **多 provider/远程压缩/复杂配置层**：copie 只需单机 pi/Bridge 预算；不引入额外配置复杂度。
- **高并发/多层嵌套**：copie 保持 3 层（Personal→项目总管→worker）与 worker 上限 4；不放大。
- **大而全 sandbox/execpolicy 移植**：copie 用现有 pi 权限/跨项目软边界/grant 审计；不重造 OS 沙箱。
- **模型默认上下文很大就少压缩**：不学；copie 坚持预算/压缩/检索。

### 10.5 DeepSeek Harness（`deepseek-ai/deepseek-harness`，开源 MIT）

**来源**：GitHub README/`docs/architecture.md`/`.agents/notes`（architecture notes 可读）；`deepseek-harness.github.io` 文档站未逐页抓取；核心结论来自仓库源码文档。

**关键做法**：
- **Everything is a plugin（Cordis）**：模型适配器、工具注册表、session log、agent loop 都是插件；profile/bundle 组合、可 patch、可卸载；CLI/Web/Desktop/SDK 共用。
- **工具输出保留 + 溢写（spill）**：`dsh-output-retention` 提供 `ItemRetainer`（head，精确 omitted 计数）与 `TextRetainer`（head/tail/headTail，UTF-8 安全）；`dsh-spill-policy` 在工具结果返回后把超大结果替换为**保留预览 + spill locator**，完整结果写 session-scoped 私有文件，模型可后续用文件工具读；工具作者可声明 canonical value + renderer，策略插件统一执行上下文预算。
- **上下文/压缩**：适配器拥有精确 route 的 `contextWindow` 容量；token meter 独立于模型；**压缩摘要请求把指令放对话末尾**（不是新 system prompt），复现上一请求前缀以复用 KV/prompt cache；`inject()` 与 turn execution 分离（注入上下文不单独开回合）；durable tokenUsage 分 uncached input/output/cache-read/cache-write，失败 attempt/重试也计，compaction 不清除历史计费；contextPressure=最新 prompt tokens / route contextWindow；路由/容量变化记录 `request/context`。
- **技能/团队/记忆**：SkillRegistry 分层（host/preset scope），SKILL.md 渐进披露（索引/正文 + references/templates 按需；超长会被 head/tail pruner 截断）；Agent Teams 复用 subagent 身份（Session id），tree-wide 通信 + task-board inbox；第三方 memory 通过 MCP，**默认关**，只提供参考配置；approval/sandbox/permission 插件化。
- **会话**：zstandard JSONL session logs、项目 session 目录、session 查询服务、durable projections。

**可借鉴（token/效率影响）**：
- **工具输出保留 + spill 文件**：超大 bash/grep/read/搜索输出只回预览+定位符，完整落盘；**token↓ 显著**，且信息不丢；copie 可先做「工具输出 head/tail + refs」，阶段 2 加 session spill 文件（文件清单/阶段调整见 10.9）。
- **压缩摘要复用前缀缓存**：摘要指令放末尾而非新 system prompt；**compact 请求 token↓**；copie 阶段 2 若做 LLM 摘要按此；默认零 LLM 归档更省。
- **Durable token 计量（缓存/失败/重试）+ contextPressure**：准确算单位 token 完成度/预算/缓存命中；**可测/可优化**；copie 阶段 2 TokenUsage/预算按此补全。
- **上下文注入不触发回合（inject 与 turn 分离）**：避免为落上下文空转一回合；**token↓**；copie pending/回报合并已有类似原则，继续坚持（只终态/需决策唤醒）。
- **技能分层 + 渐进披露 + head/tail 预算**：SKILL.md 短、references 按需、超长截断；**token↓**；copie playbooks/阶段 2。
- **Agent 身份/树内通信/任务板 inbox**：copie 已有树形问责+黑板/任务板+事件驱动，保持；不扩成网状互聊。
- **插件化架构的「可替换性」**：借鉴设计思想（模块边界清晰/策略插件），**不**在 copie 重写插件 microkernel；MVP 保持现有 Bridge+pi 扩展。

**不可照搬/去其糟粕**：
- **完整 Cordis 插件体系/大量架构层**：copie 规模小，重写成本/复杂度高；只取 retention/spill、token meter、cache-friendly compaction、skill 分层等具体做法。
- **第三方 memory MCP/embedding 默认接入**：DSH 默认关是对的；copie 继续默认关/阶段 3 可选，避免额外 LLM/依赖成本。
- **1M 大上下文/复杂路由**：不把大窗口当省 token；copie 仍预算/压缩/检索优先。
- **tree-wide 任意通信**：copie 保持树形问责+黑板/受控转发，避免网状消息风暴/越权。

### 10.6 MiniMax Code（`agent.minimax.io` + `MiniMax-Code-MiniApps` + MiniMax-M2）

**来源**：`agent.minimax.io` 动态页（可读标题/导航/描述：新建任务、插件·技能、定时、资料空间、远程、MaxHermes/MaxClaw 等；描述称支持 MCP 多智能体协作）；GitHub `MiniMax-AI/MiniMax-Code-MiniApps` README（架构/愿景）；`MiniMax-AI/MiniMax-M2` README（模型效率/基准/用法）。

**关键做法**：
- **产品形态**：MiniMax Code 桌面/网页 Agent；任务（新建任务）、插件·技能、定时任务、资料空间、远程、更多；宣传「MCP 多智能体协作」；MiniApps 是 MiniMax Plugin（插件即 App），跑在桌面 host：Host bridge & permissions（Electron surfaces、按需 Node 进程、loopback auth、credentials、per-grant permissions；注册 skills/agents/hooks/mcpServers）、Chromium 呈现面（侧栏/独立/浮动窗口/文件扩展视图）、Node 应用运行时、`window.miniapp` API（agent/session/tool.request/host/files/speech）。
- **Human-in-the-Loop / 专业 IDE 框架**：明确 AI 是「智能执行者」而非替代专业判断；用户可随时 review/edit/confirm；强调工作台/专业界面与 AI 深度共生，不是纯 Chat。
- **模型效率**：MiniMax-M2 是 compact MoE（230B 总参 / **10B 激活**），主打 coding & agentic workflows 的 **lower latency/lower cost/higher throughput**、unit economics；interleaved thinking 要求历史保留 `<think>` 内容；128k 上下文评测（benchmark 说明用 128k context/100-300 steps）。
- **定时/资料空间/远程**：支持定时任务、资料空间（文件/上下文）、远程访问（具体实现未深入核实）。

**可借鉴（token/效率影响）**：
- **任务 + 资料空间 + 验收/确认**：对应 copie 项目/IntentBrief/DoD/active-work；**token↓**（集中上下文/refs，减少重复找资料）。
- **插件/技能/agents/hooks/MCP 分层 + 权限**：copie 已有扩展 hook/角色工具矩阵；借鉴「按权限注册能力、按需加载」；**token↓**（不启用不占工具描述/上下文）；不引入 MiniApps 大生态。
- **Human-in-the-Loop / review-edit-confirm**：对应 copie 产品方向才找用户 + 高风险确认 + 代答记录可纠正；**token/返工↓**。
- **模型效率优先（10B 激活/unit economics）**：与负责人「pi 基座因效率/成本」一致；copie 模型分级/便宜 worker/单位 token 完成度；**成本↓**。
- **interleaved thinking 保留历史思考**：若使用此类模型需保留 thinking 内容否则质量降；**注意 token 成本**（思考内容也占上下文/计费）；copie 只对需要的模型/任务启用，不默认保留全部长思考。

**不可照搬/去其糟粕**：
- **MiniApps/桌面插件生态/多窗口 surface**：copie 不需要重做插件宿主/App 生态；MVP 零新 UI 组件；避免复杂度。
- **定时任务/always-on/远程**：增加后台 token/安全面；copie 只保留受预算约束的 self-wake/提醒，不做无预算常驻。
- **广域消费/办公/多模态功能**：聚焦编码多项目；不引入非核心工具（工具描述本身占 token）。
- **大而全 MCP/插件全开**：工具/技能描述占上下文；copie 按需/收窄/阶段 2 playbook。
- **模型特定实现（10B 激活/M2 参数）**：只取「效率优先/模型分级」原则，不绑定单一模型。

### 10.7 可借鉴 / 不可借鉴总表（含 token/效率影响与 copie 落点）

| 来源/做法 | 可借鉴（精华） | 不可借鉴/注意（糟粕） | token/效率影响 | copie 落点 |
|---|---|---|---|---|
| **Muse** | 任务 start-to-finish；行动前审批；完整 activity log；connector 可撤销；个性化命名/语气；用户纠正 | 消费级金融/购物/健康连接器；always-on 后台监控；单用户单上下文无项目隔离；无边界自动记忆 | 审批/审计本地≈0；主动监控/无边界记忆↑token；任务闭环/偏好复用↓返工 | 6.4 审批/代答记录；4.5 grant/审计；记忆偏好；6.5 self-wake 限频/预算 |
| **Alma** | MEMORY 索引+topics 按需；USER 偏好；SECURITY 效率优先/风险比例验证/时间盒/决策台账/先取证先复现；active-work 台账；skills 渐进披露 | 无项目层/多租户；daily 全量注入偏大；默认 embedding/自动摘要成本；情绪/人设模块 | 索引按需/active-work/风险验证显著↓token；全量注入/embedding↑ | 记忆 L1/L2/L3；DoD/风险验证；压缩 active-work；6.10 效率优先 |
| **Claude Code** | 短 CLAUDE.md/AGENTS；分层规则/skills 按需；子代理隔离长输出；fresh brief；模型/工具分级；可运行检查/Stop hook；review against spec（skip style）；缓存友好；skills 渐进披露；worktree 隔离 | 32/64 高并发；agent teams 默认（~7x token）；默认 fork 全历史；1M 窗口代替清理；频繁 compact；长 CLAUDE.md/全开 MCP；无预算后台 loop | 子代理隔离/模型分级/缓存/短指令/按需技能↓token；teams/高并发/fork/大窗口↑token 数倍 | 6.10 预算/注入；6.4.10 静态提示词；worker 隔离/摘要；DoD/验收；阶段 2 缓存计量/模型分级/playbook；不扩并发 |
| **Codex CLI** | AGENTS.md 层级+字节预算；fresh-window 压缩（跳过 LLM 摘要）；交接摘要模板；token 预算/计量含缓存失败；子代理默认继承模型/显式 override；复用 agent；close 释放槽；事件 wait；pre/post compact hooks | 默认 full-history fork；多 provider/远程压缩复杂度；高并发/深嵌套；重造 sandbox/execpolicy | AGENTS 预算/零 LLM fresh window/继承模型/复用 agent↓token；fork/高并发↑ | 阶段 1 工具输出预算/AGENTS 预算；阶段 2 fresh-window 选项/token meter/copie_budget；6.4 子代理复用/回收；压缩钩子已有 |
| **DeepSeek Harness** | 工具输出 retention+spill（预览+定位符+精确省略）；压缩摘要指令放末尾复用前缀缓存；durable token meter（缓存/失败/重试）+contextPressure；inject 不触发回合；skill 分层渐进披露；树内通信+任务板 | 完整 Cordis 插件 microkernel 重写；第三方 memory MCP/embedding 默认；1M 上下文；任意网状通信 | spill/前缀缓存/inject 分离/渐进披露/精确计量显著↓token 且可测；插件化重写成本高 | 阶段 1 工具输出 head/tail+refs；阶段 2 spill 文件/token meter/前缀友好摘要；6.4.10/6.10 保持零额外 LLM；6.9 树形+黑板 |
| **MiniMax Code** | 任务/资料空间；插件·技能/agents/hooks/MCP 分层+权限；Human-in-the-Loop review-edit-confirm；模型效率/unit economics；按需工具 | MiniApps/桌面插件生态；定时/远程/常驻；广域消费功能；MCP/插件全开；绑定单一模型 | 按需加载/权限/HITL↓返工；插件/定时/常驻/全开↑token/复杂度 | 项目/IntentBrief/DoD；6.4.10 工具矩阵；阶段 2 playbook/模型分级；不做 MiniApps/常驻 |
| **pi 基座（选型背景）** | 同任务 token 更省；轻量 harness；单位 token 效果优先 | 不照搬重 token 的 Claude Code/多 agent 做法 | 核心目标：效果/token 最大化 | 全方案 6.10/第 7 节/第 10.8–10.9 |

### 10.8 选型背景与最高原则：效率 × 成本（单位 token 效果最大化）

- **负责人选型背景**：最终选 **pi** 作为基座，很大原因是**效率和成本**——同样完成任务，pi 的 token 消耗更少；Claude Code 给负责人的感受是「花很多 token/很多钱但提升幅度不大，成品可能更好，但单位 token 的效果不如 pi」。因此对任何 Agent 都要**取其精华、去其糟粕**，不照搬重 token 的做法。
- **最高原则（v17 重申）**：**效率 × 成本是整个应用最最最重要的一点**；核心目标是**单位 token 带来更好的效果（效果/token 最大化）**，不是绝对 token 最少，也不是盲目堆模型/堆 Agent/堆反思。
- **判断任何建议/机制的硬标准**：
  1. 是否提高**单位 token 完成度**（验收通过率/完成度 ÷ tokens）？只增加成本不提升完成度/必要安全 → 不做。
  2. 是否减少**往返/重复上下文/重复读/冗长输出/无意义唤醒**？能 → 优先。
  3. 是否把 token 花在**质量关键节点**（架构/不可逆/安全合规/验收/根因/高返工成本）？是 → 值得；机械/例行/重复 → 省。
  4. 能否**零额外 LLM** 或**复用缓存/已有上下文/便宜模型**实现？能 → 优先；额外 critic/reflection/embedding/自动摘要默认关/按风险/预算封顶。
  5. 是否**可度量/可验证**（单位 token 完成度/返工率/首轮交付率/缓存命中/预算）？不可度量 → 先补计量或不做。
- **与现有总则一致**：6.10 净收益公式/结构硬上限/soft 80%-hard 100%/5 条规则 + 第 7 节意图/DoD/单位 token 完成度 + 本节调研落地；任何新增功能（包括工具输出 spill、缓存、playbook、模型分级、审批、审计）都必须说明 token 影响，默认选择更省 token 且不伤验收/安全的方案。

### 10.9 调研带来的设计调整（v17，含 MVP/阶段 2/3 与 token 影响）

| # | 调整 | 借鉴来源 | token/效率影响 | 阶段 |
|---|---|---|---|---|
| 1 | **工具输出预算 + 溢写（retention/spill）**：bash/grep/read/搜索/测试输出默认头/尾预览 + 精确省略计数 + 完整输出落 session spill 文件/refs；模型需要时再读 | DSH retention/spill；Claude 子代理隔离长输出；Codex 工具输出 | **显著↓**：大日志/搜索结果/长文件不占每回合上下文；信息不丢（可读 spill） | 阶段 1 先做 head/tail + refs/上限；阶段 2 加 spill 文件/定位符 |
| 2 | **压缩：默认零 LLM 归档 + active-work 台账；可选 fresh-window / 前缀友好摘要**：预算/上下文超限可跳过 LLM 总结直接开新窗口 + active-work/refs 交接；若做 LLM 摘要，摘要指令放末尾复用缓存前缀 | Codex token-budget fresh-window + 交接模板；DSH 前缀缓存；Claude 压缩保留清单；Alma active-work | **显著↓**：省大摘要请求；默认零额外 LLM；保留关键状态减返工 | 阶段 1 保持零 LLM 归档+active-work；阶段 2 fresh-window 选项/前缀友好摘要/预算触发 |
| 3 | **Token 计量升级**：durable `tokenUsage` 分 uncached input/output/cache-read/cache-write、失败/重试 attempt；`contextPressure`=最新 prompt tokens/route contextWindow；任务/项目/每日预算 + `copie_budget` 动态注入 | DSH token-meter/contextPressure；Codex token budget/usage；Claude /usage | **可测/可控**：暴露浪费点（缓存未命中/失败重试/长上下文），支撑单位 token 完成度/soft-hard | 阶段 2（MVP 先日志/字段，结构硬上限） |
| 4 | **项目指令/记忆预算硬上限**：`AGENTS.md`/项目记忆 root→cwd 层级 + `project_doc_max_bytes` 类字节预算 + override/fallback + path-scoped rules；超预算截断/警告 | Codex agents_md；Claude CLAUDE.md 短/分层/rules；Alma MEMORY 索引 | **↓**：防长指令/全量注入；更易遵守 | 阶段 1 预算/截断；阶段 2 规则作用域/审计 |
| 5 | **子 Agent：fresh brief 默认、复用已有 agent、模型/工具分级、深度/并发上限**：worker 默认 IntentBrief/DoD/refs（不 fork 全历史）；依赖前文才 resume/复用；便宜模型做简单/机械任务；只读/收窄工具；空闲关闭释放槽；保持 3 层/默认 3 worker/硬上限 4 | Claude 子代理/模型/工具/fresh vs fork；Codex spawn 继承模型/send_input 复用/close；DSH agent teams 复用 subagent 身份 | **↓**：避免 fork 全历史/重复探索/贵模型跑杂活；并行收益可控 | 阶段 1 提示词/brief/工具矩阵/上限；阶段 2 复用/关闭策略；阶段 3 模型分级 |
| 6 | **验收驱动 + 风险分级验证**：给可运行检查（测试/构建/lint/截图）、Stop hook 式强制（Bridge/单测/验收门）、review against spec（只报正确性/验收缺口、明确 skip style 避免过度 review/加抽象） | Claude best practices；Codex hooks/sandbox；Alma Verify in proportion to risk | **↓返工/↓无谓 review token**；质量↑；不默认额外 LLM critic | 阶段 1 DoD/验收命令/self-check；阶段 2 可选高风险 verifier（默认关） |
| 7 | **技能/playbook 渐进披露**：索引只加载名称/描述；正文/参考/脚本按需；单 skill/总预算上限（可参考 5k/25k 但按 copie 预算收紧）；超长 head/tail/裁剪 | Claude skills 生命周期/预算；DSH skill 分层/head-tail pruner；Alma skills；MiniMax 插件·技能按需 | **↓**：不把长模板/领域知识塞每回合 prompt；需要时才读 | 阶段 1 短规则/模板内联；阶段 2 playbooks/技能；阶段 3 导出 pi skill |
| 8 | **上下文注入/进度不触发回合 + 合并节流**：`inject`/pending 不单独开回合；只终态/需决策唤醒；progress 合并；消息只报结论+refs；禁止转发长输出/transcript | DSH inject 分离；Claude 子代理只回摘要；copie 已有 6.5/6.6/6.10 | **↓**：少空转回合/少重复上下文/少唤醒 | 阶段 1 已有策略引擎/合并/唤醒；继续强化并单测 |
| 9 | **权限/审批/活动日志/可撤销连接器**：行动前审批（产品方向/高风险）、完整活动/代答记录、连接器/项目授权可撤销、审计；用户可纠正 | Muse approval/activity log/revoke connector；MiniMax HITL；copie 6.4/4.5 | **≈0 额外 token**（本地审计）；减少误操作/返工/信任成本 | 阶段 1 硬规则/QuestionRecord/代答记录/grant 审计；阶段 2 UI/活动查看 |
| 10 | **模型效率与成本优先**：模型分级（Personal 强模型路由/汇总；简单/机械 worker 便宜模型；阶段 3 可配）；缓存友好（静态提示词/工具描述稳定、少改 MCP/模型/工具）；不默认 embedding/额外 LLM；单位 token 完成度为核心指标 | MiniMax-M2 unit economics；Claude 模型/effort/缓存；pi 选型背景；DSH token meter | **↓成本/↑单位 token 完成度**；避免大模型做小事/缓存失效 | 阶段 1 继承/可配；阶段 2 缓存/用量指标；阶段 3 模型分级/A-B |
| 11 | **不做清单（明确不采纳）**：Claude 32/64 并发子代理/默认 agent teams（~7x token）；默认全历史 fork；每步额外 LLM critic/reflection/意图分类器；无预算 always-on/后台 loop/定时任务；Muse 消费级金融/购物/健康连接器；MiniApps/桌面插件生态重做；完整 Cordis microkernel 重写；1M 大窗口代替清理/压缩；长 CLAUDE.md/全开 MCP/常驻长 skill；无边界自动记忆/默认 embedding/第三方 memory MCP；重造 OS 沙箱 | 各来源糟粕 | **防 token/复杂度/安全成本爆炸** | 全阶段 |

### 10.10 其他公开模式与协议（沿用前版整理）

- **Orchestrator-worker / supervisor 模式**（公开常见做法，如 Anthropic《Building effective agents》的 orchestrator-workers、LangGraph 的 supervisor、CrewAI 的 hierarchical process、AutoGen 的 group chat manager）：一个协调者拆解/路由，worker 各自执行并回传，协调者汇总；本方案的 Personal Agent ↔ 项目总管 ↔ worker 正是两层 supervisor + worker。
- **Anthropic 多 Agent 研究系统的公开经验**（公开文章）：orchestrator-worker；子任务需要清晰目标/输出格式/边界；多 Agent 系统 token 消耗远高于单 Agent（约 15 倍量级）——本方案据此坚持「只报结论 + 指针 + 合并/节流/预算」。
- **A2A（Agent2Agent）协议**（Google 2025 公开）：agent card、task 状态机（submitted/working/input-required/completed/failed/canceled）、message 与 artifact 分离、推送/流式——本方案取其状态机与 `input-required`（对应 `waiting_user`/`waiting_agent`）和「结果与协调消息分离」，不引入协议栈。
- **Blackboard（黑板）架构**：共享工作区（本方案：项目注册表 + `SwarmTask` 任务板）作为事实来源，消息只做通知/指针。
- **Actor model / supervision tree**（Erlang/Akka 公开概念）：每 agent 一个 mailbox、串行回合、有界/合并队列、父监督子——对应本方案每会话 mailbox + 层级监督 + 合并/上限。
- **事件驱动 / pub-sub**：事件通知而非轮询；本方案事件驱动（settle 回报、状态变化），不设心跳/轮询。
- **Speech acts / Contract Net**（经典多 Agent）：消息 `kind` 分类（inform/request/question/answer）；本方案用 task/answer/result/progress/question/blocked/notice，不用招标协商。
- **Router 模式**（同 Anthropic 文章）：先用轻量判断把请求分到专门的 agent 或直接回答；本方案用主模型 + 工具调用实现，避免额外分类器。
- **上下文隔离的 subagent**（Claude Code 的 Task/subagents 等）：子任务在独立上下文里跑、只把结论带回主对话；对应现有 copie 子会话与回报摘要。
- **Alma lead / swarm 技能**（本机 `~/.agents/skills/alma-lead/SKILL.md`、`~/.omp/agent/skills/alma-swarm/SKILL.md`）：lead 只规划/派线程/等待/汇总，明确「不要自己做线程的工作」；swarm 有 coordinator/worker、共享任务板、`@name` 唤醒、阻塞冒泡、结束后一份 digest，明确「只发结果、问题、阻塞、决定，不要寒暄/确认」「只点名下一步要行动的人」。本方案吸收了：路由者不干活、任务板、回报 digest、mention-only 唤醒、禁止寒暄、blocked 冒泡、显式命名寻址。
- **缪斯（Muse）**：未能联网核实具体产品形态；从用户描述看属于「单窗口 personal agent 统管多项目」这一类，本方案按其需求描述设计，未引用具体实现细节。
- **多项目工作区产品**（ChatGPT Projects / Claude Projects / Cursor 多仓库等，公开印象）：项目是持久的上下文/文件边界，会话可归属项目；本方案的项目注册表 + 每项目独立会话与此一致。
- **文件式分层记忆与压缩归档 + 多项目/多租户隔离**（Claude Code `CLAUDE.md` 层级、OpenAI Codex `AGENTS.md`、Gemini CLI `GEMINI.md`、Anthropic memory tool、MemGPT/Letta 的 core/archival/recall 与共享 block、Mem0 的 scope id、Zep 的 `group_id` 分区与时序有效性、LangGraph Store/Pinecone namespaces/Weaviate tenant 等 namespace/tenant 分桶、OpenHands microagents、Alma 的 `MEMORY.md`/`topics/`/`compaction-archive/`/`active-work.md`/thread 隔离）：详见 `docs/personal-agent-memory.md` 第 1、2、4 节（网络不可用，未在线核实；Muse/缪斯见 1.4，明确标注未核实）。本方案取其「Markdown 为事实来源 + 渐进式披露 + 核心/档案/归档分层 + 默认私有/显式共享 + 物理分桶 + 强制 scope 过滤」，不取数据库/默认 embedding/频繁 LLM 抽取。
- **助理式 human-in-the-loop / escalation**（公开实践：Claude Code/Codex 的权限确认与 plan 模式、OpenAI Agents SDK 的 human-in-the-loop/tool approval、A2A `input-required`、客服/行政助理类 agent 的「先查再问、带选项与建议」模式）：先自查/澄清/代答（凭历史+记忆+专业判断，不确定就不代答），高风险或不确定用户意图时才带背景、选项、建议升级；对应 6.4（网络不可用，未在线核实）。
- **显式授权 + 审计（软边界）**（公开实践，未在线核实）：最小权限/任务级临时授权（类似临时 token/just-in-time access）、用户在场确认（human-in-the-loop）、显式授权可撤销/可过期、操作审计日志、默认拒绝但提供可操作提示（how to authorize）；本方案 4.5 的跨项目执行 grant/审计取这些原则，但不做 OS 沙箱/死板路径限制。
- **记忆提炼/晋升/沉淀**（公开知识，未在线核实）：Generative Agents 的 reflection（周期性把零散记忆归纳为高层结论）、Reflexion/ExpeL/Agent Workflow Memory（从失败/轨迹提炼教训与可复用 workflow）、Mem0 的 extract+update/consolidate（候选与旧记忆比对后增/改/删/去重）、Letta/MemGPT 的 sleep-time 后台整理与共享 block、LangMem 的 semantic/episodic/procedural 三类记忆、Voyager/Claude Skills 的可复用 skill/playbook 与渐进披露、Claude Code/Codex/Cursor 的层级规则与记忆候选/查看/删除、Alma 的薄核心+topics 人工整理——copie 取其「候选→确认→全局元数据（来源/证据/置信度/有效期）→去重/冲突/反馈调分→可逆」；不取每回合自动 LLM 抽取、常驻后台反思 agent、图数据库/默认 embedding（详见 memory 文档第 5 节，含判断与反驳）。

---

## 11. 待产品负责人确认的问题与已定默认（v16 定稿）

> **原则**：技术/实现层面的小决定不推给用户逐项拍板——由专业 Agent 按专业判断定默认、记录、可调、可纠正；只有产品/方向/范围/优先级/花钱/不可逆/合规/用户偏好类才需要用户确认或知情。**v16：全部待选项已拍板/定稿**——侧栏按负责人方案；其余 4 项按推荐 A。

### 11.0 多角色视角评估（v15，v16 定稿）

| 角色 | 最关心什么 | 对方案的评价 | 问题合理性/已有答案/该 Agent 自定 |
|---|---|---|---|
| **最终用户（小白）** | 少被打断、说人话、事情做完整、做错能改、省钱、不用懂技术 | 方向对：Personal 一个窗口管多项目；默认完整功能（L2）+ 先查后问 + 假设一行说明；产品方向才找我，技术细节不烦我。侧栏方案：Personal 顶部独立、项目各自成组、Agent 项目与用户项目一眼区分。 | 1 侧栏、2 默认开关、10 硬规则、18 记忆晋升、19 跨项目授权影响体验/信任，已拍板；12 直连、13 代答记录已确认；16 实现顺序不该问我。 |
| **开发者** | 改动可控、复用现有、提示词稳定可缓存、Bridge 硬校验、少写新 UI | MVP 复用现有 subagents/侧栏/记忆/预算/worker；角色化提示词 v7 体系（公共+角色+任务段+动态，6.11；项目总管管理角色不写代码；测试真实性/真实行为验收 7.10）+ 静态规则/动态注入/Bridge 校验；侧栏按 `origin`/`role`/`worker_function` 渲染，Personal 不挂子行、项目总管为项目组 root；技术默认合理。 | 3–9/11/14/15/20/21 等是技术默认；16 实现顺序由架构/开发按代码依赖定；侧栏 v16 方案需改分组/配色/元数据，按 5.5.2 实施。 |
| **架构师** | 职责边界、成本、安全、可扩展、可撤销/可审计 | 树形问责+黑板+事件驱动+按需团队适合 copie；跨项目软边界平衡；记忆半自动晋升防污染；产品方向 vs 技术细节分层；侧栏「独立项目展示 + 控制归属 Personal」兼顾清晰与归属。 | 1/2/10/18/19 已按产品拍板；12/13/16 已确认；其余技术默认由专业 Agent 定并记录；可调可校准。 |
| **测试人员** | 可验证、可回归、越权/边界、指标可测、失败可恢复 | DoD/验收/风险分级验证/指标可落地；需测 L2 不越 non-goals、L1 尊重字面、技术细节不上报、硬规则仍拦截、代答记录可查可撤销、grant 生命周期/记忆只读不复制、预算截断/降级、侧栏分组/配色/切目录/默认开关迁移。 | 10 硬规则/19 跨项目边界是安全测试重点；12/13 需测（通知/写回/审计）；16 实现顺序由开发定但留回归窗口；侧栏 v16 方案需 GPUI 截图/分组/配色测试。 |
| **产品** | 定位清晰、默认体验、信任/可解释、成本可控、可迭代 | Personal 独立置顶、项目各自成组、Agent 项目/角色/worker 功能配色区分，符合「Personal 独立入口 + 每项目管好自己会话」；直连+代答记录兼顾效率信任；L2/先查后问/DoD 是体验核心。 | 1/2/10/18/19 已按推荐/负责人方案定稿；12/13 已确认；16 非产品问题；技术默认定稿，用户知情。 |

**结论（v16）**：
- **已全部拍板/定稿**：1 侧栏按负责人方案（Personal 独立置顶不挂子行；项目总管为独立项目组；Agent 项目/角色/worker 功能配色区分，5.5）；2 默认开启；10 保持 10 类硬规则 + 自定义 `must_ask`；18 记忆半自动晋升；19 跨项目软边界 A。12 直连/13 代答记录/16 实现顺序已确认；3–9/11/14/15/20/21 为技术默认（11.3）。
- **不再有待用户选择项**；后续如实现中发现新的产品方向问题，再按 7.3.4/11.1 判定是否需用户确认。

### 11.1 判定标准：产品/方向决策 vs 技术实现细节

| 类别 | 谁决定 | 清单 | 处理 |
|---|---|---|---|
| **产品/方向决策** | 用户（Personal 汇总/解释后问） | 范围/功能做不做/只做 UI 还是完整功能；优先级/排期；花钱/资源/合同/超预算；不可逆/破坏性（删除/发布/迁移/清库/force push）；对外/公开；合规/安全/权限；用户偏好/只有用户知道的业务规则/跨项目冲突；体验方向大改/默认行为改变 | 需要用户确认（`ask_user`）或至少知情；低风险可逆且能确定符合意图的可代答并透明告知 |
| **技术实现细节** | 专业 Agent（Personal 跨项目/架构；项目总管项目内；worker brief 内） | 数据结构/字段/表/索引；内部接口/模块/文件组织；命名/代码风格；参数默认值/超时/重试/日志级别；技术选型/库（不新增花钱/合规风险）；测试框架/测试组织/实现顺序/内部重构；worker 拆分/并发/工具选择 | Agent 自定并记录（IntentBrief/active-work/决策记录），可调可纠正；**不占澄清轮次、不上报用户、不要求用户确认** |

- 口诀：影响「要什么/范围/验收/优先级/花钱/不可逆/合规/偏好」→ 产品方向；只影响「怎么实现」→ 技术细节；不确定先按低风险可逆的专业默认做并一行说明，影响大/不可逆才问。
- 边界：付费/合规/权限/公共 API 契约/数据迁移/删除相关选型升级为产品方向；纯内部重构/命名/数据结构/参数默认/测试组织为技术细节；UI 交互形态大改/默认行为变化至少让用户知道；文案措辞微调为技术细节。

### 11.2 已拍板的产品方向项（v16 定稿）

#### 11.2.1 侧栏分组与视觉（按负责人方案定稿）

- **定稿方案**：
  1. **Personal Agent 是独立会话/独立项目**：显示在左侧会话栏区域顶部、单独一行（置顶）；下面**不显示任何子会话**（不挂项目总管、不挂 worker）；不归入任何项目组，不随切换目录移动。
  2. **每个项目总管 Agent 算一个独立项目**：各自独立项目文件夹/项目根；左侧会话栏按项目分组/项目名称排列（基本沿用现有项目文件夹布局）；每个项目管好自己的会话；项目会话归各自项目组，**不归 Personal 组**。
  3. **视觉区分**：Personal 派发的项目总管所创建的项目（`origin=agent`）项目标题/组头底纹与用户手动创建项目（`origin=user`）不同，一眼看出 Agent 创建 vs 用户创建；项目总管会话用独立角色色标记；项目总管派发的不同功能 worker 用不同颜色/底纹（开发/验证/调研/审查/文档通用）；均用「标题文字色 + 低饱和底纹 + 文字 pill」，无装饰状态点/左侧竖线/树轨。
- **配色/底纹规则、与现有侧栏项目分组逻辑衔接、元数据与测试**：见 **5.5（5.5.1 配色表 / 5.5.2 实现衔接）**。
- **影响**：侧栏一眼区分 Personal/用户项目/Agent 项目/项目总管/不同功能 worker；项目总管与 worker 在各自项目组内可见可点开；Personal 始终第一入口；控制归属/回报链不变（`parent_session_id` 仅控制元数据，渲染解耦）。

#### 11.2.2 默认开关（按推荐 A 定稿）

- **定稿**：**默认开启**——新安装默认启用并打开 Personal 会话；设置里可关闭；老用户升级首次提示一次。
- **理由/影响**：符合「默认会话窗口/第一个窗口」定位，打开就能用；不改变底层普通会话能力；老用户启动行为有一次性变化（已用提示缓解）；不想用可关闭；闲置不烧 token（只有实际对话/派活才消耗）。

#### 11.2.3 硬升级规则清单（按推荐 A 定稿）

- **定稿**：**保持现有 10 类**（不可逆/删数据/发布/迁移；花钱/超预算；对外发消息/公开；只有你知道的凭据/业务规则；跨项目冲突/优先级；预算/并发超限；重试仍失败；安全/合规/权限；你明确说「必须问我」；仍不确定产品方向/范围/验收）；个别项目可加自定义 `must_ask`；**技术实现细节不在此列**（由专业 Agent 自定，见 11.1/7.3.4）。
- **理由/影响**：覆盖真正高风险/产品方向，防大错；技术问题不烦你；偶尔为大事多问一次值得。

#### 11.2.4 记忆提炼/晋升（按推荐 A 定稿）

- **定稿**：**半自动**——项目总管提候选 → Personal 汇总 → 用户确认 → `memory_promote` 写全局；**自动晋升默认关**；**MVP 零额外 LLM**；支持来源/证据/置信度/有效期、可撤销/降级/过期；playbooks 阶段 2、导出 pi skill 阶段 3；用户明确说「所有项目都这样」的偏好可直写并告知（记录原话证据）。
- **理由/影响**：防项目特例污染全局、可追溯可纠正；偶尔一张确认卡（≤3 条/回合）；阶段 2 可选自动晋升（默认关，满足 ≥0.8/≥2 项目/无冲突/低风险/probation）。

#### 11.2.5 跨项目软边界（按推荐 A 定稿）

- **定稿**：**默认本项目 + 明确授权可跨**——Personal `project_dispatch` 声明（`involved_projects/allowed_roots/ops/memory_topics/expiry_mode/stale_ttl/max_lifetime`）或用户直接指令/确认即授权；授权跟任务生命周期走（`expiry_mode=task` 默认，任务完成/settle/result/取消/会话结束失效；**不默认 2h TTL**），24h 空闲 / 7d 最长兜底（可配）；可撤销、有审计（`~/.copie/audit/cross_project.jsonl`）；授权时对方项目记忆只读（默认 MEMORY/topics/archive 摘要，不含 sessions/daily），**不写对方、不复制进己方**；敏感项目可设 `require_user_confirm_cross_project`（每次确认）；`bash` 路径检测尽力而为（非 OS 沙箱）。
- **理由/影响**：跨项目任务顺畅且默认不越界；平时无感，跨项目时告知/必要时确认；比完全禁止/完全放开更平衡。

### 11.3 已按专业判断定稿的默认（无需逐项拍板；可调、可纠正、用户知情即可）

> 以下为技术/实现默认及已确认项，按专业判断直接采用；用户不需要逐项确认，若在意可随时要求调整；涉及成本/体验的会在使用中透明告知。

- **原第 21 项（v13 意图与完整交付；v14/v15/v16 已按专业判断定稿，无需拍板）**：
  1. **默认 L2 完整功能切片**：用户-facing 功能/按钮/对话框请求默认按完整功能做（UI+交互+状态/校验+API/后端+数据+错误/加载/空态+测试+必要文档）；用户明确说「只做 UI/样式/局部/别动后端」或项目非目标才按 L1 字面范围。理由：多数人只说意图，不代表只想要 UI；显式假设/非目标+可纠正防乱扩。可调：项目/用户可设「默认只做 UI/最小改动」偏好；L1 永远尊重明确范围词。
  2. **先查后问 + 高价值澄清**：先查记忆/代码/注册表/playbook；只问会改变方向/范围/验收/风险或只有用户知道的问题；≤4 问/轮、≤3 轮、带推荐默认；其余按合理假设补全并一行说明；技术问题 Agent 自己答（7.3.4）。可调：澄清上限可配；高风险/不可逆仍必须问（6.4.6）。
  3. **IntentBrief + 任务型 DoD + 风险分级验证**：brief 含目标/范围/非目标/假设/验收/风险/refs/预算；完成=验收标准逐项通过+验证证据+无回归+必要文档/说明；低风险轻量检查、普通功能跑测试/构建、高风险（删数据/权限/支付/跨项目/不可逆）加复核/验证/必要时用户确认。可调：DoD 模板按项目/任务裁剪；阶段 2 可选高风险 verifier（默认关）。
  4. **指标初始目标（仅作阶段 2 基线校准参考）**：平均澄清 ≤1 轮/任务、普通功能首轮交付率 ≥80%、返工率 ≤15%、单位 token 完成度阶段 3 相对基线 +20%；联合看完成度/返工/用户纠正/安全违规（安全一票否决）。可调：按真实基线校准。
  5. **MVP 零额外 LLM**：第一版不新增 critic/reflection/意图分类器/自动整理；用角色提示词 + 现有测试/worker + 现有记忆预算实现；可选 verifier/playbook/小模型整理放阶段 2/3、默认关/按风险/预算封顶。可调：阶段 2/3 按风险/预算启用。
  6. **用户知情即可**：说「改按钮」默认得到完整功能；技术怎么做不拿来问用户；只有产品方向/范围/优先级/花钱/不可逆/合规/偏好才找用户；多做的假设会一行说明、可纠正。
- **显式授权代答范围（技术/偏好默认，v15）**：记忆中的显式授权（如「staging 发布不用问」「可自动加 MIT 依赖」）在授权范围内允许 Personal 直接代答；硬规则 6.4.6 除外；代答**必须留记录**（可查、可纠正/撤销，阶段 2 提供记录查看/撤销与偏好管理 UI）；不要求用户逐项确认。
- **原第 3 项 记忆注入/写入预算（技术默认）**：Personal ≤3.5k（core 1.5k + USER 0.8k + 台账 0.5k + 召回 0.8k + 索引 0.2k）、项目总管 ≤1.8k、worker 0；条目软上限 500、单条 ≤400 字、每回合 ≤5 次写入。理由：控制上下文成本，保证核心信息；可调：按实测截断/预算调整。
- **原第 4 项 记忆检索（技术默认）**：MVP 本地关键词/BM25（无 embedding、无额外模型调用）；embedding/语义检索阶段 3 可选。理由：零额外 LLM/依赖，够用；可调：阶段 3 预算内可选。
- **原第 5 项 压缩阈值与保留（技术默认）**：Personal 默认 75%（项目总管 80%）；`reserveTokens = max(16384, 15%)`、`keepRecentTokens = min(20k, 10%)`。理由：Personal 长期会话更早压缩保余量；可调：按实测调。
- **原第 6 项 worker_limit（技术默认）**：默认 3、可配 1..4、硬上限 4；项目总管可按任务在 ≤4 内临时上调。理由：并行收益 vs 上下文/成本爆炸的平衡；可调：项目级配置。
- **原第 7 项 混合架构（技术默认）**：采纳 6.9（树形问责 + 黑板 + 事件驱动 + 按需/临时团队）；阶段 3 受控 consult/handoff 可选。理由：当前 copie 单用户/多项目/强成本约束下最稳；可调：阶段 3 再评估。
- **原第 8 项 自动建目录路径安全（技术默认）**：限制在 Personal 当前 cwd 下（或用户显式绝对路径），拒绝 `..`/符号链接穿越、不覆盖非空目录；需要时再显示路径/确认卡片。理由：防误建/越界；可调：确认卡片阶段 2 可选。
- **原第 9 项 助理机制默认值（技术默认）**：澄清轮次上限 3、每轮 ≤4 问/≤400 字、`clarify` 10min 提醒/30min 保守处理、每回合最多处理 4 个待决问题、同一时间 1 个待用户卡片（≤3 问）、卡片 ≤600 字。理由：防空转/打扰/成本；可调：可配轮次/超时。
- **原第 11 项 上报卡片形态（体验默认，用户知情）**：MVP 用 Personal 聊天里的 Markdown 结构化卡片（背景/原问题/分析/选项+利弊/建议/紧急度）；阶段 2 再做交互卡片（按钮/自定义/稍后提醒/跳转项目会话）。理由：MVP 零新 UI 组件；可调：阶段 2 按体验升级。
- **原第 14 项 消息默认值（技术默认）**：摘要 ≤800 字、每回合最多 1 报告 + 1 提问、同问题 24h 不重复唤醒。理由：控噪音/唤醒成本；可调：按实测调整。
- **原第 15 项 记忆整理（技术默认）**：阶段 2 可选的小模型合并默认关、每日 ≤1 次、输出 ≤1.5k tokens；不做自动整理只靠手动也可。理由：默认零额外 LLM/防成本反弹；可调：阶段 2/3 可选、预算封顶。
- **原第 16 项 实现顺序（技术默认，由架构/开发按代码判断，不列给用户）**：与 `docs/parallel-agents-research.md` 的阶段 1 同迭代落地（共享 canonical root/注入通道/扩展 hook）或由架构/开发按依赖/风险决定；不要求用户拍板，但需在开发计划中说明依赖/回归窗口。
- **原第 20 项 效率 × 成本默认预算（成本/体验默认，用户知情即可，可调）**：MVP 结构硬上限 + 角色化提示词规范（6.11：公共/角色/任务段预算，静态可缓存）；阶段 2 启用任务/项目/每日 token 预算（soft 80% 降级、hard 100% 停止自动动作并升级）；初始默认：简单问答/路由 0 worker + ≤1 Personal 回合、普通项目任务 soft 150k/hard 300k tokens、大型/多 worker 按项目配置（阶段 2 实测校准）；hard 100% 默认不允许静默 override，需用户明确确认才继续。理由：成本是硬约束但初始值需实测；可调：项目级配置；超限会透明告知/升级。

### 11.4 已确认/已拍板记录（含 v15/v16）

- **侧栏与视觉（原第 1 项，v16 负责人方案定稿）**：Personal 独立置顶、不挂子行、不进项目组；每个项目总管算独立项目、各自项目文件夹/项目组；Agent 创建项目标题/组头底纹与用户项目不同；项目总管/不同功能 worker 用不同颜色/底纹/pill；详见 5.5（配色/底纹/衔接/测试）。
- **默认开关（原第 2 项，v16 按推荐 A 定稿）**：默认开启（新安装默认打开 Personal 会话，设置可关，老用户升级首次提示一次）。
- **硬升级规则（原第 10 项，v16 按推荐 A 定稿）**：保持现有 10 类，个别项目可加自定义 `must_ask`，技术细节不在其中。
- **记忆提炼/晋升（原第 18 项，v16 按推荐 A 定稿）**：半自动（项目总管提候选 → Personal 汇总 → 用户确认 → 写全局），自动晋升默认关，MVP 零额外 LLM，可撤销/过期。
- **跨项目软边界（原第 19 项，v16 按推荐 A 定稿）**：默认本项目 + 明确授权可跨（Personal 派活声明或用户直接说就授权），授权跟任务生命周期走，24h 空闲 / 7d 最长兜底，可撤销有审计，对方记忆只读不写不复制，敏感项目可设每次确认。
- **项目总管直连用户（原第 12 项，v15 已确认）**：**可以**——项目总管可在自己会话直接问用户；但**主要交流仍通过 Personal Agent**。Personal Agent 创建的项目在左侧会话栏**能看见**，相当于用户自己创建了一个会话；区别是 Personal 创建子代理时会加角色系统提示词，让 Agent 更规范专业地做事。直连时同时通知 Personal（`subagent_report(question, needs_user=true)`），用户回答后项目继续并在 `result` 带答案，Personal 关闭 `question_id` 并写回记忆。
- **代答记录（原第 13 项，v15 已确认）**：**必须保留**——Personal 替用户代答了哪些问题要留记录（QuestionRecord：`question_id`/项目/原问题/代答内容/依据 `basis`/来源 `personal|user`/时间），**可查、可纠正/撤销**；阶段 2 提供记录查看/撤销与偏好管理 UI。显式授权代答范围按 11.3 默认（硬规则除外）。
- **实现顺序（原第 16 项，v15 已确认）**：属于**技术问题**，由专业架构师/开发工程师根据具体代码与实现依赖判断决定，不再问用户；建议与并行代理方案阶段 1 同迭代（共享 canonical root/注入通道/扩展 hook），具体排期由开发评估并在开发计划中说明。
- **跨项目共享（原第 17 项，v10 已采纳）**：默认 **a+b**（项目完全隔离 + global 只读共享用户偏好/规范；跨项目结论由 Personal 转发并写入目标项目，带 `source_project`）；阶段 2 升 **c**（`ProjectLink` 只读共享：allowlist/`visibility=shared`/有效期/撤销；仅记忆只读、不授予执行）；阶段 3 考虑 **d**（项目组/共享工作区）；同仓库合并为一个项目；项目记忆默认 `~/.copie/memory/projects/<project_id>/`。
- **测试真实性 + 实施并行拆分（v19 收尾意见，技术默认已写入）**：完成任务必须测试、单元测试只是基础、功能/E2E/真实行为验收；禁止改测试门槛/放宽断言/跳过删除/伪造通过；验收不只看测试绿；按风险分级（高风险严格/低风险受影响测试，不追求 100% 穷尽）；结果字段/Bridge 校验/审计/指标；最终评估无剩余阻塞可进入实施；实施阶段 3 个开发子 Agent 并行（A Harness 核心/数据协议；B 提示词/记忆/扩展工具；C UI/配置/侧栏/文档）+ 整合验收；实施原则成本效率平衡、避免为 100% 反复审查。
- **此前已拍板**：切目录后旧 Personal 会话保留不隐藏 + 长期记忆；Personal 强制自动压缩；新建项目允许自动建目录；项目总管 worker 默认 3/可配 1..4/硬上限 4；归属严格；token 硬约束；混合架构 6.9；Personal 是助理不是传话筒；代答为软约束（硬升级规则 6.4.6 仍硬）；跨项目授权取消默认 2h TTL，改 task 生命周期 + 24h 空闲/7d 最长兜底；效率×成本总则与三份角色提示词；工程化通向 AGI 第 7 节（默认 L2 完整切片、IntentBrief/DoD、先查后问、风险验证、指标、MVP 零额外 LLM）已按专业判断定稿。

---


### 11.5 最终评估（v19：可进入实施）

**结论：方案已完成产品方向拍板、技术默认/架构判断、角色化提示词、测试与验收真实性、成本效率与实施组织设计；没有剩余需要产品负责人拍板的产品方向问题，可以进入实施阶段（阶段 0 契约冻结 + 阶段 1 MVP）。**

**已覆盖的关键面**：
- 产品/职责：Personal（理解/转译/路由/助理/记忆，不干活）、项目总管（管理角色：规划/拆解/派 worker/验收/回报，不写代码）、worker（真正动手/解决问题/证据）；归属三层、侧栏/视觉 v16、项目注册表/自动建目录、目录切换、默认开启、记忆隔离/晋升/跨项目软边界。
- 通信/成本：树形问责+黑板+事件驱动+指针消息；self-wake/合并/节流；token 预算 soft/hard；零额外 LLM；单位 token 完成度指标；角色化提示词四层/任务段模板/预算/缓存友好。
- 意图/交付/真实性：IntentBrief/DoD/默认 L2/假设与非目标/专业分工/产品方向才问用户；**测试与验收真实性（7.10）**：单元测试只是基础、功能/E2E/真实行为、anti-test-gaming、按风险分级、验收不只看测试绿、结果字段/Bridge 校验/审计/指标。
- 实施：阶段 0/1/2/3 计划、文件清单、验证清单、3 个并行子任务拆分 + 整合验收（8.5）、实施成本效率原则（避免为 100% 反复审查）。

**剩余需在实施中持续观察的项（不是阻塞项，不需要再拍板）**：
1. **测试真实性校验的边界**：Bridge 能做字段/存在性/声明/启发式校验，不能形式化证明测试语义有效；靠提示词 + 结果字段 + 项目总管审查 + 高风险独立 verifier/reviewer + 抽样审计/用户验收组合；MVP 不做重型静态分析/AST 引擎，避免过度工程/拖慢。
2. **提示词预算/版本落地**：`common v2 / personal v7 / project_lead v7 / worker_base v4 / functions v2` 需用黄金/预算测试锁住；实施时按 6.11.7 压缩措辞，避免骨架直接照抄导致超预算/缓存失效。
3. **项目总管「不跑任务」的严格度**：默认按「不写代码/不做实现；保留只读/验收命令，可配置收紧为只读或交 verifier worker」；若负责人要求完全不执行任何命令，可在配置/工具矩阵再收紧（不阻塞实施）。
4. **并行实施的文件冲突**：UI 配置/侧栏文件与并行代理/其他工作流可能重叠；按 8.5 阶段 0 冻结契约/ownership，C 的 UI 文件等 owner 释放或合并后协调，不并行改同一文件。
5. **成本/质量基线**：token 预算/单位 token 完成度/验证成本占比/首轮交付率等初始值需阶段 2 实测校准；MVP 先结构硬上限+日志字段；不拿单一指标优化。
6. **跨项目边界/审计**：策略层软边界（非 OS 沙箱）；敏感项目可配更严格确认；审计不记密钥/完整命令；按 4.5 继续观察。
7. **过度验证风险**：按 7.10.3 风险分级/验证轮次上限/时间盒执行；验收达标+证据齐全+无 P0/P1 即停；不为 100% 正确率反复审查/全量重跑；如出现返工/缺陷逃逸再校准验证级别，而不是全局加码。

**实施启动建议（Gate）**：先完成 8.5.1 阶段 0 契约/ownership 冻结 → 派 A/B/C 三个子 Agent 并行 → 8.5.3 整合/验收 → 按阶段 1 MVP 验收标准提交推送。**可以进入实施。**

## 附录：代码位置速查

| 关注点 | 位置 |
|---|---|
| 内置 pi 扩展（工具矩阵/工具实现） | `crates/copie-desktop-harness/assets/copie-subagents.js`（`syncTools`、`subagent`、`swarm`、`subagent_send/status/abort`、`subagent_report`、`swarm_post`） |
| 扩展嵌入/落盘/传参 | `subagents.rs:21` `EXTENSION_SOURCE`、`:99` `ensure_extensions`、`:924` `base_options` |
| 子会话记录与存储 | `subagents.rs:154` `SubagentRecord`、`:340` `SubagentStore`、`:612` `push_pending`、`:624` `take_pending` |
| 子会话派生（cwd/model/父会话） | `subagents.rs:1238` `spawn_child_inner`、`:1421` `start_resume` |
| 单层/上限校验 | `subagents.rs:35-37` 常量、`:499`/`:509` `ensure_spawn_allowed`、`:1186` `validate_root_parent` |
| 控制通道 RPC | `subagents.rs:1134` `handle_rpc`（`spawn/swarm/send/status/abort/report/swarm_post/config`） |
| 子会话回报/投递 | `subagents.rs:1633` `report_to_parent`、`:1911` `deliver_to_parent`、`mod.rs:1244` `agent_settled` 自动报告 |
| 注入/steer | `mod.rs:70` `PiSessionCommand`、`:752` `handle_command`、`:800` `Inject`、`:1477` `inject_to_worker` |
| 会话 worker/回收/pending 消费 | `mod.rs:1605` `session_worker`、`:1552` 回收超时、`:1664` `take_pending` |
| 会话目录/父子解析/元数据映射 | `sessions.rs:40` `SessionMeta`、`:63` `info`、`:123` `list_sessions`、`:283` `parent_session_id_from_header` |
| pi 会话 cwd / `--fork` | pi 文档 `docs/sessions.md`（cwd 永不改变）、`docs/cli.md`（`--fork <path\|id>` 在新目录 fork 新会话）；本仓库 `rpc.rs` `PiSpawnOptions`/`spawn_with` |
| 会话创建 | `mod.rs:424` `spawn_create`、`workspace_pending.rs:38` `open_default_draft`、`workspace.rs:1593` `open_startup_draft` |
| 文件夹选择器（切 Personal 目录复用） | `workspace.rs:220` `OpenFolder`、`:4337` `confirm_folder_picker`、`:8950` `render_folder_picker`、`:9147` `folder-picker-overlay`、`:9337` `folder-picker-open` |
| 侧栏行 hover 动作（pin/close） | `workspace.rs` 约 `:6980-7090`（`sidebar-pin-*` / `sidebar-delete-*` / `sidebar-close-*`）；`workspace_pin.rs` `set_session_pinned` |
| 侧栏分组/角色配色/置顶/排序（v16） | `sidebar_projects.rs`（项目分组/项目名）、`sidebar_swarm.rs:17` `groups`（Personal 无子行；project 为项目组 root；worker 嵌套）、`workspace.rs:10483` `SidebarRow`、`:10581` `sort_sidebar_sessions`、`workspace_pin.rs`；配色/底纹/元数据见 5.5 |
| 回报的 UI 显示 | `panel.rs:3003` `PeerUserMessage` → `receive_live_input` |
| 设置与配置 | `workspace_settings.rs:1024`（Agents 区）、`config.rs:122` `AgentsConfig`、`:454` `set_agents`、`subagents.rs:44` `AgentsConfig` |
| 编排面板（总览参考） | `panel_orchestration.rs` |
| 并行代理方案 | `docs/parallel-agents-research.md` |
| 记忆系统展开设计（调研/存储/检索/注入/隔离/成本/分阶段） | `docs/personal-agent-memory.md` |
| 项目级记忆隔离（独立子树/权限/检索/写入/归档/链接） | `docs/personal-agent-memory.md` 第 4 节（4.1–4.11）；项目记忆默认位置 `~/.copie/memory/projects/<project_id>/`（家目录软件点目录）；独立 `index.json`；阶段 2 `~/.copie/project_links.json` |
| 跨项目共享选项对比与推荐（a 不共享 / b global / c ProjectLink / d 项目组 / e 其他） | `docs/personal-agent-memory.md` 4.4.1（已采纳：默认 a+b、阶段 2 c、阶段 3 d、同仓库合并为一个项目） |
| 跨项目/跨目录执行与记忆访问软边界（规范 vs 灵活） | `docs/personal-agent-memory.md` 4.5（4.5.1–4.5.7）；grant `~/.copie/grants/cross_project.json`、审计 `~/.copie/audit/cross_project.jsonl`、`E_SCOPE_AUTH_REQUIRED`、`request_cross_project_access`/`cross_project_grants`/`cross_project_revoke`；默认 own root、明确授权放行、授权时目标记忆只读、不写对方/不复制；不做硬性物理隔离/死板路径限制 |
| 效率 × 成本总则（净收益公式、可量化预算口径、派发/自己做、何时多花/省、soft/hard、5 条规则与验证）与三份角色提示词 | 本文 6.10（总则/对齐检查/5 条规则）、6.4.10（Personal v4 / 项目总管 v4 / Worker v1 成本与效率规范；静态规则 + 动态 `copie_budget` + Bridge 强制校验）；memory 文档 3.1/3.9 |
| 工程化通向 AGI：意图理解与完整交付（大白话说明、意图分级 L0–L3/默认 L2 完整切片、追问 vs 假设补全、IntentBrief/假设/非目标/纠正回写、任务型 DoD、Personal→项目总管→Worker 衔接、单位 token 完成度等指标、分阶段/风险/5 条建议） | 本文第 7 节（7.0–7.9；§7.3.4 产品方向 vs 技术细节判定；§7.5 含 6.4.10 提示词 v5/v5/v2 要点）；阶段 1 零额外 LLM；指标口径见 7.6 |
| 专业分工/多角色评估/已定默认（11.2 已全部拍板/定稿：侧栏视觉按负责人方案、默认开启、硬规则 10 类、记忆半自动晋升、跨项目软边界 A；12 直连/13 代答记录/16 实现顺序已确认；原第 21 项已定稿） | 本文 7.3.4、11.0–11.4；6.4.1/6.4.3/6.4.6/6.4.10（v5/v5/v2）；Personal 直接回答技术问题，不上报用户 |
| 侧栏与视觉方案（Personal 独立置顶不挂子行；项目总管独立项目组；Agent 创建项目/项目总管/不同功能 worker 配色底纹 pill；与现有 sidebar_projects/sidebar_swarm 分组衔接；元数据 origin/worker_function；测试/截图） | 本文 5.5（5.5.1 配色表 / 5.5.2 实现衔接）、5.9、11.2.1；ProjectRecord.origin、SubagentRecord.worker_function、SessionInfo 透出 |
| 测试与验收真实性 + 最终评估 + 并行实施（v19：单元测试只是基础、功能/E2E/真实行为、anti-test-gaming、验收不只看测试绿、风险分级/验证预算、结果字段/Bridge 校验/审计/指标；7.10；最终评估 11.5；3 个并行子任务/整合验收 8.5；实施成本效率原则） | 本文 7.10（7.10.1–7.10.4）；7.4/7.5/7.6/7.8/7.9；6.11 提示词 v19 版本（common v2/personal v7/project_lead v7/worker_base v4/functions v2）；8.5（8.5.1–8.5.4）；9 风险 33–35；11.4/11.5；附录同步 |
| 角色化系统提示词体系（v18：公共基础段 + 角色基础段 + 任务定制段 + 动态上下文；Personal 意图理解/转译、项目总管管理角色不写代码、Worker 解决问题+证据、可选 reviewer/verifier；模板/变量/预算/拼装/注入/遵循度验证/迭代；6.4.10 合并升级） | 本文 6.11（6.11.1–6.11.10）；提示词资产 `crates/copie-desktop-harness/assets/prompts/` + `manifest.json`；加载/渲染/预算 `pi_backend/prompts.rs`；6.4.10 旧草案保留素材/回退；3.2/3.3/5.6/6.8/6.9/6.10/7.5/7.7/11.3/附录同步 |
| 外部调研（v17：Muse/Alma/Claude Code/Codex/DeepSeek Harness/MiniMax Code；可借鉴/不可借鉴总表含 token 影响；选型背景与效率最高原则；10 条设计调整与不做清单；联网来源/未核实标注） | 本文第 10 节（10.0–10.10）；6.10 v17 强化；7.2 联网补充说明；来源：Bing、Microsoft Store、docs.claude.com、GitHub API（openai/codex、deepseek-ai/deepseek-harness、MiniMax-AI/*、anthropics/claude-code） |
| 项目记忆→全局记忆提炼/晋升/沉淀（点面结合：调研/判定/三档/流程/去重冲突/分级/防污染/反馈/数据结构/预算/分阶段/判断建议） | `docs/personal-agent-memory.md` 第 5 节（5.1–5.12）；候选 `~/.copie/memory/promotion/candidates.json`；playbooks `~/.copie/memory/playbooks/`；推荐默认半自动、自动晋升默认关、MVP 零额外 LLM |
| Muse（缪斯）调研（未核实）与 Alma 多项目视角 | `docs/personal-agent-memory.md` 1.3.1 / 1.4 |
| 助理澄清/代答/上报机制（问题状态机/prompt/卡片/硬规则/记忆写回） | 本文 6.4（6.4.1–6.4.12）；QuestionRecord 存 `~/.copie/questions/<question_id>.json` |
| 新增工具/RPC（助理机制） | `project_clarify`、`ask_user`、`question_answer`；`report` 扩展 `question_id`/`clarify_answer`/`options`/`recommendation` |
| pi 压缩钩子与归档 | pi 文档 `docs/compaction.md`（`session_before_compact` 提供 `preparation.messagesToSummarize`/`turnPrefixMessages`/`firstKeptEntryId`/`tokensBefore`；`session_compact` 事件）、`docs/extensions.md`（`before_agent_start`/`ctx.compact`） |
| Alma 记忆参考（只读） | `~/.config/alma/MEMORY.md`、`USER.md`、`SECURITY.md`、`memory/topics/*.md`、`compaction-archive/`、`threads/*/active-work.md`、`tasks.json`（threadId）、`emotions/context/`、`api-spec.md`（memory 配置）；`people/`、`groups/`、`chats/` 在本机当前安装不存在 |
| copie 状态目录 | `crates/copie-desktop-model/src/platform_dirs.rs`（`~/.copie`；Windows `%LOCALAPPDATA%\copie` 迁移） |
