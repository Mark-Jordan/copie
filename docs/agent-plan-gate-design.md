# Agent 计划门禁与取证式调试设计

状态：设计稿（待实施）
配套：架构落点与权衡分析见 `docs/agent-plan-gate-architecture.md`。
**注意：本文部分前提与实施顺序已被 `docs/agent-plan-gate-review.md` 修正，冲突处以该文为准（不接 TodoPlan、不拦 bash、最小 schema、DebugReport 优先）。**
范围：`copie-desktop-harness` 的 Agent 角色/提示词/子代理编排，复用 Jcode 的 todo/plan 状态与门禁。
目标：在不显著抬高成本的前提下，提高 worker 任务一次通过率、降低缺陷逃逸率、缩短排障路径。

## 1. 结论

这个想法方向正确，但不能按字面照搬，需要三处修正：

1. **"先出方案"有效，前提是方案可被证据检验。** 方案必须绑定仓库证据（`path:line`、符号、可执行命令）和验收映射，否则只是把幻觉提前写一遍。小任务（L0/L1）不应强制出方案。
2. **"盘问方案"是收益最高也最容易做坏的一环。** 同模型、同上下文的自我盘问基本无效，甚至会让错误方案更自信；盘问必须由独立上下文 + 只读工具 + 强制证据 + 结构化输出 + 有限轮次组成，且问题必须可判定。
3. **"出 bug 后再提问"要变成取证协议，不是聊天。** 强制"先复现 → 假设集 → 区分性实验 → 根因 `file:line` → 修复 → 回归测试 → 残留风险"，没有复现证据不得声称根因。
4. **worker 拆计划单元/执行单元有价值，但优先拆"权限与产物"，不是先拆"模型与会话"。** 同会话两阶段（只读计划 → 门禁通过后放开写）成本最低、上下文不丢；高风险任务再升级为独立 planner 子会话 + 独立挑战者。这样能按风险分级平衡成本。
5. **真正降低错误率的杠杆排序：确定性验证/独立信号 > 独立评审 > 计划门禁 > 事后反思 > 同模型自问。** 不要把"多问几轮"当主手段；它只是让验证更早、更便宜地发生。

## 2. 证据与判断

| 主张 | 证据方向 | 判断 |
| --- | --- | --- |
| 先计划再执行优于直接执行（多步任务） | Plan-and-Solve；ReAct 显示计划需随观察调整；Agentless 用"定位→修复→验证"三阶段在 SWE-bench 类任务上强于复杂脚手架；Claude Code / Cursor 等产品把 plan mode 作为正式阶段 | **成立，条件性**：计划必须短、结构化、基于证据、可修改；长散文计划会稀释注意力并抑制执行期判断 |
| 对方案反复盘问能显著提高正确率 | 自我修正研究显示：没有外部信号时，模型自我纠错可能让结果变差（Huang et al., 2024）；对计划的自我批评不可靠（Valmeekam et al., 2023）；经过训练/独立的 critic 才能有效抓 bug（McAleese et al., 2024） | **部分成立**：盘问者必须独立、可用工具取证、问题可判定；否则只是表演式审查 |
| 失败后结构化反思能提升重试与排障 | Reflexion 用外部反馈+情景记忆提升重试；Self-Debugging 依赖执行反馈；自由叙述式复盘容易事后合理化 | **成立，需取证约束**：以复现命令/输出/退出码为硬门槛，反思写入记忆才可复用 |
| worker 拆成 planner + executor | Plan-and-Act 等工作验证规划/执行分离；Agentless 证明阶段化流水线有效；但交接会丢上下文、增加 token | **成立，需分层**：同会话两阶段（L2）→ 独立只读 planner（L3）；用结构化产物承载交接 |
| 流程越重完成度越高 | 过度规划、重复读仓库、多轮互审会拉高成本并引入新的失败模式（上下文膨胀、计划僵化、为过门禁编造证据） | **不成立**：必须按风险分级、设预算与轮次上限、设 kill criteria |

