# Harness 竞争力分析：copie vs Alma vs 主流 Agent（2027-01-02）

> 范围：任务完成度、成本（主要是 token）、效率、并行/多代理、上下文与记忆工程。
> 数据来源分三类：① 本机 copie 真实数据（`~/.copie/usage/`、会话 jsonl）；② 本机 Alma 安装与数据库（`D:\MyApplications\Alma`、`~/.config/alma`、`~/AppData/Roaming/alma/chat_threads.db`）；③ 既有外部调研 `docs/parallel-agents-research.md` 与公开产品机制。未复测的竞品机制只按“公开设计”描述，不当作实测结论。

## 0. 结论摘要

1. **方向已经对了，但“省 token”目前无法被证明。** 三档路由（自己/task_dispatch/项目总管）+ 自做机械护栏 + 共享工作树文件租约是结构性改善；但 copie 的预算表只记录 `input+output+cache_read+cache_write` 的原始总量，没有拆出缓存、模型、单价、每次调用成本，所以既不知道真实花多少钱，也无法验证路由是否省。实测本会话一条回复：`input=1,091, cacheRead=188,672, output=641, totalTokens=190,404`（cache 命中 99.4%，见 `~/.copie/agent/sessions/...01a2d1e6...jsonl`），原始总量把实际计费放大了约一个数量级。
2. **copie 的差异化优势在“可验证的多代理交付 + 共享树并发安全 + 强制预算”，不在提示词长度。** 结构化 IntentBrief/TaskBrief、worker 结果 `test_evidence/test_changes/test_integrity` 校验与审计、角色提示词预算测试与 golden hash、`E_BUDGET` 硬拦截、跨会话 FIFO 文件租约 + 陈旧读拒绝，这些都是 Claude Code / Codex / Alma 没有同时做到的组合。
3. **copie 当前最大的成本短板是 worker 启动的 22k tokens（其中 14.6k 是 skills 列表，`docs/personal-agent-impl-notes-B.md`）**，其次是没有工具输出溢写/旧工具组摘要（Alma 有 `tool-overflow` 与 `tool_group_summaries`，4,509 次廉价模型调用/26.3M tokens），以及没有 Alma 式的压缩归档 + `active-work.md` 结构化交接。
4. **Alma 本机实测最值得抄的 5 件事**：自动选工具/技能（每轮 ~10 工具、~2.9 技能，而非全量注入）；廉价 `toolModel` 做工具摘要；超长工具输出落盘；压缩归档 + 每次压缩重写结构化 `active-work.md`；记忆分层（指针化 `MEMORY.md` + 规则按需读 + 日索引/日志 + SQLite 语义记忆 + 定时 sleep 合并）。Alma 的代价也很明显：每轮动态上下文均值 12.5k 字符（最大 28.5k）、记忆块均值 3.6k 字符，单条助手消息 input 中位数 216k tokens，重度依赖 96% 缓存命中。
5. **“多派子代理”并不自动省钱。** Alma 17 天 545M tokens 里，主记录 355M、辅助 190M；辅助里 `subagent` 仅 7 次就花 139.1M（约 19.9M/次）、`tool` 摘要 4,509 次 26.3M、`turn` 4 次 24.6M。子代理一旦带着大上下文启动并多步循环，成本会远超一次小自做。copie 的 `task_dispatch` 要继续压低 worker 启动与工具/技能暴露，否则“直接 worker 省一层”会被启动成本吃掉。

**如果只做三件事**：① 计费口径 v2（拆 input/output/cacheRead/cacheWrite/reasoning + model + 计价，派生“计费当量”，预算与展示改用它）；② worker 技能/工具渐进披露（22k → ~8k）；③ `context` 钩子里做工具输出落盘 + 旧工具组摘要（确定性优先，廉价模型可选）。做完这三件，近期三档路由的成本收益才第一次**可测、可见、可对比**。

---

## 1. copie 当前的 harness 盘点

