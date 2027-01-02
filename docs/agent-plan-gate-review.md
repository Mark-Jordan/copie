# 自审：计划门禁方案的成立性检查与修正

状态：对 `docs/agent-plan-gate-design.md` 与 `docs/agent-plan-gate-architecture.md` 的严格复核；**本文修正这两份文档中的错误假设、过度设计与实施顺序，冲突处以本文为准。**

## 1. 总体判断

方向成立，但原方案有三类问题，不能按原样实施：

1. **三处基于错误假设的设计**（已对照当前代码核实）：worker 没有 todo/plan 工具，Jcode `TodoPlan`/`jcode_todo_policy` 不在 worker 路径上；计划阶段拦截"变更型 bash"不可靠且会破坏探索；Bridge 自动派发子代理不是现成能力。
2. **两处过度设计**：PlanCard 的 `steps`/`depends_on`/`rollback` 等字段是伪项目管理，增加 token 并产生锚定效应；把"确定性校验"说成能保证方案质量（它只能保证有据、覆盖、范围）。
3. **一处顺序错误**：原方案先建门禁，但没有任何本地数据证明"计划/方案错误"是主要失败源；最便宜、成功路径零成本、最可能先见效的是取证调试协议与 brief 验收约束，计划门禁应等数据支持后再上。

修正后的方案更窄、更便宜、可验证：**先建失败分类基线 → 失败时取证调试协议（零成功路径成本）→ 最小计划报告（先软后硬）→ 独立挑战（抽样/按触发）→ 自动派发（最后，且需先证明触发频繁）**。

## 2. 经代码核实的事实（修正原方案的前提）

| 原方案假设 | 代码事实 | 影响 |
| --- | --- | --- |
| "计划状态复用 Jcode `TodoPlan`/`jcode_todo_policy`" | Copie worker 工具集只有 `read`/`bash`/`edit`/`write`/`bash_task`/`subagent_report`（`copie-subagents.js:254` 的 worker 矩阵只额外 allow `subagent_report`；真实 worker 会话工具调用统计：bash 154、read 6、write 2、edit 1、report 2，无 todo 调用） | **该假设不成立**。Jcode todo policy 不在这条运行时路径上。计划状态应存 Bridge 侧（按 session 记录），不要为复用而新增 todo 工具 |
| "计划阶段拦截变更型 bash" | worker 没有 grep/find 工具，探索主要靠 bash（154/170 次调用）；静态判断 bash 是否变更不可靠（重定向、脚本、git、formatter） | 拦截 bash 会破坏探索；改为只拦 `edit`/`write`，并用工作树快照校验兜底（见 §4.2） |
| "Bridge 按触发器自动派发排障子代理" | worker 已 deny `subagent`/`swarm`（`copie-subagents.js:254`）；派发由 lead 的工具调用经 control 完成，Bridge 虽能 spawn 会话（`subagents.rs`），但自动触发还要解决通知/路由/简报构造 | 不是顺手就能做。第一版只做"触发器埋点 + worker 以 `blocked` 请求升级"，统计频率后再决定自动化 |
| "新层要补结果证据" | 已有 `validateTestIntegrity`（`copie-subagents.js:392`）与 `subagent_report` 的 `test_evidence`/`test_integrity`/`acceptance_evidence`/`independent_verification`；`subagent_report` 会 await Bridge 的 `control("report")` 并返回 `details`（`copie-subagents.js:2246` 起） | 结果证据不要重复建设；报告通道可直接扩展 `kind`（现有 `progress/result/question/blocked/notice/clarify/clarify_answer`）承载计划与调试报告 |
| "门禁拦截、动态提示有现成挂点" | `pi.on("tool_call")` 可返回 `{block:true, reason}`（先例 `personalSelfWorkBlock`，`copie-subagents.js:801/1026`）；`prompt_dynamic` RPC 存在（`subagents.rs:1936/3254`）；spawn env 目前不含 `risk_level` | 挂点真实存在，但需要 Bridge 在 spawn 时下发 `COPIE_TASK_RISK`（或走控制通道），否则扩展不知道级别 |
| "计划阶段的探索会被复用，成本只增 10–20%" | 取决于执行者是否真的按 evidence refs 回读；无本地测量 | 成本数字是假设，不是结论；必须先埋点分阶段 token 再判断 |