关键洞察：**计划与盘问的价值来自"更早、更便宜地获得可验证信号"**，而不是来自"多写一段文字、多问几个问题"。因此落地的核心是把计划/调试变成**结构化产物 + 确定性校验 + 门禁**，提示词只是外壳。

## 3. 设计原则

1. **风险分级，门禁按需**：L0/L1 直接做，L2 计划门禁，L3 独立计划 + 独立挑战 + 强制取证调试。
2. **产物优先于散文**：PlanCard / PlanChallenge / DebugReport 都有固定 schema，可被 Bridge 确定性校验。
3. **证据强制**：方案里的每个事实引用 `path:line` 或命令；调试报告必须含复现命令、输出摘要、退出码。
4. **权限与阶段绑定**：计划阶段只读（禁 edit/write/变更型 bash），门禁通过才放开写。
5. **独立审查**：挑战者用独立上下文/子会话，带只读工具，不得复用计划者的推理过程。
6. **有界流程**：每阶段 token 预算、挑战最多 2 轮、问题最多 5 个、超限升级给 lead/用户而不是继续自转。
7. **允许偏离但必须显式**：执行者可基于新证据偏离计划，但要提交 PlanDelta（改了什么、为什么、证据），禁止静默漂移。
8. **一切可度量**：门禁、轮次、拒绝、返工、逃逸缺陷都进 telemetry，用数据决定保留/收紧/砍掉。

## 4. 目标架构

```
Personal / Project Lead（现有）
  └─ task_brief（现有，含 risk_level / acceptance_criteria / test_commands / allowed_paths）
       └─ Worker（按风险分级）
            Phase P  Plan（只读）
              - 探索并收集证据（path:line / 命令）
              - 产出 PlanCard
              - Bridge 确定性校验（schema / 路径 / 验收映射 / 范围 / 预算）
              - PlanChallenge（L2 自查或 lead 快审；L3 独立只读挑战者）
              - 接受 / 修订 / 升级
            Phase E  Execute（放开写权限）
              - 按 PlanCard 执行；偏离需提交 PlanDelta
              - 运行测试与验收命令
            Phase V  Verify（复用现有 verify worker，独立上下文）
            Phase D  Debug（失败/被拒时）
              - DebugReport 取证协议
              - 回归测试 + 记忆条目
```

### 4.1 风险分级

| 级别 | 判定 | 计划 | 盘问 | 调试 | 成本目标 |
| --- | --- | --- | --- | --- | --- |
| L0 | 单行/错字/纯文档 | 无 | 无 | 无 | 与现状持平 |
| L1 | ≤2 文件、无行为/契约变化 | 3 行内联计划 | 无 | 轻量 | ≤ +10% token |
| L2 | 多文件或行为变化、需跑测试 | PlanCard | 1 轮自查（带证据）或 lead 快审 | DebugReport（失败时） | ≤ +25% token |
| L3 | 跨模块、持久化、安全、发布、验收流程 | PlanCard（独立只读 planner 可选） | 独立挑战者 ≥1 轮 | DebugReport 强制 + 回归测试 | ≤ +40% token |

分级由 lead 在 task_brief 的 `risk_level` 给出；worker 可上调不可下调（上调需一句理由）。

### 4.2 PlanCard（结构化计划）

```json
{
  "task_id": "...",
  "risk_level": "L2",
  "goal": "一句话",
  "non_goals": ["..."],
  "evidence": [
    {"path": "crates/x/src/y.rs", "lines": "120-168", "fact": "当前渲染走旧路径"}
  ],
  "steps": [
    {"id": "S1", "action": "...", "files": ["..."], "symbols": ["..."],
     "depends_on": [], "verify": "命令或检查"}
  ],
  "acceptance_map": [
    {"criterion": "brief 中的验收项原文", "how": "如何验证", "command": "..."}
  ],
  "invariants": ["不能破坏的约束"],
  "risks": [{"risk": "...", "mitigation": "...", "detection": "..."}],
  "assumptions": [{"claim": "...", "verified_by": "path:line 或命令", "open": false}],
  "out_of_scope": ["..."],
  "test_plan": [{"command": "...", "expected": "..."}],
  "executor_discretion": ["执行者可自行决定的事项"],
  "rollback": "..."
}
```