| 机制 | 实现/位置 | 现状评价 |
|---|---|---|
| 三档路由：自做 / 直接 worker / 项目总管 | `assets/prompts/roles/personal.md`（硬判据与成本条款）、`subagents.rs:2006 task_dispatch_rpc`、`MAX_DIRECT_WORKERS=4`（与 8 个总管分开计） | 刚落地；减少小任务走三层，明确“主会话实现类会被每轮重放”的成本理由 |
| 自做机械护栏 | `assets/copie-subagents.js:493-525,704` | 单文件 ≤2 次写、第二个文件、改后构建/测试直接 block；比纯提示词可靠 |
| 强制结构化交接 | `project_dispatch` IntentBrief（缺项 `E_INVALID`，`subagents.rs:3628-3639`）；`task_dispatch` TaskBrief；`worker_brief`/`reviewer_brief` 模板与 manifest 必填字段 | 业界少见的硬门槛；避免“一句原话甩给下级” |
| 结果真实性与审计 | `report_to_parent` 校验 `test_evidence/test_changes/test_integrity`，拒绝写入审计；verifier/reviewer 角色段；测试真实性规则在 common 提示词 | 完成度方面的核心资产 |
| 共享工作树并发安全 | `coordination.rs`：`FileTouches`（30 分钟触达 + 通知）、`FileLeases`（FIFO、10s 等待/30s 上限、60s TTL）、陈旧读拒绝；`file_check/file_touch/file_seen/file_lease/file_release` | 调研范围内没有竞品在共享树上做到跨会话写互斥；成本仅几次本地 RPC |
| 提示词资产与预算 | `prompts.rs` 版本/hash/golden 测试；静态预算 personal 1600 / project 1400 / worker 1400-1500 tokens；`docs/personal-agent-impl-notes-B.md` 实测裁剪后 Personal ≈6.3k、Lead ≈7.3k、Worker ≈22k（14.6k 为 skills 列表） | 提示词本身很克制；**运行时注入才是大头** |
| 上下文压缩 | `compact_strategy=summary` 或 `fresh`（零 LLM 确定性交接：last request/latest update/touched files/checkpoint）；`compact_percent` 可调 | 零 LLM fresh 是成本优势；但无压缩归档、无跨压缩结构化工作状态 |
| 记忆 | global/project 分域、topic、置信度/访问/替代历史（superseded）、自动召回 ≤320 tokens、promote/reject/consolidate（0-LLM 可 apply）、只读 doctor、备份/审计、密钥脱敏 | 结构比 Alma 更工程化（版本/权威/审计）；检索以关键词+同义词为主，无向量；无定时后台整理 |
| 预算与模型分层 | `usage.rs` 按日/项目/任务/session/角色累计；项目日预算 soft 80%/hard 100% `E_BUDGET` 拦截派发与新 worker；`task_token_budget`；`personal_model/project_model/worker_model` | 有硬拦截是强项；但计量口径是原始总 token，未区分缓存/输出/模型，预算读数与实际账单偏差大 |
| 调度/唤醒/恢复 | pending 合并补投、background wake 策略、crash recovery、LAN 移动端 | 基础扎实；无 cron/routines、无外部消息路由 |
| 并行隔离 | 手动 sidebar worktrees 已有基础；默认共享树靠租约 | 缺大任务的自动 worktree + 合并门 |

## 2. 本机实测数据

### 2.1 copie（单日样本 `~/.copie/usage/20819.json`，2027-01-02 UTC 日）

- 当日 total_tokens = **117,574,596**（7 个会话）。
- 按角色：`root` 98,275,256（83.6%）；`worker` 19,299,340（16.4%）。
  - Personal 主会话 `01a2d1e6`：38,567,016（32.8%）；
  - 两个子代理 `01a2d1ec` + `01a2d1fe`：19.3M（正是 /clear 修复与复核）；
  - 另外 3 个会话（`01a2cc87` 8.4M、`01a2d214` 22.4M、`01a2d21d` 25.4M）在 `by_role.root` 下。
- 单条消息的会话 jsonl `message.usage` 实际字段：`input / output / cacheRead / cacheWrite / reasoning / totalTokens / cost`。抽样本会话最近一条助手消息：`input=1091, cacheRead=188672, cacheWrite=0, output=641, reasoning=1, totalTokens=190404`，缓存命中 **99.4%**。
- 写入计量时被压成一个数：`pi_backend/mod.rs:2195-2221` 用 `sessions::usage_counters` 拆出四项后，仅把 `input + output + cache_read + cache_write` 传给 `subagents::record_token_usage`（`subagents.rs:3112-3125`），`usage.rs` 的 `DayUsage` 只有 `total_tokens` 与按 project/task/session/role 的同一总量。→ 账单不可复原。
- 系统中 117.6M 是“原始上下文吞吐”，不等于账单：按 99% 缓存、缓存读通常按输入价 10%～25% 计，实际计费当量可能是 ~20-40M token 等价量级（具体看 provider 折扣）。

### 2.2 Alma（本机安装 2026-12-24 版，数据库 `~/AppData/Roaming/alma/chat_threads.db`）