## 3. 原方案不成立或过度的地方

1. **把形式校验当成方案质量。** 确定性校验只能保证：证据路径存在、验收项全覆盖、改动面在 `allowed_paths` 内、计划前没改代码。它**不能**判断方案是否正确。方案质量只能靠独立挑战（有成本）或更清晰的 brief。预期收益必须按这个边界表述，不能把"门禁"说成"提高方案正确率"。
2. **Schema 过重与锚定效应。** 编码任务中读代码会推翻计划；`steps[].depends_on`、逐步骤伪代码、`rollback` 叙述会诱导模型写一份看似完整但很快过期的计划，并把执行者锚定在早期错误理解上。应改为最小 PlanCard，不强制有序步骤，允许显式偏离（PlanDelta）。
3. **挑战者容易变成"另一个泛泛意见"。** 独立上下文只解决独立性问题，不解决有效性问题。挑战者必须有检查清单并实际执行取证命令：每条验收是否有改动面+验证命令；每条 evidence 是否真的支持 claim；关键符号的调用点是否用 grep 覆盖；invariants/越界；未决假设。否则就是多花一份 token 得到通用担忧。
4. **自动派发被低估。** 除了机制复杂度，成本上它是最贵的一档（新会话重读仓库）。在触发频率未知时默认自动化，可能为低频问题常驻一套高风险逻辑。先观测、后自动化。
5. **实施顺序倒置。** 计划门禁作用于所有 medium/high 任务的**成功路径**，成本常驻；调试协议只作用于失败路径，成功路径零成本；brief 补全验收标准/测试命令成本近零且已有字段支持（`acceptance_criteria`/`test_commands`/`allowed_paths` 已存在）。原方案没有先做这两项就上重门禁。

## 4. 修正后的方案（v2）

### 4.1 分层与落点（收敛为三层）

- **Bridge 状态与确定性校验**：按 session 保存 `risk_level`、计划报告、门禁状态、工作树快照；校验 schema/证据路径/验收覆盖/越界/快照。复用 `subagent_report` 通道（新增 `kind: "plan"` 与 `kind: "debug"`），Bridge 在 `control("report")` 的返回里给出 accept/reject 与结构化原因；不新增独立工具，不接 Jcode todo。
- **动态提示**：阶段指令与最小 schema 走 `prompt_dynamic` 注入，只在 `medium`/`high` 且处于对应阶段时可见；`low` 零成本。
- **编排（后置）**：独立挑战者与排障者由 lead 派发；Bridge 只负责按规则埋点与通知。worker 保持无派发权限。

### 4.2 计划阶段：只拦 edit/write + 工作树快照

- spawn 时 Bridge 记录 `HEAD` 与 tracked 文件 diff 基线（`git diff` 哈希），并下发 `risk_level`。
- `Planning` 阶段 `tool_call` 拦截 `edit`/`write`；`bash` 放行（探索必需）。
- 提交 `plan` 时 Bridge 校验：若 tracked 工作树相对基线有变化 → 拒绝，要求回退并重新提交（或把已发生改动纳入计划并明确说明）；同时记录 `plan_phase_write` 事件。
- 残余风险如实记录：bash 仍可能在计划阶段写文件，快照校验只能保证"未申报的改动不能通过门禁"，不能阻止写入发生。
- 门禁 fail-open（校验/控制通道不可用时放行并记 `gate_error`），lead/用户可旁路（记 `gate_override`）。

### 4.3 最小 PlanCard（替换原 schema）

必填且可校验/被消费的字段：

```json
{
  "goal": "一句话目标",
  "evidence": [{"path": "src/x.rs", "lines": "10-30", "fact": "..."}],
  "change_surface": [{"file": "src/x.rs", "symbols": ["fn_x"], "intent": "..."}],
  "acceptance_map": [{"criterion": "brief 原文", "how": "改动+验证方式", "command": "..."}],
  "assumptions": [{"claim": "...", "verified_by": "path:line 或命令", "open": false}],
  "risks": ["..."],
  "out_of_scope": ["..."],
  "executor_discretion": ["执行者可自行决定的部分"]
}
```