Bridge 确定性校验（不依赖模型）：

- schema 完整；`steps` 非空且每步有 `verify`。
- `evidence[].path` 必须存在；`lines` 在文件范围内。
- `acceptance_map` 必须覆盖 brief 的全部 `acceptance_criteria`。
- `files`/`allowed_paths` 不得越界（L2/L3 越界直接拒绝）。
- `test_plan[].command` 必须是仓库可识别的命令（或在 brief 的 `test_commands` 中）；新增测试需标注。
- `assumptions[].open == true` 时 L3 不得进入 Execute。
- 大小上限（例如 steps ≤ 8，evidence ≤ 12），超限要求合并或升级。

### 4.3 PlanChallenge（盘问）

```json
{
  "verdict": "accept | revise | reject",
  "blocking_questions": [
    {"id": "Q1", "question": "...", "why_blocking": "...",
     "evidence_ref": "path:line 或 命令", "answer_form": "yes/no | 证据 | 选择"}
  ],
  "unverified_assumptions": ["..."],
  "missing_acceptance": ["..."],
  "scope_or_risk_gaps": ["..."],
  "notes": ["..."]
}
```

规则：

- 挑战者使用独立上下文（L3 为独立子会话），只读工具，不看计划者推理过程，只看 brief + PlanCard + 仓库。
- 最多 5 个 blocking question，每个必须给出 `evidence_ref`，或明确写"在 X 中未找到证据"。
- 问题必须可判定；禁止"你觉得还有风险吗"这类开放题。
- 计划者逐条回答（带证据）或修订 PlanCard；最多 2 轮，未收敛则升级给 lead/用户。
- 挑战者不得直接改代码；`verdict=accept` 也不能跳过 Phase V 验证。

### 4.4 DebugReport（取证式调试）

```json
{
  "symptom": "...",
  "expected": "...",
  "actual": "...",
  "repro": {"command": "...", "output_excerpt": "...", "exit_code": 1, "deterministic": true},
  "hypotheses": [
    {"claim": "...", "test": "区分性实验", "result": "..."}
  ],
  "root_cause": {"file": "...", "line": 0, "explanation": "...", "why_escaped": "..."},
  "fix": {"files": ["..."], "summary": "..."},
  "regression_test": {"path": "...", "command": "...", "fails_before": true, "passes_after": true},
  "verification": [{"command": "...", "exit_code": 0}],
  "residual_risk": ["..."],
  "memory_note": "可复用的失败模式/检查项"
}
```

硬门槛：

- 没有 `repro`（命令 + 输出 + 退出码）时，`root_cause` 必须标注 `confidence: unverified` 并说明已尝试的复现路径；不得把猜测写成结论。
- L2+ 的修复必须给出回归测试（先失败后通过）或明确说明为何无法加测试。
- 所有 `verification` 必须记录真实退出码；未运行的项标注未运行，不得省略。
- `memory_note` 由 lead/系统沉淀到记忆或提示词检查清单，形成闭环。

## 5. 在本仓库的落地改动

现有基础：`crates/copie-desktop-harness/src/pi_backend/prompts.rs`（角色/任务模板/版本与预算）、`assets/prompts/manifest.json`、`subagents.rs`（spawn/brief/worker_function）、`questions.rs`（澄清状态机）；Jcode 侧已有 `TodoPlan`、`TodoState` 与 `jcode_todo_policy` 延迟门禁可复用。

### 5.1 提示词与模板

