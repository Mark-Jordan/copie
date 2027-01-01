# Personal Agent 记忆系统设计（copie）

状态：调研 + 方案 v6（项目级记忆隔离见第 4 节；跨项目执行软边界见 4.5（v5 修订有效期）；项目记忆 → 全局记忆提炼/晋升见第 5 节；**v6：明确「效率 × 成本」总则并统一记忆注入/检索/压缩/晋升预算口径，见 3.1/3.9 与主文档 6.10**），待产品负责人确认后进入实现。只写文档，未改代码、未提交。

关联文档：

- `docs/personal-agent-design.md`：Personal Agent 总体架构、通信模型、上下文压缩、成本约束（本文细化其 5.10/5.11）。
- `docs/parallel-agents-research.md`：多代理并行防冲突（与本方案共用项目根/注册表）。

调研来源：

- 本机 Alma（只读查看 `C:\Users\Administrator\.config\alma\`）：`MEMORY.md`、`USER.md`、`SECURITY.md`、`memory/YYYY-MM-DD.md`、`memory/topics/*.md`、`compaction-archive/`、`threads/<id>/active-work.md`、`tasks/`、`tasks.json`、`emotions/context/`、`api-spec.md`（`memory` 配置）。
- Muse（缪斯）：**网络不可用，未能在线核实**；见 1.4（基于已有知识的推断性分析与待核实清单，不冒充其具体实现）。
- 本机 pi 文档（`@earendil-works/pi-coding-agent/docs`：`compaction.md`、`extensions.md`、`configuration.md`、`skills.md`、`sessions.md`）。
- 业界：**网络不可用**（`curl https://duckduckgo.com` 6s 超时），基于已有知识并标注未在线核实。

---

## 0. 结论摘要

推荐方案：**文件式分层记忆（Markdown 为事实来源）+ 轻量机器索引 + 渐进式披露 + 与 pi 压缩/归档联动**。借鉴 Alma 的「薄核心 + 主题档案 + 每日笔记 + compaction-archive + active-work 台账」、MemGPT/Letta 的 core/archival 分层、Claude Code/Codex 的层级规则文件；针对 copie 的多 Agent（Personal / 项目总管 / worker）、切目录保留旧会话、强制自动压缩、token 硬约束做改造。

四层（详见 3.3）：

| 层 | 内容 | 位置 | 注入 |
|---|---|---|---|
| L0 工作记忆 | pi 会话当前分支 + 压缩摘要 + `active-work.md` 台账 | pi session JSONL + `~/.copie/memory/sessions/<id>/`（Personal）或 `~/.copie/memory/projects/<project_id>/sessions/<id>/`（项目总管） | 会话内；压缩后由 pi 摘要承载 |
| L1 核心长期 | 用户偏好（`USER.md`）、跨项目规则/长期决定/项目索引（`MEMORY.md`） | `~/.copie/memory/MEMORY.md`、`USER.md` | **每回合常驻注入** Personal（合计 ≤ 2.3k tokens） |
| L2 主题档案 | 按项目/领域的明细（架构、决策、接口、教训） | `~/.copie/memory/topics/*.md`、`projects/<project_id>/topics/*.md` | **不自动注入**；`memory_search`/`memory_read` 按需读（单次 ≤ 1.5k tokens） |
| L3 日志与归档 | 每日笔记、压缩摘要、压缩原文归档、索引 | `daily/`、`sessions/<id>/summary.md`、`compaction-archive/`、`index.json`（global 与每个项目各自独立） | 默认不注入；按需检索/读取 |

关键决策：

1. **存储形态**：Markdown 文件为事实来源（人类可读可改、可 grep、可备份）；`index.json` 只是 Bridge 维护的检索缓存，可随时从 Markdown 重建；**不用数据库、不默认用 embedding**（本地 BM25/关键词，零额外 token/网络）。
2. **多 Agent 隔离**：`scope` 分 `global` / `project:<id>` / `session:<id>`。Personal 读写 global、可检索 project；项目总管读写自己的 project、只注入项目记忆 + 全局用户偏好子集；**worker 不注入长期记忆、不可写**（只带任务 brief）。**记忆默认拒绝跨项目读写**：项目 A 记忆不注入项目 B、默认不可被 B 检索；存储分桶（`projects/<project_id>/` 独立子树）+ Bridge 逻辑校验双保险（见 3.7 与第 4 节）。**但执行/文件访问是软边界（4.5）**：项目总管默认在自己项目根内工作，**有明确指令（Personal dispatch 声明 / 用户直接指令 / 用户确认）时可跨到其他项目目录执行**，放行需记录审计；被授权跨项目执行时可**只读**目标项目相关记忆（grant 限定），不写对方项目记忆、不把对方记忆复制进自己项目；跨项目结论由 Personal 汇总/转发。**规范与灵活平衡**：不做硬性物理隔离/死板路径限制，也不完全放开（默认拒绝 + 显式授权放行 + 可追溯审计 + 可撤销/过期）。
3. **注入预算硬上限**：Personal 每回合记忆注入 ≤ 3.5k tokens（目标 ~2.5k：core 1.5k + USER 0.8k + 台账指针 0.5k + 自动召回 0.8k + 索引提示 0.2k，按优先级裁剪）；项目总管 ≤ 1.8k；worker 0。
4. **压缩与记忆联动**：Personal **强制启用**自动压缩（默认 80%，推荐 75%）；`session_before_compact` 把折叠掉的原文写入 `compaction-archive/`（Alma 风格，可 grep/read，零额外 LLM）；`session_compact` 把摘要写成 `active-work.md` + 索引条目（复用摘要，零额外 LLM）；下一回合重新注入 core/USER/台账指针 + 项目注册表，所以压缩不丢长期事实。
5. **写入**：显式工具 `memory_save/update/forget/search/read`（经 Bridge control RPC，Bridge 单写者、原子写、文件锁）；自动捕获只复用压缩摘要与归档，不额外调用模型；整理/合并可选且预算封顶（默认关）。
6. **成本**：记忆读写不额外烧 token（除工具调用本身与可选整理）；检索本地；归档/摘要零 LLM；每回合注入与召回都有硬上限；超限截断并降级。
7. **分阶段**：MVP = L1 core/USER + 强制压缩 + 归档/摘要 + `memory_save/search/read` + 项目记忆独立子树与索引；阶段 2 = 自动召回 + topics/BM25 + daily 笔记 + active-work 模板 + 设置页/整理 + 受控跨项目只读链接；阶段 3 = embedding/语义检索、跨项目共享契约/镜像、保留策略。
8. **项目级记忆独立隔离（v2，见第 4 节）**：每个项目一棵独立记忆子树 `~/.copie/memory/projects/<project_id>/`（`MEMORY.md`、`topics/`、`daily/`、`sessions/`、`archive/`、`index.json`）；`project_id` 来自项目注册表并与 canonical root 唯一映射；默认拒绝跨项目读写（Personal 可显式检索，项目总管只能读写自己的项目 + 只读全局用户偏好子集，worker 无）；**跨项目共享推荐（见 4.4.1）**：默认 a+b（项目隔离 + global 只读共享用户偏好/规范，跨项目结论由 Personal 转发并写入目标项目）；明确依赖阶段 2 升 c（`ProjectLink` 只读共享）；3+ 强关联项目/产品线阶段 3 再考虑 d（项目组共享工作区）；同一仓库直接合并为一个项目。项目归档只读、删除需确认且 `project_id` 不复用；检索按 scope 分桶加载 + Bridge 强制校验。
9. **项目记忆 → 全局记忆的提炼/晋升（v3，见第 5 节）**：点面结合——项目记忆持续产生，好经验/偏好经「候选 → 确认 → 写入全局」沉淀；四类沉淀（偏好/规则/经验教训/模式 playbook）；**默认半自动**（项目总管只写项目 + 标记 `promote_hint`，Bridge 自动生成候选；Personal 汇总审阅，用户确认后写入 global，带 `source_projects`/证据/置信度/有效期）；用户明确说「所有项目都这样」的偏好可快速通道直写；**自动晋升默认关**（阶段 2 可选开启，严格门槛 + 可撤销）；MVP 零额外 LLM（复用 `memory_save` 标记与项目归档摘要结构化小节），可选小模型整理仅阶段 2/3 且默认关、预算封顶；全局晋升条目可修改/降级/撤销/过期，按 `USER/MEMORY/RULES/topics/lessons/playbooks` 分级存储与检索。
10. **跨项目执行/记忆访问软边界（v4，4.5；v5 修订有效期）**：默认项目根内/own project scope；跨 scope 检查授权来源（Personal `project_dispatch` 声明的 `involved_projects`/`allowed_roots`/`ops`；用户直接指令；用户确认；阶段 2 `ProjectLink` 仅记忆只读）→ 有则放行并写审计（`~/.copie/audit/cross_project.jsonl`），无则拒绝 `E_SCOPE_AUTH_REQUIRED` 并给出可操作提示（如何获得授权）；授权可追溯（谁/范围/ops/失效方式/可撤销）、可下放 worker（受限 child grant）；**有效期不再默认 2h**：主机制是生命周期绑定（任务结束/settle/会话结束/归档/删除失效；用户明确长期才长期），时间只做兜底（默认 24h 空闲超时 + 7d 最长寿命，可配；活跃长任务不会 2h 中断）；跨项目执行时目标项目记忆**只读**（默认 MEMORY/topics/archive 摘要，不含 sessions/daily 原始内容）、不写对方、不把对方记忆写入自己项目。
11. **效率 × 成本总则（v6，见 3.1/3.9 与主文档 6.10）**：在满足质量/验收/安全硬规则的前提下，最小化 token 与延迟（净收益 = 质量/完成度 + 时间节省 − token 成本 − 协调/返工成本）。**可量化口径**：注入硬上限（Personal ≤3.5k/回合、项目总管 ≤1.8k、worker 0）；检索/读取/召回上限；消息 ≤400/800 字、卡片 ≤600 字；澄清 ≤3 轮 ×≤4 问；候选 ≤100/审阅 ≤3 条/回合/每日晋升 ≤5；压缩 75–80% + 归档零额外 LLM；MVP 记忆整理/embedding 零额外 LLM（阶段 2/3 可选、默认关、预算封顶）；**任务级 token 预算** soft 80% 提醒/hard 100% 停自动动作并升级（初始建议值可配，阶段 2 计量后校准）；**多花 token 换质量**只在架构决策/不可逆/安全合规/验收/根因/高返工成本节点；**省**在例行状态/机械并行/重复查询（用记忆/黑板/本地检索）。

## 1. 调研：Alma 与 Muse（缪斯）

### 1.1 实际目录与文件

| 路径（`~/.config/alma/`） | 内容 | 使用方式（Alma 的做法） |
|---|---|---|
| `MEMORY.md`（约 6 KB） | 长期记忆核心：角色、工作协议、全局铁律速查、项目索引、高频红线、记忆纪律 | 只放核心；2026-12-23 做过「瘦身（渐进式披露）」；明确写「明细在 `memory/topics/`（**不自动注入**）」；用法：先 `rg -n '^## ' topics/` 或关键词定位小节 → 再定点 Read，**不要整读大文件** |
| `USER.md`（约 1.7 KB） | 用户档案：身份、技术背景、语言、工作偏好、未完成事项 | 与 `MEMORY.md` 分开；frontmatter（`name`/`language`） |
| `SECURITY.md`（约 3.9 KB） | 跨项目「开发通用铁律」（安全/效率/验收/修复门控），优先级最高 | 注释写明「每次对话完整注入」；与记忆分离（规则不是记忆） |
| `memory/YYYY-MM-DD.md`（5 KB–129 KB） | 每日笔记：当天新结论 + 文件路径 + 过程反思 + 教训 | 只写新结论 + 路径，别抄长文；`MEMORY.md` 注明「只注入末尾 12k 字符」 |
| `memory/topics/*.md`（12 个，5–58 KB） | 主题档案：如 `newapi-billing.md`、`newapi-deploy-build.md`、`global-work-rules.md`、`noova-ai.md` | 不自动注入；每个文件用 `## ` 小节组织；先 `rg -n '^## '` 找小节，再定点读 |
| `compaction-archive/<thread-id>/<seq>-<timestamp>.md`（0.5–1.2 MB） | 每次压缩折叠掉的**完整原文**，按消息顺序 | 文件头说明归档时间、消息数、`## [n] ROLE · id` 格式，提示「grep 一个 id/path/error，或 Read 带 offset/limit」 |
| `threads/<thread-id>/active-work.md`（约 5–6 KB） | 线程工作台账 | 注释：`rewritten at every compaction and read first by the next one`；结构：Original request / Done / In progress / Not done (priority order) / Promised / Waiting on / First next action / Hard facts (verbatim) |
| `threads/<thread-id>/` | 每个对话线程一个目录 | 与 `compaction-archive/<thread-id>/` 对应 |
| `tasks/tasks.json` + `tasks/logs/` | 任务记录与日志 | 任务状态另存，不混进记忆 |
| `personal/bots-runtime.json`、`emotions/`、`cron/`、`scratch/`、`plugins/` | 运行时/情感/定时/临时/备份 | `scratch/memory-backup-20261223/MEMORY.md` 是瘦身前备份 |
| `api-spec.md` 的 `memory` 设置 | `enabled`、`autoSummarize`、`autoRetrieve`、`maxRetrievedMemories`（1–20）、`similarityThreshold`、`queryRewriting`、`summarizationModel`、`toolModel`、`embeddingModel` | 记忆可配置：自动摘要、自动检索、召回条数上限、相似度阈值、查询重写、模型选择 |

### 1.2 核心思想（值得借鉴）

1. **渐进式披露（progressive disclosure）**：`MEMORY.md` 薄而稳（只放所有任务都用到的规则与索引）；明细在 `topics/` 不自动注入；靠标题/关键词定位小节后定点读。**直接控制 token**，也避免核心文件无限膨胀。
2. **分层职责清晰**：core（长期核心/索引）、USER（用户是谁）、SECURITY（铁律规则）、daily（当天新结论）、topics（明细档案）、archive（压缩原文）、active-work（任务台账）各司其职，不重复。
3. **压缩不是丢弃**：`compaction-archive` 保留被摘要折叠掉的完整原文（可按 id/path/error 检索）；`active-work.md` 在每次压缩时重写、下次压缩先读，保证压缩后能接着干。
4. **写入纪律**：daily 只写新结论 + 文件路径；细节进 topics；core 只留跨任务规则与索引；「以代码为事实来源，不凭记忆推断」；发现要记的先记账、做完当前任务再处理。
5. **可配置的检索与摘要**：自动摘要/自动检索/最多召回 1–20 条/相似度阈值/查询重写/模型都可配。

### 1.3 不适合 copie 的地方 / 需要改造

| Alma 做法 | copie 的差异 | 改造 |
|---|---|---|
| 单助手全局记忆（一个 `MEMORY.md`/`USER.md` 给所有对话） | copie 有 Personal、项目总管、worker 多角色 + 多项目 + 切目录 fork | 加 `scope`（global / project:<id> / session:<id>）与按角色注入矩阵；项目隔离；worker 不注入 |
| 靠 agent 的 shell `rg`/Read 读 topics/archive | Personal 禁用写/命令（最多保留只读 read/grep）；项目总管有完整工具 | 提供只读、带 token 上限与 scope 校验的 `memory_search`/`memory_read` 工具；Personal 也可保留只读 `read`/`grep` 作为补充 |
| topics 单文件 5–58 KB、daily 注入末尾 12k 字符 | copie 的 Personal 每回合记忆预算要 ≤ ~3k tokens（项目总管 ≤ ~1.8k） | 收紧注入上限；daily 默认不注入或只注入尾部/摘要；topics 一律按需读 |
| Markdown 无机器索引/自动召回（靠模型主动 rg） | copie 需要可编程检索、自动召回、预算控制 | Bridge 维护 `index.json`（由 Markdown 生成，可重建）+ 本地 BM25/关键词；不默认 embedding |
| active-work 是每 thread 的 | copie Personal 是长期单会话（+ 切目录 fork）；项目总管是长期项目会话 | 会话级台账绑定会话压缩流程（`sessions/<id>/active-work.md`）；项目级记忆放项目 scope；worker 不设台账 |
| 单进程写入 | copie 多个 pi 进程 + Bridge | 写入统一经 Bridge（单写者、文件锁、原子写、mtime 缓存）；用户手改容错 |

### 1.3.1 Alma 对多项目隔离的借鉴与不适合点

- **本机实际状态**：`people/`、`groups/`、`chats/` 在当前安装中不存在（已检查）；存在 `threads/<thread-id>/`（每对话一个目录，含 `active-work.md`）、`tasks.json`（任务带 `threadId`）、`emotions/context/<thread-id>.md`、`skills/`（技能库）、`compaction-archive/<thread-id>/`、`personal/bots-runtime.json`。Alma 用 **thread id** 把工作台账、任务、情感状态、压缩归档关联起来，天然是「每对话/每任务一个工作区」。
- **可借鉴到 copie 的项目级隔离**：
  1. 每 thread 独立 `active-work.md` → 项目总管会话的 `active-work/summary/compaction-archive` 落在 `projects/<project_id>/sessions/<session_id>/`，项目内闭环。
  2. `tasks.json` 的 `threadId` 关联 → 项目注册表/任务板用 `project_id` 关联，记忆/会话/任务共用同一 id。
  3. 技能渐进披露（只注入 name+description，按需读 `SKILL.md`）→ 记忆索引只注入标题/摘要，按需 `memory_read`；项目 topics 不自动注入。
  4. `MEMORY.md` 薄核心 + `topics/` 明细 + `USER.md` 用户画像 → 对应 global 的 core/USER 与项目自己的 `MEMORY.md`/`topics/`。
  5. `compaction-archive/<thread>` 原文归档 → 按项目子树归档，归档项目时随项目一起处理。
- **不适合 copie 多项目场景的地方**：
  1. **只有全局 + thread，没有 project 层**：Alma 的 `MEMORY.md`/`USER.md`/`topics/` 是单用户全局命名空间，`topics` 靠文件名约定区分项目（如 `newapi-*`、`noova-ai`），**没有强制隔离**；copie 必须有 `project:<id>` 独立子树 + Bridge 强制 scope，不能靠文件名。
  2. **无多 Agent 权限模型**：Alma 单进程单助手；copie 有 Personal / 项目总管 / worker 三种角色，需要默认拒绝、按角色读写、worker 无记忆工具。
  3. **无项目生命周期**：Alma 没有项目归档/删除/跨项目链接语义；copie 需要项目归档只读、删除确认、id 不复用、阶段 2 的 `ProjectLink` 只读共享。
  4. **检索依赖 shell `rg`/Read + 全局向量配置**：Alma 的 `api-spec.md` 有 `autoRetrieve`/`maxRetrievedMemories`(1–20)/`similarityThreshold`/`embeddingModel` 等配置，属于「全局检索 + 向量」思路；copie 的 Personal 禁用 shell，需要按 scope 分桶的本地检索 + Bridge 强制过滤，embedding 放阶段 3。
  5. **daily 注入 12k 字符偏大**：copie 的 Personal 每回合记忆预算 ≤3.5k tokens，项目总管 ≤1.8k；daily 默认不注入或只注入摘要。

### 1.4 Muse（缪斯）调研（网络不可用，未核实）

> 说明：`curl` 访问外部站点均超时（000），**无法在线核实 Muse（缪斯）的公开文档/产品细节**。以下不冒充 Muse 的具体实现；只给出「同类 personal agent 产品的记忆/个性化设计」分析框架与待联网核实清单，方案中只吸收与 copie 约束一致、且不依赖某产品专有实现的原则。

- **待核实的维度**（联网后按此清单补齐，避免把推测写成事实）：
  1. 它如何记住用户：显式保存 vs 自动抽取；用户画像/偏好/事实/关系如何分类；用户能否查看/编辑/删除。
  2. 长期与短期记忆分层：是否有常驻核心（core/profile）+ 可检索档案（archival）+ 会话/任务工作记忆（recall/active-work）；压缩时如何归档与摘要。
  3. 检索与上下文注入：全量注入 vs 索引+按需；检索用关键词/向量/混合；召回条数/相似度阈值/查询重写/预算控制；何时触发自动召回。
  4. 多任务/多项目隔离：是否按项目/工作区/会话分区；项目间是否共享用户偏好；跨项目关联如何表达；删除/归档如何处理。
  5. 多 Agent / 多租户（若有）：作用域 id/namespace/collection、读写权限、共享块/链接、冲突与合并。
- **同类 personal agent 的常见设计模式（行业通识，未针对 Muse 核实）**：
  - 个性化记忆 = 用户画像/偏好（全局）+ 项目/任务上下文（局部）+ 会话工作记忆；常驻核心小、明细按需检索。
  - 记忆写入多为「显式保存 + 从对话/任务自动提炼」混合；自动提炼需要去重/更新/过期，否则容易膨胀与过时。
  - 检索普遍用「元数据/作用域过滤 + 关键词/向量混合 + top-k + 阈值」；注入前做预算裁剪。
  - 多项目隔离的常见做法是 namespace/scope id（user/project/workspace/session）+ 查询过滤；更严格时按项目/租户物理分库或分 collection。
- **对 copie 的结论**：Muse 的具体做法待联网核实；本方案不依赖其专有设计，继续采用已被 Alma/Letta/Mem0/Zep/Claude Code 等验证的通用原则：**薄核心常驻 + 主题按需 + 压缩归档 + 显式 scope + 默认拒绝 + 项目独立子树 + 显式共享**。若后续核实到 Muse 有更优的个性化/隔离机制（如更好的偏好提炼、项目切换连续性），再在阶段 2/3 评估引入。

---

## 2. 业界参考（网络不可用，基于已有知识，未在线核实）

| 方案 | 记忆机制 | 借鉴 | 不取 |
|---|---|---|---|
| Claude Code（`CLAUDE.md` 层级） | 企业/用户/项目/本地多级 `CLAUDE.md` + imports，启动加载；`/memory`；子代理独立上下文 | 层级规则文件；项目规则随仓库走（copie 项目内可用 AGENTS.md，pi 原生加载） | 全量塞系统提示（token 大、无按需检索） |
| Anthropic memory tool / context editing | 客户端文件式 memory 目录，模型用工具读写，跨会话；context editing/compaction | 文件式记忆 + 模型工具读写；压缩与记忆配合 | 无 scoping/索引需自建；工具默认全量可见需约束 |
| OpenAI Codex / `AGENTS.md` | 仓库/用户/全局分层 AGENTS.md；会话记忆 | 全局 vs 项目分层；规则与记忆分离 | 无项目/多代理隔离 |
| Gemini CLI `GEMINI.md`、Cursor rules/memories、Windsurf memories、Cline memory bank | 规则文件 + 项目记忆 + 会话记忆 | 项目级知识与规则；用户可编辑 | 各自格式；不统一 |
| MemGPT / Letta | core memory blocks（常驻、可自编辑、可显式共享给其他 agent/只读）+ archival memory（外部检索）+ recall memory（历史检索）；模型主动调工具换页 | core/archival/recall 三层；自编辑工具；每层有预算；**共享 block 显式声明、私有默认** | 全自动分页/频繁 LLM 调用（成本高）；默认按 agent 存 DB 需服务 |
| Mem0 | 抽取/更新/去重/图记忆；向量检索；按 `user_id`/`agent_id`/`run_id`（session）与 metadata 过滤划分作用域，可多 collection/多租户 | 写入去重/更新（同事实不重复）；显式 scope id + 过滤；抽取有价值事实 | 默认依赖 LLM 抽取 + 向量库（成本/依赖）；仅逻辑过滤需应用层强制 |
| Zep（Graphiti 时序知识图谱） | 按 `group_id` 分区（多租户/项目）、`user`/`session` 作用域；事实带有效时间窗、失效/冲突处理 | 用 `group_id`/分区 id 做硬隔离；时序有效性与冲突/失效处理 | 托管服务/图数据库重；copie 不引入 |
| LangGraph Store / 向量库多租户（Pinecone namespaces、Weaviate tenant、Qdrant collection/payload filter） | 层级 namespace（如 `(user, project, ...)`）或按租户/项目物理分 namespace/collection；查询强制带 filter | 命名空间/分桶 + 查询强制过滤（不只靠 post-filter） | 需自建存储层（copie 用文件目录+索引分桶） |
| ChatGPT memory / Claude memory | saved memories（显式/自动）+ reference chat history；用户可查看删除 | 用户可见/可删；显式保存 + 自动摘要 | 黑盒、无项目作用域 |
| Devin knowledge / playbooks、OpenHands microagents | 项目知识库/触发器/仓库级微代理（repo 内 `.openhands/microagents` vs 用户级 `~/.openhands/microagents`） | 项目级知识档案；repo 作用域 vs 用户作用域 | 托管服务/黑盒 |
| Alma（本机） | 见第 1 节 | 渐进式披露、compaction-archive、active-work、daily/topics 分层 | 单助手全局作用域、无索引 |

**趋同点**：分层（常驻核心 + 外部档案 + 历史/归档）+ 文件/规则 + 按需检索 + 压缩归档 + 作用域。**多项目/多租户隔离的趋同做法**（详见 4.1）：默认私有 + 显式作用域 id/namespace + 物理分桶（目录/collection/tenant）+ 查询强制过滤 + 跨域共享显式声明（共享 block/链接）+ 冲突/过期/生命周期管理。**Muse（缪斯）**：网络不可用，未能核实其具体实现（见 1.4，不冒充事实）。**copie 的约束**：多 Agent + token 硬约束 + 本地无服务 + 用户手改 + pi 会话/压缩机制已有。

---

## 3. 方案：copie Personal Agent 记忆系统

### 3.1 设计原则

1. **Markdown 为事实来源**：可读、可改、可 grep、可备份；`index.json` 只是缓存（Bridge 可重建）。不用数据库（无迁移/锁/黑盒）；不默认 embedding。
2. **渐进式披露**：常驻注入只放小而稳的 core/USER；明细在 topics/项目档案，按需 `memory_search`/`memory_read`；每层有 token 上限。
3. **作用域隔离（规范 + 灵活）**：`global` / `project:<id>` / `session:<id>`；读、写、注入三张权限分开（见 3.7）；记忆默认拒绝跨项目读写，项目级独立子树 + Bridge 强制 scope 校验（存储分桶 + 逻辑双保险，见第 4 节）。**执行/文件访问是软边界**：默认在项目根内，有明确指令（Personal dispatch / 用户指令 / 用户确认）可跨项目目录执行并审计；授权时目标项目记忆只读、不写对方、不复制到己方；不做硬性物理隔离/死板路径限制（见 4.5）。
4. **单写者 + 原子写**：所有写入经 Bridge control RPC（扩展/工具只调用），文件锁 + temp+rename；用户手改通过 mtime 检测，下一回合生效。
5. **压缩与记忆联动**：原文归档 + active-work 台账 + 摘要入库 + 核心重注入；不依赖压缩摘要保留一切。
6. **成本硬约束**：每回合注入上限、自动召回 top-k 小、检索本地、归档/摘要零额外 LLM、整理可选且封顶。
7. **效率 × 成本（v6 总则）**：能力/效率与 token 成本平衡——**质量/验收/安全优先，但不为低价值步骤多花 token**；净收益 = 质量/完成度 + 时间节省 − token 成本 − 协调/返工成本。量化口径：注入/检索/读取/消息/卡片/澄清轮次/候选队列/审阅条数/每日晋升/压缩阈值全部有硬上限；任务级 token 预算 soft 80%/hard 100%（超限压缩/降级/停止自动动作/上报）；关键质量节点（架构决策、不可逆、安全合规、验收、根因、高返工成本）值得多花 token；机械并行/例行状态/重复查询用便宜子任务、黑板/注册表/本地检索；**MVP 零额外 LLM**（整理/自动晋升/embedding 默认关，阶段 2/3 可选且预算封顶）。
8. **与 pi 原生机制分工**：pi session JSONL 是原始历史；pi compaction 是会话摘要；pi 的 `AGENTS.md`/skills 是静态规则/技能（可选用）；copie memory 放 `~/.copie/memory/`（**不放 `~/.copie/agent/`**，避免 pi 的 context file 机制把它注入到 worker/所有会话）。

### 3.2 存储布局（`~/.copie/`）

```
~/.copie/
  memory/
    MEMORY.md                       # L1 全局核心 + 主题索引（≤1.5k tokens 注入 Personal）
    USER.md                         # L1 用户档案/偏好（≤0.8k tokens 注入 Personal）
    RULES.md                        # 可选：跨项目铁律（≤1k 注入；也可并入 MEMORY.md）
    index.json                      # 全局索引缓存（仅 global 条目；可由 Markdown 重建）
    daily/
      YYYY-MM-DD.md                 # L3 全局每日笔记（append-only；默认不注入或只注入尾部）
    topics/
      <topic>.md                    # L2 全局主题档案（不自动注入；`## ` 小节）；含 `lessons.md`（跨项目经验/教训）
    playbooks/
      <slug>.md                     # L2 跨项目模式/做法（playbook；不自动注入；index 只给触发词/摘要，按需读）
    promotion/
      candidates.json               # 晋升候选队列（Bridge 单写者；状态机；可重建审计摘要）
      audit.log                     # 晋升/驳回/降级/合并的 append-only 审计（可选 JSONL）
    sessions/
      <session_id>/                 # Personal 会话（global personal scope）
        active-work.md              # L0/L3 工作台账（压缩时重写；下次压缩先读）
        summary.md                  # 最近一次压缩摘要副本（可选）
        compaction-archive/
          <seq>-<timestamp>.md      # L3 压缩原文归档（Alma 风格，可 grep/read）
    projects/
      <project_id>/                 # 项目级独立记忆子树（与项目注册表 id 一一对应）
        MEMORY.md                   # L2 项目核心/索引（项目总管注入 ≤1k）
        topics/
          <topic>.md                # L2 项目主题（architecture/decisions/interfaces/lessons/tasks/glossary…）
        daily/
          YYYY-MM-DD.md             # 可选：项目每日笔记（按需，不自动注入）
        sessions/
          <session_id>/             # 该项目总管的会话级记忆（active-work/summary/compaction-archive）
        archive/
          YYYY-MM-DD-summary.md     # 项目归档/结束时的沉淀（目标/最终状态/决策/教训/遗留）
        index.json                  # 项目独立索引分桶（仅 project:<id> 条目；可单独重建）
    backups/                        # 可选：整理/覆盖/删除前快照
```

- 项目记忆默认放 ~/.copie（不污染仓库、不随 git 提交/分支切换冲突）；**项目仓库内只放 `AGENTS.md` 类静态项目规则**（pi 原生加载，随仓库走）；阶段 3 可选「导出/只读镜像到仓库 `.copie/memory/`」（不是权威）。
- **项目记忆以 `project_id` 为主键，不以路径为主键**：`project_id` 来自项目注册表（`~/.copie/projects/<project_id>.json`），canonical root 只用于创建时幂等匹配/并行代理分桶；项目根移动/重命名只改注册表，记忆目录不变。
- 项目总管的会话级记忆（active-work/summary/compaction-archive）物理上放在该项目子树 `projects/<project_id>/sessions/<session_id>/` 下；Personal 会话记忆在 `memory/sessions/<session_id>/`；worker 不设长期记忆。
- **每个 scope 独立索引文件**：global `memory/index.json`、项目 `memory/projects/<project_id>/index.json`（可由对应 Markdown 重建）；检索只加载调用者允许 scope 的索引，不跨项目扫描。
- 用户可直接编辑 `MEMORY.md`/`USER.md`/`topics/*.md`；Bridge 读取时容错（格式不对跳过并告警），索引按 mtime 重建；孤儿项目目录（无注册表条目）只读保留并告警，不自动删。
- 索引字段（每条 = 一个 `## ` 小节或 daily 块）：`{id, scope, project_id?, kind, file, heading, line, summary(≤200字), tags[], importance(1-3), pinned, visibility?(private|shared), source_project?, source_session, updated_at_ms, last_used_at_ms, use_count}`；晋升相关扩展：`source_projects[]`、`promoted_from?`（candidate_id）、`confidence(0-1)`、`status?(active|probation|deprecated|superseded)`、`expires_at?`、`evidence_count`、`confirmed_by?(user|personal|auto)`。

### 3.3 记忆分层与内容职责

| 层 | 内容 | 存储 | 谁写 | 谁读/注入 | 注入上限 | 生命周期 |
|---|---|---|---|---|---|---|
| L0 工作记忆 | 当前会话上下文、当前任务、在办/等待项、下一步 | pi 会话 JSONL + `sessions/<id>/active-work.md`（Personal）或 `projects/<project_id>/sessions/<id>/active-work.md`（项目总管） | Bridge/扩展（压缩时重写） | 会话自己 | 由 pi 上下文管理 | 会话内；压缩重写 |
| L1 核心长期（global） | 用户偏好/工作习惯（USER）；跨项目规则、长期决定、重要教训、项目索引（MEMORY/RULES）；晋升的高置信偏好/规则 | `memory/MEMORY.md`、`USER.md`、`RULES.md` | Personal（用户明确偏好/决定/确认晋升）；项目总管只能建议候选（经 `promote_hint`/回报） | Personal 每回合注入；项目总管注入 USER 子集 | Personal ≤2.3k（MEMORY 1.5k + USER 0.8k，RULES 另算 ≤1k）；项目总管 ≤0.5k | 长期；人工/整理/晋升更新，可降级/撤销 |
| L2 主题档案 | 项目/领域明细：架构、决策、接口、部署、教训、未完成项；**全局经验 `topics/lessons.md` 与模式 `playbooks/<slug>.md`** | `memory/topics/*.md`、`memory/playbooks/*.md`、`memory/projects/<id>/topics/*.md`、项目 `MEMORY.md` | Personal（global/项目）；项目总管（仅 own project scope）；全局晋升经确认 | 不自动注入；`memory_search`/`memory_read` 按需；项目总管注入项目 `MEMORY.md` ≤1k | 单次读取 ≤1.5k tokens | 长期；按需更新，可过期/降级 |
| L3 日志与归档 | 每日新结论+路径、压缩摘要、压缩原文、索引 | `daily/`、`sessions/<id>/summary.md`、`projects/<id>/sessions/<id>/...`、`compaction-archive/`、各 scope `index.json` | Bridge/扩展自动；Personal 可写 global daily | 默认不注入；检索/回看/恢复用 | 归档不进上下文；检索返回摘要 ≤1.5k | daily 可长期保留/归档；archive 手动清理 |

**各角色记什么**：

- **Personal**：用户偏好/约束（USER）；跨项目长期决定、教训、规则（MEMORY）；项目索引（指向注册表/项目记忆）；跨项目协调结论；daily 新结论。不记：项目内部实现细节（在项目记忆）、寒暄/临时状态。
- **项目总管**：仅写自己的项目 scope（目标/约束、架构与关键决策、接口/数据流、踩坑教训、未完成项/下一步）；可读全局 USER/规则子集以尊重用户偏好；不写 global、不读 Personal 的对话/daily/session 记忆、**不读其他项目**。
- **Worker**：**不注入、不写**长期记忆；只拿项目总管给的自包含 brief；任务结果回报项目总管，由项目总管决定是否写入项目记忆（防污染、省 token）。

### 3.4 注入（上下文预算）

**机制**：扩展 `before_agent_start` 动态注入 section `copie_memory`（pi 按 section diff 打补丁，缓存友好；无内容时不加 section，保持前缀稳定）。压缩后的下一回合自动重新注入。

**Personal 每回合注入（硬上限 3.5k tokens，按优先级裁剪）**：

| 组成 | 来源 | 上限 | 条件 |
|---|---|---|---|
| 核心长期 | `MEMORY.md`（+ 可选 `RULES.md` 若未并入） | 1.5k | 总是 |
| 用户档案 | `USER.md` | 0.8k | 总是 |
| 工作台账 | `sessions/<id>/active-work.md` 的压缩摘要/指针（不整读） | 0.5k | 存在时 |
| 自动召回 | 本地检索 top-3 条目摘要（`event.messageType == "user"` 时用 `event.prompt` 做 query） | 0.8k | 仅用户消息且命中阈值；无命中不注入 |
| 索引提示 | 一行：topics/项目记忆可用 `memory_search` 查；索引列表（≤20 条标题） | 0.2k | 存在时 |

- 超出按优先级裁剪（core > USER > active-work > recall > index）；截断时附一行提示「已截断，用 `memory_search` 查看」。
- **Personal**：每回合仅注入 global（core/USER/台账/召回/索引提示），**不自动注入任何项目记忆**（项目摘要来自注册表 `copie_projects`；需要细节时显式 `memory_search(scope="project:<id>")`）。
- **项目总管**：仅注入自己项目 `MEMORY.md`（≤1k）+ 全局 `USER.md` 子集（≤0.5k）+ 自己项目 active-work 指针（≤0.3k）≤1.8k；不注入 Personal 的 core/daily/entries/其他项目。
- **Worker**：0（仅任务 brief）。
- 注入内容只放结论/索引，不放原文（原文在 topics/archive，按需读）；注入构建只读取调用者允许 scope 的文件/索引。

### 3.5 检索（索引 + 按需读取）

- **索引**：**每个 scope 独立索引文件**（global `memory/index.json`、项目 `memory/projects/<project_id>/index.json`）；Bridge 扫描该 scope 的 Markdown 生成/更新（每个 `## ` 小节一条；daily 的 `##` 块一条；`summary.md`/archive 头部一条）；文件 mtime 变化时重建对应 scope 索引；**检索只加载调用者允许 scope 的索引，不跨项目扫描**。
- **MVP 检索**：本地关键词/BM25（纯 Rust，无网络/无 LLM/无 embedding）：`score = 关键词/标题命中 * 2 + tag 匹配 + importance + 时间衰减(recency) + pinned + scope 匹配`；阈值过滤；取 top-k。
  - **调用者身份由 Bridge 绑定**（`caller: {role, session_id, project_id}`，不信任模型传入的 scope 参数）；scope 与调用者允许列表取交集，越权请求返回 `E_SCOPE_DENIED`（不静默降级）。
  - 自动召回：top-3、总长 ≤800 tokens、仅用户消息、无命中不注入；Personal 只召回 `global`，项目总管只召回自己的 `project:<id>`。
  - `memory_search(query, scope?, kind?, limit?)`：默认 8、最多 20；返回 `{id, scope, project_id?, kind, file, heading, line, summary, tags, visibility, confidence?, status?, source_projects?, updated_at}`（摘要 ≤200 字/条；`status=deprecated/superseded` 默认过滤）；全局 `topics/lessons.md` 与 `playbooks/*.md` 同样索引可搜（playbook 命中返回 name/description/triggers + file）；
    - Personal：默认 `scope="global"`；可显式 `scope="project:<id>"` 或 `scope="all"`（跨项目协调时；结果按项目标注，不自动注入其他项目上下文）；自己的 `session:*` 可检索；
    - 项目总管：默认且只能 own `project:<id>`；可选只读 `scope="global"`（用户偏好/规则）；**不得请求其他项目**；
    - 跨项目链接（阶段 2）：仅当存在有效 `ProjectLink` 且目标条目/topic 为 `visibility=shared` 时，可只读链接项目的共享部分（见 4.4）；
    - worker：无记忆工具。
  - `memory_read(file, heading? | line?, limit?)`：读取一个小节/片段（单次 ≤1.5k tokens，超出截断并给 offset）；路径先 canonicalize，**必须位于调用者允许 scope 的根目录内**（拒绝 `..`、绝对路径、符号链接穿越、其他项目目录）。
  - `memory_topics()`：仅列出调用者允许 scope 的主题索引（≤20 条标题 + 路径）。
- **归档检索**：`memory_search(scope="archive", query)` 只扫描调用者自己的会话归档：Personal → `memory/sessions/<id>/compaction-archive/`；项目总管 → `memory/projects/<project_id>/sessions/<id>/compaction-archive/`（本地 grep 式，限制扫描文件数与返回长度），返回 `file:line`；用 `memory_read` 定点读。**不把 archive 原文注入上下文**。
- **直接读文件**：Personal 若保留只读 `read`/`grep`/`ls`（已设计为可选），可直接看 `~/.copie/memory/`（如 Alma 的 `rg '^## '` + 定点 Read）；项目总管有完整工具可直接读自己的项目记忆；`memory_*` 工具是主通道（带预算与 scope 校验，且在禁用 read 时仍可用）。
- **阶段 3 可选**：本地 embedding / 小模型重排（默认关，有预算上限）；跨项目共享契约/只读链接（见 4.10）。

### 3.6 写入（何时写、写什么、谁写）

**工具**（Personal；项目总管仅可写 own `project:<id>`；worker 不可写）：

| 工具 | 参数 | 行为 |
|---|---|---|
| `memory_save` | `text`, `scope?`, `topic?`, `title?`, `tags?`, `importance?=2`, `pinned?=false` | 经 Bridge RPC：校验调用者写权限；Personal 默认 `global`，项目总管默认且只能 own `project:<id>`（写 global/其他项目被拒）；追加一个 `## <title> — <date>` 小节到目标文件（`scope=global`→`topics/<topic>.md`；`project:<id>`→`projects/<id>/topics/<topic>.md`；`pinned` 且 scope=global→写 `MEMORY.md`，受 1.5k 上限约束）；单条 ≤400 字；更新对应 scope 索引；返回 `id` |
| `memory_update` | `id`, `text?` / `pinned?` / `importance?` | 校验条目所属 scope 的写权限后更新；重建对应 scope 索引 |
| `memory_forget` | `id` | 校验写权限后删除小节（或标 removed）；移除索引 |
| `memory_search` / `memory_read` / `memory_topics` | 见 3.5 | 只读检索/读取（按调用者 scope 强制过滤） |

**写入门槛（提示词 + 工具描述）**：

- **写**：用户明确的偏好/约束/长期决定；项目目标/架构/关键决策/接口/踩坑教训；跨会话仍需的结论；用户回答 `ask_user` 问题 / 纠正代答 / 做出长期决定后写回（`type=preference|decision|rule`、`key`、`scope`、`applies_to`、`source=question_id`、`expires_at?`），供 Personal 下次代答（design 6.4.8）。
- **不写**：寒暄、临时状态、工具输出、文件内容/diff、密钥/凭据（写入前做密钥模式检测并拒绝/提示）、已在项目注册表里的名称/根/状态（避免重复）。
- **格式**：短小、结论式、带日期与来源（session/project）；一条一个事实；优先 `memory_update` 已有条目，不重复新增。

**自动捕获（零额外 LLM）**：

1. `session_before_compact`（pi 扩展钩子）：把 `preparation.messagesToSummarize` + `preparation.turnPrefixMessages` 的原文序列化写入**该会话所属 scope**的 `compaction-archive/<seq>-<timestamp>.md`（Personal：`memory/sessions/<id>/compaction-archive/`；项目总管：`memory/projects/<project_id>/sessions/<id>/compaction-archive/`）；Alma 风格（header + `## [n] ROLE · id · sent-at` + 原文；提示 grep/read）；同时把当前 `active-work.md` 一并保留/更新。
2. `session_compact`：把 `event.compactionEntry.summary` 写入同一会话目录的 `summary.md` 与 `active-work.md`（按结构化模板；见 3.8）；追加一条 `kind=summary`、`scope=session` 的索引条目（importance=1）；摘要已由 pi 生成，**零额外 LLM**。
3. `ask_user` 决策：用户回答后，提示词要求 Personal 立即 `memory_save(scope=global|project:<id>, importance=3, type=preference|decision|rule, source=question_id)`；项目相关决定写入对应项目 scope，跨项目偏好/规则写 global；纠正代答用 `memory_update` 修正旧条目（不新增矛盾条目）；同 key 更新不重复新增；一次性决定标 `applies_to`/`expires_at`，只有用户明确「以后都这样」才提升为 rule。
4. daily 笔记：Personal 显式 `memory_save(topic="daily")` 写 `memory/daily/YYYY-MM-DD.md`；项目总管写 `memory/projects/<project_id>/daily/YYYY-MM-DD.md`（只写新结论 + 路径）；不自动每回合写（避免噪声/token）。

**跨 scope 写入规则**：不自动跨 scope 合并/提升。项目总管想沉淀全局规则 → 在项目记忆写 `kind=lesson|pattern|rule` + `promote_hint=true`（或项目归档摘要「可晋升候选」小节），由 Bridge 生成候选；由 Personal 汇总审阅、用户确认后 `memory_promote` 写入 global（带 `source_projects`/证据/置信度）；Personal 可写项目 scope（创建项目时目标/初始架构；转达用户决定/跨项目结论），但项目总管只能写自己的项目。用户明确「所有项目都这样」的偏好可由 Personal 快速通道直写 global（记录原话证据）。详见第 5 节；项目归档/结束的沉淀见 4.7。

**整理/合并（阶段 2，可选，默认关）**：当条目 > 500、core 超限或用户触发时，做一次带预算的整理（小模型：输入 ≤4k tokens 候选条目，输出 ≤1.5k tokens 合并后的 core/topics；每日 ≤1 次；保留 `backups/` 原文）；失败不丢数据；结果需可审阅。

**并发/一致性**：Bridge 单写者 + 文件锁 + 原子写（temp + rename）；每回合最多 5 次 `memory_save`；单条 ≤400 字；损坏文件跳过并告警；写前可选备份。

### 3.7 多 Agent 记忆：共享与隔离矩阵

| scope / 存储 | Personal | 项目总管 | Worker | 自动注入 |
|---|---|---|---|---|
| global：`MEMORY.md`、`USER.md`、`topics/`（用户偏好/全局规则/跨项目主题） | 读写；每回合注入 core+USER+召回 | 只读（注入 USER 子集 ≤0.5k；可 `memory_search(scope="global")` 只读） | 无 | Personal：core+USER；项目总管：USER 子集 |
| project:<id>：`projects/<id>/MEMORY.md`、`topics/`、`daily/`、`sessions/<sid>/`、`archive/` | 可读（显式 search/read 用于汇总/协调；不自动注入）；可在创建项目/用户回答/转达结论时写入（带 `source`） | 读写；仅 own project；启动/恢复注入 `MEMORY.md` ≤1k + 项目台账指针 | 无 | 仅项目总管 |
| session:<id>：`sessions/<sid>/`（Personal）或 `projects/<pid>/sessions/<sid>/`（项目总管） | 自己的 Personal 会话可读；**不读**项目总管的 session 记忆（除非用户打开会话/归档） | 自己的会话可读（own project 子树内） | 无（不保存长期记忆） | 会话自身（台账指针） |
| 其他项目 | Personal 可显式检索（全局视角，不自动注入） | 默认不可见；**有有效跨项目 grant（4.5）时只读相关记忆**（默认 MEMORY/topics/archive 摘要，按 grant allowlist）；不能写对方、不复制到己方 | 无（除非受让 worker child grant 且仅执行范围；无记忆工具） | 无 |
| 跨项目链接（阶段 2，`ProjectLink`） | 可创建/撤销链接；可读两端 | 仅链接声明范围内的对方 `shared` topic/条目（只读） | 无 | 无（按需读） |
| 跨项目执行 grant（4.5，`grants/cross_project.json`） | 创建/撤销/查看（dispatch 声明、用户指令、用户确认）；可代用户确认 | 可请求（`request_cross_project_access`）；有 grant 可在授权 ops/路径内跨目录读写/执行；可下放受限 worker grant；写审计 | 仅当被下放 narrowed child grant 时可在授权路径/ops 内执行；默认拒绝 | 无 |
| 晋升候选（`promotion/candidates.json`） | 列候选/确认后 `memory_promote`/驳回/反馈/降级；Tier A 显式用户偏好直写 global | 仅可 `memory_save(..., promote_hint=true)` 提议候选；不能读候选队列、不能 promote/写 global | 无 | 无 |

- **写权限**：global 仅 Personal（项目总管想沉淀全局规则 → 在回报里建议，由 Personal/用户决定）；project scope 由项目总管写（Personal 也可写，带 `source`）；worker 不能写。
- **防污染**：项目 A 记忆不注入/不可被 B 检索；worker 不注入长期记忆；Personal 的对话细节不自动进项目记忆（只有 Personal/项目总管显式写）；项目记忆不写密钥；跨项目知识只在 Personal 显式检索、链接项目只读共享、授权跨项目执行只读或显式协调时使用；不把对方记忆内容复制进己方项目记忆（仅可记指针/自己的结论）。
- **跨项目共享**：用户偏好/全局规则（global）、项目索引（项目注册表）天然跨项目；项目 A 的细节不主动推给项目 B，需要时由 Personal 转发结论并写入目标项目（带 `source_project`），或阶段 2 用显式 `ProjectLink` 只读共享（见 4.4/4.4.1）；**跨项目执行/跨目录访问另由软边界 grant 授权（见 4.5），与记忆共享正交**；**禁止把两个项目记忆库合并**。
- **代答前自查**：Personal 代答/上报前先 `memory_search` 查用户偏好/决定，作为综合判断的输入之一（不是硬门槛，见 design 6.4.3/6.4.4/6.4.8）；结合交流历史、记忆与专业判断能确定回答符合用户意图就代答，不确定则先向项目总管澄清或上报用户。
- **详细隔离机制（物理分桶/索引过滤/跨项目链接/归档删除）见第 4 节。**

### 3.8 上下文自动压缩策略（与记忆联动）

**强制**：Personal **必须启用**（拍板 2）：pi `compaction.enabled = true` + copie 的 80% 检查开启；设置里不提供关闭 Personal 压缩的选项（只可调阈值）。项目总管与 worker 默认开启。

**阈值与保留**：

- 默认阈值 **80%** 有效上下文窗口（与现有 `AUTO_COMPACT_PERCENT = 80` 一致；pi 自身 `contextWindow - reserveTokens` 兜底）；Personal 推荐 **75%**（可配 `[agents] compact_percent`，默认 80）。
- `reserveTokens = max(16384, 15% * window)`；`keepRecentTokens = min(20k, 10% * window)`（默认 20k）。
- 触发时机：`agent_settled`（回合结束、空闲）由扩展检查触发；不在工具执行中；保留防重入（`contextCompactionPending` + `lastContextCompactionTokens`）；pi 自身在 `prepareNextTurn`/新用户 prompt 前/overflow 恢复也会触发，双保险。
- 失败不阻断：`session_compact_failed` 通知用户，下次再试；不因压缩失败丢会话。

**保留什么（Personal 专用 `customInstructions` / `session_before_compact` 定制摘要）**：

- 必须保留：用户目标/偏好/约束；当前在办事项与等待项（哪个项目、等谁、等用户什么决定）；已做决策及理由；未解决问题；重要实体（项目 id/名称、路径、会话 id、文件）；最近明确承诺；`active-work` 结构。
- 明确丢弃/压缩：工具输出全文、文件内容、重复日志、已完成任务细节（指向注册表/记忆/项目会话）。
- 建议摘要结构（Alma `active-work.md` 风格）：Original request / Goals / Decisions / In progress / Not done (priority) / Waiting on / Open questions / Hard facts (verbatim) / Pointers / First next action。

**压缩前/时/后（Alma 联动）**：

1. **压缩前（`session_before_compact`）**：把 `preparation.messagesToSummarize` + `turnPrefixMessages` 原文写入**该会话所属 scope**的 `compaction-archive/<seq>-<ts>.md`（Personal：`memory/sessions/<id>/`；项目总管：`memory/projects/<project_id>/sessions/<id>/`；完整可 grep）；把当前 `active-work.md` 作为上下文/保留（pi 的摘要指令可引用）。
2. **压缩时**：pi 生成摘要（`customInstructions` 要求包含上面结构；`reserveTokens`/`keepRecentTokens` 生效）；保留最近 `keepRecentTokens` 原文不摘要。
3. **压缩后（`session_compact`）**：摘要 → `summary.md` + `active-work.md`（下次压缩先读）+ 索引条目（scope=session, importance=1）；可选提示 Personal 把摘要中「长期事实」`memory_save`（提示词/摘要指令要求列出待保存事实）；下一回合 `before_agent_start` 重新注入 core/USER/台账指针/项目清单。
4. **多次压缩**：pi 以上次 compaction 的 `firstKeptEntryId` 为界继续摘要；archive 逐次保留原文（`0001-…`、`0002-…`）；最早细节可 `memory_search(scope="archive")` + `memory_read` 找回。

**与记忆的分工**：

| 需求 | 承载 |
|---|---|
| 当前会话进行中的上下文 | pi 会话 + 压缩摘要 + `active-work.md` |
| 跨会话长期事实（偏好/决策/教训） | L1/L2 记忆（Markdown + index） |
| 被压缩掉的原文细节 | `compaction-archive/`（按需检索） |
| 项目事实（名称/根/状态/最近摘要） | 项目注册表（`~/.copie/projects/<id>.json`，每回合注入 `copie_projects`） |
| 原始完整对话 | pi session JSONL（旧会话保留不隐藏） |

**成本**：压缩本身 1 次 LLM（pi 已禁用该次 prompt-cache write）；archive 写入零 LLM；摘要复用零额外 LLM；若频繁触发压缩（> 每 N 回合），先检查注入上限/回报长度/项目清单条数。

### 3.9 成本与预算（token）

**总则（效率 × 成本，v6）**：在满足质量/验收/安全硬规则前提下最小化 token 与延迟；`净收益 = 质量/完成度 + 时间节省 − token 成本 − 协调/返工成本`。**何时多花**：架构决策、不可逆/破坏性操作、安全合规、验收/复核、根因调试、高返工成本、用户意图不确定；**何时省**：例行状态查询（pull 不唤醒）、机械并行（便宜子任务）、重复查询（记忆/黑板/本地检索）、格式/日志/脚本类工作；**超预算**：soft 80% 减少召回/并发/汇报、压缩上下文；hard 100% 停止自动唤醒/新派发/新 worker、压缩并升级用户；绝不因省 token 跳过安全/硬规则。MVP 只用结构硬上限（下表）；阶段 2 加任务/项目/每日 token 计数与 soft/hard 预算；阶段 3 自动降速。

| 项 | 预算/默认 | 说明 |
|---|---|---|
| 每回合记忆注入（Personal） | 硬上限 3.5k tokens（目标 ~2.5k） | core 1.5k + USER 0.8k + 台账 0.5k + 召回 0.8k + 索引 0.2k，按优先级裁剪 |
| 每回合记忆注入（项目总管） | 硬上限 1.8k | 项目 core 1k + USER 子集 0.5k + 台账指针 0.3k |
| 每回合记忆注入（worker） | 0 | 只给任务 brief |
| 自动召回 | top-3，≤800 tokens，仅用户消息 | 无命中不注入；保持 prompt 前缀稳定 |
| `memory_search` | 默认 8 条、最多 20 条摘要，≤1.5k tokens | 本地检索，无 LLM/无 embedding |
| `memory_read` | 单次 ≤1.5k tokens | 超出截断并给 offset |
| 写入 | 仅工具调用；单条 ≤400 字；每回合 ≤5 次 | 无额外 LLM |
| 压缩归档 | 零额外 LLM | 复用 pi 摘要；archive 不进上下文 |
| 整理（阶段 2，可选） | 默认关；开启后每日 ≤1 次、输入 ≤4k tokens、输出 ≤1.5k tokens | 超预算停；保留 backups |
| 监控 | 每回合注入估算、检索次数、写入次数、整理 token | 超限降级（截断/关召回/关整理） |
| 项目索引/条目上限（软） | 单项目 ≤200 条、单条 ≤400 字；项目 `MEMORY.md` ≤1k tokens；项目索引只加载 own scope | 超出提示整理/归档；不跨项目扫描 |
| 每回合检索次数 | Personal ≤3 次 `memory_search`、≤2 次 `memory_read`；项目总管 ≤3 次（own project；global 只读另计 ≤1 次）；链接项目/授权跨项目记忆只读 ≤1 次/回合、≤1k tokens | 防检索循环；自动召回已占 1 次 |
| 任务级 token 预算（阶段 2 计量后生效） | 每任务/项目/每日 soft 80% 提醒降级、hard 100% 停止自动动作并升级；初始示例值可配，实测校准（见主文档 6.10） | MVP 先结构硬上限（上表）+ 计量；阶段 3 自动降速 |

**明确拒绝**：全量注入 topics/daily/archive；每回合自动 LLM 摘要；每回合 embedding；把 archive 原文塞回上下文；让 worker 写记忆；跨项目全量搜索；把 memory 放进 `~/.copie/agent/`（会被 pi 注入所有会话含 worker）。

### 3.10 失败 / 安全 / 隐私

- **用户控制**：Markdown 可直接查看/编辑/删除；阶段 2 设置页可看条目数/清空/导出/备份；`memory_forget` 可删单条。
- **密钥**：禁止写入（工具层模式检测 + 提示词 + 不存 `auth.json` 类内容）；记忆文件在用户 ~/.copie。
- **损坏/缺失**：跳过损坏文件并告警；对应 scope 的 `index.json` 可重建（损坏只影响该 scope）；写前可选备份（`backups/`）；archive 不自动删除（保留策略阶段 3）。
- **项目归档/删除/迁移**：默认归档只读（`projects/<id>/archive/` + 索引保留）；真正删除需用户二次确认，先导出/备份再删项目记忆子树，`project_id` 不复用；项目根移动/重命名只改注册表，记忆目录不变；孤儿项目目录（无注册表）只读保留并告警（见 4.7）。
- **切目录/fork/重启**：记忆在 `~/.copie/memory/`，与 cwd/session id 无关；旧 Personal 会话保留不隐藏（拍板 1）；新会话启动加载 core+USER+index；`previous_session_ids` 对应的 `sessions/<id>/` 仍可检索。
- **隐私**：项目记忆不跨项目注入；Personal 可检索项目记忆用于协调，但不把项目细节注入其他项目总管；记忆仅在需要时进入模型上下文（经 provider）；不上传第三方（本地文件）。
- **与 pi 上下文文件/技能**：`~/.copie/agent/AGENTS.md`（pi context file）用于静态通用规则（可选，pi 原生加载到所有会话）；memory 用于动态分层记忆，二者不重复；项目规则放仓库 `AGENTS.md`。

### 3.11 分阶段落地

**阶段 0：约定与目录（0.5 天）**

- 目录结构（3.2）、Markdown 格式（`## ` 小节）、各 scope `index.json` 字段、注入预算常量；项目记忆独立子树 `projects/<project_id>/`（与注册表 id 一致）；晋升候选 schema、`copie-meta` 内联元数据、`promotion/` 目录（第 5 节）。
- 扩展钩子：`before_agent_start`（注入 `copie_memory`）、`session_before_compact`（写 archive）、`session_compact`（写 summary/active-work/索引）。
- pi 配置：Personal/项目总管 `compaction.enabled = true`；`[agents] compact_percent`（默认 80，Personal 推荐 75）。

**阶段 1（MVP）**

- L1：`MEMORY.md` + `USER.md` 模板；Personal 每回合注入 core+USER（≤2.3k）；项目 `MEMORY.md` 注入项目总管（≤1k）。
- **项目级隔离**：项目子树 `projects/<project_id>/`（`MEMORY.md`、`topics/`、`daily/`、`sessions/`、`archive/`、`index.json`）；`project_id` 来自项目注册表并与 canonical root 唯一映射；Bridge 强制 scope（caller 绑定、default-deny、路径 canonicalize、按 scope 加载索引）；Personal 读 global + 显式读项目；项目总管仅读写 own project + 只读 global USER/RULES；worker 无；**跨项目共享按 4.4.1 推荐只做 a+b**（项目隔离 + global 只读共享偏好/规范；跨项目结论由 Personal 转发并写入目标项目，带 `source_project`；不做 live link/group）；项目归档只读、删除确认且 id 不复用。
- 压缩联动：强制自动压缩；`session_before_compact` 写所属 scope 的 `compaction-archive/`；`session_compact` 写 `active-work.md` + `summary.md` + 索引条目（scope=session）；项目总管会话记忆落在 `projects/<id>/sessions/<sid>/`。
- 工具：`memory_save`（写 global topics / own project topics / pinned core；项目可带 `kind=lesson|pattern|rule` + `promote_hint=true` 生成候选）、`memory_search`（本地关键词，scope 强制过滤）、`memory_read`、`memory_forget`、`memory_candidates`/`memory_promote`/`memory_reject`/`memory_feedback`/`memory_demote`（第 5 节；MVP 候选队列 + Personal 审阅 + 用户确认写入 global）；Bridge RPC + 单写者/原子写。
- **全局晋升（MVP，零额外 LLM，第 5 节）**：`memory_save(promote_hint)` 与项目归档摘要「可晋升候选」小节生成候选；Personal 汇总审阅（≤3 条/次）→ 用户确认/编辑/驳回 → `memory_promote` 写入 `USER/MEMORY/RULES/topics/lessons` + `copie-meta`（来源项目/证据/置信度/有效期）+ 备份/审计；同 key 去重合并；Tier A 仅限用户明确全局偏好（原话证据）；自动晋升默认关；源项目条目标 `promoted_to_global`；L1 满溢 topics + 指针；全局索引扩展字段；单测覆盖越权/去重/冲突/撤销/预算截断。
- **跨项目执行软边界（MVP，4.5）**：`project_dispatch` 声明 `involved_projects/allowed_roots/ops` 创建 task 级 grant；用户直接指令识别创建 grant（message id/原话证据）；跨 root 默认拒绝 + `E_SCOPE_AUTH_REQUIRED` 可操作提示；grant ops/路径/过期校验 + 审计（`cross_project.jsonl`）；`request_cross_project_access`（记录 pending/通知 Personal）；授权时目标项目记忆只读（默认 MEMORY/topics/archive 摘要，不含 sessions/daily）；永远禁止写对方记忆；worker 需 narrowed child grant；不做硬性物理隔离/死板路径限制；单测覆盖授权/拒绝/越权/worker/记忆只读。
- 项目总管：项目记忆索引注入 + 可读写 own project scope；worker 不注入/不可写。
- 不做（MVP 不做）：自动召回、BM25 高级排序、embedding、设置 UI、daily 自动注入、archive 检索工具（可先用只读 grep/read 或阶段 2 加）、跨项目只读链接（阶段 2 c）、项目组（阶段 3 d）、playbooks/自动晋升/后台整理（阶段 2+）。

**阶段 2**

- 自动召回 top-3（用户消息）；topics + 索引 + BM25；daily 笔记（只注入尾部/摘要）；`memory_search(scope="archive")` + `memory_read`；项目 active-work/教训模板；可选整理（预算封顶）；设置页查看/清空/导出/备份；`/memory` 命令；记忆用量显示。
- **项目级隔离增强**：**跨项目共享升级到 c**：`ProjectLink`（`~/.copie/project_links.json` 或注册表字段）显式只读共享（`visibility=shared` + topic/entry allowlist、有效期/撤销；仅记忆只读，不授予执行）；项目归档自动总结模板（`archive/`，含「可晋升候选」结构化小节）；项目内整理；按项目查看/导出/清空；孤儿/迁移修复工具；全局提升审阅（Personal 确认 + `source_project`）；**跨项目执行增强（4.5）**：`request_cross_project_access` 用户确认卡片/问题中心、`cross_project_grants`/`cross_project_revoke` 查看与撤销、`expiry_mode`/stale_ttl/max_lifetime/ops/memory_topics 配置、每项目 `require_user_confirm_cross_project`、审计查看器、更完整的 bash/路径解析与提示；**晋升增强（第 5 节）**：跨项目重复检测/置信度自动计算、`playbooks/<slug>.md` + 索引 hints + 检索、`memory_review` 审阅入口/设置页、冲突审阅、过期/stale、反馈调分/降级、可选自动晋升（默认关、probation）、可选小模型整理（默认关、预算封顶）。

**阶段 3**

- embedding/语义检索（可选、预算内）；保留策略/过期清理；记忆 diff/审阅；**晋升阶段 3**：效果评估（完成度/返工/纠正次数聚合）、可选 embedding 辅助去重/检索、playbook 导出 pi skill/项目模板（用户显式）、可选后台 consolidation（预算封顶）、跨机器同步/导出；可选仓库内只读镜像/导出（`<repo>/.copie/memory/`，非权威）；**跨项目共享可选 d/e**（项目组/共享工作区、只读镜像/契约仓库，按需）；跨项目共享契约自动同步（仍只读、显式）；多用户/多租户命名空间扩展；**跨项目执行阶段 3**：可选长期授权/策略模板/项目组级授权（用户显式、可撤销）、授权使用统计/异常提示、更细粒度路径规则（仍非 OS 沙箱，不默认硬隔离）。

### 3.12 风险

1. **记忆错误/过期**：写错的事实会长期存在 → 来源/日期、可更新/删除、重要决策可追溯会话/archive；提示词「以代码/事实为准，不凭记忆推断」；整理可审阅。
2. **污染/跨项目泄漏**：scope 校验在 Bridge（不信任工具参数）；按 scope 加载索引；路径 canonicalize 防穿越；注入矩阵测试；worker 不注入；项目 A/B 记忆默认互不可见；**跨项目执行软边界（4.5）**：默认拒绝 + 显式 grant（Personal dispatch/用户指令/确认）+ 审计 + 可撤销/过期，授权时只读目标记忆、不写对方、不复制。
3. **Token 超支**：注入硬上限 + 截断 + 监控；召回 top-k 小；不自动 LLM 摘要/embedding；整理默认关。
4. **压缩丢关键信息**：archive + active-work + core 重注入 + 摘要指令；`session_compact_failed` 不阻断并重试。
5. **用户手改格式/索引不一致**：Markdown 为准、索引可重建、容错解析、告警。
6. **并发写/损坏**：Bridge 单写者 + 文件锁 + 原子写 + 备份；每 scope 独立索引损坏不扩散。
7. **pi 钩子/版本变化**：`session_before_compact`/`session_compact`/`before_agent_start` 行为随版本变化 → 容错降级（拿不到原文就只存摘要/跳过 archive）。
8. **隐私**：记忆会进入模型上下文（经 provider）→ 用户可查看/清空；不存密钥；项目隔离。
9. **实现范围膨胀**：MVP 只做 L1 + 压缩联动 + 3 个工具 + 候选队列/晋升基础；BM25/自动召回/整理/playbooks/embedding 全部后置，避免一上来做「记忆平台」。
10. **全局晋升污染/过度泛化**：项目特例升为全局规则 → 默认半自动确认、准入/风险检查、跨项目重复证据、置信度/有效期、可降级/撤销/过期、冲突不覆盖、项目总管无 global 写权、备份/审计（第 5 节）。
11. **审阅疲劳/token 反弹**：候选队列/每日卡片/晋升数量封顶；MVP 零额外 LLM；后台整理/自动晋升默认关且预算封顶；不打断项目；用户可关闭（第 5 节）。
12. **项目记忆串味/越权**：项目 A 读到 B、或把项目细节提升到 global → 存储分桶 + 按 scope 加载索引 + Bridge 校验 + 显式提升（source_project）+ 默认无跨项目 link；跨项目执行/记忆访问软边界（4.5）默认拒绝 + 显式授权只读 + 审计；单测覆盖拒绝/授权场景（见 4.11）。
13. **project_id 与路径/注册表不同步**：根移动/重命名/孤儿目录 → 以 `project_id` 为准、canonical root 仅辅助；启动校验孤儿目录只读保留；归档/删除不删错。
14. **项目删除不可恢复**：默认归档/软删除；真正删除二次确认 + 备份/导出；`project_id` 不复用。

---

## 4. 项目级记忆隔离（多项目 / 多 Agent）

> 目标：每个项目有自己独立、可迁移、可归档/删除的记忆模块/副本，**避免项目间记忆混杂、串味、错乱**；同时保留 Personal 的全局视角与用户偏好连续性。

### 4.1 隔离模式总结与借鉴（调研结论）

| 模式 | 代表（公开知识，未在线核实） | 做法 | copie 采用 |
|---|---|---|---|
| 逻辑作用域（scope id + metadata filter） | Mem0（user/agent/run + metadata）、Zep（`group_id` + user/session） | 每条记忆带 scope id，查询按 id/过滤条件过滤 | **采用**：每条目强制 `scope`/`project_id`，Bridge 强制过滤 |
| 物理分区（namespace/collection/tenant） | Pinecone namespaces、Weaviate tenant、Qdrant collection、Mem0 多 collection | 按项目/租户独立目录/collection；查询只访问该分区 | **采用**：`projects/<project_id>/` 独立子树 + 独立 `index.json` |
| 私有默认 + 显式共享块 | Letta/MemGPT shared memory blocks（可附加给多个 agent、可只读） | 记忆默认归 agent；共享需显式挂载/授权 | **采用**：默认拒绝；阶段 2 `ProjectLink` 显式只读共享 |
| 层级规则文件（用户/项目/目录） | Claude Code `CLAUDE.md` 层级、Codex/AGENTS.md、OpenHands microagents | 用户级全局 + 项目/仓库级规则；子目录按需加载 | **采用**：global（USER/MEMORY/RULES）+ 项目子树；仓库内只放 AGENTS.md 静态规则 |
| 项目/组织知识库 + 会话隔离 | Devin Knowledge/Playbooks、ChatGPT Projects（未核实细节） | 项目/组织级持久知识 vs 会话上下文隔离；跨项目不自动共享 | **采用**：项目级持久记忆 + 会话级 active-work/archive 分开 |
| 时序有效性/冲突失效 | Zep/Graphiti 事实有效期与失效、Mem0 更新/去重 | 新事实使旧事实失效/更新；带时间与来源 | **采用**：`expires_at`/`supersedes`/`memory_update`；更具体 scope 优先（4.7） |
| 默认拒绝 + 查询前过滤 | 向量库多租户实践（tenant/namespace + 强制 filter） | 先限定分区再检索，不做「全库搜完再后过滤」 | **采用**：只加载调用者允许 scope 的索引；越权返回错误 |

**从 Alma 借鉴（多项目视角，见 1.3.1）**：每 thread 的 `active-work.md`/任务/归档隔离 → 项目子树的 `sessions/<session_id>/`；`tasks.json` 的 `threadId` 关联 → 统一 `project_id`；技能渐进披露 → 索引/按需读；薄核心 + topics → 项目 `MEMORY.md` + `topics/`；compaction-archive → 项目子树归档。**从 Muse 借鉴**：待联网核实（1.4）；暂只采用通用原则（薄核心、按需检索、作用域隔离、用户可控），不依赖专有实现。

### 4.2 设计原则

1. **项目记忆是项目资产**：每个项目独立记忆库（子树/索引/归档）；记忆默认不可跨项目读写；不把所有记忆糅合在一个全局库。
2. **默认拒绝 + 显式授权放行（记忆）**：读写/注入/检索均按调用者 scope 白名单；跨项目记忆访问必须显式授权（4.5 的跨项目执行 grant 只读目标项目相关记忆，或阶段 2 `ProjectLink` 只读共享），或经 Personal 转发并写入目标项目（带 `source_project`）。
3. **存储分桶 + 逻辑校验双保险（不是硬隔离沙箱）**：`projects/<project_id>/` 独立目录 + 独立索引桶（防串味/可迁移/归档），Bridge 每次校验 caller 角色/`project_id` 与目标 scope/路径（canonicalize 防 `..`/符号链接穿越）。**执行/文件访问是软边界**（4.5）：不做硬性物理隔离/死板路径限制；默认项目根内，有明确指令可跨目录执行并审计。
4. **单一写者**：Bridge 写（scope/项目锁 + 原子写）；项目总管只能写 own `project:<id>`；global 仅 Personal 写；worker 不写不注入；跨项目执行 grant 不放宽记忆写权限（不能写对方项目记忆）。
5. **全局只放跨项目事实**：用户偏好/铁律/跨项目约定/项目索引；项目细节留在项目；全局提升必须显式（记录 `source_project`）。
6. **与注册表共用 `project_id`**：`project_id` 是唯一主键；canonical root 仅用于创建时幂等匹配/并行代理分桶/跨项目授权目标解析；项目根移动/重命名不改记忆目录。
7. **生命周期完整**：项目归档只读、删除确认且 id 不复用；记忆可导出/备份；孤儿目录只读保留并告警；项目归档/删除时撤销相关跨项目 grant。
8. **规范与灵活平衡（v4）**：合理跨项目工作要允许（有明确指令时）；默认不放开（默认拒绝 + 可操作提示）；授权可追溯/可过期/可撤销；执行跨目录不等于可读写对方记忆；详见 4.5。

### 4.3 存储布局与归属（详 3.2）

- **global**：`~/.copie/memory/{MEMORY.md, USER.md, RULES.md, topics/, daily/, index.json}`（跨项目）。
- **项目**：`~/.copie/memory/projects/<project_id>/{MEMORY.md, topics/, daily/, sessions/<session_id>/, archive/, index.json}`（项目独立子树）。
- **Personal 会话**：`~/.copie/memory/sessions/<session_id>/{active-work.md, summary.md, compaction-archive/}`（不含项目细节，只存项目 id/摘要指针）。
- **项目总管会话**：`~/.copie/memory/projects/<project_id>/sessions/<session_id>/...`（在项目子树内，随项目归档/删除）。
- **Worker**：无长期记忆目录（会话 JSONL 由 pi 管理；任务结果回报项目总管）。
- **跨项目 grant / 审计（v4，4.5）**：`~/.copie/grants/cross_project.json`（Bridge 单写者，原子写；也可拆成每 grant 一文件）、`~/.copie/audit/cross_project.jsonl`（append-only；记录 allow/deny/grant/revoke/worker child grant）；均与记忆目录分开，不进注入上下文；项目归档/删除/授权过期时清理或标记失效。
- **为什么放 `~/.copie/memory/projects/<id>/` 而不是项目仓库**：不污染仓库/不被 git 提交或分支切换影响/不随仓库删除丢失；多项目统一备份/检索/权限；与项目注册表/归档同一 ~/.copie；项目根可移动。**仓库内只放 `AGENTS.md` 类静态规则**（pi 原生加载、可 code review）；阶段 3 可选「导出/只读镜像到 `<repo>/.copie/memory/`」，不是权威。
- **主键与 canonical root**：`project_id` 来自 `~/.copie/projects/<project_id>.json`；`canonical root`（git toplevel/规范化 cwd）在注册表内唯一映射到 `project_id`（`project_create` 同 root 幂等返回已有项目）；并行代理的 `coordination.rs` 按 canonical root 分桶，记忆按 `project_id` 分桶；`SubagentRecord.project_id` / `COPIE_PROJECT_ID` 绑定项目总管会话到记忆 scope。
- **重叠/嵌套根**：同一 canonical root 只能有一个 `project_id`（幂等）；两个不同 canonical root 互相包含（monorepo 子项目）视为两个独立项目（各自隔离），需要共享则显式 `ProjectLink`，不自动合并记忆。

### 4.4 作用域与读写权限矩阵

| 能力 | Personal | 项目总管（own project） | 项目总管（其他项目） | Worker |
|---|---|---|---|---|
| 注入 global core/USER | ✅ 每回合 | ✅ USER/RULES 子集（≤0.5k） | 同左（只读 global） | ❌ |
| 注入项目记忆 | ❌ 不自动注入（项目摘要来自注册表） | ✅ own `MEMORY.md` ≤1k + 台账指针 | ❌ | ❌ |
| `memory_search` 默认 scope | `global`（可显式 `project:<id>`/`all`） | own `project:<id>`（可显式只读 `global`） | 默认拒绝；有跨项目 grant（4.5）时可只读授权范围（默认 MEMORY/topics/archive 摘要，按 allowlist） | ❌ 无工具 |
| `memory_read` | global + 任意项目（显式，审计） | own project 子树 + global 只读 | 默认拒绝；有 grant 时只读授权 topic/文件（不含 sessions/daily 除非显式） | ❌ |
| `memory_save/update/forget` | global + project（创建/用户回答/转达结论，带 `source`） | own project only | **永远拒绝**（即使有跨项目执行/文件写 grant；不写对方项目记忆、不复制对方记忆进己方） | ❌ |
| 项目归档/删除 | ✅（确认） | ❌（由 Personal/用户） | ❌ | ❌ |
| 跨项目链接（阶段 2） | ✅ 创建/撤销 `ProjectLink` | 仅链接声明的对方 `shared` topic/条目只读 | ❌ | ❌ |
| 跨项目执行/文件访问（4.5） | 创建/撤销/查看 grant（dispatch 声明、用户指令/确认） | own 项目根内自由；跨目录需有效 grant（授权 ops/路径内）；可请求授权 | 同项目总管（需目标 grant，非自动）；worker 需 narrowed child grant | 仅被下放 child grant 时在授权范围内执行；无记忆工具 |

- **项目 A 的 Agent 能否读项目 B 的记忆**：**默认不能**（即使同一用户、同一 cwd 上级目录）；只有存在有效 `ProjectLink`（阶段 2，只读、allowlist、可过期/撤销）、有效跨项目执行 grant（4.5，只读目标项目相关记忆，按 allowlist，不含 sessions/daily 除非显式），或 Personal 把 B 的结论转发并写入 A（带 `source_project`）时，A 才能看到 B 的某个结论/相关记忆，且不是 live 全量读取。
- **项目 A 的 Agent 能否到项目 B 目录执行**：**默认不能**（cwd/root 为 own project），但**有明确指令授权时可以**（Personal dispatch 声明 / 用户直接指令 / 用户确认；见 4.5）；授权内可读写/执行目标路径，写审计；无授权返回 `E_SCOPE_AUTH_REQUIRED` 并给出如何授权的提示；不是硬性路径沙箱。
- **Personal 跨项目读取**：允许用于协调/汇总/代答，但结果**不自动注入**到任何项目总管上下文；需要给项目 A 时由 Personal 显式写入 A 的项目记忆（`source_project=B`、只读快照）或发消息指针。
- **跨项目关联（前后端关联项目）**：**选项对比与推荐见 4.4.1（已采纳）**；本节只列机制要点：
  1. **MVP（推荐，对应 4.4.1 方案 a+b）**：不建立 live 读取；跨项目信息由 Personal 读取两端后转发结论并写入目标项目（带 `source_project`/`source_entry_id`）或经 `project_dispatch` 传指针；共享的用户偏好/规范放 global（只读）。
  2. **阶段 2：`ProjectLink` 只读共享（方案 c）**：`~/.copie/project_links.json`（或注册表字段）记录 `{link_id, from_project_id, to_project_id, kind: depends_on|related|shared_contract, shared_topics: [...], shared_entry_ids?: [...], read_only: true, created_by: personal|user, created_at, expires_at?, status}`；项目总管调用 `memory_search(scope="project:<peer>", link_id=...)` / `memory_read` 时 Bridge 校验链接有效且目标条目 `visibility=shared`（或在 allowlist topic 内）；只能读、不能写、不能列未共享条目；链接由 Personal/用户创建/撤销，审计记录。
  3. **共享契约文件**：项目 `topics/interfaces.md` 等可标 `visibility=shared`（或 frontmatter `shared: true`）供链接项目只读；变更由所属项目负责，链接方只读。
  4. **阶段 3 可选：项目组/共享工作区（方案 d）**：3+ 强关联项目/产品线才考虑，见 4.4.1。
- **共享边界**：global 的用户偏好/铁律可被所有项目读取（只读）；项目间不共享 memory 库；Personal 是唯一能读所有项目的角色（审计）。

### 4.4.1 跨项目共享：选项、对比与推荐（已采纳：默认 a+b、阶段 2 c、阶段 3 d）

**问题背景（什么场景需要跨项目共享）**：

- **同一产品的关联项目**：前端项目 A 与后端项目 B 要改同一个接口契约（字段/错误码/版本/鉴权）——A 需要 B 的接口定义，B 需要 A 的调用约束。
- **多项目共享偏好/规范**：用户偏好（回答风格、语言、审批习惯）、团队规范（发布前跑全量测试）、技术栈约定（pnpm/目录结构）等，所有项目都应一致。
- **共享组件/设计系统/公共库/数据字典**：设计系统项目的 token、公共库的 API、多个服务共享的数据模型。
- **同一产品线多个子项目/服务**：长期协作、共享发布日历/契约/决策。
- **临时协作**：项目 A 只需项目 B 的某个架构结论/数据模型，一次性同步即可。
- **要避免**：把 B 的项目细节自动灌进 A（串味）、A 误改 B 的记忆、共享内容过期后两边不一致。

**可选方案（大白话 + 术语）**：

| 方案 | 大白话 / 术语 | 怎么工作 | 例子 |
|---|---|---|---|
| **a. 不共享（完全隔离 + Personal 转达）** | 各项目记忆库完全独立；跨项目靠 Personal 当协调员转发/复制结论（broker + copy） | A/B 各自 `projects/<id>/`；Personal 读两端后把结论 `memory_save(scope=project:A, source_project=B)` 写入目标或发消息；A 永远不能直接读 B | A 要 B 的接口摘要 → Personal 摘一段写进 A 的 `topics/interfaces.md` |
| **b. 全局共享层（global shared layer）** | 只把跨项目通用内容放 global；所有项目只读 | global `USER.md`/`MEMORY.md`/`RULES.md`/`topics/`；Personal 写、所有项目总管只读注入/检索；项目私有细节不放 global | 用户偏好「中文、先给结论」；规范「发布前跑全量测试」；技术栈「pnpm」 |
| **c. 显式声明关联的只读共享（ProjectLink / 关联项目组）** | A 声明 B 为关联项目；B 指定 topic/条目对 A 只读可见，可撤销 | `~/.copie/project_links.json`：`{link_id, from:A, to:B, kind, shared_topics, shared_entry_ids, read_only:true, expires_at?, status}`；B 的条目/topic 标 `visibility=shared`；A 通过 `memory_search(scope="project:B", link_id=...)`/`memory_read` 只读；Bridge 校验 link + allowlist；不能写/不能列未共享 | 前端 A 只读后端 B 的 `topics/interfaces.md`；共享组件只读设计系统项目的 `tokens.md` |
| **d. 共享工作区/项目组（group / team workspace）** | 把 A、B、C 放进同一个 group，组内共享一块区域（group memory），成员按角色读写 | `ProjectGroup{group_id, name, members[], shared_scope}`；组内共享 `groups/<group_id>/`（规范/契约/决策/任务板）；成员可读写或只读；跨组仍隔离 | 同一产品线 4 个子项目共享「产品线规范/接口契约/发布日历」 |
| **e. 其他方式（补充/不推荐默认）** | ① 复制/快照同步（export/import/Personal 复制）；② 共享契约仓库/只读镜像（repo 内 `contracts/` 或独立 memory repo）；③ 事件/订阅（B 变更发布，A 订阅后更新本地副本）；④ 同一仓库直接合并为一个项目；⑤ 共享块（Letta shared block 式挂载，属 c 的变体） | 各自机制；e 通常是 a/c 的补充 | 接口契约放仓库 `contracts/openapi.yaml` 供两端读；monorepo 子项目直接同一 `project_id` |

**对比**：

| 方案 | 隔离性/安全性 | 便利性 | 成本/复杂度 | 适用场景 | 主要风险 |
|---|---|---|---|---|---|
| a 不共享 + Personal 转达 | 最高（零跨项目读） | 低-中（需 Personal 转发，可能滞后） | 最低（MVP 已有） | 独立项目、敏感项目、一次性协调、默认 | 重复、同步滞后、Personal 负担 |
| b 全局共享层 | 高（只读、Personal 写） | 中-高（偏好/规范自动一致） | 低 | 用户偏好/团队规范/跨项目铁律 | 把项目细节误放 global 污染所有项目 |
| c ProjectLink 只读共享 | 高（显式 link + allowlist + 只读 + 可撤销/过期） | 中-高（按需实时读共享 topic） | 中（维护 link/shared 标记/审计） | 明确依赖：前后端契约、共享组件/设计系统、上下游 | link 滥用/过期/共享范围过大；单向只读 |
| d 项目组/共享工作区 | 中（组内共享，跨组隔离） | 高（多项目统一共享区） | 高（组管理/权限/冲突/审计） | 3+ 强关联项目/产品线/团队长期协作 | 大杂烩、权限/写冲突、隔离弱于 c |
| e 复制/镜像/契约仓库/事件/合并 | 视实现（镜像/仓库可高；复制易漂移） | 中 | 中 | 契约文件、monorepo、导出备份 | 双写/过期/同步成本；同一仓库应直接合并 |

**推荐（已采纳，v10）**：

1. **默认（MVP，阶段 1）：a + b 组合**——项目间默认完全隔离（a）；只有用户偏好/跨项目规范/跨项目铁律放 global 只读共享（b）；跨项目信息由 Personal 读取两端后转发结论并写入目标项目（带 `source_project` 的只读快照），不合并记忆库。**理由**：隔离最强、零额外机制、符合「每个项目独立记忆」；覆盖大多数场景（偏好一致 + 项目细节不串味）。
2. **明确依赖时升级（阶段 2）：c（ProjectLink 只读共享）**——适用于同一产品前后端 A/B 共享接口契约、共享组件/设计系统、明确上下游依赖。由 Personal/用户创建 link，B 将指定 topic/entry 标 `visibility=shared`；A 只读、allowlist、可撤销/过期、审计；不能写、不能列未共享。**理由**：比 d 简单、隔离可控、比 a 实时、比 b 精细。
3. **3+ 强关联项目/产品线/团队长期协作（阶段 3，可选）：d（项目组/共享工作区）**——只有 c 不够（多个项目频繁共享多类内容、需要组级权限/共享区）才上；需要组管理/权限/冲突/审计，MVP 不做。
4. **e 作为补充**：接口契约/设计 token 等文件型内容优先放仓库 `contracts/`/`AGENTS.md` 或只读镜像（可 code review、随仓库走）；**若 A/B 实际同一仓库/同一产品代码库 → 直接合并为一个项目（同一 `project_id`/canonical root）**，不要用跨项目共享模拟；复制/事件订阅默认不做（易双写漂移）。
5. **判断口诀（决策流程）**：
   - 共享的是用户偏好/通用规范？→ **b**
   - 同一仓库/同一代码库？→ **合并为一个项目**
   - 项目私有信息、一次性协调？→ **a（Personal 转发/复制结论）**
   - 明确依赖的接口/契约/共享组件，需实时只读？→ **c（阶段 2）**
   - 3+ 强关联项目/产品线长期共享多类内容？→ **d（阶段 3）**
   - 文件型契约/规范？→ 仓库内 `contracts/`/`AGENTS.md` 或只读镜像（e 的补充）
6. **不要做的事**：默认开 live 跨项目全量读；把项目 A 的私有记忆自动放进 global；让项目总管直接写其他项目；把两个项目记忆库合并；无 allowlist/无过期的 link。
7. **注意（执行 ≠ 记忆共享）**：跨项目**执行/文件访问**（到 B 目录改代码等）不由 `ProjectLink` 授予，而由 4.5 的跨项目执行 grant（Personal dispatch / 用户指令 / 用户确认）授权；`ProjectLink` 只授予**记忆只读共享**；授权跨项目执行时默认附带目标项目相关记忆只读（grant 内 `memory_access`），但**永远不能写对方项目记忆**、不复制对方记忆到己方。

### 4.5 跨项目/跨目录执行与记忆访问：软边界与显式授权（规范 vs 灵活）

> 产品负责人修正（v4）：跨项目共享方案采纳，但**规则不能写死**。跨项目工作真实存在（例如同一产品前端 A 的任务要改后端 B 的接口契约/共享库，项目总管需要跑到 B 目录执行），应允许；前提是**有明确任务指令**（来自 Personal 的 dispatch 声明，或用户直接指令/确认）。不做硬性物理隔离或死板路径限制，也不完全放开：**默认在自己项目 scope/根目录内；有明确授权时可跨；放行写审计；无授权默认拒绝并给出可操作提示**。

#### 4.5.1 两个边界要分开（避免混淆）

| 边界 | 默认 | 授权后 | 性质 |
|---|---|---|---|
| **执行/文件访问**（读写文件、bash、跨目录工作） | 项目总管 cwd=own project root，仅 own root 内自由 | 有有效 grant 时，可在授权 ops/路径内读写/执行目标项目目录；写审计 | **软边界（策略层）**：不是 OS 沙箱/chroot/ACL，不移动文件、不阻止用户手改；默认拒绝 + 显式授权放行 |
| **记忆读写**（`memory_*`、注入、索引） | own project 读写 + global 只读；跨项目记忆默认拒绝 | 有跨项目执行 grant 时，可**只读**目标项目相关记忆（allowlist）；`ProjectLink`（阶段 2）只读 shared topic/条目 | **默认拒绝 + 授权只读**：永远不能写对方项目记忆；不把对方记忆内容复制/镜像进自己项目 `MEMORY/topics`；不合并记忆库 |

- **「物理分桶」不是安全沙箱**：`projects/<project_id>/` 独立子树 + 独立索引是记忆存储分桶（防串味/可迁移/可归档），不是把项目文件锁死；跨项目执行由策略/授权控制，不是硬性路径限制。
- **执行授权不放宽记忆写权限**：即使 grant 允许在 B 目录写代码，项目总管 A 也不能 `memory_save/update/forget` B 的项目记忆；B 的记忆由 B 的项目总管或 Personal 写。
- **不复制对方记忆**：A 可在自己的任务记录/`active-work`/回报里写指针（如「契约见 `project:B/topics/interfaces.md`」）或自己的结论，但不把 B 的记忆条目内容抄进 A 的 `MEMORY.md`/`topics/`；跨项目结论由 Personal 汇总/转发（带 `source_project`）写入合适 scope，或由 B 的项目总管自己记录。

#### 4.5.2 授权来源（谁可以授权）

| 来源 | 触发方式 | `granted_by` | 默认范围 / 有效期 | 证据 |
|---|---|---|---|---|
| **Personal dispatch** | `project_dispatch(project_id, task, involved_projects?, allowed_roots?, ops?, memory_topics?, expiry_mode?, stale_ttl?, max_lifetime?)` 声明本次任务涉及的项目/目录/操作 | `personal` | 目标项目/根 + ops（默认 `read,write,exec`，可缩小）；**`expiry_mode=task`（默认）**：任务完成/settle/result/取消时失效，同一任务多回合有效；**不再默认 2h TTL**；时间兜底：默认 24h 空闲超时（滑动）+ 7d 最长寿命（可配）；可撤销 | dispatch message id（及用户原消息 id 若来自用户） |
| **用户直接指令** | 用户在项目会话或 Personal 对话明确说「去 B 目录改 X」「帮 A 改 B 的接口」 | `user` | 目标路径/项目 + ops；默认 `task`（当前任务结束/会话结束失效）；用户可选 `once`/`session`；只有用户明确说「以后都可以/长期」才 `long_term`（可见/可撤销，默认无固定到期，30 天提醒复核）；不再默认 2h | user message id + 原话 quote |
| **用户确认** | 项目总管/Personal 请求授权（`request_cross_project_access` → 用户确认卡片/`ask_user`）后用户确认 | `user_confirm` | 用户可选 `once`（一次性）/`task`（当前任务，默认）/`session`（当前会话）/`long_term`（长期，仅用户显式）；ops/路径按请求 | question_id / confirm id |
| **关联项目声明（阶段 2）** | `ProjectLink`（4.4.1 c） | `project_link` | **仅记忆只读**（shared topic/条目）；不授予文件执行 | link_id |
| **长期规则（仅记忆只读，谨慎）** | 用户明确全局规则「A 可只读 B 的某 topic」 | `user`/`rule` | 仅只读某 topic/条目；不授予写/执行；可撤销 | 规则条目 id |

**授权有效期设计分析（v5，为什么不再默认 2 小时 TTL）**：

- **TTL 想解决的真需求**：① 授权是任务级临时通行证，任务结束应收回（最小权限）；② 防遗忘/长期敞口（用户/Personal 授权后忘了撤销、项目切换/跨天后旧授权仍在）；③ 异常退出/崩溃/未正常 settle 时兜底失效；④ 缩小误用/提示注入后的越权窗口；⑤ 对齐项目生命周期（归档/删除/根移动后旧授权不应继续）；⑥ 审计可解释（何时失效/为何失效）。
- **哪些是过度设计**：把**固定墙钟 TTL（2h）当主失效机制**——短任务结束后授权还多留 2h（多余敞口），长任务 2h 中途被腰斩（误伤）；所有来源一刀切同一 TTL（Personal dispatch、用户指令、用户确认、ProjectLink、worker child 生命周期不同）；强制频繁续期/打扰用户。
- **如果永久授权直到手动撤销**：一次「帮 A 改 B 接口」后授权永久留着，A 之后任何任务都能写 B；用户忘记撤销；多项目并行/跨天后 grant 列表膨胀；崩溃/会话异常结束无 settle 时永远 active；项目归档/根移动后旧 grant 仍指向旧路径；worker 子 grant 永久残留；被误用/提示注入时可长期利用。
- **2h 的问题**：没有依据（编码任务从几分钟到几天，2h 既非典型时长也非安全量化结果）；长任务（大型重构/全量测试/前后端联调/隔夜构建/跨天任务）中途失效 → 任务中断/反复请求授权/体验差；短任务又多留敞口。**2h 不合理作为统一默认值**。
- **推荐（v5）**：**生命周期优先 + 时间只做兜底**：
  1. 主失效：`expiry_mode=task`（默认，任务完成/settle/result/取消失效；多回合有效）；用户可选 `once`/`session`/`long_term`；worker child 继承父生命周期且不能更长；项目归档/删除/会话结束立即失效；`ProjectLink` 沿用自身有效期。
  2. 时间兜底（防崩溃/遗忘）：默认 `stale_ttl` **24h 无授权活动**自动失效（活动=该 grant 下跨项目操作/任务回合活动，滑动续期，长任务不会 2h 中断）；`max_lifetime` 默认 **7d**（可配，活跃可续；超过需 Personal/用户确认）；长期授权仅用户显式，不受 max_lifetime 限制但可见/可撤销/30 天提醒复核。
  3. 可配置：敏感项目可调短 `stale_ttl`（如 1h/2h）或 `require_user_confirm_cross_project=true`；长任务可调长 `max_lifetime`；**2h 仅作为可选短 TTL，不是默认**。
  4. 失效原因写入审计：`task_end|session_end|once_used|stale|max_lifetime|revoked|archive|root_changed|expired`。
- **代价/风险**：依赖生命周期钩子（settle/result/会话关闭/归档）可靠；异常退出靠空闲兜底（最多 24h 窗口，可配短）；7d 最长寿命需续期（可配）；实现比单一 `expires_at` 稍复杂（`expiry_mode` + `stale_ttl` + `max_lifetime` + 活动时间），但语义更合理。

- **默认授权策略**：Personal dispatch 声明涉及项目时**自动创建 grant**（因为来自 Personal 的明确任务指令；若项目设置 `require_user_confirm_cross_project=true` 则需用户确认）；用户直接指令/确认也可创建；无任何来源则拒绝。默认 `expiry_mode=task`，不再默认 2h TTL（见上）。
- **范围最小化**：grant 绑定 `from_project_id`（项目总管自己的项目）、目标 `target_project_id`/`target_root`、`allowed_paths?`（默认目标根，可限定子路径如 `src/api`、`contracts/`）、`ops`（`read`/`write`/`exec` 子集）、`memory_access`（只读目标项目，默认 `MEMORY.md`+`topics/`+`archive/` 摘要，默认不含 `sessions/`/`daily/`，可用 `topics` allowlist 进一步限定）。
- **一次性 vs 任务级 vs 会话级 vs 长期**：默认 `task`（随任务结束/settle/取消失效）；`once`（首次跨 scope 操作后消费）；`session`（当前会话结束失效）；`long_term` 只有用户明确长期授权才允许（默认无固定到期，可见/可撤销/30 天提醒复核）；时间兜底 `stale_ttl=24h` 空闲 + `max_lifetime=7d`（可配，见上）；项目归档/删除/根变化自动撤销相关 grant。
- **Worker 下放**：默认不继承；项目总管派 worker 时可在 `subagent`/`swarm` 参数带 `grant_id` + 目标（或 `cross_project` 声明），Bridge 创建 **child grant**：`parent_grant_id`、范围/ops 只能**相等或更窄**、同 expiry；worker 无 grant 时跨目录默认拒绝；父 grant 撤销/过期 → 子 grant 同步失效；审计记父子 grant。

**Grant 数据结构**（`~/.copie/grants/cross_project.json`，Bridge 单写者/原子写/文件锁）：

```json
{
  "version": 1,
  "grants": [
    {
      "grant_id": "grant-<uuid8>",
      "from_project_id": "proj-a",
      "target_project_id": "proj-b",
      "target_root": "/canonical/root/b",
      "allowed_paths": ["src/api", "contracts/"],
      "ops": ["read", "write", "exec"],
      "memory_access": {
        "scope": "project:proj-b",
        "mode": "read_only",
        "include": ["MEMORY.md", "topics/", "archive/"],
        "topics": ["interfaces", "architecture"]
      },
      "granted_by": "personal|user|user_confirm|project_link",
      "evidence": {"message_id": "...", "question_id": "...", "quote": "..."},
      "task_id": "...",
      "session_id": "project-manager-session",
      "parent_grant_id": null,
      "expiry_mode": "task|once|session|long_term",
      "stale_ttl_ms": 86400000,
      "max_lifetime_ms": 604800000,
      "last_used_at": "...",
      "created_at": "...",
      "expires_at": null,
      "expired_reason": null,
      "status": "active|used|expired|revoked",
      "revoked_by": null
    }
  ]
}
```

#### 4.5.3 判定流程（伪代码）

```text
handle_request(caller, tool, args):
  caller = resolve_caller()  # Bridge 绑定 role/session_id/project_id/cwd/root，不信任模型参数
  target = resolve_target(tool, args)  # 规范化路径/项目/root；canonicalize；解析 op

  # ---- 0) 角色基线（与是否跨项目无关）----
  if caller.role == worker and tool in memory_tools: deny E_SCOPE_DENIED
  if caller.role == personal and tool in {bash, edit, write}: deny E_ROLE_TOOL_DENIED

  # ---- 1) 记忆访问（独立判定；默认拒绝 + 授权只读）----
  if is_memory_tool(tool):
    if caller.role == personal:
      allow + audit(cross_project_memory_read)   # Personal 可读所有项目用于协调，不自动注入
    if target.scope == global:
      if is_write(tool): allow only personal else deny E_SCOPE_DENIED
      else allow(read)  # 项目总管只读 global
    if target.scope == caller.project_scope:
      allow  # own project 读写（按角色/工具）
    if target.scope == other_project:
      if is_write(tool): deny E_SCOPE_DENIED  # 永远不能写对方项目记忆
      grant = find_active_grant(caller, target.project_id, op="read",
                                require_memory_allow=target.topic/file)
      if grant: allow(read_only) + audit(memory_read_with_grant)
      else: deny E_SCOPE_AUTH_REQUIRED + hint(how_to_authorize, required={target_project, ops:["read"]})
    if target.scope == "archive": allow only own session archive

  # ---- 2) 执行/文件访问（软边界；默认拒绝 + 显式授权放行）----
  if is_file_or_exec_tool(tool):
    # 2a) 在本会话/own root 内：放行
    if within(caller.root, target.path) or target.root == caller.root:
      allow
    # 2b) 跨 root：需要有效 grant（或从当前用户消息解析）
    else:
      grant = find_active_grant(caller, target.root, op=target.op, path=target.path)
      if grant == null and user_message_explicitly_authorizes(caller, target.root, target.op):
        grant = create_grant(from=caller, target=target.root, ops=[target.op],
                             granted_by="user", evidence=current_user_message_id,
                             expiry_mode="task", stale_ttl=24h, max_lifetime=7d)
      if grant == null:
        # 尝试向 Personal/用户请求（工具 request_cross_project_access 可先创建 pending）
        deny E_SCOPE_AUTH_REQUIRED + hint({
          required: {target_project_id?, target_root, ops, paths},
          how_to_authorize: [
            "Personal: project_dispatch 声明 involved_projects/allowed_roots/ops",
            "用户: 在对话中直接明确指示（如“去 <路径/项目> 改 <文件>”）",
            "用户确认: 调用 request_cross_project_access 由用户确认",
            "阶段 2: ProjectLink 仅授予记忆只读共享，不授予文件执行"
          ],
          request_tool: "request_cross_project_access"
        })
      # 2c) 授权内：校验 ops/路径/expiry/status；放行 + 审计
      if target.op not in grant.ops or not within_any(grant.allowed_paths, target.path):
        deny E_SCOPE_AUTH_REQUIRED + hint(required={ops, allowed_paths})
      if grant.once and already_used(grant): deny E_SCOPE_AUTH_REQUIRED
      allow + audit(cross_project_op, grant_id, target_path, op, tool)
      if grant.once: mark_used(grant)

  # ---- 3) 其它工具/消息按既有规则 ----
```

**关于 bash/exec 的诚实说明**：跨项目路径校验是**尽力而为的策略层**（检查 cwd、明显路径参数/`cd`/重定向等）；任意 shell 脚本难以完全解析，**不声称是安全沙箱**。检测到目标路径超出 own root 且无 grant → 拒绝并给提示；检测不到但事后审计/审计日志可发现异常；敏感项目可配 `require_user_confirm_cross_project` 或更严格策略（不默认）。不阻止用户手动在外部编辑器修改文件。

**可操作提示（错误载荷示例）**：

```json
{
  "error": "E_SCOPE_AUTH_REQUIRED",
  "message": "跨项目/跨目录访问需要明确授权：请让 Personal 派发时声明涉及项目，或由用户直接指令/确认。",
  "required": {"target_project_id": "proj-b", "target_root": "/.../b", "ops": ["write"], "paths": ["src/api"]},
  "how_to_authorize": [
    "Personal 调用 project_dispatch(..., involved_projects=[\"proj-b\"], allowed_roots=[\".../b\"], ops=[\"read\",\"write\",\"exec\"], task=...) ",
    "用户在本对话明确指示：去 proj-b 的 src/api 改 X",
    "调用 request_cross_project_access 发起授权请求，由用户确认",
    "阶段 2：ProjectLink 仅可只读共享记忆，不能执行文件操作"
  ],
  "request_tool": "request_cross_project_access"
}
```

#### 4.5.4 工具/接口与审计

| 工具/接口 | 调用者 | 作用 |
|---|---|---|
| `project_dispatch(..., involved_projects?, allowed_roots?, ops?, memory_topics?, expiry_mode?, stale_ttl?, max_lifetime?)` | Personal | 派发时声明涉及项目/目录/操作 → Bridge 创建 task 级 grant（`granted_by=personal`，记录 dispatch/用户消息证据）；`expiry_mode=task` 默认，任务结束/settle 失效；时间兜底 24h 空闲 + 7d 最长寿命（可配） |
| `request_cross_project_access(target_project_id?/target_root?, ops[], reason, paths?/topics?)` | 项目总管 | 发起跨项目访问请求：若当前用户消息/已有 dispatch grant 已覆盖 → 直接批准并创建 grant（`granted_by=user`）；否则创建 pending 请求并通知 Personal/用户确认；未批准前不能跨 |
| `cross_project_grants(project_id?/grant_id?)` | Personal（全部）/项目总管（仅 own 相关） | 查看 active/pending/expired/revoked grant（谁授权、范围、ops、有效期、是否一次性、证据） |
| `cross_project_revoke(grant_id)` | Personal/用户 | 撤销 grant（含子 grant 级联）；立即生效；写审计 |
| 用户直接指令（非工具） | 用户 | 在项目会话/Personal 对话明确指示 → Bridge/扩展记录 message id + 原话作为证据，创建任务级 grant（`granted_by=user`） |
| 审计 `~/.copie/audit/cross_project.jsonl` | Bridge 自动（append-only） | 记录 grant 创建/批准/拒绝/撤销/过期、跨项目文件操作 allow/deny、worker child grant、跨项目记忆读取；字段：`{ts, grant_id?, actor_role, actor_session_id, from_project_id, target_project_id?, target_path, op, tool, task_id?, message_id?, granted_by?, decision: allow|deny|request|approve|revoke|expire, reason?, evidence?}` |

- **审计可追溯**：谁授权（`granted_by` + `evidence` message_id/question_id/quote）、授权范围（目标项目/root/`allowed_paths`/`ops`/`memory_access`）、有效期/是否一次性、是否下放 worker（`parent_grant_id`）；拒绝也记录（含 hint 原因）。
- **可见/可撤销**：Personal 可查看全部 grant 并撤销；项目总管可查看 own 相关 active grant；项目归档/删除、会话结束、任务 settle、`once` 使用、空闲超时（默认 24h）/最长寿命（默认 7d）/手动撤销均失效并写审计原因；阶段 2 可在设置/项目面板展示 active grants 与撤销按钮。
- **审计容量**：append-only JSONL，按大小/时间滚动（如单文件 ≤5MB，保留 30 天或最近 10k 条，可配）；不记录完整命令原文/密钥，只记录路径/工具/决策/证据 id。

#### 4.5.5 记忆层面规则（与 4.4/4.6 对齐）

- **被授权跨项目执行时**：项目总管 A 可用 `memory_search(scope="project:B", grant_id=...)` / `memory_read(file, grant_id=...)` **只读** B 的相关记忆：默认 `MEMORY.md` + `topics/` + `archive/` 摘要；默认不含 B 的 `sessions/`（含 compaction-archive）与 `daily/`，除非 dispatch/用户显式授权；可按 `memory_topics` 进一步 allowlist。
- **永远不能写 B 的记忆**：`memory_save/update/forget` 目标 B → `E_SCOPE_DENIED`（即使 grant 包含 B 目录写权限）；B 的记忆由 B 的项目总管或 Personal 写。
- **不复制对方记忆**：A 不把 B 的记忆条目内容写入 A 的 `MEMORY.md`/`topics/`；A 自己的任务记录/`active-work`/回报只能记**指针**（`project:B/topics/interfaces.md`）或本任务自己的结论；跨项目结论由 Personal 汇总/转发（`source_project`）写入适当 scope，或由 B 的项目总管自己沉淀。
- **Personal 汇总**：A 回报结果给 Personal；Personal 决定是否写入 A 的项目记忆（带 `source_project=B`）、B 的项目记忆（由 Personal 写，带 `source_project=A`）或 global 晋升候选；**不把两个项目记忆库合并**。
- **ProjectLink（阶段 2）**：只授予记忆只读共享（shared topic/条目），不授予文件执行；执行跨项目仍需 4.5 的 grant。
- **检索/读取预算**：授权跨项目记忆读取仍受每回合 search/read 上限与单次 ≤1.5k tokens 限制（与 own project 检索共享预算或单独 ≤1 次/回合、≤1k tokens，可配）；不自动注入到 A 的上下文（仅按需 read）。

#### 4.5.6 测试要点（实现阶段必须覆盖）

1. **own scope 放行**：项目总管在 own root 内读写/执行无需 grant；无 `E_SCOPE_AUTH_REQUIRED`。
2. **默认拒绝 + 可操作提示**：跨 root/其他项目无 grant → 返回 `E_SCOPE_AUTH_REQUIRED`，载荷含 `required`/`how_to_authorize`/`request_tool`；审计记录 deny；路径 `..`/符号链接/绝对路径 canonicalize 后仍拒绝。
3. **Personal dispatch 授权与生命周期**：`project_dispatch(involved_projects=[B], ops=[read,write])` 创建 grant（`expiry_mode=task`）；A 可在 B 的 `allowed_paths` 内读写/执行；超出路径/ops 拒绝；任务 settle/result/取消立即失效；**长任务（>2h）只要任务活跃/有跨项目操作不会因 2h 失效**；空闲 24h 失效；超过 7d 最长寿命需续期；项目归档/删除/根变化/手动撤销失效；失效原因写审计。
4. **ops 粒度**：只给 `read` → 拒绝写/执行；给 `write` → 允许写文件但**拒绝写 B 记忆**（`E_SCOPE_DENIED`）；给 `exec` 仅执行；不隐式包含其他 op。
5. **用户直接指令/确认与授权模式**：用户在项目会话明确说「去 B 的 src/api 改 X」→ 创建 `granted_by=user`、绑定 message id/quote、默认 `expiry_mode=task`；用户可选 `once`/`session`/`long_term`（仅显式长期）；不会自动继承给其他会话/任务；用户确认卡片（`request_cross_project_access`）批准后生效；拒绝/超时则不生效；默认不设 2h 固定 TTL。
6. **worker 下放**：worker 无 grant 跨 root 拒绝；带 `grant_id` 创建 child grant 范围/ops 不能大于父、同 expiry；父撤销/过期级联子失效；worker 仍无记忆工具。
7. **记忆只读边界**：有 grant 时 A 可只读 B 的 `MEMORY.md`/`topics`/`archive` 摘要；默认读不到 B `sessions/`/`daily/`（除非显式）；不能 `memory_save/update/forget` B；不能把 B 条目复制进 A 的 `topics`（只能记指针/自己的结论）；Personal 可读 B 并转发（`source_project`）。
8. **ProjectLink 与 grant 正交**：`ProjectLink` 只允许记忆只读 shared topic/条目，不允许文件执行；跨目录执行必须另有 grant。
9. **审计**：allow/deny/grant/approve/revoke/expire/worker child grant/跨项目记忆读取均写 `~/.copie/audit/cross_project.jsonl`；字段完整（谁/范围/证据/decision）；不记录密钥/完整命令；滚动/上限生效；重启后 active grant 恢复、过期清理。
10. **生命周期/并发**：项目归档/删除撤销相关 grant；会话结束/任务 settle 失效；撤销立即生效；grant 存储与审计原子写/锁/损坏容错；无 grant 不阻塞 own scope；不把策略层当 OS 沙箱（用户仍可外部改文件）。

#### 4.5.7 风险与平衡

1. **bash 绕过/路径解析不完整**：策略层只能尽力检测（cwd/显式路径），复杂 shell 可绕过 → 文档明确不是安全沙箱；敏感项目可配更严格策略/用户确认；审计留痕；不默认硬性封锁以免误伤合法跨项目任务。
2. **授权膨胀/长期不撤**：默认 `expiry_mode=task` + 24h 空闲兜底 + 7d 最长寿命（可配）+ `once`/`session` 选项 + 可撤销；不再默认 2h TTL（避免长任务中断/短任务留尾巴）；长期授权需用户明确且可见/可撤销/30 天提醒复核；`cross_project_grants` 可见；项目归档/删除自动撤销。
3. **worker 下放滥用**：child grant 只能收窄、同 expiry、父撤销级联；审计父子；worker 无记忆工具。
4. **误判用户指令自动授权**：只对明确的路径/项目 + 操作生效；记录原话证据；保守默认（不确定则不自动授权，走 `request_cross_project_access` 用户确认）；可配置关闭自动解析用户指令。
5. **记忆复制/串味**：授权执行只读目标记忆、禁止写对方、禁止把对方记忆写入己方（只能指针/自己的结论）；跨项目结论由 Personal 转发（`source_project`）；测试覆盖。
6. **审计隐私**：只记路径/工具/决策/证据 id，不记完整命令/密钥；滚动清理；仅本地。
7. **过度限制影响效率**：默认 own root + 明确授权放行；Personal dispatch 自动声明授权（不额外问用户）；提示可操作（告诉怎么授权）；避免死板路径限制。

### 4.6 检索隔离（强制实现细节）

- **调用者身份由 Bridge 绑定**：`caller = {role, session_id, project_id?}`（来自会话记录/环境变量，不接受模型参数伪造）；`MemoryQuery` 的 `scope` 必须与 `caller` 允许列表取交集，越权返回 `E_SCOPE_DENIED`（不静默回退到 global/空结果混淆）。**跨项目读取**：项目总管默认仅 own project + 只读 global；**有有效跨项目执行 grant（4.5）时可只读目标项目相关记忆**（必须带 `grant_id`，Bridge 校验 grant active、`memory_access` allowlist/topics、只读；默认 `MEMORY.md`+`topics/`+`archive/` 摘要，不含 `sessions/`/`daily/` 除非显式）；无 grant → `E_SCOPE_AUTH_REQUIRED` + 可操作提示；`ProjectLink`（阶段 2）只读 shared topic/条目。
- **分桶索引**：global `memory/index.json` 只含 global 条目；`projects/<id>/index.json` 只含该项目条目；检索只加载允许 scope 的索引文件，**不做「先全库检索再后过滤」**；每个条目带 `scope`/`project_id`，读取后二次校验（defense-in-depth）。
- **路径校验**：`memory_read`/写入路径先 canonicalize，必须位于该 scope 根目录内（或 grant 明确授权的目标项目根/allowlist 内）；拒绝 `..`、绝对路径、符号链接穿越、未授权项目目录、未知 project_id。**跨项目 grant 只读**：不能 `memory_save/update/forget` 目标项目；不能读取未授权 topic/文件。
- **注入隔离**：`copie_memory` 只按 caller scope 构建；Personal 只注入 global（不自动注入项目）；项目总管只注入 own project + global 子集；worker 0；跨项目链接内容不自动注入（仅按需 `memory_read`）。
- **归档检索**：`scope="archive"` 只映射到 caller 自己的会话归档（Personal → `memory/sessions/...`；项目总管 → own `projects/<id>/sessions/...`）；项目归档 `archive/` 仅 Personal/用户或归档项目只读访问。
- **索引损坏/重建**：每个 scope 独立索引，可单独从 Markdown 重建；损坏不影响其他项目。

### 4.7 写入、提炼与跨域提升

| 信息类型 | 写哪 | 谁写 | 例子 |
|---|---|---|---|
| 用户偏好/工作习惯/沟通规范/工具偏好 | global（USER/MEMORY） | Personal（用户回答/纠正/明确表达） | 「回答先给结论」「中文」「不新增付费服务」 |
| 跨项目铁律/长期原则/跨项目决定 | global（RULES/MEMORY/topics） | Personal（用户确认/跨项目协调） | 「所有项目用 pnpm」「发布前必须全量测试」 |
| 项目目标/范围/架构/接口/数据模型/部署/术语/项目内决定/教训/未完成项 | `project:<id>`（MEMORY/topics） | 项目总管（主）+ Personal（创建/用户回答/转达） | 「登录接口兼容旧 token」「支付模块用 X 表」 |
| 项目每日进展/摘要 | `project:<id>/daily/` | 项目总管/扩展（可选） | 只写新结论 + 路径 |
| 会话台账/压缩摘要/原文归档 | 所属会话 scope（项目总管在项目子树） | Bridge/扩展自动 | active-work/summary/compaction-archive |
| 项目注册表事实（名称/根/状态/最近摘要/链接） | 注册表（不是记忆） | Bridge | — |
| 临时状态/工具输出/diff/日志/密钥/凭据 | 不写 | — | — |

- **提炼规则**：一条一个事实；结论式、带日期/来源；优先 `memory_update` 同 key 而非重复新增；项目内教训先写项目，只有跨项目适用且经 Personal/用户确认才提升 global（`source_project`/`source_entry_id`）。
- **晋升到全局（v3，详见第 5 节）**：项目总管写项目记忆时可标 `kind=lesson|pattern` + `promote_hint=true`（或项目归档摘要「可晋升候选」小节），Bridge 自动生成候选（零额外 LLM）；Personal 汇总候选 → 用户确认/编辑 → `memory_promote` 写入 global（带 `source_projects`/证据/置信度/有效期）；用户明确「所有项目都这样」的偏好可快速通道直写（记录原话证据）；项目总管不直接写 global；全局条目可 `memory_demote`/`memory_forget`/`supersedes`/过期。
- **冲突与优先级**：同 scope 同 key 以最新/`supersedes` 为准（保留历史）；跨 scope 冲突时**更具体 scope 优先**（`project:<id>` > `global`），但 global 的铁律/安全规则/用户明确 `must_ask` 不可被项目覆盖；检索/注入时标注来源；用户纠正用 `memory_update` 并通知相关项目。
- **跨项目执行时的记忆写回（4.5）**：项目总管被授权到 B 执行任务时，**只能读 B 的相关记忆（只读）**，不能写 B 的项目记忆，也不把 B 的记忆条目复制进 A 的 `MEMORY/topics`；A 自己的 `active-work`/项目记忆只记本任务指针（如 `project:B/topics/interfaces.md`）或自己的结论；跨项目结论由 A 回报 Personal，Personal 汇总/转发（带 `source_project`）写入适当 scope（A/B 项目或 global 晋升候选）；B 的记忆由 B 的项目总管或 Personal 写。
- **项目结束/归档沉淀**：`project_archive` 时生成 `projects/<id>/archive/YYYY-MM-DD-summary.md`（目标/最终状态/关键决策/接口/教训/遗留项/链接）；`MEMORY.md` 标 archived；索引保留只读；项目总管会话停止/回收；Personal 在 global 项目索引更新一行（名称/状态/归档路径）；**不自动把项目细节提升到 global**，只可由 Personal/用户审阅后提升跨项目教训。
- **项目删除**：默认归档/软删除；真正删除需用户二次确认，先导出/备份（`backups/`），删除 `projects/<project_id>/` 子树与注册表条目；`project_id` 不复用；会话文件按现有策略保留/归档；删除后旧消息里的 id 不会指向新项目。
- **项目重命名/迁移**：`project_id` 与记忆目录不变；只更新注册表 `name`/`root`；canonical root 变化不迁移记忆（仍按 id）；若用户要搬到另一台机器，导出 `projects/<id>/` + 注册表条目。

### 4.8 与压缩/归档、canonical root/注册表的对齐

- **项目总管压缩**：`session_before_compact` 归档到 `projects/<project_id>/sessions/<session_id>/compaction-archive/`；`session_compact` 写同目录 `active-work.md`/`summary.md` + 项目索引的 session 条目；物理在项目子树 → 不会进入 global/其他项目注入，项目归档/删除时随项目处理。
- **Personal 压缩**：归档在 `memory/sessions/<personal_session_id>/`；摘要只含项目 id/摘要指针，不含项目内部细节。
- **与项目注册表/canonical root 共用 id**：`project_id` 由 `ProjectStore` 生成（如 `proj-<uuid8>`）；注册表 `~/.copie/projects/<project_id>.json` 唯一事实来源；记忆目录、索引、会话归档、消息 `project_id`、`SubagentRecord.project_id`、`COPIE_PROJECT_ID` 全部用同一 id；canonical root 仅用于 `project_create` 幂等与 `coordination.rs` 文件触达分桶；根目录移动/重命名/切分支不影响记忆归属。
- **启动校验**：扫描 `memory/projects/` 与注册表：注册表有 id 无记忆目录 → 空项目记忆按需创建；记忆目录无注册表条目 → 标 orphan 只读保留并告警（不自动删）；归档项目 → 记忆只读；`project_id` 格式校验防路径注入（只允许 `[A-Za-z0-9_-]`）。
- **跨项目 grant/审计对齐（4.5）**：grant 的 `from_project_id`/`target_project_id` 与注册表 `project_id` 一致；`target_root` 用 canonical root（与并行代理分桶同源）；项目根移动/重命名时按 `project_id` 更新 grant 的 target_root 或要求重新授权（保守：root 变化使旧 grant 失效，需重新授权）；项目归档/删除/会话结束/settle 撤销相关 grant；启动时清理过期 grant；审计 `~/.copie/audit/cross_project.jsonl` 独立于记忆目录、不注入。

### 4.9 成本预算

- **注入**：Personal ≤3.5k（global only，不含项目记忆）；项目总管 ≤1.8k（own project MEMORY ≤1k + global USER/RULES 子集 ≤0.5k + 台账指针 ≤0.3k）；worker 0。
- **检索**：Personal ≤3 次 `memory_search` + ≤2 次 `memory_read`/回合；项目总管 ≤3 次（own project；global 只读另计 ≤1 次）；链接项目/授权跨项目记忆只读 ≤1 次/回合、≤1k tokens（或与 own project 检索共享预算，可配）；`memory_read` 单次 ≤1.5k tokens；`memory_search` 默认 8/最多 20 条摘要。
- **grant/审计**：grant 文件/审计 JSONL 本地 append，无额外 LLM/token；审计滚动上限（单文件 ≤5MB、保留 30 天或最近 10k 条，可配）；路径/授权检查本地 O(1)~O(grants)；不因跨项目授权增加上下文注入（授权记忆只按需 read，不自动注入）。
- **容量软上限**：单项目 ≤200 条/单条 ≤400 字；项目 `MEMORY.md` ≤1k tokens；项目 topics 总量建议 ≤200KB（超出提示整理/归档）；global 条目 ≤500；索引只加载 allowed scope。
- **零额外 LLM**：压缩归档/摘要复用 pi；项目内整理可选且预算封顶（阶段 2，默认关）；项目归档总结默认由现有回合/模板生成（阶段 2 可配置小模型，单次 ≤1.5k tokens）；不自动跨项目整理/embedding（阶段 3 可选、预算内）。

### 4.10 分阶段落地

- **阶段 0**：约定 `project_id` 生成规则/格式校验、`projects/<id>/` 子树布局、每 scope `index.json`、`caller` 身份绑定与 `E_SCOPE_DENIED`/`E_SCOPE_AUTH_REQUIRED` 错误码；注册表/canonical root 唯一映射；grant schema、`~/.copie/grants/cross_project.json`、`~/.copie/audit/cross_project.jsonl`、`copie-meta` 等格式（4.5）。
- **MVP（阶段 1）**：记忆存储分桶子树（含项目 `sessions/`、`archive/`、`index.json`）；Bridge 强制 scope（caller 绑定、default-deny、路径 canonicalize、按 scope 加载索引）；Personal 读 global + 显式读项目；项目总管仅 own project + 只读 global USER/RULES；worker 无；**跨项目共享按 4.4.1 推荐只做 a+b**（项目隔离 + global 只读共享偏好/规范；跨项目结论由 Personal 转发并写入目标项目，带 `source_project`；不做 live link/group）；**跨项目执行软边界 MVP（4.5）**：`project_dispatch` 声明 `involved_projects/allowed_roots/ops` 创建 task 级 grant；用户直接指令识别并创建 grant（记录 message id/原话）；跨 root 文件/执行默认拒绝 + `E_SCOPE_AUTH_REQUIRED` 可操作提示；grant 路径/ops/过期校验 + 审计（`cross_project.jsonl`）+ `request_cross_project_access`（至少通知 Personal/记录 pending）+ 授权时目标项目记忆只读（默认 MEMORY/topics/archive 摘要，不含 sessions/daily）+ 永远禁止写对方记忆；worker 需 narrowed child grant；**全局晋升 MVP（第 5 节，零额外 LLM）**：`promote_hint`/归档摘要生成候选、`memory_candidates/promote/reject/feedback/demote`、Personal 汇总用户确认写入 global（来源/证据/置信度/有效期）+ 备份/审计 + 同 key 去重 + Tier A 显式全局偏好直写；项目归档只读、删除确认且 id 不复用；项目总管压缩归档落项目子树；单测覆盖越权拒绝与跨项目授权/拒绝场景。
- **阶段 2**：**跨项目共享升级到 c**：`ProjectLink` 只读共享（`visibility=shared` + allowlist + 有效期/撤销；仅记忆只读，不授予执行）；共享契约 topic；项目归档自动总结模板（含可晋升候选小节）；项目内整理；按项目查看/导出/清空/备份；孤儿/迁移修复工具；全局提升审阅（Personal 确认 + `source_project`）；**跨项目执行增强**：`request_cross_project_access` 用户确认卡片/问题中心、`cross_project_grants`/`cross_project_revoke` 查看与撤销 UI、`expiry_mode`/stale_ttl/max_lifetime/ops/memory_topics 配置、每项目 `require_user_confirm_cross_project`、审计查看器、更完整的 bash/路径解析与提示；**晋升增强**：跨项目重复检测/置信度、playbooks、`memory_review` 审阅入口、可选自动晋升（默认关）、可选小模型整理（默认关、预算封顶）、过期/降级/反馈调分（第 5 节）。
- **阶段 3**：**跨项目共享可选 d/e**（项目组/共享工作区、只读镜像/契约仓库）按需；可选仓库内只读镜像/导出（`<repo>/.copie/memory/`）；每项目独立 embedding/语义检索（可选、预算内）；跨项目共享契约自动同步（仍只读、显式）；保留策略/过期清理；多用户/多租户命名空间扩展；**跨项目执行阶段 3**：可选长期授权/策略模板/项目组级授权（用户显式、可撤销）、授权使用统计/异常提示、更细粒度路径规则（仍非 OS 沙箱，不默认硬隔离）。

### 4.11 风险

1. **跨项目串味/越权**：记忆存储分桶 + 按 scope 加载索引 + Bridge caller 绑定/canonicalize 校验 + 默认无 link；**跨项目执行软边界（4.5）**：默认拒绝 + 显式 grant（Personal dispatch/用户指令/确认）+ 审计；项目 A 无 grant 的 search/read/save 请求 B 必须被拒/不可见；有 grant 只读目标记忆、不写对方、不复制；Personal 可显式读但结果不自动注入。
2. **project_id 与路径/注册表不同步**：根移动/重命名/孤儿目录 → 以 id 为准、canonical root 仅辅助；启动校验孤儿只读保留；归档/删除不删错。
3. **项目删除不可恢复**：默认归档/软删除；真正删除二次确认 + 备份/导出；`project_id` 不复用。
4. **全局提升污染**：只有 Personal/用户显式提升，记录 `source_project`；项目特例不自动改 global；global 铁律不可被项目覆盖；**晋升候选 + 确认门槛 + 置信度/证据/有效期 + 可降级/撤销 + 备份（第 5 节）**。
5. **共享链接越权/过期**：link 由 Bridge 管理、只读、allowlist、可过期/撤销；默认无 link；审计。**跨项目 grant 越权/膨胀**：默认 `expiry_mode=task` + 24h 空闲兜底 + 7d 最长寿命（可配，不再默认 2h）+ ops 最小化/路径 allowlist/可撤销；worker child grant 只能收窄/继承父生命周期；项目归档/删除/会话结束/任务 settle 自动失效；`cross_project_grants` 可见；审计记录 allow/deny/grant/revoke/expire 及原因（4.5.7）。
6. **索引分桶损坏/漂移**：每 scope 独立 `index.json` 可单独重建；损坏只影响单项目；mtime 检测。
7. **项目记忆不随仓库/多机不可见**：默认 ~/.copie；文档说明；阶段 3 提供导出/只读镜像；仓库内只放 AGENTS.md。
8. **成本增长**：项目多时索引/检索增长 → 只加载 allowed scope + 每项目容量软上限 + 本地检索无 LLM/embedding。
9. **跨项目共享方式误用**：默认 a+b 被绕过（项目细节写进 global）、link 无 allowlist/过期、把同仓库拆成多项目共享、过早引入项目组 → 按 4.4.1 推荐与口诀执行；global 提升需审阅；link 由 Bridge 强制 allowlist/过期/只读；同 canonical root 合并为同一项目。
10. **跨项目执行被误当成完全禁止**：死板路径限制会阻碍合法跨项目任务（前端 A 改后端 B 契约）→ 软边界：默认 own root，Personal dispatch/用户指令/确认可跨并审计；`E_SCOPE_AUTH_REQUIRED` 带可操作提示；不做硬性物理隔离。
11. **跨项目执行被完全放开**：无授权可随意跨目录/写其他项目 → 默认拒绝 + 显式 grant + 路径/ops 校验 + 审计 + 可撤销/过期；不把策略层当安全沙箱但保留默认拒绝。
12. **bash/路径解析不完整**：复杂 shell 可绕过路径检查 → 文档明确尽力而为；敏感项目可配 `require_user_confirm_cross_project`/更严格策略；审计留痕；不默认硬性封锁。
13. **授权误判/长期不撤**：用户指令解析误判或授权长期有效 → 只对明确路径/项目+操作自动授权，记录原话证据，不确定走用户确认；默认 `expiry_mode=task` + 24h 空闲兜底 + 7d 最长寿命（不再默认 2h）+ once/session 选项；可撤销/可见；长期仅用户显式。
14. **跨项目记忆复制/串味**：授权执行时把 B 记忆抄进 A 或写 B → 只读 B 记忆、永远禁止写 B、只允许指针/自己的结论；跨项目结论由 Personal 转发（`source_project`）；测试覆盖。
15. **审计隐私/体积**：审计记录路径/证据 id 不记完整命令/密钥；滚动上限（≤5MB/30 天/10k 条）；本地存储。

---

## 5. 项目记忆 → 全局记忆：提炼/晋升/沉淀（点面结合）

> 目标：项目记忆（点）不断产生好经验/好做法/偏好信号，经提炼沉淀到全局记忆（面），让 Personal 越用越懂用户、跨项目复用经验、提升后续项目效率与完成度；同时**防止项目特例/错误经验污染全局**。

### 5.1 调研：业界记忆提炼/沉淀做法（网络不可用，未在线核实）

| 做法/代表（公开知识，未在线核实） | 机制 | 可借鉴 | 不适合 copie / 需改造 |
|---|---|---|---|
| **Generative Agents（Park 2023）reflection** | 定期把近期 memory stream 归纳成更高层「reflection」条目写回记忆；检索按 recency/importance/relevance | 周期性把零散经验综合成高层结论；importance 分数；证据链 | 高频自动 LLM 反思成本高；无 scope/确认/防污染；不适合每回合跑 |
| **Reflexion / ExpeL / Agent Workflow Memory** | 失败后写 verbal self-reflection / 从多条轨迹提炼 insights、upvote/downvote、归纳可复用 workflow | 从失败/返工提炼教训；多项目重复出现提升置信度；workflow/playbook 沉淀 | 需评估成功/失败信号；自动执行/嵌入检索过重；copie 先半自动 |
| **MemGPT/Letta（core/archival + 自编辑 + shared blocks）** | core memory blocks 常驻、archival/recall 按需；工具显式改记忆；sleep-time agent 后台整理 | 分层（core/archival）；显式编辑/审计；后台整理与主循环分离；共享块显式挂载 | 后台额外 agent/LLM 成本；block 结构复杂；copie 用 Markdown + Bridge |
| **Mem0（extract + update/consolidate）** | 抽取候选事实，与旧记忆比较后 ADD/UPDATE/DELETE/NOOP；去重/合并/冲突更新；metadata 作用域 | 候选→与已有比对→更新/合并/失效；scope/metadata 过滤 | 每回合 LLM 抽取成本；黑盒向量库；copie 用零 LLM 标记 + 可选整理 |
| **Zep/Graphiti** | 时序知识图谱；事实带有效期/失效/矛盾处理；group_id 分区 | 有效期/失效/`supersedes`；冲突显式失效；证据时间 | 图数据库/抽取服务过重；copie 用 Markdown 元数据 + 索引 |
| **LangMem / LangChain memory** | semantic（事实/偏好）/episodic（经历）/procedural（做法）三类；hot-path 与 background formation | 四类沉淀（偏好/规则/经验/playbook）；后台整理可选 | 依赖库/LLM 调用；copie 保持文件式、无额外依赖 |
| **Claude Code / Codex / Cursor rules + memory** | 用户/团队手写层级规则（CLAUDE.md/AGENTS.md）；部分产品提供「记忆已更新」候选/查看/删除 | 人工可编辑规则；透明告知；可查看/删除/关闭；repo 内静态规则 | 多数靠人工维护、无自动跨项目提炼；copie 补半自动候选 + 审阅 |
| **Voyager skill library / Claude Skills** | 成功行为存成可复用 skill/代码，按描述检索复用；渐进披露（先 name+description） | 可复用 playbook/skill；索引只放摘要，按需加载；阶段 3 可导出 pi skill | 自动写代码/嵌入检索过重；copie 先 Markdown playbook |
| **Alma（本机）** | 薄 `MEMORY.md` + `topics/` + `USER.md` + daily + active-work；主要靠人工整理沉淀 | 薄核心/主题按需；人工可改；daily 只记新结论+路径 | 无自动提炼/候选/置信度/跨项目晋升；全局单作用域 |
| **ChatGPT/Devin 等产品记忆（未核实）** | 显式偏好记忆 + 项目知识/playbooks；用户可查看删除；跨会话保留 | 偏好显式确认、可管理、可删除；playbook 概念 | 闭源细节未核实；copie 不依赖具体实现 |

**结论**：业界趋同 = 分层（常驻核心 + 档案/归档）+ 候选提炼 + 去重/冲突/时效 + 人工可控 + 渐进披露。copie 取「显式标记/归档零 LLM 生成候选 → 用户/Personal 确认 → 全局元数据（来源/证据/置信度/有效期）→ 反馈调分」；**不取**每回合自动 LLM 抽取、后台常驻反思 agent、图数据库、默认自动写全局。

### 5.2 目标与原则

1. **点面结合**：项目记忆是「点」（项目资产，独立、可归档/删除）；全局记忆是「面」（跨项目偏好/规则/经验/playbook，薄核心 + 按需档案）。项目只产出候选，不直接写 global。
2. **宁缺毋滥**：全局是「 curated 小核心 + 可检索档案」，不是项目记忆的倾倒场；进 L1 core 的必须少而稳。
3. **证据与可追溯**：每条晋升带 `source_projects[]`、`source_entries[]`/原话证据、`confidence`、`confirmed_by`、`created_at`/`expires_at?`；可审计。
4. **可逆**：可修改/降级/撤销/过期/`supersedes`；晋升前自动备份（`memory/backups/`）；绝不自动删除。
5. **默认半自动**：候选自动生成（零/低 LLM），**默认要用户确认**才写入全局；仅「用户明确全局偏好」可快速通道；自动晋升默认关（阶段 2 可选、严格门槛、可撤销）。
6. **token 硬约束**：候选/审阅/整理都有上限；注入预算不因晋升增长（L1 满了溢到 topics/playbooks 索引）；MVP 零额外 LLM。
7. **透明可控**：用户能看到「学到了什么/为什么/来自哪个项目/用过几次/被纠正过」；可一键撤销/关闭。

### 5.3 什么值得晋升（判定标准）

**四类沉淀**：

| 类型 | 定义 | 例子 | 目标位置 | 注入 |
|---|---|---|---|---|
| **偏好 preference** | 用户跨项目的沟通/工具/工作习惯 | 「中文、先给结论」「不新增付费服务」「提交前跑全量测试」 | `USER.md`（高置信）或 `MEMORY.md` | Personal 常驻；项目总管 USER 子集只读 |
| **规则 rule** | 跨项目铁律/纪律/安全/验收门控 | 「发布前必须全量测试」「数据库迁移必须可回滚」 | `RULES.md`/`MEMORY.md`（核心）或 `topics/global-work-rules.md` | Personal 常驻；项目总管 RULES 子集 |
| **经验 lesson** | 跨项目可复用的踩坑/成功教训（为什么/何时适用） | 「Vite 项目改 base 前先查部署前缀，否则静态资源 404」 | `topics/lessons.md` 或领域 topic | 不自动注入；search/按需；阶段 2 自动召回 |
| **模式 playbook** | 一类任务的可复用做法/检查清单/步骤 | 「新增 API 端点：schema→migration→handler→test→contract→文档」 | `playbooks/<slug>.md`（frontmatter: name/description/triggers） | 不自动注入；索引只给 name+description+triggers；按需读；阶段 3 可导出 pi skill |

**准入标准（建议全部满足；单项目项需用户确认）**：

- **普适性**：不依赖具体项目名/路径/表名/客户/一次性约束；通过「换一个新项目还用得上吗？」测试。
- **证据/重复**：≥2 个不同项目重复出现，或用户重复纠正/明确表达 ≥2 次，或用户明确说「所有项目/以后都这样」；单项目经验默认只留项目，除非用户显式确认。
- **复用价值**：影响未来决策/流程/质量/效率（规则、坑、做法），不是进度/临时状态/一次决定。
- **可执行/精炼**：一条一个结论，祈使句/清单化，≤400 字（playbook ≤1.5k tokens），可验证。
- **安全/隐私**：无密钥、凭据、个人隐私、客户敏感信息；安全/权限/合规类必须用户确认。
- **不冲突**：与现有 global 规则不矛盾；矛盾则进冲突审阅，不自动覆盖。

**反例（不晋升，留在项目或丢弃）**：

- 项目特有细节：某接口路径、某表字段、某客户配置、某次部署参数、某项目架构/目录结构。
- 一次性/临时：本次 deadline、临时绕行方案、当前分支名、某次报错堆栈。
- 未验证猜测、工具输出原文、日志/diff、寒暄/情绪、密钥/凭据。
- 泛泛而谈（「要注意质量」「多测试」）——不可执行。
- 与已有全局规则重复（合并证据/提升置信度即可，不新增）。

**置信度（0–1，初值 0.5，用于排序/审阅，不替代确认）**：

- 加分：每多 1 个不同来源项目 +0.15（上限 +0.45）；同项目重复 +0.05/次（上限 +0.15）；用户确认 +0.2；`helpful` 反馈 +0.1/次（上限 +0.2）。
- 减分：`wrong`/用户纠正 −0.2/次；冲突未解决 −0.15；过期未用 90 天 −0.1。
- 分档：≥0.8 高（可默认推荐/自动晋升候选）；0.5–0.79 中（需确认）；<0.5 低（默认不晋升/进整理）。

### 5.4 谁来做提炼：自动 / 半自动 / 手动（三档）

| 档位 | 谁做 | 范围 | 默认 | token |
|---|---|---|---|---|
| **A 快速通道（自动直写）** | Personal | **仅用户明确全局偏好/纠正**（原话含「所有项目/以后都/每次」等）；记录原话证据 `confirmed_by=user`；写入 USER/MEMORY；透明告知可撤销 | 开（仅限显式用户表达） | 零额外 LLM |
| **B 半自动（默认主路径）** | 项目总管/Personal 产出候选；Bridge 去重；Personal 汇总审阅；**用户确认/编辑/驳回**；Personal `memory_promote` 写入 | 经验 lesson、模式 playbook、规则 rule、非显式偏好 | **默认** | MVP 零额外 LLM；审阅用现有 Personal 回合（摘要 ≤1.2k tokens） |
| **C 手动** | 用户直接编辑 Markdown 或 `/memory promote`/`memory_save(scope=global)` | 任意 | 支持 | 零额外 |
| **可选自动晋升（阶段 2，默认关）** | Bridge/Personal 按门槛自动 `memory_promote` | 高置信（≥0.8）、≥2 不同项目、无冲突、低风险、非安全/权限；状态 `probation` 试用期 | 默认关（设置开启） | 零额外 LLM（规则判定） |
| **可选后台整理（阶段 2/3，默认关）** | 小模型/整理任务批量归纳/去重 | 仅生成候选/合并建议，不直接写 global | 默认关 | 每次 ≤4k in/≤1.5k out；≤1 次/天 |

**触发时机**：

1. **项目写入时（MVP，零 LLM）**：项目总管 `memory_save(kind=lesson|pattern|rule, promote_hint=true, tags=[...])` → Bridge 生成候选（不写 global）。
2. **项目归档/结束时（MVP，零 LLM）**：`project_archive` 生成的 `archive/YYYY-MM-DD-summary.md` 含结构化小节 `## 可晋升候选（cross-project）`（每条：kind/title/why/evidence），Bridge 解析入队；项目总管提示词要求只列真正跨项目适用项。
3. **用户显式表达/纠正（MVP，快速通道或候选）**：Personal 在对话/`ask_user` 回答/代答被纠正时写回；明确「所有项目」→ Tier A 直写；否则候选/项目 scope。
4. **跨项目重复检测（阶段 2，零 LLM）**：写入/候选时按 `normalized_key` + 标签/关键词相似度比对已有候选与 global 条目；同 key 出现在 ≥2 项目 → 合并 `source_projects`、`recurrence_count++`、置信度加分；已存在 global 条目则只追加证据/提分，不新建。
5. **手动/周期审阅（MVP 手动；阶段 2 可选）**：`/memory review` 或 `memory_candidates`；Personal 在空闲/`agent_settled` 若待审 ≥3 或每周一次，用一条精简摘要提示用户（不打断项目；不频繁打扰）。
6. **项目归档/结束后的可选整理（阶段 2/3，默认关）**：小模型对候选去重/归纳/生成 playbook 草稿，产出仍为候选。

**token 成本控制**：候选队列 ≤100 条（超出按置信度/时间裁剪到 `rejected/expired`，不删源项目条目）；单候选摘要 ≤400 字 + ≤2 条证据（每条 ≤200 字）；Personal 审阅摘要 ≤1.2k tokens/回合，每次最多 3 条卡片（≤600 字）；每日最多晋升 5 条（可配）；后台整理默认关且预算封顶（≤4k in/≤1.5k out，≤1 次/天）；注入预算不增。

### 5.5 晋升流程（候选 → 审阅 → 写入 → 后续维护）

```
项目记忆（点）
  │ memory_save(kind=lesson|pattern|rule, promote_hint=true)
  │ 或 project_archive 摘要「可晋升候选」小节
  │ 或用户显式全局偏好（Tier A 直写）/ 手动
  ▼
候选队列 ~/.copie/memory/promotion/candidates.json
  │ Bridge: 生成 normalized_key、去重/合并/冲突检测（本地关键词，零 LLM）
  │ 候选状态：pending → needs_user → approved | rejected | merged | conflict | expired
  ▼
Personal 审阅（Tier B）
  │ 汇总（≤3 条/次、≤600 字/卡）；展示：类型/标题/正文/来源项目/证据/置信度/建议
  │ 用户确认 / 编辑 / 驳回 / 稍后；明确全局偏好走 Tier A 直写
  ▼
写入 global（memory_promote）
  │ 目标：USER.md / MEMORY.md / RULES.md / topics/lessons.md / topics/<domain>.md / playbooks/<slug>.md
  │ 写入内联元数据（来源项目/证据/置信度/状态/有效期/确认者）
  │ 索引更新 + 自动备份（memory/backups/）
  │ 源项目条目标记 promoted_to_global=<id>（避免重复晋升）
  ▼
后续：修改 / 降级 / 撤销 / 过期 / 合并 / 反馈调分（5.9）
```

- **审阅卡格式（给用户，≤600 字）**：`[类型] 标题`；一句话内容；`来自：项目 A、项目 B（重复 2 次）`；`为什么值得全局：…`；`置信度 0.8（高）`；选项：`采纳 / 修改后采纳 / 驳回 / 稍后`。Personal 先做去重/冲突检查，不把明显项目细节推给用户。
- **快速通道（Tier A）**：用户明确「以后所有项目都这样」→ Personal `memory_save(scope=global, confirmed_by=user, evidence=原话)`，同时在 Personal 回复里一句话告知「已写入全局偏好，可随时改」；若涉及安全/权限/不可逆规则仍按硬规则确认。
- **写入位置选择**：高置信且必须每回合遵守的偏好/规则 → `USER.md`/`RULES.md`/`MEMORY.md`；其余经验 → `topics/lessons.md`；做法 → `playbooks/<slug>.md`；L1 满时自动溢到 topics 并只在 core 留一行指针（保持注入预算）。
- **来源项目后续处理**：源项目记忆保留原文并标 `promoted_to_global=<id>`；项目归档/删除不自动删除已晋升全局条目（全局资产），但删除确认时可勾选「移除仅来自该项目的全局晋升」；来源项目 id 保留在元数据用于审计（标 `source_archived=true`）。
- **修改/撤销/降级**：`memory_update` 改正文/置信度/有效期；`memory_demote(entry_id, reason)` → `status=deprecated`（保留历史、不再注入/默认检索降权）；`memory_forget` 删除/归档（global 仅 Personal/用户）；`supersedes` 记录新旧关系；每次操作写 `promotion/audit.log` + 备份。

### 5.6 去重、合并与冲突

- **去重/相似判定（本地、零 LLM）**：`normalized_key`（`kind + slug(title) + tags`）+ 标题/正文关键词 shingle 相似度；阈值高（如 Jaccard ≥0.6）视为同一候选/条目；阶段 3 可选 embedding 辅助。
- **同 key 且一致**：不新增；合并 `source_projects`/`source_entries`/`evidence`，`recurrence_count++`，置信度按规则加分；正文取更通用/更新版本（保留旧证据）。
- **已晋升条目再次出现**：只追加证据/提分（`memory_update` provenance），不重复写条目；若新证据与旧正文有实质差异 → 生成 `conflict` 候选供审阅。
- **冲突处理**：
  - **项目例外 vs 全局规则**：global 铁律/安全规则不可被项目覆盖；项目可在 own scope 记录 `exception`（需说明理由），Personal 可见；若例外多次跨项目出现 → 晋升候选提议修订 global。
  - **真矛盾（同一主题相反规则）**：候选标 `conflict_with=[global_id]`，不自动覆盖；审阅时并列展示旧/新 + 证据，用户选「保留旧/采纳新（旧标 `superseded`）/合并为条件规则（if…then…）」；未决期间不注入新条目。
  - **优先级**：用户最新明确 > 安全/权限/合规铁律 > 已确认全局规则 > 经验/playbook；同一层最新/`supersedes` 优先。
- **过期/陈旧**：`expires_at`（临时规则/时效经验）；90 天未使用且置信度 <0.5 → 标 `stale` 进审阅（不自动删）；全局 topics 容量软上限（建议 ≤300KB）触发整理。

### 5.7 分级存储、检索与注入

| 类型 | 文件 | 注入 | 检索 | 备注 |
|---|---|---|---|---|
| 偏好 preference | `USER.md`（满则 `MEMORY.md`/topics） | Personal 常驻（≤0.8k）；项目总管只读子集 | `memory_search(scope=global)` | 高置信、稳定；可编辑 |
| 规则 rule | `RULES.md`/`MEMORY.md` 核心 | Personal 常驻；项目总管只读 RULES/USER 子集（≤0.5k） | 同上 | 铁律不可被项目覆盖；满则溢 topics + 指针 |
| 经验 lesson | `topics/lessons.md` 或领域 topic | 不自动注入；阶段 2 自动召回 top-3（≤800 tokens，仅用户消息） | 关键词/BM25（阶段 2）；按 `## ` 小节 | 带来源/置信度/有效期 |
| 模式 playbook | `playbooks/<slug>.md`（frontmatter: name/description/triggers；正文：适用/步骤/检查清单/反例/验证） | 不自动注入；索引只给 name+description+triggers（≤0.2k hints）；按需读（≤1.5k tokens） | `memory_search(scope=global, kind=playbook)`；触发词匹配 | 阶段 3 可导出 pi skill/项目模板 |

- 全局索引 `memory/index.json` 增加上述元数据字段；Personal 注入段只增「全局 playbooks/lessons 名称索引提示」≤0.2k，不增预算；项目总管可只读检索 global（偏好/规则/经验/playbook），但结果不自动注入其上下文。
- 检索返回标注 `kind/source_projects/confidence/status`，agent 据此判断可信度；`status=deprecated/superseded` 默认过滤（除非显式查看历史）。

### 5.8 防污染（把项目特例/错误经验挡在全局外）

1. **默认要确认**：经验/模式/规则默认 Tier B（用户确认），自动晋升默认关；只有显式用户全局偏好走 Tier A。
2. **项目总管无 global 写权**：只能写 own project + `promote_hint`；Bridge 校验，违规 `E_SCOPE_DENIED`。
3. **准入检查**：Bridge 生成候选时做本地规则检查——含项目名/绝对路径/表名/密钥模式/过长 → 标 `risk=medium/high` 或直接不生成；审阅卡提示风险。
4. **样本量/重复**：跨 ≥2 项目或用户明确确认才升规则；单项目默认只留项目；同项目重复不算跨项目普适（可作证据但不单独触发）。
5. **证据 + 置信度 + 有效期**：低置信/试用期（`probation`）条目可检索但审阅/自动晋升门槛更高；临时经验带 `expires_at`。
6. **可撤销/可降级/可过期/备份**：晋升前快照；用户可一键撤销；负面反馈自动降分/降级；不自动删除。
7. **冲突不覆盖**：冲突进审阅，旧条目标 `superseded` 而非静默覆盖；global 铁律不可被项目覆盖。
8. **频率/容量上限**：每日晋升 ≤5、候选队列 ≤100、global 条目 ≤500、topics/playbooks 容量软上限；超限触发整理/审阅，不无限膨胀。
9. **透明**：Personal 告知「已学到/来自哪里/可撤销」；审阅 UI 可查看来源项目/证据/使用次数/纠正次数。

### 5.9 反馈闭环：用了之后效果怎么评估

- **自动信号（零 LLM）**：`memory_search`/`memory_read` 命中 → `use_count++`、`last_used_at`；条目被注入/召回记录（可配）；项目归档/任务结果里的 `rework`/`failed`/用户纠正事件作为负信号来源（阶段 2 起关联）。
- **显式反馈工具**：`memory_feedback(entry_id, signal=helpful|wrong|outdated|applied, note?)`——Personal 对 global 条目；项目总管对 own project 条目；用户纠正/说「不对/以后别这样」时由 Personal 调 `wrong`/`outdated`。
- **调分规则**：`helpful` +0.1（上限 +0.2）；`wrong`/纠正 −0.2；`outdated` −0.1 并标待复核；`applied` 只记使用次数。连续 2 次负信号或用户明确纠正 → 自动降为 `probation`/`deprecated` 并进审阅（不直接删）；高负分且未使用 90 天 → 标 stale。
- **效果评估（阶段 3）**：按条目统计「关联项目完成度/返工次数/用户纠正次数/复用次数」；不额外 LLM，用现有任务/结果/纠正数据聚合；审阅时展示「用过 N 次、有帮助 A、被纠正 B」；效果差降级，效果好提置信度/推荐晋升类似条目。
- **注意**：反馈稀疏/有偏，不因一次成功就自动升规则；置信度只辅助排序，不替代用户确认（自动晋升设置除外）。

### 5.10 落地方案（数据结构、文件布局、工具、预算、分阶段）

**候选数据结构**（`~/.copie/memory/promotion/candidates.json`，Bridge 单写者，原子写）：

```json
{
  "version": 1,
  "candidates": [
    {
      "candidate_id": "cand-<uuid8>",
      "kind": "preference|rule|lesson|playbook",
      "normalized_key": "testing.run-full-before-release",
      "title": "发布前跑全量测试",
      "body": "≤400 字结论/步骤/检查清单",
      "tags": ["testing", "release"],
      "source_projects": ["proj-a", "proj-b"],
      "source_entries": [
        {"scope": "project:proj-a", "entry_id": "...", "session_id": "...", "quote": "≤200 字原话/摘要"}
      ],
      "trigger": "memory_save_hint|archive_summary|recurrence|user_explicit|manual",
      "recurrence_count": 2,
      "distinct_projects_count": 2,
      "confidence": 0.65,
      "risk": "low|medium|high",
      "status": "pending|needs_user|approved|rejected|merged|conflict|expired",
      "conflict_with": [],
      "promoted_entry_id": null,
      "created_at": "...",
      "updated_at": "...",
      "reviewed_by": null,
      "reviewed_at": null
    }
  ]
}
```

**全局条目元数据**（写在每个 `## ` 小节标题下一行，HTML 注释，渲染不可见；索引重建可解析）：

```markdown
## 发布前跑全量测试
<!-- copie-meta: {"id":"gl-<uuid8>","kind":"rule","source_projects":["proj-a","proj-b"],"evidence":["cand-..."],"confidence":0.8,"status":"active","confirmed_by":"user","created_at":"...","updated_at":"...","expires_at":null,"use_count":0,"last_used_at":null} -->
...正文...
```

**文件布局新增**（在 3.2 基础上）：`~/.copie/memory/promotion/{candidates.json,audit.log}`；`~/.copie/memory/playbooks/<slug>.md`；`~/.copie/memory/topics/lessons.md`（可选领域 topic）；全局 Markdown 条目内联 `copie-meta`；备份在 `memory/backups/`。

**工具 / 接口**（均经 Bridge control RPC，Bridge 单写者/原子写/锁；caller 绑定）：

| 工具/接口 | 调用者 | 作用 |
|---|---|---|
| `memory_save(..., kind=lesson|pattern|rule, promote_hint=true, tags=[...])` | 项目总管（own project）/Personal | 写项目记忆并自动生成候选（不写 global）；`promote_hint` 仅建议，不保证晋升 |
| `memory_candidates(limit?, kind?)` | Personal | 列待审候选（紧凑摘要 + 置信度/来源/风险） |
| `memory_promote(candidate_id, target?, edits?)` | Personal（需用户确认或 Tier A 证据） | 写入 global 目标文件（USER/MEMORY/RULES/topics/lessons/playbooks）+ 内联元数据 + 索引 + 备份；候选状态 approved；源条目标 `promoted_to_global` |
| `memory_reject(candidate_id, reason?)` | Personal | 标 rejected + 审计；不写 global |
| `memory_feedback(entry_id, signal, note?)` | Personal（global）/项目总管（own project） | 调置信度/使用记录/触发降级 |
| `memory_demote(entry_id, reason?)` | Personal | global 条目 `status=deprecated`（保留历史，不注入） |
| 现有 `memory_update/forget/search/read` | 按 scope | 改/删/搜/读；global 仅 Personal/用户 |
| Bridge RPC | 扩展/工具 | `memory_candidate_create/list/get/promote/reject/feedback`；`project_archive` 解析摘要「可晋升候选」小节入队；写入时重复检测 |
| 用户入口 | Personal 对话 / `/memory review` / 设置页（阶段 2） | 审阅卡片（采纳/修改/驳回/稍后）、查看/撤销/降级、关闭自动晋升 |

**预算上限**：候选 ≤100 条、单候选正文 ≤400 字 + ≤2 证据（≤200 字/条）；审阅摘要 ≤1.2k tokens/回合、≤3 条卡片（≤600 字/卡）；每日晋升 ≤5；自动晋升门槛（若开启）≥0.8、≥2 项目、无冲突、risk=low；后台整理默认关（≤4k in/≤1.5k out、≤1 次/天）；注入预算不变（L1 满溢 topics + 指针）；检索/读取沿用 3.9/4.9 上限；grant/审计沿用 4.9（本地无额外 LLM，审计滚动上限）。

**分阶段**：

- **阶段 0**：约定候选 schema、`copie-meta` 内联元数据格式、`normalized_key` 规则、`promotion/` 目录与审计；不自动晋升。
- **MVP（阶段 1，零额外 LLM）**：`memory_save(promote_hint)` 生成候选；项目归档摘要「可晋升候选」小节解析入队；`memory_candidates`/`memory_promote`/`memory_reject`/`memory_feedback`/`memory_demote`；Personal 审阅卡（用户确认/编辑/驳回，≤3 条/次）；Tier A 显式用户全局偏好直写（带原话证据）；写入 global（USER/MEMORY/RULES/topics/lessons）+ `copie-meta` + 来源/证据/置信度/有效期 + 备份 + 审计；同 key 去重合并；源项目 `promoted_to_global`；全局索引字段扩展；L1 预算满溢 topics；单测覆盖越权/去重/冲突/撤销/预算截断。
- **阶段 2**：跨项目重复检测/置信度自动计算；`playbooks/<slug>.md` + 索引 hints + 检索；`memory_review` 审阅入口/设置页（查看/撤销/降级/关闭自动晋升）；冲突审阅流程；过期/stale；反馈自动调分/降级；可选自动晋升（默认关、严格门槛、probation）；可选小模型整理（默认关、预算封顶）；归档摘要模板完善；全局条目使用统计。
- **阶段 3**：效果评估（完成度/返工/纠正次数聚合）；可选 embedding 辅助去重/检索；playbook 导出 pi skill/项目模板（用户显式选择）；可选后台 consolidation（sleep-time，预算封顶）；跨机器同步/导出。

### 5.11 风险

1. **全局污染/过度泛化**：项目特例升成全局规则 → 默认确认 + 准入检查 + 跨项目重复/证据 + 风险标记 + 可撤销/过期 + 冲突审阅；项目总管无 global 写权。
2. **审阅疲劳/打扰用户**：候选太多/卡片太频繁 → 候选队列上限、每天最多 3 条卡片、低价值不进队、批量审阅、`/memory review` 主动查看；不打断项目；可关闭建议。
3. **错误经验固化**：一次成功/错误总结被当规则 → 置信度分档、`probation`、反馈/纠正降级、过期、不自动删；用户可编辑。
4. **token 成本反弹**：后台整理/反思 agent 烧 token → MVP 零额外 LLM；整理默认关、预算封顶、限频；注入预算不变。
5. **冲突/重复条目**：多项目重复提炼 → 本地去重/合并/`supersedes`；冲突不自动覆盖，审阅决策。
6. **来源项目删除后 provenance 悬空**：保留 id/标记 `source_archived`；删除确认可选级联清理仅来自该项目的全局晋升；不自动删全局。
7. **用户手改与元数据不一致**：内联元数据可选/容错；缺失时索引推断 `source=manual`；mtime 重建；不因格式问题丢正文。
8. **反馈稀疏/有偏**：置信度只辅助排序，不替代确认；不因一次反馈自动升规则；阶段 3 才做效果评估。
9. **安全/隐私泄露**：密钥/客户信息/内部路径不进 global → 模式检测 + 审阅提示 + 用户可删；安全/权限规则必须用户确认。
10. **与项目内记忆冲突**：更具体 scope 优先；global 铁律不可被项目覆盖；项目例外需理由并可反向提议修订 global。

### 5.12 判断与建议（可反驳）

1. **建议采用「默认半自动 + 可逆 + 证据化」**，不要一上来做自动反思/自动晋升/embedding 技能挖掘：自动反思每回合/每次归档都烧 token，且最容易把项目特例写成全局规则，污染后很难清理；copie 的 token 是硬约束、用户手改 Markdown 是既有习惯。
2. **最高 ROI 的「personal」来自用户偏好/纠正的快速通道**（Tier A）：用户说一次「以后都这样」就直接写 USER/MEMORY 并告知，这比复杂 reflection 更能让 Personal 越用越顺手；经验/playbook 走慢速候选 + 确认。
3. **MVP 先做「候选队列 + 审阅 + 全局写入/来源/撤销」**，零额外 LLM；playbooks/重复检测/自动晋升/整理放阶段 2/3；先用 `memory_save(promote_hint)` + 归档摘要小节喂候选，等真实候选质量/数量有数据后再决定是否开自动晋升或小模型整理。
4. **反对把全局做成大而全知识库**：L1 保持薄核心（偏好/规则），经验/playbook 放 L2 按需检索；否则注入预算爆炸、噪声大。
5. **反对项目总管直写 global**：项目视角天然偏局部，必须由 Personal 汇总 + 用户确认；项目总管只提议候选。
6. **建议后续（阶段 2/3）验证的指标**：候选采纳率、审阅耗时、晋升条目复用次数、用户纠正率、项目返工/完成度、注入/审阅 token；若自动晋升误报高，保持默认关。

---

## 6. 与 `docs/personal-agent-design.md` 的对应

- 3.3 角色定义（Personal / 项目总管 / worker 的职责与归属）：本文 3.7 的读写/注入矩阵与第 4 节隔离机制与之对齐（拍板 5）。
- 5.9 切目录保留旧会话：记忆在 ~/.copie，不随 cwd/session id；旧会话保留可查（拍板 1）。
- 5.10 长期记忆（概览）：本文为展开版（存储/写入/检索/注入/多 Agent/项目级隔离/成本）；**项目记忆 → 全局记忆提炼/晋升（点面结合）见本文第 5 节**。
- 5.11 上下文压缩：本文 3.8 为展开版（阈值/保留内容/active-work/archive/与记忆关系）；项目总管归档落在项目子树（第 4 节）。
- 6.5 self-wake / 6.6 防风暴 / 6.10 成本硬约束：记忆注入上限、召回上限、写入限流、每项目预算/容量是同一预算体系的一部分。
- 8 分阶段 / 9 风险：本文 3.11/3.12 与 4.10/4.11/5.10/5.11 为记忆部分细化。
- 6.7 工具：`memory_*` 的 scope 强制过滤/路径校验/`E_SCOPE_DENIED` 与本文 4.4/4.6 对齐；跨项目执行/记忆访问软边界（grant/审计/提示）见本文 4.5，与 design 6.7/6.8 对齐；`ProjectLink`（阶段 2）见 4.4/4.7；晋升工具（`memory_candidates/promote/reject/feedback/demote`）见第 5 节（5.10）。
- 6.10 效率×成本总则 / 6.4.10 三份角色提示词：本文 3.1/3.9 与之对齐（注入/检索/压缩/晋升预算硬上限、MVP 零额外 LLM、soft 80%/hard 100% 阶段 2 预算、质量节点多花/机械例行省）；任务级预算与验证见 design 6.10。


## 7. 实现状态（P0/P1 已落地）

- 写入路由：Personal 的全局偏好（`topic=user` 或 `kind=preference` + `confirmed_by=user`）写 `USER.md`，全局规则（`topic=rules` 或 `kind=rule` + `confirmed_by=user`）写 `RULES.md`；`topic=memory/core` 或 `pinned` 写 `MEMORY.md`；项目 pinned 写项目 `MEMORY.md`。`memory_save` 支持稳定 `key`：同 key 同内容原地更新元数据；同 key 内容变化时保留旧条目并标 `superseded` + `superseded_by`/`valid_to_ms`，新条目带 `supersedes`/`valid_from_ms`（跨 topic 文件移动同样处理），不再静默覆盖历史。
- 注入渲染：`MEMORY.md`/`USER.md`/`RULES.md`/`active-work.md`/`summary.md` 统一经过解析渲染，剥离 `<!-- copie-meta -->`，过滤 `deprecated`/`superseded`/`removed`/过期条目；Personal 注入核心 1500 + 用户 800 + 规则 500 + 台账 500 + 索引 200 = 3500 tokens；项目注入 800 + 400 + 300 + 200 + 100 = 1800 tokens。
- 检索与预算：Personal `scope=all` 可检索所有项目（含项目会话摘要与日常记录，用于掌握项目进度/任务状态）；项目会话仍只能看自己项目，跨项目需授权。单次搜索结果总预算 ≤1200 tokens；每轮 `memory_search` ≤3 次、`memory_read` ≤2 次，`prompt_dynamic` 在每轮开始时重置计数；搜索命中写回 `use_count`/`last_used_at_ms`，重建索引时保留统计。
- 压缩与候选：归档对疑似密钥/凭据行脱敏，单条消息截断 20k 字符，最多保留 20 个归档文件；`record_summary` 确定性解析 `## 待保存事实` / `## 可晋升候选`（每份最多 3 条），生成带 `origin=capture`/`target_scope` 的候选，不调用额外 LLM；`memory_candidates`/`memory_promote` 等 RPC 的 action 名称已与队列处理对齐；晋升遇到同 key 已有条目时相同内容复用、不同内容标记 `conflict`。
- 记忆门与输出：Personal/Project Lead 提示词增加显式/隐式记忆规则、按范围路由与压缩摘要约定；Worker 不写长期记忆，可在 `subagent_report` 附带 ≤2 条 `memory_suggestions` 由上级决定；共同提示词增加输出与思考纪律（结论先行、内部消息极简、高风险/多步清晰模式、按任务分级思考）。
- 检索质量与时间性（参照开源项目后的落地）：索引增加可重建的 `keywords`（ASCII 词 + CJK bigram，无 LLM/embedding），摘要外的正文细节也可命中；排序综合短语/标题/摘要/tag/keyword 命中、重要性、pinned、置信度、probation/负反馈惩罚、使用次数与 30 天时效衰减；`memory_search` 支持 `as_of_ms` 时间点查询（含已 superseded 的历史版本）。
- 自动召回（`copie_memory_recall`）：`before_agent_start` 把当前用户 prompt 传给 `prompt_dynamic`，以确定性词法匹配从允许范围（Personal 全局+所有项目；项目总管本项目+全局只读）召回最多 3 条、≤320 tokens 的 L2/项目记忆；排除已注入的核心文件（USER/RULES/MEMORY/active-work）、当前会话摘要、probation/低置信条目与单弱摘要命中，不调用 LLM、不消耗每轮 `memory_search` 预算。召回作为独立动态 section 追加在 `copie_memory` 之后，保持稳定核心前缀以利 prompt cache；`[agents] memory_auto_recall = false` 可关闭。
- 召回评估与调优：可复用离线 fixture `crates/copie-desktop-harness/assets/memory_recall_eval.json`（v2：35 条多项目/中英文/过期/probation/superseded/对抗词条目 + 29 条查询，按稳定 ref 断言期望、禁用、top-1、空结果、作用域隔离与排除不变量）。当前基准：recall@3 100%（26/26）、top-1 100%（15/15）、误注入 0、隔离违规 0、负例 4/4 为空、非空查询平均 109.7 tokens/最大 136 tokens（预算 320）；另覆盖命中数上限 3 与 token 预算截断路径。
- 词法匹配与排序细节：ASCII 检索词按 token 边界匹配（避免 `api` 命中 `capital`、`auth` 命中 `author`、`test` 命中 `contest`）；同义词组扩展保持确定性；项目会话对本项目条目加 0.8 的适度偏好，避免全局同名条目压过项目自身决策。`[agents] memory_auto_recall = false` 由 bridge 单测验证不产生 `copie_memory_recall` 且保留稳定核心记忆；真实 pi E2E 增加非匹配 prompt 不触发自动召回的负例。
- Personal 项目态势账本（`copie_projects`）：只列未归档项目，按最近更新排序，每项包含 `name (project_id) [status]`、目标（≤80 字）、最近摘要（≤120 字）与路径；超过 8 个活跃项目时附“另有 N 个”提示，`project_list`/`project_status` 的 summary 也返回 `goal`，便于 Personal 在不增加额外 LLM 的情况下掌握跨项目目标与状态。
- 来源感知初始置信度：保存时按来源赋初始 `confidence`（用户确认 0.9、Personal 0.7、Project Lead 0.6），同 key 覆盖/同内容更新保留或继承；反馈继续按既有规则调分。自动召回/搜索排序与 `probation` 过滤使用该置信度。
- 安全与诊断：`memory_save`/`update` 拒绝控制字符与双向文本控制符；密钥检测扩展到 JWT、URL 内嵌凭据、GitHub/Slack/Google/AWS/npm/HF/Stripe token 与私钥；新增只读 `memory_doctor`（Personal/Project Lead）报告坏元数据、重复 id、断裂 supersede 链、过期未标条目、疑似密钥与陈旧索引，不自动修改。
- 设置页可发现性：Settings → Agents 新增 **Automatic memory recall** 开关（写回 `[agents] memory_auto_recall`，立即影响下一轮 `prompt_dynamic`）与 **Memory health** 行；打开 Agents 分组或点击该行时通过 `copie_desktop_harness::memory_health_summary()` 只读扫描全局+所有项目，显示健康状态、已扫描条目数与待审候选数，不在渲染循环里读盘。
- 确定性整理（`memory_consolidate`，零 LLM）：默认 `apply=false` 只做 dry-run，报告过期未标条目、超过 60 天未处理的 pending 候选、高负反馈且 90 天未使用的 probation 条目、以及同 scope 重复 active key；`apply=true` 仅把过期条目和 stale pending 候选标为 `expired`（保留正文、先备份并写审计，不删除），`memory_update(status=active, expires_at_ms=0)` 可恢复过期条目。Personal 默认 scope=all，Project Lead 只能整理本项目，Worker 拒绝。
- 晋升冲突闭环：同 key 不同内容的新候选会合并为 `status=conflict` 并把候选正文更新为新提案（保留旧 global 条目 id 于 `conflict_with`）；`memory_promote` 默认仍拒绝静默覆盖，传 `resolution="replace"` 时把旧条目标 `superseded`/`superseded_by`/`valid_to_ms` 并追加带 `supersedes`/`valid_from_ms` 的新条目；也可用 `edits` 修改 title/tags/`key` 重新计算 normalized key 以避开冲突。
- 开源调研后的取舍：保留“Markdown 唯一真源 + 可重建本地索引 + 零额外 LLM + 候选审阅晋升”；采纳 ECC/tigerless 的历史不可覆盖、doctor、置信度/范围相关性排序与更严格密钥扫描；不采用 Graphiti/Zep 的图数据库、Mem0/Letta 的默认向量/服务依赖、A-MEM 的每次写入 LLM 组织、ECC/claude-mem/Letta 的后台反思或 Stop-hook 自动抽取（token/运维成本高于当前收益；自动召回与 sleep-time 整理留作后续可选实验）。
- 验证：`memory::` 单元测试、Bridge RPC 功能测试（保存→注入→跨项目检索→候选→晋升→轮次预算→doctor）、`node crates/copie-desktop-harness/assets/copie-subagents.test.mjs` 以及真实 pi E2E 场景 `memory_save_and_recall`（Personal 显式保存后下一轮注入召回）。