- 数据窗口 2026-12-12 ~ 2026-12-29（17 天）：`usage_records` 498 条 → 总 **545,214,961** tokens；input 542,003,864、output 3,211,097（**input:output ≈ 169:1**）、cached_input 518,848,157（**缓存命中 95.7%**）、reasoning 759,131。非缓存 input 仅 23.16M（4.3%）。
- 辅助调用 `aux_usage_records` 4,520 条，按用途：
  - `tool` 4,509 条 / 26.29M tokens（平均 5.8k/次，绝大多数跑在廉价/免费模型，如 `magpie:auto/hy4flash-free` 3,296 条、12.1M）；
  - `subagent` 7 条 / **139.12M**（~19.9M/次）；
  - `turn` 4 条 / 24.65M。
- 会话与消息：111 个 thread、1,549 条消息；600 条带 metadata 的消息中，182 条有工具统计：`autoSelectedTools` 平均 10.3（最大 24）、`loadedTools` 平均 16.2；`autoSelectedSkills` 平均 2.94（最大 4，来自 52 个 bundled + 69 个已存 skill，用户还手工精简到 45 enabled，见 `~/.config/alma/skill-pruning-2026-12-15.md`）。
- 每条助手消息的 input 中位数 **216,060**、均值 243,223；内嵌 usage 的缓存比 79.7%（部分 provider 未报缓存）。
- 上下文注入：581 条 `turn_contexts`，`memory` 块平均 3,583 字符、`dynamic` 块平均 **12,546 字符**（最大 28,477）。dynamic 里包含日期/环境提醒、Emotion System、`MEMORY.md` 全文（1.7KB）、今日/昨日笔记、thread id、time-clue 候选等；记忆块为空（由 dynamic 承载）。
- 记忆与整理：`memories` 127 条（metadata 含 `importance/accessCount/durability/originAnchors/source/tags`）；`memory_archive` 50；`memory_sleep_runs` 15 次（定时，去重/过期/相似/LLM 合并，输入输出 token 很小）；`thread_briefs` 72 条（JSON：topic/goal/objects/conclusions，带 content_hash/material_len/user_turns）；`tool_group_summaries` 269 条（多语言一句话摘要）；`agent_op_traces` 796 条 / steps 22,157。
- 多代理数据结构：`agent_missions` 7、`agent_runs` 5、`agent_handoffs` 5、`mission_sprints` 0、`sprint_contracts` 0、`sprint_evaluations` 0 → 调度/评估 schema 存在但实际几乎未用；实际使用的是 `tasks.json` 的后台 run（如 `maxSteps: 300`、`parentToolCallId`、`workspacePath`、`agentProfileId`）。
- Agent 配置：`chat.autoCompact={enabled:true, keepRecentMessages:3, threshold:80}`；`toolModel.model=magpie:auto/deepseek-v4.1-flash`；`reasoning_effort` medium 97 / high 14；`context-limits.json` 按 provider:model 记录动态探测的可用上下文上限（如 465,450 / 1,048,585 等）；`tool_approval_grants` 50 条按 `thread+命令前缀/all` 记忆授权。

> 注意：两家工作量、模型、provider 缓存策略、统计口径（copie `totalTokens` 含缓存；Alma `input_tokens` 含缓存）不同，数字不能直接当胜负；可比的是**结构与比例**（缓存依赖、子代理/辅助开销占比、固定提示大小、每轮注入量）。

## 3. Alma 架构拆解（本机实证）

**形态**：Electron 桌面 + WASM 前端（`resources/web/*.wasm.gz`，41MB）+ bun 打包 CLI/服务端（`resources/cli/alma`，810KB Node 脚本，REST `localhost:23001`）；数据落 SQLite `chat_threads.db` + `~/.config/alma` 文件系统；工具是 CLI 一等公民（`alma personal/herdr/lead/memory/tasks/plan/...`），外加 Read/Edit/Write/Bash/BashOutput/KillShell/Skill/ToolSearch/Task/run_script/widget 等内置工具。

**设计支柱与可借鉴点**：