删除 `steps[].depends_on`、`rollback`、`non_goals`（并入 `out_of_scope`）等无下游消费者的字段。校验规则：路径/行号存在、`acceptance_map` 覆盖 brief 全部验收项、`change_surface` 在 `allowed_paths` 内、`test_plan` 命令可识别、`open` 假设在 `high` 下阻断。

### 4.4 挑战者检查清单（只读，按触发/抽样）

必须逐项报告并附实际命令输出：验收项→改动面→验证命令的闭环；evidence 是否支持 claim；`change_surface` 符号的调用点 grep 覆盖；allowed_paths/invariants；未决假设。最多 5 个 blocking 问题、2 轮，超限升级 lead/用户。挑战者不改代码。**先在 `high` 或抽样（如 20% medium）上做对照，而不是全量。**

### 4.5 DebugReport（保留，作为阶段 1 重点）

复用 `subagent_report` 新增 `kind: "debug"`（或 `blocked` 扩展字段）。硬门槛：复现命令 + 退出码 + 输出摘要；无复现只能标 `unverified` 根因；`medium/high` 修复需回归测试先失败后通过（或说明为何无法加）。成功路径零成本，失败时替代自由发挥式排障。`memory_note` 可选，先不做自动写入。

## 5. 重排后的实施顺序与决策门（每步先证明前提）

| 阶段 | 做什么 | 进入下一阶段的条件 |
| --- | --- | --- |
| 0 | 从现有 session JSONL / `subagent_report` / verify 结果做失败分类；加 telemetry（分阶段 token、返工、verify 结果） | 得到失败源占比。若"方案/定位错误"占比低（例如 <20%），计划门禁降级为次要项，优先做 brief 与调试协议 |
| 1 | brief 补全 `acceptance_criteria`/`test_commands`（medium/high 必填，字段已存在）；失败时 DebugReport（先软要求，不阻断） | 失败任务 DebugReport 覆盖率、复现证据率、排障耗时变化；成功路径 token 无变化 |
| 2 | 最小 PlanCard 报告（`kind:"plan"`，软校验不拦截），仅 medium/high | 统计跳过率、证据不实率、计划后返工率。若模型普遍不提交或先改后补 → 进入阶段 3；若证据/覆盖错误率高 → 先修校验规则与 brief |
| 3 | 硬门禁（拦 edit/write + 工作树快照 + fail-open + 旁路） | 门禁误拦率/旁路率、一次通过率变化；误拦高则先修规则再谈强制 |
| 4 | 独立挑战（high 全量或 medium 抽样对照） | 挑战发现真实阻断问题的比例、被接受任务质量变化；无命中则砍掉 |
| 5 | 自动派发（仅当阶段 0/1 显示"执行者反复失败且独立排障有效"、触发频率足够） | 先由 worker 以 `blocked` 请求、lead 手动派发，验证收益后再自动化 |

## 6. 修正后的预期与不确定性

- **较高信心**：brief 验收/测试命令约束、DebugReport 协议——成功路径零成本、失败路径可观测、与现有 `subagent_report` 通道天然兼容。
- **中等信心、需数据验证**：最小计划报告与硬门禁——成本常驻，收益取决于失败源分布与模型是否真的按计划执行；成本估算（medium +10–20%、high +20–40%）仍是无依据假设，必须分阶段埋点实测。
- **较低信心、应后置**：独立挑战全量、Bridge 自动派发——成本最高、机制最复杂、收益最依赖实现质量。
- **仍然成立的核心判断**：不要做同模型同上下文自审；不要重复建设已有的结果证据校验；不要把无法校验的字段写进必填 schema；不要把门禁做成纯提示词。

## 7. 结论

原方案"混合分层"的方向成立，但落地细节与顺序需要按本文修正：**不接 TodoPlan、不拦 bash、不做重 schema、不先做门禁、不先做自动派发；先做失败分类与 DebugReport，再按数据逐层加最小计划报告、硬门禁、抽样挑战。** 这样才是在完成率、正确率、成本之间可验证的平衡，而不是把四个机制一次性压上去赌收益。