- 新增 `assets/prompts/roles/worker_plan.md`：只读计划阶段的行为约束（先取证、产出 PlanCard、不得写文件）。
- 新增 `assets/prompts/tasks/plan_card.md`、`plan_challenge.md`、`debug_report.md`：schema 与输出契约。
- 修改 `assets/prompts/roles/worker_base.md`：按风险级别声明阶段（L0/L1 直做；L2+ 先计划；失败走 DebugReport），保持短小（预算内）。
- 新增 worker_function：`plan`（只读 planner）、`challenge`（只读挑战者，可复用 `review` 的只读约束）。
- `manifest.json` 增条目并 bump 版本；`prompts.rs` 增加 `TaskTemplate::{PlanCard, PlanChallenge, DebugReport}` 与对应 `PromptProfile`，更新渲染函数。

### 5.2 编排与门禁（`subagents.rs` + Bridge）

- worker 会话增加阶段状态：`Planning → PlanAccepted → Executing → Verifying → Debugging`。
- 门禁：`Planning` 阶段拦截变更型工具（edit/write/变更 bash）；`PlanCard` 通过确定性校验 + challenge 接受后才进入 `Executing`。拦截点放在工具调用入口，不靠提示词自觉。
- L3 流程：lead 先派 `plan` worker（只读）产出 PlanCard → 派 `challenge` 或 lead 自审 → 派 `dev` worker，把 PlanCard 与证据 refs 放进 brief/refs，避免重复探索。
- 复用 `questions.rs`：blocking question 升级给 lead/用户时走现有 clarify/ask_user 状态机；agent 之间的盘问不打扰用户。
- 结构化解析：对 PlanCard / PlanChallenge / DebugReport 做 schema 解析与校验，失败则要求重出（计一次重试，有上限）。
- 复用 Jcode `TodoPlan`/`TodoState` 存计划状态与门禁观测，避免另造一套状态存储；需要新增字段时在 Jcode 仓库改，不在 Desktop 侧做兼容层。
- PlanDelta：执行阶段允许提交偏离说明，Bridge 记录并与 PlanCard 关联；静默修改 allowed_paths 之外的文件直接拦截。

### 5.3 测试

- 单元测试（`copie-desktop-harness`）：
  - PlanCard 校验器：缺验收映射、路径不存在、越界、open assumption、超限。
  - 门禁：未接受计划时写工具被拒；接受后放行；L0/L1 不触发门禁。
  - 挑战轮次上限与升级路径。
  - DebugReport 校验：无复现禁止 verified 根因；缺回归测试告警。
- 集成/验收：离线 fixture 跑一条 L2 任务，断言计划产物、门禁事件、DebugReport 产物与 telemetry 记录；不依赖真实用户会话。

### 5.4 Telemetry

新增事件：`plan_created`、`plan_validation_failed`、`plan_challenge_round`、`plan_accepted`、`gate_blocked`、`plan_deviation`、`debug_report`、`verify_result`、`rework_count`，以及分阶段 token 用量（plan/execute/verify/debug）。按 `risk_level` 与角色维度聚合。

## 6. 成本模型与平衡

成本约等于 `token × 轮次`。控制手段按优先级：

1. **分级跳过**：L0/L1 不出计划、不盘问，避免大多数小任务被拖慢。
2. **分阶段预算**：在 brief 的 `budget` 中给 plan/execute/debug 各自上限；超预算停止并升级，不静默烧 token。
3. **轮次上限**：挑战 2 轮、问题 5 个、重出 schema 1 次。
4. **模型分层**：计划/执行用主力模型；挑战、schema 修复、轻量校验可用更便宜模型或复用 lead 快审；确定性校验零模型成本。
5. **避免重复探索**：PlanCard 携带 evidence refs，执行者按需回读，不再全仓重搜。
6. **缓存与裁剪**：挑战者只看 brief + PlanCard + 相关文件，不灌完整会话历史。
7. **Kill criteria**：上线前写死阈值——若 L2 门禁使 token 增幅超过 25% 而一次通过率无提升，则收紧到只对 L3 启用；若 L3 增幅超过 40% 仍无收益，回退为软提示。