1. **主对话保持轻，重活外派**（`bundled-skills/personal-agent`）：主会话持有进度与结论；`alma personal dispatch` 起带独立模型/effort 的后台工作 thread，完成/阻塞/等用户批准以卡片回报，可 `send/stop`，支持每日预算与动作规则（每类动作 allow/ask/never；后台不能改规则或自批）。编码任务默认不与主会话混做：交给 herdr 里的 Claude Code / Codex / pi / agy（`herdr` skill），`alma lead` 可跨本机/远程/不同 agent 起线程，`--isolated` 做无记忆无画像的盲评/红队。`alma lead handoff` 带摘要切换 agent。
2. **渐进披露（工具+技能）**：每轮只按需选工具（~10 个）与技能（~2.9 个），而不是全量灌入；`__auto__` 默认自动选择；`ToolSearch`/`Skill` 做懒加载；同轮 metadata 记录 `autoSelectedTools/Skills` 与 `loadedTools`。配套用户侧 skill 修剪文档（45 enabled / 66 disabled）。
3. **上下文减负三件套**：
   - `tool-overflow/*.txt`：超长工具输出落盘（观察样本为 Bash 命令/输出）；
   - `tool_group_summaries`：把已完成的工具调用组压成一句话多语言摘要（269 条），由廉价 `toolModel` 生成（4,509 次/26.3M，平均 5.8k/次，多为廉价模型）；
   - 压缩归档 + 主动工作状态：每次压缩把被折叠消息原文完整写入 `compaction-archive/<thread>/NNNN-<ts>.md`（可按 id/路径/错误 grep 或 Read），同时重写 thread 的 `active-work.md`（`Original request / Done / In progress / Not done (priority order) / Promised, not yet delivered / Waiting on / Hard facts / First next action`），下一个上下文"先读它"。
4. **记忆分层**：`MEMORY.md` 只放每次必知的结论+指针；细节放 `rules/` 按需 Read；`memory/YYYY-MM-DD.md` 只是 ≤2KB 索引，细节进 `journal/YYYY-MM-DD.md`；SQLite `memories` 带重要性/访问次数/持久度/originAnchors，配 embedding 检索（`maxRetrievedMemories: 3`）；`memory_sleep_runs` 定时整理（精确去重/过期/孤儿/相似/LLM 合并），每轮可选抽取记忆（600 条样本中 198 条有 `memoryExtracted`）与技能提炼（`extractedSkill` 35）。
5. **线程摘要**：`thread_briefs` 持久化结构化 JSON（topic/goal/objects/conclusions + content_hash/material_len/user_turns），用于续聊/检索/回放而不必重读全 thread。
6. **工作区/隔离**：`workspaces` 表带 `is_worktree/auto_worktree/worktree_branch/parent_workspace_id/remote_host_id/additional_paths`；herdr 一个项目一个 workspace、其下多 chat tab（不同 agent），跨电脑 `--computer`；`board` 做多任务看板；`plan-weave` 文件化 DAG 计划（claim→execute→submit + review gate + 返工）与 `agent_missions/mission_sprints/sprint_contracts/sprint_evaluations` 数据库表（合同→评估→通过/返工）。
7. **权限/安全**：动作规则 allow/ask/never、后台不得自批；按 thread+命令前缀持久化的 `tool_approval_grants`；`security.autoApproveToolRequests`；受限 secrets 表加密存储；MCP 支持；team 频道只起草不代发。
8. **个人助理生态**：routines/cron、外部消息（邮件/Telegram/桌面通知/`personal inbound`）分诊→忽略/通知/新 thread/续 thread；bots 与 rooms；团队频道（多人 Alma）；移动端；Emotion/个人画像；TTS/computer-use/lark 等。

**Alma 的代价/弱点（实测/结构）**：

- 每轮固定注入很重：dynamic 12.5k 字符 + memory 3.6k 字符；单条助手消息 input 中位数 216k tokens。缓存 96% 时便宜，一旦前缀/时间/笔记变化导致缓存失效，成本陡增。
- 上下文/辅助调用高度依赖模型调用：工具摘要 4,509 次、turn 摘要 4 次、每轮记忆/技能抽取；主模型之外有 stable 但可观的 aux 账单。
- 子代理/后台运行 token 集中度极高（7 次 139M）；由于每个 run 共享全量动态上下文，外派并不天然便宜。
- 编码执行外包给 Claude Code/Codex/pi（herdr）——省自研，但 harness 控制力（预算、证据 schema、边界）在别人手里。
- mission/sprint/contract/evaluation 这套"严格验收"schema 在本机 0 使用，说明靠 schema ≠ 自动落地；copie 的强项（机器校验 report 字段）恰好补这一点。
- 没有跨会话共享树的写互斥（要么共享、要么靠 worktree/herdr 隔离）；团队/多人是另一种协作而非代码并发。

## 4. 与主流 Agent 的 harness 对比

> 竞品部分基于公开机制/既有调研（`docs/parallel-agents-research.md` 已抓取 Claude Code、Zed、Copilot Coding Agent、Devin、OpenHands、jcode、pi 官方文档），未对未公开实现做臆测。

