# pi Agent 渐进 Rust 化：模块排序与路线

状态：调研 + 排序（未改代码）。目标是在**不重写** pi 的前提下，把收益最高、风险最低的模块逐步移到 Rust。

## 0. 结论

性价比最高的是**工具执行层**（read/write/edit/grep/glob/ls）与**搜索/索引**，
其次是**打包裁剪**（把桌面用不到的 TUI/shiki 从 bundle 里去掉，属于删除而非重写）。
Provider 流式、agent loop/compaction、扩展宿主（jiti/MCP/packages）性价比最低，最后做或不做。

## 1. 现状事实（可复核）

| 事实 | 证据 |
|---|---|
| pi bundle 共 89 个 chunk、约 11MB | `du -sh .../pi/bundle`，`ls chunks | wc -l` |
| 其中第三方 SDK 约 7.2MB，自有代码约 3.1MB（压缩后） | 按 chunk 内是否出现 `node_modules/` 统计 |
| 主要第三方：bedrock 899KB、shiki 语法库 967KB、openai 670KB、zod 1.49MB | `ls -S chunks | head` |
| 自有代码里 278 处 >2KB 的模板字符串（提示词/工具描述） | `grep -o '`[^`]\{2000,\}`' chunk-I52WLI6L.js | wc -l` |
| 内置工具只有 7 个：bash/read/write/edit/grep/find/ls | `grep -oE 'name:"(bash|read|write|edit|grep|find|ls)"'` |
| grep 走外部 `rg`，find 走外部 `fd`，缺失时从 GitHub releases 下载 | `spawn(rg,[...])`；`TOOLS={fd:…,rg:…}`；`ensureTool()` |
| pi 支持按名字排除/限定工具 | `--no-builtin-tools/-nbt`、`--tools/-t`、`--exclude-tools/-xt`、`--no-tools/-nt` |
| copie 已注入 JS 扩展并配了 Rust 控制面 | `assets/copie-subagents.js`、`subagents.rs` `bind_control`/`serve_control`、`COPIE_CONTROL_PORT` |
| copie 启动参数只有 `--mode rpc` + session/extension/model/thinking/append-prompt | `pi_backend/rpc.rs:44` |
| 会话读侧已经在 Rust | `pi_backend/sessions.rs`（解析 jsonl、用量聚合） |
| token 估算已在 Rust 有一份 | `pi_backend/prompts.rs:421` |
| Rust 依赖里没有 `ignore`/`globset`/`nucleo`；有 `walkdir`/`memchr`/`aho-corasick`/`rayon`/`regex` | `Cargo.lock` |
| 桌面 UI 没有 @ 文件提及/快速打开的文件搜索面 | `grep -rn 'mention|quick_open|file_palette'` 无结果 |
| 打包脚本只拷 `node.exe` 和 `bundle`，不带 `rg`/`fd` | `scripts/package-copie-windows.ps1:49-50` |

## 2. 排序表

评分口径：收益 = 去掉多少真实开销/依赖；风险 = 改坏 agent 表现或兼容性的可能；
成本 = 人周量级；性价比 = 收益 ÷（风险 × 成本）。

| # | 模块 | pi 侧现状 | 收益 | 风险 | 成本 | 性价比 |
|---|---|---|---|---|---|---|
| 1 | 工具执行层 grep/glob/ls/read | 调外部 `rg`/`fd`，缺则联网下载 | 去掉运行时下载与 PATH 依赖；进程内完成；ignore 规则统一 | 中低（可开关、可对拍） | 2–4 周 | ★★★★★ |
| 2 | 打包裁剪（TUI/shiki/未用 provider） | 实测**不可行**：`rpc-entry.js` 闭包 77 文件 / 8.80MB，与 `index.js`（77 / 8.81MB）几乎相同，TUI 与 shiki chunk 都在闭包里 | 无（无法安全获得） | 高（需 pi 源码重建 bundle） | — | ☆☆☆☆☆ |
| 3 | 写类工具 write/edit + 文件变更串行队列 | JS `withFileMutationQueue` | 与桌面端写入共用一把锁，原子写 | 中（语义需逐字对齐） | 1–2 周 | ★★★☆☆ |
| 4 | 搜索索引（工作区文件索引，供未来 @/快速打开） | 目前无 | 为大仓库交互铺路 | 低 | 1 周 | ★★★☆☆（缺消费方） |
| 5 | token 估算 / 截断规则 | JS 与 Rust 各一份 | 去掉重复实现 | 中（口径不一致会静默劣化） | 3–5 天 | ★★☆☆☆ |
| 6 | 会话写侧 / compaction | 全在 JS | 目前读侧已在 Rust，收益有限 | 高（质量敏感） | 2–3 月 | ★☆☆☆☆ |
| 7 | bash / PTY | Node child_process | 取消/超时/进程树更稳 | 高（Windows 细节多） | 2–3 周 | ★★☆☆☆ |
| 8 | MCP 客户端 | Node 侧 | 生命周期统一 | 中高 | 3–4 周 | ★☆☆☆☆ |
| 9 | Provider 流式（SSE/tool-call 增量） | openai/aws-sdk/zod | 只有性能与类型收益 | 高（永久维护税） | 2–3 月 | ★☆☆☆☆ |
| 10 | Agent loop / 压缩策略 | 全在 JS | 无 | 极高（不可测的质量回归） | 3–4 月 | ☆☆☆☆☆ |

## 3. 前三项深挖

### 3.1 工具执行层（#1）

- 现在的代价是双份的：每次 grep/find 都要 spawn 一次外部二进制；机器上没装就联网下载
  （`ensureTool` 走 GitHub releases），离线/代理环境直接失效。copie 打包也不带 `rg`/`fd`。
- 接入点已验证：pi 先把 builtin 塞进 `definitionRegistry`，再 `for (let tool of allCustomTools)
  definitionRegistry.set(tool.definition.name, …)`，**扩展注册的同名工具直接覆盖内置**，
  不需要 `--exclude-tools`，也不需要 `--no-builtin-tools` 补齐 7 个工具。
- 实测：带/不带 `--exclude-tools grep` 都能用扩展注册名为 `grep` 的工具，不报冲突。
- copie 已有 `COPIE_CONTROL_PORT` 控制面与 token 鉴权，扩展里 `fetch("http://127.0.0.1:PORT/rpc")`
  的写法已经在 `copie-subagents.js:311` 用了。
- 待办（已核实）：`COPIE_CONTROL_PORT` / `COPIE_SESSION_TOKEN` 对主会话**已经可用**：
  主会话在 `mod.rs:537` `issue_token()`、`mod.rs:542` 走 `base_options`、`mod.rs:559` `bind_token`，
  而 `base_options` 在 `ctx.control.port != 0` 时注入这两个环境变量（`subagents.rs:1572`）。
- 覆盖机制在本仓已有**生产先例**：`assets/copie-bash.js` 用
  `import { createBashToolDefinition } from "@earendil-works/pi-coding-agent"` + `pi.registerTool({...normal, name, …})`
  覆盖内置 `bash`/`powershell`，并用 `pi.getAllTools()/getActiveTools()/setActiveTools()` 保持激活列表不变。
- pi 导出 `createGrepToolDefinition` / `createFindToolDefinition` / `createLsToolDefinition`（`bundle/index.js`）。
  因此**不需要抄写提示词**：`{...def, execute: rustExecute}` 只替换执行体，
  description / promptSnippet / parameters / promptGuidelines / exposure 原样保留 → 提示词漂移风险基本清零。
- 名字不变 → 下游不用动：UI 按名字取图标（`tool_icon.rs:189-192`），
  角色工具矩阵按名字 allow/deny（`copie-subagents.js:197,868-871`）。
- 剩余风险只在输出/错误/取消三处对齐：`ls` 的格式已提取（目录 `/` 后缀、`(empty directory)`、
  `[N entries limit reached. Use limit=2N for more]`、51200 字节截断、`toLowerCase().localeCompare` 排序）；
  `grep`/`find` 的 `rg`/`fd` 文本输出与截断规则、错误文案（`Path not found: …`、`Not a directory: …`、
  `Cannot read directory: …`）、`Operation aborted`、`details` 字段。排序语义（JS localeCompare vs Rust）
  是最容易出细微偏差的地方。
- 实施隔离手段：新扩展单独成文件（不动 `copie-bash.js`/`copie-subagents.js`）、默认关闭开关、
  同参数新旧输出逐字对拍（空目录/超限/长行截断/dotfile/gitignore/Windows 路径/非 UTF-8 文件名）。
- 风险控制：工具描述与输出格式逐字对齐（主 chunk 里有 278 处大模板字符串，措辞即行为），
  用对拍脚本比对新旧输出；默认关闭，开关走设置项。
- 落地顺序：`ls` → `glob` → `grep`（只读、无副作用）→ 再考虑 `read`/`write`/`edit`。

### 3.2 打包裁剪（#2，已实测否决）

- 假设是"桌面只跑 `--mode rpc`，可以只带 rpc 闭包"。实测不成立：
  `rpc-entry.js` 静态 import 主 chunk `chunk-I52WLI6L.js`，后者又 import TUI chunk
  `chunk-HXHRNNYN.js` 与 TUI 组件 `chunk-KC7XQ4Y6.js`；闭包 77 文件 / 8.80MB，与 `index.js` 相同。
- 要真的裁掉只能从 pi 源码重新构建 bundle（copie 不拥有 pi 源码），或在 dist 上二次
  tree-shake（副作用代码无法安全移除）。因此**不做**，原建议撤回。
- 实测参考：node 基线 107ms；`cli.js --version` 556ms；单独 import 主 chunk 479ms；
  单独 import TUI/shiki chunk 241ms。裁剪的理论上限约 0.2s/进程，但拿不到。

### 3.3 写类工具 + 变更串行队列（#3）

- 现在 `withFileMutationQueue` 在 JS 里按路径串行；桌面端自己有写入路径时两边不互斥。
- 把队列与原子写（临时文件 + rename）移到 Rust，可以和桌面共享同一把锁。
- 风险在 `edit` 的精确文本替换语义（唯一匹配、重叠检测），必须逐条用例对齐。

## 4. 建议节奏

1. #2 已否决，不做。
2. 第一刀：新扩展 `copie-tools.js`（默认关闭开关）复用 `create*ToolDefinition` 只替换 `execute`，
   经现有控制面 `/rpc` 调到 Rust 实现的只读 `ls`/`find`/`grep`；同名覆盖内置，激活列表保持原样。
3. 对拍：同参数下新工具与 pi 内置输出逐字比对（含边界用例）；通过后再考虑 `read`，
   最后才是 `write`/`edit`。`bash` 已有 `copie-bash.js` 在管，不动。
4. #5 之后的项目在 #1 跑稳之前不要动。

## 5. 实施记录：ls（第一刀）

已落地（`[agents] rust_tools = true` 才启用，默认关）：

- `crates/copie-desktop-harness/src/pi_backend/tools.rs`：`ls` + `truncateHead` + `formatSize`。
- `crates/copie-desktop-harness/assets/copie-tools.js`：复用 `createLsToolDefinition`，只替换 `execute`，
  在 `session_start` 注册并恢复 `getActiveTools()` 原列表。
- `subagents.rs`：`tool_ls` 控制方法、`rust_tools` 开关、第三个扩展文件、`COPIE_RUST_TOOLS` 注入。

已对齐（对拍 pi 内置 `createLsToolDefinition` 同 fixture 逐字一致）：
目录 `/` 后缀、`(empty directory)`、`[N entries limit reached. Use limit=2N for more]` 与
`details.entryLimitReached`、`Path not found: …`、`Not a directory: …`、`limit<=0` 钳到 1、
`~` 展开、51200 字节截断（`maxLines` 用 `Number.MAX_SAFE_INTEGER`）。

已知未对齐（记录在案，暂不影响常规路径）：
- `file://` URL 路径未转换（pi 的 `normalizePath` 会 `fileURLToPath`）。
- pi 的 `forms()` 会对路径做 Unicode NFD / 弯引号 / NBSP 变体尝试，Rust 侧只试原样路径。
- 排序用 Rust 小写字典序，非 JS `localeCompare`（ASCII 文件名一致；带重音/标点/多语言名称可能不同）。
- `read_dir` 失败时错误文案是 Rust io 错误，不是 Node 的 `EACCES: permission denied, scandir …`。
- 空 `details` 序列化为 `null`，pi 是 `undefined`。

## 6. 验收分层与时间预算

验收必须做，但不能吃掉任务的大头时间。实测（本机 Windows，热编译）：

| 层 | 命令 | 耗时 | 何时跑 |
|---|---|---|---|
| Tier 1 单测 | `cargo test -p copie-desktop-harness --lib` | 运行 ~7s（300 项） | 每次改动后 |
| Tier 2 单场景 e2e | `scripts/accept-harness.sh`（真 pi + 本地 mock provider） | ~7s/场景 | 每次改动后，只跑相关的那一个 |
| Tier 3 全量 | `--workspace`、`cargo check -p copie-desktop-ui` | 28s+ / 全量 e2e 约 90s+ | 提交前一次 |

- `scripts/accept-harness.sh [scenario...]` 串起 Tier 1 + 指定 e2e 场景并打印每步耗时；默认只跑 `rust_ls_tool`。
- e2e 用 `COPIE_E2E_SCENARIO=<name>` 按场景过滤，不跑全量。
- 真实耗时大头是编译（改一个 crate 冷编译 ~25–40s）和与运行中的桌面应用抢 cargo target 锁；把改动限制在单个 crate、避免每次碰 UI crate，是最有效的省时手段。
- 新增的 `rust_ls_tool` 场景：真 pi 进程 + 本地 mock provider 发起 `ls` 工具调用 → `copie-tools.js` 扩展 → 控制面 `/rpc` → Rust `tools::ls`，断言返回 `alpha.txt\nBeta/\ngamma/` 且模型侧只有一份 `ls` 工具定义。