## 7. 指标与验证方法

- 主指标：一次通过率（verify 无需返工即通过）、任务成功率、逃逸缺陷率（合并后 7 天内被发现的缺陷/任务数）、返工轮次、排障耗时（从失败到根因）。
- 成本指标：每任务 token、每被接受任务 token、墙钟时间、门禁开销占比。
- 方法：先只埋点收集基线（阶段 0），再按 `risk_level` 做开关对照（同一类任务交替开启/关闭），样本足够后再判断；避免只看个别任务的主观感受。
- 预警指标：计划被拒率过高（说明 brief 不清或校验过严）、挑战轮次触顶比例、为过门禁的重试次数、L0/L1 延迟变化。

## 8. 分阶段实施

| 阶段 | 内容 | 退出条件 |
| --- | --- | --- |
| 0 | 只加 telemetry 与基线统计，不改行为 | 能按风险级别统计成功率/返工/token |
| 1 | 提示词 + PlanCard + 确定性校验，L2 软门禁（只告警不拦截） | 校验器单测通过；离线 fixture 产出 PlanCard；收集误报率 |
| 2 | L2 硬门禁 + 1 轮挑战；L3 独立 planner/challenger | 门禁拦截与放行测试通过；挑战轮次与升级路径验证 |
| 3 | DebugReport 协议 + 回归测试门槛 + memory_note 沉淀 | 失败任务必须产出 DebugReport；回归测试证据可校验 |
| 4 | 按数据调阈值/预算/分级，A/B 后决定默认开启范围 | 达到第 6 节成本阈值且主指标有提升；否则按 kill criteria 收紧 |

## 9. 失败模式与缓解

| 失败模式 | 缓解 |
| --- | --- |
| 计划幻觉、引用不存在的文件/符号 | 确定性校验路径与行号；证据不足打回 |
| 同模型自审互吹、形式化盘问 | 独立上下文 + 只读工具 + 证据引用 + 可判定问题 + 轮次上限 |
| 计划过细压制执行判断 | `executor_discretion` 字段；PlanDelta 显式偏离机制 |
| 交接丢上下文 | PlanCard 携带 evidence refs 与 acceptance_map；执行者按需回读 |
| 成本失控 | 风险分级、阶段预算、模型分层、轮次上限、kill criteria |
| 为过门禁编造测试/输出 | 校验命令真实执行与退出码；verify 独立复核；telemetry 抽查 |
| 简单任务变慢、流程僵化 | L0/L1 绕过；门禁超时自动降级并记录 |
| 反思变成事后合理化 | 复现证据硬门槛；无复现只能标 unverified |

## 10. 明确不做

- 不对 L0/L1 强制计划与盘问。
- 不做无限轮次自审或"直到满意"的循环。
- 不接受纯散文计划、无证据引用、无验收映射。
- 不让挑战者直接改代码，也不让计划者自己批准自己的计划（L3）。
- 不把门禁做成纯提示词约定；必须有工具层拦截与确定性校验。

## 11. 参考方向

- Wang et al., *Plan-and-Solve Prompting* (ACL 2023)
- Yao et al., *ReAct: Synergizing Reasoning and Acting in Language Models* (2022)
- Xia et al., *Agentless: Demystifying LLM-based Software Engineering Agents* (2024)
- Shinn et al., *Reflexion: Language Agents with Verbal Reinforcement Learning* (NeurIPS 2023)
- Chen et al., *Teaching Large Language Models to Self-Debug* (2023)
- Huang et al., *Large Language Models Cannot Self-Correct Reasoning Yet* (ICLR 2024)
- Valmeekam et al., *Can Large Language Models Really Improve by Self-critiquing Their Own Plans?* (2023)
- McAleese et al., *LLM Critics Help Catch LLM Bugs* (2024)
- Erdogan et al., *Plan-and-Act: Improving Planning of Agents for Long-Horizon Tasks* (2025)