| 维度 | copie | Alma | Claude Code | Codex (OpenAI) | Cursor / Devin / OpenHands（概要） |
|---|---|---|---|---|---|
| 指令/角色体系 | 版本化 prompt 资产 + 三角色 + 强制 IntentBrief/TaskBrief + 测试固化预算与 hash | 单主对话 + 52 skills + claude-code 式 rules/CLAUDE 风格 MEMORY.md | CLAUDE.md 层级 + skills + subagents + hooks + slash/plugins | AGENTS.md + 内置 apply_patch/plan/sandbox/approval | .cursor/rules + codebase index；Devin playbooks/knowledge；OpenHands microagents/事件流 |
| 渐进披露 | 弱（角色提示词小，但 worker 全量 skills 14.6k tokens；工具按角色粗筛） | 强：每轮自动选 ~10 工具/~2.9 技能，Skill/ToolSearch 懒加载 | 较成熟（skills 按需、subagent 隔离上下文） | 工具少而精（apply_patch 省 token），无庞大技能目录 | Cursor 检索增强；OpenHands condenser；Devin 预置工具集 |
| 上下文压缩 | summary / fresh 零 LLM；无归档、无 active-work 文件、无工具输出摘要 | 归档 + active-work.md + 工具组摘要 + 廉价 aux 模型 + 80% 阈值 | auto-compact/microcompact + /compact（模型摘要） | 自动压缩 + 续接摘要 | OpenHands condenser；Devin 上下文管理；Cursor 摘要 |
| 记忆 | 强结构化：分域/置信/版本/召回/晋升/审计/脱敏，但关键词检索、无定时整理 | 强产品化：指针 MEMORY.md + 规则按需 + 日索引/日志 + SQLite 语义检索 + 定时 sleep 合并 + 每轮抽取 | CLAUDE.md + 自动记忆（文件式） | AGENTS.md（无独立记忆系统） | Cursor Memories；Devin Knowledge；OpenHands memory |
| 多代理/并行 | Personal→直属 worker→Project Lead + 机器护栏 + 文件租约（唯一共享树写互斥）+ 预算硬拦 | personal dispatch 后台 thread + herdr 跨 agent/跨机 lead + isolated 盲评 + board/plan-weave；无共享树写互斥 | agent teams + subagent + worktree + 跨会话消息；官方建议避免文件冲突 | cloud 任务在隔离容器并行；本地单会话 + 审批/沙箱 | Cursor 后台/云端 agent + worktree；Devin 并行 session；OpenHands 运行时隔离 |
| 隔离/安全 | 角色工具矩阵 + 授权/审计 + 文件租约；未见 OS 级沙箱 | 动作规则 allow/ask/never + 授权记忆 + secrets 加密 + worktree/远程机 | permission modes + hooks + sandbox | OS 沙箱（Seatbelt/Landlock）+ 审批策略最明确 | Devin/OpenHands VM/容器沙箱；Cursor 云 VM |
| 完成度/验收 | **强**：结果字段机器校验 + test_integrity 审计 + verifier/reviewer 角色 + 验收标准强制 | 验证规则文件/skill + isolated 盲评；mission 评估 schema 未用；结果靠提示词 | 靠提示词 + hooks/CI，用户自建验收 | 靠模型/测试 + `/review`，无强制证据 schema | Devin 自评/playbook；OpenHands 基准驱动（SWE-bench） |
| 成本可见性/控制 | 有日/任务硬预算（E_BUDGET），但计量口径粗（仅原始 total）；有 per-message 明细却未入库 | 每请求 input/output/cached/reasoning + 模型/thread/日期 + aux 分类；预算/花费对用户可见；廉价 toolModel | 用量/限额展示、缓存；无本地细粒度成本库 | 订阅/用量限额 | Devin ACU 计量；OpenHands 自管 |
| 自动化/生态 | LAN 移动端、语音输入、崩溃恢复、worktrees（手动）、记忆工具 | cron/routines、外部消息分诊、bots/团队/移动端、computer-use、TTS、herdr | hooks/plugins/MCP/IDE/headless；生态最成熟 | 云任务、MCP、GitHub 集成 | Cursor 生态/云；Devin Slack；OpenHands 开源平台 |
| 模型自由度 | pi 运行时多供应商 + 3 层模型绑定；支持本地/兼容 API | 多 provider（含 magpie 动态测上下文上限）+ 每 job/线程 model/effort | 仅 Anthropic（Bedrock/Vertex） | 仅 OpenAI | Cursor/Devin 托管模型；OpenHands 多模型 |

**逐家要点（对 copie 的启示）**：

- **Claude Code**：生态与 hooks 最完整，skills/subagent 隔离上下文、agent teams 的“避免文件冲突”是提示层约定（没有共享树写锁）；强在分发与工作流，弱在封闭与预算透明度。copie 的直接 worker 对应其 subagent，但 copie 多出“机器校验结果证据 + 文件租约 + 跨层预算”。
- **Codex**：`apply_patch` 结构化补丁 + OS 沙箱/审批 + 隔离云端任务；工具集克制所以单步 token 低。copie 可以借鉴 `apply_patch` 类低 token 写工具与“云/隔离任务”思路，但 copie 的本地共享树多会话是它没覆盖的场景。
- **Cursor / Devin / OpenHands**：分别代表 IDE 检索/云 VM 隔离/事件流+condenser 开源架构；Devin 的 ACU 成本模型提醒我们“按可计费当量结算”才可管理；OpenHands 的 event log 与 condense 值得在 copie 的持久化/压缩上对照。
- **Manus（个人 agent 参考）**：公开的上下文工程原则与本机 Alma 高度一致：KV-cache 命中率是 agent 成本第一指标、上下文 append-only、稳定前缀、文件系统当外置记忆、用 todo/复述维持注意力、工具按需 mask 而非删定义。
- **jcode / pi**：copie 的运行时是 pi（hook 扩展能力强），jcode 的 `file_lock.rs` 是进程内文件写串行、跨会话只做通知——copie 进一步做成跨会话 FIFO 短租约 + 陈旧读拒绝，是明确的领先点。
- **Alma**：个人助理完成度与上下文/记忆产品化最好的是 Alma：主对话轻、后台派发、跨 agent/跨机编排、每轮自适应选技能工具、廉价 aux 模型、落盘归档、定时记忆整理、盲评隔离。它的问题是每轮重注入多、外派依赖外部 agent、验收靠提示词/schema 未落地。copie 应该“学其上下文/记忆/渐进披露 + 盲评，保留并扩大自己在强制证据链、共享树并发、预算硬约束上的优势”。

## 5. 近期改动是否真的改善？（评估）

| 改动 | 完成度 | 成本/token | 证据与前提 |
|---|---|---|---|
| 三档路由 + `task_dispatch` 直派 worker | 中等偏正：中等任务减少 Project Lead 这一层（省 7.3k 启动 + 规划/验收回合），但直派 worker 无独立验收层，靠 Personal 轻验收；需 `verifier` 补强 | 方向正确但**收益被 worker 22k 固定启动吃掉**：当前 worker 启动 22k（14.6k skills），个人自做一次中等实现虽然污染主会话，但每次仅增量；只有把 worker 压到 ~8k，直派才在多数中等任务上严格更便宜 | `docs/personal-agent-impl-notes-B.md`；`task_dispatch` 强制 brief/cwd 防“大而全”上下文 |
| 自做机械护栏（1 文件/2 次写/改后不跑构建测试） | 正：阻止“看起来小”的多文件实现流入主会话，明确可预期 | 降低主会话长期记忆污染（主会话 38.5M/日 占 32.8%，且每条消息都重放） | `copie-subagents.js:493-525`；本会话 41 条消息即 2.56MB jsonl |
| 文件租约 FIFO + 陈旧读 | 正：共享树写互斥 + 避免基于旧读覆盖 | 成本极小（本地 RPC，毫秒级）；仅 `edit/write` 覆盖，bash 写入仍靠通知 | `coordination.rs` + subagents RPC |
| 预算体系 | 有硬拦截是优势，但**计量口径失真**：把 cached 当全价计入总量，没有模型/输出/缓存维度，无法指导路由与模型选择 | 需先修计量（P0）；当前 117.6M 里 83.6% 是长活主会话、其中 99% 级缓存命中，按 raw total 管预算会过早触发 hard、同时看不到真正贵的输出/非缓存输入 | `mod.rs:2195-2221`、`usage.rs` |
| 提示词预算/golden | 正：防提示词膨胀；copie 自身体系（6.3k/7.3k）比 Alma 每轮 12.5k 字符动态+3.6k 记忆更克制 | 真正大头在 worker skills 列表与工具输出增长，不在角色提示词 | `prompts.rs` 预算测试 |
| 记忆系统 | 完成度结构性领先（版本/置信/审计/分域/晋升），但比 Alma 少语义向量检索、每轮自动抽取、定时整合 | 零 LLM 设计省成本；可选向量/LLM 整理应默认关 | `docs/personal-agent-memory.md`、`memory_*.rs` |

**判断**：机制上已经把“该派谁”的大方向纠偏，并补上了共享树最大的正确性漏洞；但从 token 成本看，当前处于“潜在改善但未兑现、也未测出”的状态。兑现需要把 worker 固定成本降下来 + 把计费口径做实 + 把工具输出/压缩交接优化。否则“直接 worker 省一层”可能反而更贵。

## 6. 路线图（按 token 收益/完成度收益排序）

### P0（先做，直接决定成本可测与下降）

1. **计费口径 v2（Cost Meter v2）**
   - 在 `pi_backend/mod.rs:2195` 已经拿到 `(input, output, cache_read, cache_write)`，并可从 message 取 `model/provider/reasoning/cost`；改 `usage.rs` 存 `input_tokens/output_tokens/cache_read/cache_write/reasoning_tokens/cost_total` 分模型/角色/任务聚合，派生 **billable_equivalent**（可配缓存折扣，如 cache_read=0.1×input；cache_write=1.25×input；输出=输出价），保留 raw total 兼容旧数据。
   - `budget_state` 增加可选 metric（raw / billable）；`copie_budget` 行展示 raw、billable、缓存命中率、按任务/项目花费；`usage` 保留每 message 或采样保真。
   - 验收：用真实会话 jsonl 的 usage 回放，对拍本会话 190,404 raw → ~20k 当量；旧测试更新；新增聚合/缓存比测试。
2. **Worker 启动瘦身（渐进披露）**
   - 给 `worker_function` 定义 skills 白名单（dev: 2–4 个编码相关；verify/review/research/docs/general: 0–2 个），`before_agent_start` 将 `skills` 裁到白名单（当前仅 personal/project 置空，worker 全量 14.6k tokens）。
   - 工具按 worker_function 精简 schema（verify/review/research 不需 edit/write/bash_task 等；保留只读+shell 验证工具）；或提供 `skill_catalog`（仅名称+一句话）按需 `read` 完整 SKILL.md。
   - 验收：`estimate_tokens(worker static)` 从 ≈22k 降到 ≤9k；worker 启动后首条 usage 记录 input 下降；`extension_headless_roundtrip` 场景加断言。
3. **上下文维护钩子（工具输出溢写 + 旧工具组摘要）**
   - 利用现有 `pi.on("context")`（`copie-subagents.js:590`，现在只裁图片）：把 >阈值（如 8k 字符）工具结果写入 `~/.copie/tool-overflow/<session>/<id>.txt`，上下文里替换为“路径 + 首尾 X 字符 + 行数/大小”，模型需要时用 read/grep 回读；
   - 旧于最近 N 轮的工具调用组用确定性摘要（命令+退出码+前几行/后几行）替换；可选 `aux_model`（默认关闭/廉价模型）生成一句话摘要，记录到 `aux_usage` 分类，避免用主模型上下文做压缩；
   - 验收：长任务（≥50 步）session jsonl 长度与 compaction 次数下降；context 估算 token 降幅记录；headless 场景覆盖溢写/回读。

**P0 实施状态**：① Cost Meter v2、② Worker 启动瘦身（任务角色 overlay + skills 白名单过滤 + 渐进披露）、③ `context` 钩子工具输出溢写与旧工具组确定性摘要（含落盘指针）均已在 copie 实现并通过 `cargo test -p copie-desktop-harness --lib` 与 17 个扩展 headless 场景；未实现的可选项：`usage` 的 per-message 采样保真、旧工具组摘要的廉价辅助模型版本（默认保持零 LLM）。

### P1（完成度与连续性）

4. **压缩归档 + `active-work.md`**：`fresh`/`summary` 压缩时把被折叠的消息区间记录成指针（jsonl 行号/消息 id，不重复存），同时把结构化工作状态写入 `<session>/active-work.md`：Original request / Done / In progress / Not done（按优先级）/ Promised, not yet delivered / Waiting on / Hard facts / First next action；压缩后的首条注入提示“先读 active-work.md”。验收：续跑 24h 以上任务时不再重复探索已完成项；对照压缩后首轮 token 与重复读取次数。
5. **会话简报（thread brief）**：为每个会话持久化 JSON brief（topic/goal/objects/conclusions/content_hash/material_len），用确定性规则或廉价模型更新；`task_dispatch`/`project_dispatch` 的 IntentBrief 草稿可从 brief 取 refs/context，减少重复读与重述。验收：派发 brief 生成耗时/tokens 下降、首轮验收通过率提升。
6. **盲验模式（isolated verifier）**：给 verifier/reviewer 增加 `isolated`：只收 TaskBrief/ReviewerBrief + diff refs + 测试命令，不注入项目记忆、并行状态、父会话历史（对标 Alma `--isolated` 与 Claude Code 子代理隔离）；中高风险任务或 `acceptance_criteria` 含安全/核心路径时由 `task_dispatch` 自动追加 independent verification 字段并落审计。验收：返工率与漏检率（用缺陷注入案例集）。
7. **可选语义记忆 + 定时整合**：现有 `memory_consolidate` 已可零 LLM apply；增加可选 embedding 检索（本地/供应商可配，默认关）、origin anchors（thread/message）、每日 idle 定时 consolidate（去重/过期/相似合并；默认零 LLM，开启 LLM 时计入 aux 预算）。

### P2（规模化与评测）

8. **自动 worktree 大任务**：Project Lead/大 `task_dispatch` 可选 `worktree=true`（复用已有 sidebar_worktrees），共享树继续用租约兜底；合并门 = 验收证据 + 差异审查。
9. **评测基准（必须做，否则无法证明“超越”）**：
   - 固定任务集（8–12 个）：① 提问/查证；② 单文件微改；③ 单文件 bugfix 要跑测试；④ 多文件功能；⑤ 需求含糊需澄清；⑥ 任务中途改需求；⑦ 长任务跨压缩；⑧ 高风险安全改动（要盲验）；⑨ 双会话并发改同一文件；⑩ 研究/文档类派发；⑪ 失败/重试恢复。
   - 每个跑 3 次，记录：验收通过率（真实测试+人工抽查）、**每成功任务计费当量**、raw 吞吐、cache 命中率、worker 启动 input、首轮通过率、返工轮数、墙钟时间、主会话上下文增量、压缩次数/恢复损失。
   - 先做 copie 前后对比（A/B：旧提示词 vs 三档路由；租约开/关），再与 Claude Code / Codex / Alma（本机）同任务对齐模型后对比。作为 CI/文档基线，每次 harness 改动跑一次。
10. **个人助理扩展（对标 Alma 生态，低优先）**：routines/cron、外部消息分诊（webhook/邮件/通知）、任务看板；copie 已有 LAN/语音/记忆，补齐后可形成“桌面 + 手机 + 定时 + 派发”闭环。

## 7. 优势定位（拿什么去“超越”）

不要与 Claude Code/Codex 比生态与模型，也不要与 Alma 比个人生活助理功能；copie 的可防守优势应是：**一个可验证、可计费、并发安全的本地多代理交付系统**。

1. **机器强制的质量契约**：IntentBrief/TaskBrief 必填 + 结果证据字段校验 + test_integrity 审计 + 盲验/复核 + 验收驱动汇总（竞品多为提示词约定或依赖用户自建 CI）。
2. **共享工作树的并发正确性**：跨会话 FIFO 文件租约 + 陈旧读拒绝 + 通知（竞品要么靠 worktree 隔离、要么只给“避免冲突”的建议）。
3. **透明的成本与路由经济学**：细化到模型/缓存/输出/角色/任务的计费当量 + 预算硬拦 + 按三层模型绑价 + 三档路由（自做/直派 worker/项目总管 + 机械护栏）。做完 P0 后，copie 可以回答“这个任务为什么自做/直派/派总管、花了多少钱、比派出去省多少”，竞品目前都没有在本地产品里这么闭环。
4. **上下文维护可组合**：小静态提示 + 动态限额 + 压缩归档/active-work + 工具输出落盘/摘要 + 渐进技能 —— 目标是在同模型下，把每成功任务的计费当量做到比 Claude Code/Codex/Alma 更低，而不是追求上下文更大。

**三个可对外承诺的指标**：① 每验收通过任务的计费当量最低（同模型、同任务集）；② 完成度证据可审计（失败有状态、无“测试绿=完成”）；③ 多会话同时改同一项目零丢失、零覆盖。

## 8. 复现命令（只读）

```bash
# copie 当日用量
cat ~/.copie/usage/20819.json
# copie 会话内单条 usage（含 cache/cost）
python - <<'EOF'
import glob, json, os
f = glob.glob(os.path.expanduser('~/.copie/agent/sessions/*01a2d1e6*.jsonl'))[0]
for line in open(f, encoding='utf-8'):
    o = json.loads(line); u = o.get('message', {}).get('usage')
    if u: print(u)
EOF

# Alma 用量/技能/记忆统计（SQLite 只读）
python - <<'EOF'
import sqlite3, os
con = sqlite3.connect(os.path.expanduser('~/AppData/Roaming/alma/chat_threads.db'))
c = con.cursor()
print(c.execute("select count(*), sum(input_tokens), sum(output_tokens), sum(cached_input_tokens), sum(total_tokens) from usage_records").fetchone())
print(c.execute("select purpose, count(*), sum(total_tokens) from aux_usage_records group by purpose").fetchall())
print(c.execute("select count(*) from memories").fetchone(), c.execute("select count(*) from memory_sleep_runs").fetchone(), c.execute("select count(*) from tool_group_summaries").fetchone())
EOF
# Alma 配置与技能
ls ~/.config/alma ~/.config/alma/rules /d/MyApplications/Alma/alma-server/resources/bundled-skills
```
