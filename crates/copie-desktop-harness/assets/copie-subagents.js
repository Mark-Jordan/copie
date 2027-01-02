import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";

// Built-in copie subagent bridge extension.
//
// Loaded into every pi process started by copie. Tools stay inactive until
// the user enables Subagents or Swarm in Settings; child sessions additionally
// receive subagent_report so they can talk back to their parent at any time.

const CONTROL_PORT = process.env.COPIE_CONTROL_PORT || "";
const SESSION_TOKEN = process.env.COPIE_SESSION_TOKEN || "";
const PARENT_SESSION_ID = process.env.COPIE_PARENT_SESSION_ID || "";
const AGENT_LABEL = process.env.COPIE_AGENT_LABEL || "";
const SWARM_TASK_ID = process.env.COPIE_SWARM_TASK_ID || "";
const SWARM_MAX_TASKS = 4;

// Personal Agent role wiring (contract §2 / design 6.11.1). The Bridge binds
// these environment variables when it spawns a session; when absent the
// extension keeps its legacy root/child behaviour.
const AGENT_ROLE = (process.env.COPIE_AGENT_ROLE || "").trim().toLowerCase();
const PROJECT_ID = (process.env.COPIE_PROJECT_ID || "").trim();
const WORKER_FUNCTION = (process.env.COPIE_WORKER_FUNCTION || "").trim().toLowerCase();
const ROOT_ROLE = AGENT_ROLE || (PARENT_SESSION_ID ? "worker" : "root");
const EFFECTIVE_FUNCTION =
  ROOT_ROLE === "worker" ? WORKER_FUNCTION || "general" : "";
// Skills the dispatcher explicitly asked for (names or matching keywords).
// The full skill bodies stay on disk; the system prompt only carries the
// filtered <available_skills> catalog (progressive disclosure).
const TASK_SKILLS = (() => {
  const raw = (process.env.COPIE_TASK_SKILLS || "").trim();
  if (!raw) return [];
  const seen = new Set();
  const out = [];
  for (const part of raw.split(",")) {
    const value = part.trim().toLowerCase();
    if (!value || seen.has(value)) continue;
    seen.add(value);
    out.push(value);
  }
  return out;
})();

// Deterministic, role- and task-aware skill catalog filter. The extension
// keeps only the skills relevant to this agent's identity/function (plus any
// explicit dispatcher allowlist) so a worker does not carry ~100 unrelated
// skill descriptions into every request. Skill bodies are still read on
// demand by the model from the catalog's file paths.
const SKILL_FILTERS = {
  personal: {
    cap: 4,
    keywords: [
      "memory", "memories", "memory-management", "planning", "plan", "research",
      "writing", "verification", "verify", "记忆", "规划", "调研", "核实", "整理",
    ],
  },
  project: {
    cap: 6,
    keywords: [
      "planning", "plan", "review", "code-review", "verification", "verify",
      "debug", "debugging", "architecture", "research", "spec", "audit",
      "规划", "审查", "评审", "验收", "调试", "架构",
    ],
  },
  worker: {
    dev: {
      cap: 6,
      keywords: [
        "test", "tests", "testing", "tdd", "debug", "debugging", "code", "coding",
        "refactor", "frontend", "ui", "backend", "api", "review", "verification",
        "verify", "performance", "security", "build", "开发", "测试", "调试",
        "重构", "前端", "接口", "性能", "安全", "验证",
      ],
    },
    verify: {
      cap: 6,
      keywords: [
        "test", "testing", "tdd", "verification", "verify", "debug", "debugging",
        "review", "playwright", "browser", "e2e", "测试", "验证", "验收", "调试", "浏览器",
      ],
    },
    review: {
      cap: 6,
      keywords: [
        "review", "code-review", "audit", "security", "quality", "test",
        "verification", "审查", "评审", "审计", "安全", "质量",
      ],
    },
    research: {
      cap: 5,
      keywords: [
        "research", "search", "analysis", "analyze", "writing", "docs",
        "references", "ripgrep", "调研", "检索", "分析", "写作", "文档",
      ],
    },
    docs: {
      cap: 5,
      keywords: [
        "docs", "documentation", "writing", "write", "readme", "changelog",
        "文档", "写作", "说明",
      ],
    },
    general: {
      cap: 4,
      keywords: [
        "verification", "verify", "test", "research", "writing",
        "验证", "测试", "调研", "写作",
      ],
    },
  },
};

function skillFilterFor(role, workerFunction) {
  if (role === "worker") {
    const functions = SKILL_FILTERS.worker;
    return functions[workerFunction] || functions.general;
  }
  return SKILL_FILTERS[role] || null;
}

function skillKeywordMatches(haystack, keyword) {
  if (!keyword) return false;
  // ASCII keywords match whole words (so "ui" does not match "build");
  // non-ASCII keywords match as substrings.
  if (/^[a-z0-9_-]+$/.test(keyword)) {
    const pattern = new RegExp(`(^|[^a-z0-9_])${keyword.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}([^a-z0-9_]|$)`, "i");
    return pattern.test(haystack);
  }
  return haystack.includes(keyword);
}

function selectSkills(skills, role, workerFunction) {
  if (!Array.isArray(skills)) return skills;
  const profile = skillFilterFor(role, workerFunction);
  if (!profile) return skills;
  const explicit = TASK_SKILLS;
  const scored = [];
  for (const skill of skills) {
    const name = String(skill?.name || "");
    const description = String(skill?.description || "");
    const haystack = `${name} ${description}`.toLowerCase();
    let explicitHit = false;
    for (const token of explicit) {
      if (skillKeywordMatches(haystack, token)) {
        explicitHit = true;
        break;
      }
    }
    let score = 0;
    for (const keyword of profile.keywords) {
      if (skillKeywordMatches(haystack, keyword)) score += 1;
    }
    if (explicitHit) score += 100;
    if (score > 0) scored.push({ skill, score, name });
  }
  if (scored.length === 0) return [];
  scored.sort((left, right) => {
    if (right.score !== left.score) return right.score - left.score;
    return left.name.localeCompare(right.name);
  });
  const explicitCount = scored.filter((entry) => entry.score >= 100).length;
  const limit = Math.min(10, Math.max(profile.cap, explicitCount));
  return scored.slice(0, limit).map((entry) => entry.skill);
}

const LEGACY_TOOLS = [
  "subagent",
  "swarm",
  "subagent_send",
  "subagent_status",
  "subagent_abort",
  "subagent_report",
  "swarm_post",
];

// Role tool matrix. Role boundaries (who implements vs. who routes) are a
// soft constraint carried by the role prompts; only coordination tools that
// define the collaboration protocol are role-scoped here. Every agent keeps
// the ordinary agent toolset (read/search/edit/write/shell/MCP/skills) so it
// can inspect facts and act when it genuinely should.
//
// A worker function (dev/verify/review/research/docs/general) is a bias, never
// a permission: it selects the focus segment of the prompt and the sidebar
// tint. Review and verify keep edit/write, because an agent with no way to fix
// what it found finishes less of the job, not more of it.
const STANDARD_TOOLS = [
  "read",
  "bash",
  "powershell",
  "edit",
  "write",
  "grep",
  "find",
  "ls",
  "bash_task",
];

const ROLE_TOOL_MATRIX = {
  personal: {
    allow: [
      ...STANDARD_TOOLS,
      "project_list",
      "project_create",
      "project_dispatch",
      "task_dispatch",
      "subagent_send",
      "subagent_status",
      "subagent_abort",
      "project_answer",
      "project_clarify",
      "project_status",
      "ask_user",
      "question_answer",
      "cross_project_grants",
      "cross_project_revoke",
      "memory_save",
      "memory_update",
      "memory_forget",
      "memory_search",
      "memory_read",
      "memory_topics",
      "memory_doctor",
      "memory_consolidate",
      "memory_candidates",
      "memory_promote",
      "memory_reject",
      "memory_feedback",
      "memory_demote",
    ],
  },
  project: {
    allow: [
      ...STANDARD_TOOLS,
      "subagent",
      "swarm",
      "subagent_send",
      "subagent_status",
      "subagent_abort",
      "subagent_report",
      "project_list",
      "project_status",
      "request_cross_project_access",
      "cross_project_grants",
      "memory_save",
      "memory_update",
      "memory_forget",
      "memory_search",
      "memory_read",
      "memory_topics",
      "memory_doctor",
      "memory_consolidate",
      "memory_feedback",
    ],
  },
  worker: {
    denyBuiltins: ["subagent", "swarm", "subagent_send", "subagent_status", "subagent_abort"],
    allow: ["subagent_report"],
  },
};

const NEW_TOOL_NAMES = [
  "project_list",
  "project_create",
  "project_dispatch",
  "task_dispatch",
  "project_answer",
  "project_clarify",
  "project_status",
  "ask_user",
  "question_answer",
  "request_cross_project_access",
  "cross_project_grants",
  "cross_project_revoke",
  "memory_save",
  "memory_update",
  "memory_forget",
  "memory_search",
  "memory_read",
  "memory_topics",
  "memory_doctor",
  "memory_consolidate",
  "memory_candidates",
  "memory_promote",
  "memory_reject",
  "memory_feedback",
  "memory_demote",
];

const MANAGED_TOOLS = Array.from(new Set([...LEGACY_TOOLS, ...NEW_TOOL_NAMES]));

const TOOL_NAMES = [
  "subagent",
  "swarm",
  "subagent_send",
  "subagent_status",
  "subagent_abort",
  "subagent_report",
  "swarm_post",
];

async function control(method, params = {}, signal) {
  if (!CONTROL_PORT) {
    throw new Error("copie subagent control channel is not available");
  }
  const timeout = AbortSignal.timeout(60000);
  const combined =
    signal && typeof AbortSignal.any === "function"
      ? AbortSignal.any([signal, timeout])
      : timeout;
  let response;
  try {
    response = await fetch(`http://127.0.0.1:${CONTROL_PORT}/rpc`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "x-copie-token": SESSION_TOKEN,
      },
      body: JSON.stringify({ method, params }),
      signal: combined,
    });
  } catch (error) {
    throw new Error(`copie control request failed: ${error?.message || error}`);
  }
  const text = await response.text();
  let payload = {};
  try {
    payload = text ? JSON.parse(text) : {};
  } catch {
    payload = {};
  }
  if (!response.ok || payload.error) {
    throw new Error(payload.error || `copie control ${method} failed (${response.status})`);
  }
  return payload.result;
}

function currentSession(ctx) {
  const manager = ctx?.sessionManager;
  return {
    id: manager?.getSessionId?.() || undefined,
    file: manager?.getSessionFile?.() || undefined,
    cwd: ctx?.cwd || undefined,
    model:
      ctx?.model?.provider && ctx?.model?.id
        ? `${ctx.model.provider}/${ctx.model.id}`
        : undefined,
    thinking: ctx?.thinkingLevel || undefined,
  };
}

function compact(text, limit = 4000) {
  const value = String(text || "").trim();
  if (value.length <= limit) return value;
  return `${value.slice(0, limit)}\n… (${value.length - limit} more characters)`;
}

// Head/tail cap for tool output: keeps the beginning and the end, drops the
// middle, and points at refs instead of pasting long logs (design 6.11.3).
function headTail(text, head = 1200, tail = 300) {
  const value = String(text || "");
  if (value.length <= head + tail) return value;
  const omitted = value.length - head - tail;
  return `${value.slice(0, head)}\n… (${omitted} chars omitted; use refs for the full output) …\n${value.slice(-tail)}`;
}

function capJson(result, limit = 4000) {
  return headTail(JSON.stringify(result ?? {}, null, 1), limit, Math.min(400, limit));
}

function readTaskSegment() {
  const file = process.env.COPIE_TASK_SEGMENT_FILE || "";
  if (file) {
    try {
      return readFileSync(file, "utf8").trim();
    } catch {
      return "";
    }
  }
  return String(process.env.COPIE_TASK_SEGMENT || "").trim();
}

function contextSessionId(ctx) {
  try {
    return ctx?.sessionManager?.getSessionId?.() || undefined;
  } catch {
    return undefined;
  }
}

// Test integrity pre-check (design 7.10 / contract §3). The Bridge repeats
// the hard validation; this gives the model an immediate, actionable error
// before the report is sent.
function validateTestIntegrity(params) {
  const kind = String(params?.kind || "progress");
  if (kind !== "result") return null;
  const role = ROOT_ROLE;
  const isWorker = role === "worker";
  // Whether code changed is a fact the worker reports about its own turn, not a
  // label the runtime assigns: a review worker that fixes a one-line bug owes
  // the same evidence as a dev worker, and a research worker that only read
  // files owes none.
  const writesCode = isWorker && params?.code_changed === true;
  const evidence = Array.isArray(params.test_evidence) ? params.test_evidence : [];
  const integrity =
    params.test_integrity && typeof params.test_integrity === "object" ? params.test_integrity : null;
  if (writesCode) {
    if (evidence.length === 0 || !integrity) {
      return "E_TEST_EVIDENCE_REQUIRED: a worker result must include test_evidence (real command, exit_code, result_summary) and test_integrity (no_gaming, unverified_items, manual_checks)";
    }
    for (const item of evidence) {
      if (
        !item ||
        typeof item.command !== "string" ||
        !item.command.trim() ||
        item.exit_code === undefined ||
        item.exit_code === null ||
        typeof item.result_summary !== "string" ||
        !item.result_summary.trim()
      ) {
        return "E_TEST_EVIDENCE_REQUIRED: each test_evidence needs command, exit_code and result_summary";
      }
    }
    if (typeof integrity.no_gaming !== "boolean") {
      return "E_TEST_EVIDENCE_REQUIRED: test_integrity.no_gaming must be declared (true only if no test was weakened, skipped, deleted or faked)";
    }
    if (!Array.isArray(integrity.unverified_items)) {
      return "E_TEST_INTEGRITY: test_integrity.unverified_items must be an array (empty when everything ran)";
    }
  }
  const changes = Array.isArray(params.test_changes) ? params.test_changes : [];
  for (const change of changes) {
    if (
      !change ||
      !Array.isArray(change.files) ||
      typeof change.reason !== "string" ||
      !change.reason.trim() ||
      typeof change.spec_ref !== "string" ||
      !change.spec_ref.trim() ||
      typeof change.assertions_changed !== "boolean" ||
      typeof change.coverage_preserved !== "boolean"
    ) {
      return "E_TEST_INTEGRITY: test_changes entries must state files, reason, spec_ref, assertions_changed and coverage_preserved";
    }
  }
  if (integrity) {
    const skipped = evidence.some((item) => Number(item?.skipped || 0) > 0);
    if (skipped && !(typeof integrity.skipped_tests_reason === "string" && integrity.skipped_tests_reason.trim())) {
      return "E_TEST_INTEGRITY: skipped tests must be declared with test_integrity.skipped_tests_reason";
    }
    if (integrity.no_gaming === false && !(typeof integrity.skipped_tests_reason === "string" && integrity.skipped_tests_reason.trim())) {
      return "E_TEST_INTEGRITY: no_gaming=false requires an explanation in skipped_tests_reason and reviewer follow-up";
    }
  }
  const level = String(params.verification_level || "").toLowerCase();
  if (level === "high") {
    const acceptance = Array.isArray(params.acceptance_evidence) ? params.acceptance_evidence : [];
    if (acceptance.length === 0) {
      return "E_TEST_EVIDENCE_REQUIRED: verification_level=high requires per-criterion acceptance_evidence";
    }
    const hasIndependent = params.independent_verification && typeof params.independent_verification === "object";
    const waiver = String(params.independent_verification_waiver || "").trim();
    if (!hasIndependent && !waiver) {
      return "E_TEST_EVIDENCE_REQUIRED: verification_level=high requires independent_verification (verify/review worker) or an explicit independent_verification_waiver reason";
    }
  }
  return null;
}


const AUTO_COMPACT_PERCENT = 80;
let autoCompactPercent = AUTO_COMPACT_PERCENT;
let compactStrategy = "summary";
let coordinationEnabled = true;
const IMAGE_OMITTED_TEXT = "[Earlier image omitted by copie image retention]";

function contextSettings(ctx) {
  const dir = process.env.PI_CODING_AGENT_DIR || "";
  const sessionId = ctx?.sessionManager?.getSessionId?.() || "";
  if (!dir || !sessionId) return {};
  try {
    const text = readFileSync(join(dir, "copie-context.json"), "utf8");
    const data = JSON.parse(text);
    const settings = data?.sessions?.[sessionId];
    return settings && typeof settings === "object" ? settings : {};
  } catch {
    return {};
  }
}

function pruneRetainedImages(messages, keep) {
  if (!Number.isInteger(keep) || keep < 0) return messages;
  let total = 0;
  for (const message of messages) {
    if (!Array.isArray(message?.content)) continue;
    for (const block of message.content) {
      if (block?.type === "image") total += 1;
    }
  }
  if (total <= keep) return messages;
  const cutoff = total - keep;
  let seen = 0;
  let changed = false;
  const next = messages.map((message) => {
    if (!Array.isArray(message?.content)) return message;
    let localChanged = false;
    const content = message.content.map((block) => {
      if (block?.type !== "image") return block;
      seen += 1;
      if (seen <= cutoff) {
        localChanged = true;
        return { type: "text", text: IMAGE_OMITTED_TEXT };
      }
      return block;
    });
    if (!localChanged) return message;
    changed = true;
    return { ...message, content };
  });
  return changed ? next : messages;
}

const TOOL_OVERFLOW_CHARS = 8000;
const TOOL_SUMMARY_KEEP_TURNS = 4;
const TOOL_SUMMARY_MIN_CHARS = 300;
const TOOL_OVERFLOW_HEAD_CHARS = 600;
const TOOL_OVERFLOW_TAIL_CHARS = 400;
const TOOL_OVERFLOW_PREFIX = "[copie tool overflow]";
const TOOL_SUMMARY_PREFIX = "[copie tool summary]";

function toolResultText(message) {
  if (!message) return "";
  if (typeof message.content === "string") return message.content;
  if (!Array.isArray(message.content)) return "";
  return message.content
    .map((block) => {
      if (typeof block === "string") return block;
      if (block?.type === "text" && typeof block.text === "string") return block.text;
      return "";
    })
    .join("\n");
}

function replaceToolResultText(message, text) {
  const rest = Array.isArray(message.content)
    ? message.content.filter((block) => !(block?.type === "text" || typeof block === "string"))
    : [];
  return { ...message, content: [{ type: "text", text }, ...rest] };
}

function safePathPart(value) {
  return String(value || "unknown").replace(/[^a-zA-Z0-9._-]/g, "_").slice(0, 80) || "unknown";
}

function toolOverflowDir(sessionId) {
  const override = (process.env.COPIE_TOOL_OVERFLOW_DIR || "").trim();
  const agentDir = (process.env.PI_CODING_AGENT_DIR || "").trim();
  const root = override || (agentDir ? join(agentDir, "..", "tool-overflow") : "");
  if (!root) return "";
  return join(root, safePathPart(sessionId || "session"));
}

function writeToolOverflow(sessionId, callId, text) {
  const directory = toolOverflowDir(sessionId);
  if (!directory) return "";
  try {
    mkdirSync(directory, { recursive: true });
    const path = join(directory, `${safePathPart(callId || "call")}.txt`);
    writeFileSync(path, text, "utf8");
    return path;
  } catch {
    return "";
  }
}

function previewToolText(text, max) {
  const flat = String(text || "").replace(/\s+/g, " ").trim();
  if (flat.length <= max) return flat;
  return `${flat.slice(0, max)}…`;
}

function toolArgsBrief(args) {
  if (!args || typeof args !== "object") return "";
  const parts = [];
  for (const key of ["command", "path", "file_path", "pattern", "query", "url"]) {
    if (typeof args[key] === "string" && args[key].trim()) {
      parts.push(`${key}=${args[key].trim()}`);
    }
  }
  if (parts.length === 0) {
    try {
      return previewToolText(JSON.stringify(args), 120);
    } catch {
      return "";
    }
  }
  return previewToolText(parts.join(" "), 140);
}

// Deterministic context maintenance: save oversized tool results to disk and
// replace old tool-result groups with a compact summary (command/exit/preview
// + overflow pointer). No LLM call is made; the model can read the overflow
// file on demand.
function maintainToolContexts(messages, ctx, options) {
  const keepTurns = options.keepTurns;
  const overflowChars = options.overflowChars;
  const sessionId = ctx?.sessionManager?.getSessionId?.() || "session";
  const assistantIndexes = [];
  const callArgs = new Map();
  for (let index = 0; index < messages.length; index += 1) {
    const message = messages[index];
    if (message?.role === "assistant") {
      assistantIndexes.push(index);
      for (const block of Array.isArray(message.content) ? message.content : []) {
        if (block?.type === "toolCall" && block.id) {
          callArgs.set(block.id, { name: block.name || "", args: block.arguments });
        }
      }
    }
  }
  const keepFrom =
    keepTurns > 0 && assistantIndexes.length > keepTurns
      ? assistantIndexes[assistantIndexes.length - keepTurns]
      : keepTurns === 0
        ? messages.length
        : 0;
  let changed = false;
  const next = messages.map((message, index) => {
    if (message?.role !== "toolResult") return message;
    const text = toolResultText(message);
    if (!text) return message;
    if (text.startsWith(TOOL_OVERFLOW_PREFIX) || text.startsWith(TOOL_SUMMARY_PREFIX)) {
      return message;
    }
    const callId = message.toolCallId || "";
    const call = callArgs.get(callId) || {};
    const toolName = message.toolName || call.name || "tool";
    const isOld = index < keepFrom;
    const lines = text.split(/\r?\n/).length;

    if (text.length > overflowChars) {
      const path = writeToolOverflow(sessionId, callId || `${toolName}-${index}`, text);
      if (path) {
        const head = text.slice(0, TOOL_OVERFLOW_HEAD_CHARS);
        const tail = text.slice(Math.max(0, text.length - TOOL_OVERFLOW_TAIL_CHARS));
        const replacement = [
          `${TOOL_OVERFLOW_PREFIX} ${toolName} output saved to ${path} (${text.length} chars, ${lines} lines).`,
          `head:\n${head}`,
          `tail:\n${tail}`,
          `Read or grep that file when the full output is needed.`,
        ].join("\n");
        changed = true;
        return replaceToolResultText(message, replacement);
      }
    }

    if (isOld && text.length > TOOL_SUMMARY_MIN_CHARS) {
      const brief = toolArgsBrief(call.args);
      const status = message.isError ? "error" : "ok";
      const textLines = text
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean);
      const firstLine = textLines[0] || "";
      const lastLine = textLines.length > 1 ? textLines[textLines.length - 1] : "";
      const parts = [
        `${TOOL_SUMMARY_PREFIX} ${toolName}${brief ? ` (${brief})` : ""} => ${status}`,
        `${text.length} chars, ${lines} lines`,
      ];
      if (firstLine) parts.push(`head: ${previewToolText(firstLine, 140)}`);
      if (lastLine) parts.push(`tail: ${previewToolText(lastLine, 120)}`);
      if (message.details?.exitCode !== undefined) parts.push(`exit: ${message.details.exitCode}`);
      // Keep the full old output recoverable on disk: the summary only carries
      // the shape, and the model can read/grep the file when it needs detail.
      const path = writeToolOverflow(sessionId, callId || `${toolName}-${index}`, text);
      if (path) parts.push(`full output: ${path}`);
      const replacement = parts.join(" | ");
      changed = true;
      return replaceToolResultText(message, replacement);
    }
    return message;
  });
  return changed ? next : messages;
}

function compactionMessageText(message) {
  if (!message) return "";
  if (typeof message.content === "string") return message.content;
  if (!Array.isArray(message.content)) return "";
  return message.content
    .map((block) => {
      if (typeof block === "string") return block;
      if (block?.type === "text" && typeof block.text === "string") return block.text;
      return "";
    })
    .filter(Boolean)
    .join("\n");
}

function compactionPathSet(value) {
  if (!value) return [];
  if (Array.isArray(value)) return value.filter((item) => typeof item === "string");
  if (typeof value[Symbol.iterator] === "function") {
    return Array.from(value).filter((item) => typeof item === "string");
  }
  return [];
}

function truncateHandoff(text, limit) {
  const value = String(text || "").trim();
  if (value.length <= limit) return value;
  return value.slice(0, limit) + "…";
}

// Deterministic, zero-LLM fresh-window handoff (design v17/10.9). Returning
// { compaction } without firstKeptEntryId starts a new context window from
// this checkpoint; the earlier transcript is archived by the Bridge.
function buildFreshCompaction(preparation, messages) {
  let lastUser = "";
  let lastAssistant = "";
  for (const message of messages) {
    const text = compactionMessageText(message).trim();
    if (!text) continue;
    if (message.role === "user") lastUser = text;
    else if (message.role === "assistant") lastAssistant = text;
  }
  const fileOps = preparation?.fileOps || {};
  const modified = Array.from(
    new Set([
      ...compactionPathSet(fileOps.edited),
      ...compactionPathSet(fileOps.written),
    ]),
  ).sort();
  const read = compactionPathSet(fileOps.read)
    .filter((path) => !modified.includes(path))
    .sort();
  const previous = String(preparation?.previousSummary || "").trim();
  if (!lastUser && !lastAssistant && !previous && modified.length === 0) return null;
  const lines = [
    "# Fresh context window (deterministic handoff)",
    "The previous transcript was archived without an LLM summary. Continue from this checkpoint; re-read files before editing and do not assume every earlier decision is listed here.",
  ];
  if (previous) lines.push("", "## Previous checkpoint", truncateHandoff(previous, 800));
  if (lastUser) lines.push("", "## Last user request", truncateHandoff(lastUser, 1200));
  if (lastAssistant) lines.push("", "## Last assistant update", truncateHandoff(lastAssistant, 800));
  if (modified.length > 0 || read.length > 0) {
    lines.push("", "## Files touched");
    if (modified.length > 0) lines.push("Modified: " + modified.slice(0, 12).join(", "));
    if (read.length > 0) lines.push("Read: " + read.slice(0, 12).join(", "));
  }
  lines.push(
    "",
    "## Continuity",
    "- Project state, memory, active task brief, and budget are re-injected on the next turn.",
    "- Use tool output and memory to recover details; inspect or ask instead of guessing.",
  );
  return { summary: lines.join("\n"), tokensBefore: Number(preparation?.tokensBefore) || 0 };
}

function toolArgs(event) {
  const args = event?.input || event?.args || {};
  return args && typeof args === "object" ? args : {};
}

function toolTouchPath(event) {
  const op = String(event?.toolName || "").toLowerCase();
  if (op !== "edit" && op !== "write" && op !== "apply_patch") return "";
  const input = toolArgs(event);
  const raw =
    typeof input.path === "string"
      ? input.path
      : typeof input.file_path === "string"
        ? input.file_path
        : "";
  return raw.trim();
}

function toolReadPath(event) {
  if (String(event?.toolName || "").toLowerCase() !== "read") return "";
  const input = toolArgs(event);
  return typeof input.path === "string" ? input.path.trim() : "";
}

// tool_call and tool_result both carry toolCallId; tool_execution_end does too.
function leaseKey(event, path) {
  const callId = typeof event?.toolCallId === "string" ? event.toolCallId : "";
  return `${callId || event?.toolName || "tool"}|${path}`;
}

// How long a modifying tool waits behind an earlier session's write lease.
const LEASE_WAIT_MS = 10000;

// Personal self-work limit: one file, at most two writes to it per turn, and no
// build/test command after it has already edited something. Anything bigger is
// a dispatch (task_dispatch for a scoped task, project_dispatch for a project).
const SELF_WORK_MAX_FILES = 1;
const SELF_WORK_MAX_WRITES = 2;
const BUILD_TEST_COMMAND =
  /\b(?:cargo\s+(?:build|test|check|clippy|run|bench)|(?:npm|pnpm|yarn|bun)\s+(?:run\s+)?(?:test|build|lint|typecheck|check)|pytest|vitest|jest|python[0-9.]*\s+-m\s+(?:pytest|unittest)|go\s+(?:test|build|vet)|dotnet\s+(?:build|test)|make(?:\s|$)|cmake\s|tsc(?:\s|$)|mvn\s|gradle\s|msbuild)\b/i;
let selfWorkFiles = new Set();
let selfWorkWrites = 0;

function personalSelfWorkBlock(event) {
  if (ROOT_ROLE !== "personal") return "";
  const name = String(event?.toolName || "").toLowerCase();
  const input = toolArgs(event);
  if (name === "edit" || name === "write" || name === "apply_patch") {
    const path = toolTouchPath(event);
    if (!path) return "";
    const known = selfWorkFiles.has(path);
    if (!known && selfWorkFiles.size >= SELF_WORK_MAX_FILES) {
      return `Self-work limit: Personal already changed ${Array.from(selfWorkFiles).join(", ")} in this turn. Scope the task and start a worker with task_dispatch (or project_dispatch for project-level work) instead of editing another file.`;
    }
    if (known && selfWorkWrites >= SELF_WORK_MAX_WRITES) {
      return `Self-work limit: Personal may write at most ${SELF_WORK_MAX_WRITES} times to one file per turn. Use task_dispatch for changes that need more passes.`;
    }
    selfWorkFiles.add(path);
    selfWorkWrites += 1;
    return "";
  }
  if (name === "bash" || name === "powershell" || name === "bash_task") {
    const command = String(input.command || input.cmd || "");
    if (selfWorkFiles.size > 0 && BUILD_TEST_COMMAND.test(command)) {
      return `Self-work limit: Personal already edited ${Array.from(selfWorkFiles).join(", ")} this turn. Build, test and verification commands belong to a worker: dispatch with task_dispatch (or project_dispatch for project-level work).`;
    }
  }
  return "";
}

let contextCompactionPending = false;
let lastContextCompactionTokens = null;

export default function copieSubagents(pi) {
  async function syncTools() {
    let config = { subagents: false, swarm: false };
    try {
      config = await control("config");
    } catch {
      config = { subagents: false, swarm: false };
    }
    const configuredPercent = Number(config?.compact_percent);
    if (Number.isFinite(configuredPercent)) {
      autoCompactPercent = Math.min(95, Math.max(50, Math.round(configuredPercent)));
    }
    coordinationEnabled = config?.coordination !== false;
    compactStrategy =
      String(config?.compact_strategy || "summary").trim().toLowerCase() === "fresh"
        ? "fresh"
        : "summary";
    if (typeof pi.getActiveTools !== "function" || typeof pi.setActiveTools !== "function") {
      return;
    }
    const active = new Set(pi.getActiveTools());
    for (const name of MANAGED_TOOLS) active.delete(name);
    // Legacy root sessions (no COPIE_AGENT_ROLE): keep the original matrix.
    if (ROOT_ROLE === "root") {
      const management = ["subagent_send", "subagent_status", "subagent_abort"];
      if (config.subagents) {
        active.add("subagent");
        for (const name of management) active.add(name);
      }
      if (config.swarm) {
        active.add("swarm");
        for (const name of management) active.add(name);
      }
      pi.setActiveTools(Array.from(active));
      return;
    }
    // Personal Agent role matrix (contract §2.1 / design 6.11.1).
    const spec = ROLE_TOOL_MATRIX[ROOT_ROLE] || ROLE_TOOL_MATRIX.worker;
    const denied = new Set(spec.denyBuiltins || []);
    for (const name of denied) active.delete(name);
    for (const name of spec.allow || []) active.add(name);
    if (ROOT_ROLE === "worker" && SWARM_TASK_ID) active.add("swarm_post");
    // Keep only the selected shell tool when this role allows shell access.
    if (active.has("bash") || active.has("powershell")) {
      const shellKind = (process.env.COPIE_AGENT_SHELL_KIND || "").trim().toLowerCase();
      if (shellKind === "powershell" && process.platform === "win32") {
        active.delete("bash");
        active.add("powershell");
      } else {
        active.delete("powershell");
        active.add("bash");
      }
    }
    pi.setActiveTools(Array.from(active));
  }

  pi.on("session_start", async () => {
    await syncTools();
  });

  pi.on("context", async (event, ctx) => {
    const settings = contextSettings(ctx);
    const original = event.messages || [];
    let messages = original;
    if (Number.isInteger(settings.keep_recent_images)) {
      messages = pruneRetainedImages(messages, settings.keep_recent_images);
    }
    const overflowChars =
      Number.isInteger(settings.tool_overflow_chars) && settings.tool_overflow_chars > 0
        ? settings.tool_overflow_chars
        : TOOL_OVERFLOW_CHARS;
    const keepTurns =
      Number.isInteger(settings.tool_summary_keep_turns) && settings.tool_summary_keep_turns >= 0
        ? settings.tool_summary_keep_turns
        : TOOL_SUMMARY_KEEP_TURNS;
    messages = maintainToolContexts(messages, ctx, { overflowChars, keepTurns });
    if (messages !== original) return { messages };
  });

  pi.on("agent_settled", async (_event, ctx) => {
    if (contextCompactionPending) return;
    try {
      const settings = contextSettings(ctx);
      const usage = ctx.getContextUsage?.();
      if (!usage || usage.tokens == null) return;
      const window = Number.isFinite(settings.context_window) && settings.context_window > 0
        ? settings.context_window
        : usage.contextWindow;
      if (!Number.isFinite(window) || window <= 0) return;
      const percent = (usage.tokens / window) * 100;
      if (percent < autoCompactPercent) return;
      if (usage.tokens === lastContextCompactionTokens) return;
      lastContextCompactionTokens = usage.tokens;
      contextCompactionPending = true;
      const customInstructions =
        ROOT_ROLE === "personal" || ROOT_ROLE === "project"
          ? "Keep: user goals/preferences/constraints; current in-progress and waiting items (which project, who, what decision); decisions and reasons; open questions; important entities (project ids/names, paths, session ids, files); recent commitments. Drop/compress: full tool output, file contents, repeated logs, completed task details (point to registry/memory/project sessions). Structure: Original request / Goals / Decisions / In progress / Not done / Waiting on / Open questions / Hard facts / Pointers / First next action."
          : undefined;
      ctx.compact({
        customInstructions,
        onComplete: () => {
          contextCompactionPending = false;
        },
        onError: () => {
          contextCompactionPending = false;
          lastContextCompactionTokens = null;
        },
      });
    } catch {
      contextCompactionPending = false;
    }
  });

  let taskSegmentInjected = false;

  async function injectDynamicSections(event, ctx) {
    const sections = event?.systemPromptOptions?.sections;
    if (!sections) return;
    if (ROOT_ROLE === "root") return;
    let payload = null;
    try {
      payload = await control("prompt_dynamic", {
        session_id: contextSessionId(ctx),
        role: ROOT_ROLE,
        project_id: PROJECT_ID || undefined,
        worker_function: EFFECTIVE_FUNCTION || undefined,
        prompt: event?.messageType === "user" ? event.prompt || undefined : undefined,
      });
    } catch {
      payload = null;
    }
    const data = payload?.sections && typeof payload.sections === "object" ? payload.sections : payload || {};
    for (const name of [
      "copie_projects",
      "copie_memory",
      "copie_project_state",
      "copie_budget",
      "copie_parallel",
      "copie_memory_recall",
    ]) {
      const value = typeof data?.[name] === "string" ? data[name].trim() : "";
      if (value) sections[name] = value;
      else delete sections[name];
    }
  }

  // pi appends "Additional tools may be available." to its <tools> section
  // because upstream pi can declare more tools after the prompt is built (late
  // MCP servers, tool_search/codemode). copie declares its whole tool set up
  // front and never exposes tool_search, so that sentence is false here, and
  // models primed on a tool-loading protocol (ToolSearch / DeferExecuteTool)
  // read it as "edit/write are not loaded yet" — they keep waiting to load
  // tools and spin in read-only loops (session 2027-01-02T10-07-49Z: 752 bash
  // + 121 read, 0 edit/write in 4h50m, 172 turns saying "load tools first").
  // Restate the section truthfully, and stop pointing at pi docs/examples
  // paths that the packaged app does not ship.
  const TOOLS_SECTION_SUFFIX =
    "Every tool listed above is already loaded and callable now. There is no tool-search or tool-loading step.";
  const DOCS_MISSING_NOTICE =
    "pi documentation files are not bundled with this app. Answer questions about the harness from the pi bundle source instead of reading docs.";

  function rewritePromptSections(event) {
    const options = event?.systemPromptOptions;
    if (!options || options.customPrompt) return;
    if (!options.sections || typeof options.sections !== "object") options.sections = {};
    const snippets = options.toolSnippets;
    if (snippets && typeof snippets === "object") {
      const hidden = new Set(Array.isArray(options.hiddenTools) ? options.hiddenTools : []);
      const selected = Array.isArray(options.selectedTools) ? options.selectedTools : [];
      const lines = [];
      for (const name of selected) {
        if (hidden.has(name)) continue;
        const snippet = typeof snippets[name] === "string" ? snippets[name].trim() : "";
        if (!snippet) continue;
        lines.push(`- ${name}: ${snippet}`);
      }
      if (lines.length > 0) {
        options.sections.tools = `${lines.join("\n")}\n\n${TOOLS_SECTION_SUFFIX}`;
      }
    }
    if (!piDocsAvailable()) options.sections.docs = DOCS_MISSING_NOTICE;
  }

  // pi resolves its docs/examples from the package directory above the running
  // bundle; the app ships only the bundle, so those paths dangle.
  function piDocsAvailable() {
    const entry = process.argv[1];
    if (!entry) return true;
    let dir = dirname(resolve(entry));
    for (let depth = 0; depth < 4; depth += 1) {
      if (
        existsSync(join(dir, "package.json")) &&
        existsSync(join(dir, "README.md")) &&
        existsSync(join(dir, "docs"))
      ) {
        return true;
      }
      const parent = dirname(dir);
      if (parent === dir) break;
      dir = parent;
    }
    return false;
  }

  pi.on("before_agent_start", async (event, ctx) => {
    selfWorkFiles = new Set();
    selfWorkWrites = 0;
    // Keep only the skills that fit this agent's identity/function (+ any
    // explicit dispatcher allowlist); bodies load on demand when the model
    // reads a catalog entry's file path.
    if (ROOT_ROLE !== "root" && Array.isArray(event?.systemPromptOptions?.skills)) {
      event.systemPromptOptions.skills = selectSkills(
        event.systemPromptOptions.skills,
        ROOT_ROLE,
        EFFECTIVE_FUNCTION,
      );
    }
    await syncTools();
    await injectDynamicSections(event, ctx);
    rewritePromptSections(event);
    // Task segment (L2): injected once as the first task context message when
    // the Bridge passes it through COPIE_TASK_SEGMENT(_FILE). The Bridge may
    // instead send the rendered brief as the first prompt (then leave these
    // env vars unset) — never both.
    if (!taskSegmentInjected && event?.messageType === "user") {
      const taskSegment = readTaskSegment();
      if (taskSegment) {
        taskSegmentInjected = true;
        return {
          message: {
            customType: "copie-task-brief",
            content: taskSegment,
            display: true,
          },
        };
      }
    }
  });

  const pendingLeases = new Map();

  async function releaseHeldLease(event) {
    const path = toolTouchPath(event) || toolReadPath(event);
    const key = leaseKey(event, path);
    const leaseId = pendingLeases.get(key);
    if (!leaseId) return;
    pendingLeases.delete(key);
    try {
      await control("file_release", { lease_id: leaseId });
    } catch {
      // The Bridge reclaims an unreleased lease on session end or after TTL.
    }
  }

  pi.on("tool_call", async (event, ctx) => {
    const guard = personalSelfWorkBlock(event);
    if (guard) return { block: true, reason: guard };
    if (!coordinationEnabled) return;
    const path = toolTouchPath(event);
    if (!path) return;
    try {
      const result = await control("file_check", {
        session_id: contextSessionId(ctx),
        path,
        op: event.toolName,
      });
      const notice = typeof result?.notice === "string" ? result.notice.trim() : "";
      if (notice && typeof pi.sendMessage === "function") {
        pi.sendMessage(
          { customType: "copie-file-activity", content: notice, display: true },
          { deliverAs: "steer", triggerTurn: false },
        );
      }
    } catch {
      // Coordination is advisory; a failed check never blocks the tool.
    }
    // Short write lease: the first writer runs, a later writer waits in line,
    // and a write based on a stale read is refused so the model re-reads first.
    try {
      const lease = await control("file_lease", {
        path,
        op: event.toolName,
        wait_ms: LEASE_WAIT_MS,
      });
      if (lease?.granted) {
        if (lease.stale) {
          if (lease.lease_id) {
            try {
              await control("file_release", { lease_id: lease.lease_id });
            } catch {
              // Ignore: the lease lapses on its own.
            }
          }
          return {
            block: true,
            reason:
              (typeof lease.reason === "string" && lease.reason.trim()) ||
              `File activity: ${path} changed after you last read it. Read it again, then retry.`,
          };
        }
        if (lease.lease_id) pendingLeases.set(leaseKey(event, path), lease.lease_id);
      } else if (lease?.timeout) {
        const notice = typeof lease.notice === "string" ? lease.notice.trim() : "";
        if (notice && typeof pi.sendMessage === "function") {
          pi.sendMessage(
            { customType: "copie-file-activity", content: notice, display: true },
            { deliverAs: "steer", triggerTurn: false },
          );
        }
      }
    } catch {
      // A lease is best effort here; a Bridge hiccup must never block the edit.
    }
  });

  pi.on("tool_result", async (event, ctx) => {
    if (!coordinationEnabled) return;
    const readPath = toolReadPath(event);
    if (readPath && !event?.isError) {
      try {
        await control("file_seen", { path: readPath });
      } catch {
        // Losing a seen mark only costs a stale warning later.
      }
    }
    if (!event?.isError) {
      const path = toolTouchPath(event);
      if (path) {
        try {
          await control("file_touch", {
            session_id: contextSessionId(ctx),
            path,
            op: event.toolName,
          });
        } catch {
          // Advisory only.
        }
      }
    }
    await releaseHeldLease(event);
  });

  // A blocked or aborted call never fires tool_result; release on the
  // execution end event too so the lease cannot outlive the attempt.
  pi.on("tool_execution_end", async (event) => {
    if (!coordinationEnabled) return;
    await releaseHeldLease(event);
  });

  pi.on("session_before_compact", async (event, ctx) => {
    const preparation = event?.preparation || {};
    const messages = [
      ...(Array.isArray(preparation.messagesToSummarize) ? preparation.messagesToSummarize : []),
      ...(Array.isArray(preparation.turnPrefixMessages) ? preparation.turnPrefixMessages : []),
    ];
    if (ROOT_ROLE !== "worker" && ROOT_ROLE !== "root" && messages.length > 0) {
      try {
        await control("memory_archive", {
          session_id: contextSessionId(ctx),
          messages,
        });
      } catch {
        // Archiving is best-effort; compaction must never be blocked by it.
      }
    }
    if (compactStrategy === "fresh" && ROOT_ROLE !== "root") {
      const compaction = buildFreshCompaction(preparation, messages);
      if (compaction) return { compaction };
    }
  });

  pi.on("session_compact", async (event, ctx) => {
    if (ROOT_ROLE === "worker" || ROOT_ROLE === "root") return;
    try {
      const summary = String(event?.compactionEntry?.summary || "").trim();
      if (!summary) return;
      await control("memory_summary", {
        session_id: contextSessionId(ctx),
        summary,
      });
    } catch {
      // Summary persistence is best-effort.
    }
  });

  pi.on("session_compact_failed", async () => {
    // Do not block the session; allow the next settle to retry compaction.
    contextCompactionPending = false;
    lastContextCompactionTokens = null;
  });

  pi.registerCommand("copie-reload-runtime", {
    description: "Reload Pi model, provider and skill configuration",
    handler: async (_args, ctx) => {
      try {
        await ctx.modelRegistry.refresh();
      } catch (error) {
        try {
          ctx.ui.notify(`Failed to reload models: ${error?.message || error}`, "error");
        } catch {}
      }
      // A loaded skill list is part of the session's system prompt. Reloading
      // resources picks up settings changes immediately while idle; a running
      // turn keeps its current list and picks up the new one on the next
      // session or reload.
      if (!ctx.isIdle()) return;
      try {
        await ctx.reload();
      } catch (error) {
        try {
          ctx.ui.notify(`Failed to reload skills: ${error?.message || error}`, "error");
        } catch {}
      }
    },
  });

  // Used by the desktop "resend" / "edit and send" actions: navigating to a
  // user message moves the leaf to its parent, so that prompt and everything
  // after it leave the context while the session file stays the same.
  pi.registerCommand("copie-rewind", {
    description: "Drop the conversation from a user message onwards",
    handler: async (args, ctx) => {
      const entryId = String(args || "").trim();
      if (!entryId) return;
      try {
        await ctx.navigateTree(entryId, { summarize: false });
      } catch (error) {
        ctx.ui.notify(`Failed to rewind session: ${error?.message || error}`, "error");
      }
    },
  });

  // ---- Personal Agent tools (contract §2.1) ----------------------------
  // Each tool forwards to a Bridge control RPC with the caller identity bound
  // by the session token. The role matrix in syncTools decides which tools
  // are active; the Bridge re-checks permissions and scope.
  function registerRpcTool(def) {
    pi.registerTool({
      name: def.name,
      label: def.label || def.name,
      description: def.description,
      promptSnippet: def.promptSnippet,
      promptGuidelines: def.promptGuidelines,
      parameters: def.parameters,
      defaultActive: false,
      async execute(_toolCallId, params, signal) {
        const input = params && typeof params === "object" ? params : {};
        const payload = def.map ? def.map(input) : input;
        const result = await control(def.method, payload, signal);
        const text = def.render ? def.render(result, input) : capJson(result);
        return { content: [{ type: "text", text }], details: result };
      },
    });
  }

  const idList = { type: "array", items: { type: "string" } };
  const taskBriefProperties = {
    task_id: { type: "string", description: "Optional task id; the Bridge generates one when omitted." },
    goal: { type: "string", description: "One-sentence concrete outcome." },
    scope_in: idList,
    scope_out: idList,
    assumptions: { type: "array", items: {} },
    acceptance_criteria: idList,
    dod: { type: "string" },
    constraints: idList,
    allowed_paths: idList,
    ops: idList,
    budget: { type: "string" },
    refs: idList,
    diff_refs: { type: "array", items: { type: "string" } },
    test_commands: idList,
    risk_level: { type: "string", enum: ["low", "medium", "high"] },
    focus: { type: "string" },
    skip_style: { type: "boolean" },
    output_format: { type: "string" },
  };
  const taskBriefSchema = {
    type: "object",
    description:
      "Structured TaskBrief rendered into the worker's task segment (goal/scope_in/scope_out/acceptance_criteria/refs required; include test_commands and risk_level when known). task_id/worker_function are filled from the dispatch when omitted.",
    properties: taskBriefProperties,
    additionalProperties: false,
  };
  const rpcTools = [
    {
      name: "project_list",
      label: "List Projects",
      description: "List registered projects with status and latest summary pointer.",
      promptSnippet: "List registered projects and their status",
      parameters: { type: "object", properties: {}, additionalProperties: false },
      method: "project_list",
    },
    {
      name: "project_create",
      label: "Create Project",
      description:
        "Register a project (idempotent per canonical root) and start its project lead session. Defaults to a new directory under the Personal working directory.",
      promptSnippet: "Register a project and start its project lead",
      parameters: {
        type: "object",
        properties: {
          name: { type: "string", description: "Project name." },
          root: { type: "string", description: "Optional explicit project root path." },
          goal: { type: "string", description: "One-line project goal." },
        },
        required: ["name"],
        additionalProperties: false,
      },
      method: "project_create",
    },
    {
      name: "project_dispatch",
      label: "Dispatch To Task Lead",
      description:
        "Dispatch a completed IntentBrief task to a project lead. Required intent fields: goal, scope_in, scope_out, acceptance_criteria and refs; fill user scenario/expected outcome/assumptions/risks when they matter, and declare involved_projects/allowed_roots/ops for cross-project work.",
      promptSnippet: "Dispatch a structured IntentBrief task to a project lead",
      promptGuidelines: [
        "Always call project_dispatch with a structured intent (IntentBrief): goal, scope_in, scope_out, acceptance_criteria, refs; add user_scenario, expected_outcome, assumptions, risks and dod so the project lead receives a self-contained requirement.",
        "Before dispatching, use your normal agent tools (read/grep/bash/memory_search/etc.) to fill in missing repo, project and user context; never forward raw user text unchanged.",
        "Declare involved_projects/allowed_roots/ops on project_dispatch when the task legitimately crosses project boundaries.",
      ],
      parameters: {
        type: "object",
        properties: {
          project_id: { type: "string", description: "Target project id." },
          task: { type: "string", description: "Optional short task label or summary; the structured intent is authoritative." },
          intent: {
            type: "object",
            description:
              "IntentBrief fields: goal, user_quote, intent_level, user_scenario, expected_outcome, scope_in, scope_out, assumptions, acceptance_criteria, dod, risks, refs, budget.",
            properties: {
              goal: { type: "string", description: "One-sentence concrete outcome (<=120 chars)." },
              user_quote: { type: "string", description: "The user's original wording (<=300 chars)." },
              intent_level: { type: "string", enum: ["L0", "L1", "L2", "L3"] },
              user_scenario: { type: "string" },
              expected_outcome: { type: "string" },
              scope_in: { type: "array", items: { type: "string" } },
              scope_out: { type: "array", items: { type: "string" } },
              assumptions: { type: "array", items: {} },
              acceptance_criteria: { type: "array", items: { type: "string" } },
              dod: { type: "string" },
              risks: { type: "array", items: { type: "string" } },
              refs: { type: "array", items: { type: "string" } },
              budget: { type: "string" },
            },
            required: ["goal", "scope_in", "scope_out", "acceptance_criteria", "refs"],
          },
          involved_projects: idList,
          allowed_roots: idList,
          ops: idList,
          memory_topics: idList,
          expiry_mode: { type: "string", enum: ["task", "once", "session", "long_term"] },
          stale_ttl: { type: "number" },
          max_lifetime: { type: "number" },
          mode: { type: "string", enum: ["auto", "steer", "follow_up"] },
        },
        required: ["project_id", "intent"],
        additionalProperties: false,
      },
      method: "project_send",
      map: (params) => ({ kind: "dispatch", ...params }),
      render: (result) =>
        `Dispatch ${result?.accepted ? "accepted" : "rejected"} (${result?.delivery || "queued"})${
          Array.isArray(result?.grant_ids) && result.grant_ids.length
            ? `; grants: ${result.grant_ids.join(", ")}`
            : ""
        }.`,
    },
    {
      name: "task_dispatch",
      label: "Dispatch Direct Worker",
      description:
        "Start a worker directly (no project lead) for one scoped task: a single clear deliverable, about 1-5 files, unambiguous requirements. The brief is the only context the worker sees: pass goal, scope_in, scope_out, acceptance_criteria and refs, plus cwd (its project folder) or project_id. The worker runs in the background in that folder, appears in the sidebar, reports back to you and can be messaged with subagent_send.",
      promptSnippet: "Start a direct worker for one scoped medium task",
      promptGuidelines: [
        "Use task_dispatch for scoped, unambiguous work (fix, small feature, verification, docs) that does not need a project lead's planning or independent acceptance; use project_dispatch for project-level work with multiple parts, design tradeoffs or high risk.",
        "Always pass cwd (the target project folder) or project_id, plus goal, scope_in, scope_out, acceptance_criteria and refs; add test_commands and risk_level when known. The worker cannot see this conversation.",
        "Infer the task from the goal before dispatching: write a short task_prompt (identity + required capabilities + task-specific rules) when the task needs expertise or standards beyond the generic function prompt, and pass a small skills list when a specific procedure matters; keep both concise and non-duplicative.",
        "After the worker reports, check its evidence (test_evidence, test_changes, diff) before telling the user it is done; reply with subagent_send when it asks something.",
      ],
      parameters: {
        type: "object",
        properties: {
          cwd: {
            type: "string",
            description: "Working directory the worker runs in (its project root). Required unless project_id is given.",
          },
          project_id: {
            type: "string",
            description: "Existing registered project id; its root becomes the worker's cwd and its memory, budget and audit scope apply.",
          },
          task: { type: "string", description: "Optional short task label or summary." },
          label: { type: "string", description: "Short sidebar label for the worker." },
          worker_function: {
            type: "string",
            enum: ["dev", "verify", "review", "research", "docs", "general"],
            description: "Focus of this worker: dev (implement/fix), verify, review, research, docs or general.",
          },
          goal: { type: "string", description: "One-sentence concrete outcome." },
          scope_in: { type: "array", items: { type: "string" } },
          scope_out: { type: "array", items: { type: "string" } },
          acceptance_criteria: { type: "array", items: { type: "string" } },
          refs: { type: "array", items: { type: "string" } },
          assumptions: { type: "array", items: {} },
          constraints: { type: "array", items: { type: "string" } },
          risk_level: { type: "string", enum: ["low", "medium", "high"] },
          test_commands: idList,
          budget: { type: "string" },
          task_prompt: {
            type: "object",
            description:
              "Task-specific role overlay you write for this dispatch: {identity, capabilities?, rules?}. Concise, normative and applicable only to this task; appended after the fixed role prompt (identity <=80 chars, <=6 capabilities, <=4 rules).",
            properties: {
              identity: { type: "string", description: "Short role identity for this task." },
              capabilities: { type: "array", items: { type: "string" } },
              rules: { type: "array", items: { type: "string" } },
            },
            required: ["identity"],
            additionalProperties: false,
          },
          skills: {
            type: "array",
            items: { type: "string" },
            description:
              "Optional skills whitelist for this worker (names or keywords, <=8). Skill bodies are still loaded on demand (progressive disclosure).",
          },
        },
        required: ["goal", "scope_in", "scope_out", "acceptance_criteria", "refs"],
        additionalProperties: false,
      },
      method: "task_dispatch",
      render: (result) =>
        `Direct worker "${result?.label || result?.session_id}" started (session ${result?.session_id}) in ${result?.cwd || result?.project_id || "the target folder"}. It reports back when done; use subagent_send to talk to it.`,
    },
    {
      name: "project_answer",
      label: "Answer Task Lead",
      description:
        "Answer a project lead's question or blocked report with your own judgement (basis required). Use ask_user instead for product/irreversible/合规 decisions.",
      promptSnippet: "Answer a project lead question with a recorded basis",
      parameters: {
        type: "object",
        properties: {
          project_id: { type: "string" },
          answer: { type: "string" },
          question_id: { type: "string" },
          basis: { type: "string", description: "memory:<id> | conversation_context | inference | project_decision ..." },
          mode: { type: "string", enum: ["auto", "steer", "follow_up"] },
        },
        required: ["project_id", "answer"],
        additionalProperties: false,
      },
      method: "project_send",
      map: (params) => ({ kind: "answer", ...params }),
      render: (result) =>
        `Answer ${result?.accepted ? "accepted" : "rejected"} (${result?.delivery || "queued"}).`,
    },
    {
      name: "project_clarify",
      label: "Clarify With Task Lead",
      description:
        "Ask a project lead up to 4 focused clarifying questions (max 3 rounds per question, <=400 chars, each with q/why/impact).",
      promptSnippet: "Ask the project lead focused clarifying questions",
      parameters: {
        type: "object",
        properties: {
          project_id: { type: "string" },
          question_id: { type: "string" },
          questions: {
            type: "array",
            maxItems: 4,
            items: {
              type: "object",
              properties: {
                q: { type: "string" },
                why: { type: "string" },
                impact: { type: "string" },
                expected: { type: "string" },
              },
              required: ["q", "why", "impact"],
              additionalProperties: false,
            },
          },
        },
        required: ["project_id", "question_id", "questions"],
        additionalProperties: false,
      },
      method: "project_clarify",
      render: (result) => `Clarify sent (round ${result?.clarify_round ?? "?"}).`,
    },
    {
      name: "project_status",
      label: "Project Status",
      description: "Show project status, workers and pending work (summary by default).",
      promptSnippet: "Check project status and pending work",
      parameters: {
        type: "object",
        properties: {
          project_id: { type: "string" },
          detail: { type: "string", enum: ["summary", "full", "grants"] },
        },
        additionalProperties: false,
      },
      method: "project_status",
    },
    {
      name: "ask_user",
      label: "Ask User",
      description:
        "Escalate a decision that only the user can make (product direction, scope, priority, money, irreversible, compliance, preferences). Card <=600 chars, <=3 questions.",
      promptSnippet: "Escalate a product/user decision as a structured question card",
      promptGuidelines: [
        "Use ask_user only for product direction, scope, priority, money, irreversible, compliance or user-preference decisions; answer technical implementation details yourself with project_answer.",
      ],
      parameters: {
        type: "object",
        properties: {
          background: { type: "string" },
          question: { type: "string" },
          options: {
            type: "array",
            items: {
              type: "object",
              properties: {
                label: { type: "string" },
                meaning: { type: "string" },
                pros: { type: "string" },
                cons: { type: "string" },
                reversible: { type: "boolean" },
                impact: { type: "string" },
              },
              required: ["label"],
              additionalProperties: false,
            },
          },
          recommendation: { type: "string" },
          project_id: { type: "string" },
          question_id: { type: "string" },
          urgency: { type: "string", enum: ["blocking", "non_blocking"] },
        },
        required: ["background", "question"],
        additionalProperties: false,
      },
      method: "ask_user",
      render: (result) =>
        `Question ${result?.question_id || ""} recorded (${result?.state || "awaiting_user"}).`,
    },
    {
      name: "question_answer",
      label: "Answer User Question",
      description: "Record the user's answer to an open question and deliver it to the project lead.",
      promptSnippet: "Record the user's answer to a pending question",
      parameters: {
        type: "object",
        properties: {
          question_id: { type: "string" },
          answer: { type: "string" },
          source: { type: "string", enum: ["personal", "user"] },
        },
        required: ["question_id", "answer"],
        additionalProperties: false,
      },
      method: "question_answer",
      render: (result) => `Answer recorded (${result?.delivery || "delivered"}).`,
    },
    {
      name: "request_cross_project_access",
      label: "Request Cross-Project Access",
      description:
        "Ask for cross-project access (ops and paths/topics). Auto-approved when already covered by a dispatch/user instruction; otherwise pending for Personal/user confirmation.",
      promptSnippet: "Request cross-project access when a task needs another project root",
      parameters: {
        type: "object",
        properties: {
          target_project_id: { type: "string" },
          target_root: { type: "string" },
          ops: idList,
          reason: { type: "string" },
          paths: idList,
          topics: idList,
          expiry_mode: { type: "string", enum: ["task", "once", "session", "long_term"] },
        },
        required: ["ops", "reason"],
        additionalProperties: false,
      },
      method: "request_cross_project_access",
      render: (result) =>
        `Cross-project access: ${result?.status || "pending"}${result?.grant_id ? ` (grant ${result.grant_id})` : ""}${result?.pending_id ? ` (pending ${result.pending_id})` : ""}.`,
    },
    {
      name: "cross_project_grants",
      label: "List Cross-Project Grants",
      description: "List active/pending/expired cross-project grants visible to this session.",
      promptSnippet: "List cross-project grants and their scope",
      parameters: {
        type: "object",
        properties: { project_id: { type: "string" }, grant_id: { type: "string" } },
        additionalProperties: false,
      },
      method: "cross_project_grants",
    },
    {
      name: "cross_project_revoke",
      label: "Revoke Cross-Project Grant",
      description: "Revoke a cross-project grant (child grants cascade).",
      promptSnippet: "Revoke a cross-project grant",
      parameters: {
        type: "object",
        properties: { grant_id: { type: "string" } },
        required: ["grant_id"],
        additionalProperties: false,
      },
      method: "cross_project_revoke",
      render: (result) =>
        `Revoked: ${Array.isArray(result?.revoked) ? result.revoked.join(", ") : result?.grant_id || ""}.`,
    },
    {
      name: "memory_save",
      label: "Save Memory",
      description:
        "Save one durable fact (<=400 chars, no secrets) into long-term memory. Same key + same text updates metadata; same key + changed text supersedes the old entry (history kept). Personal: topic=user (or preference + confirmed_by=user) routes to global USER.md, topic=rules (or rule + confirmed_by=user) to RULES.md, topic=memory/core or pinned to MEMORY.md; project leads write their own project scope (promote_hint proposes a global candidate).",
      promptSnippet: "Save a durable preference/decision/lesson to long-term memory",
      promptGuidelines: [
        "Use memory_save only for facts that will matter next time and are not in the current context: user preferences, decisions, rules, lessons; never secrets or transient state.",
        "Explicit user requests to remember something should be saved immediately with a stable key; implicit durable facts can be saved once confirmed or repeated.",
        "Personal global preferences go to topic=user, global rules to topic=rules, project decisions/lessons to the project scope (or topics). Project leads never write global scope; use promote_hint for cross-project lessons.",
        "For time-bound facts set expires_at_ms; for decisions/lessons include short evidence (file/session ref) so the entry stays traceable.",
      ],
      parameters: {
        type: "object",
        properties: {
          text: { type: "string", description: "Conclusion-style fact, <=400 chars." },
          scope: { type: "string", description: "global | project:<id> | session:<id>" },
          topic: { type: "string", description: "Topic slug, or user/rules/memory/core to route to USER.md/RULES.md/MEMORY.md." },
          key: { type: "string", description: "Stable upsert key; same key + same text updates metadata, changed text supersedes the old entry." },
          title: { type: "string" },
          tags: idList,
          importance: { type: "number", minimum: 1, maximum: 3 },
          pinned: { type: "boolean" },
          kind: { type: "string", enum: ["preference", "decision", "rule", "lesson", "pattern", "note", "fact"] },
          promote_hint: { type: "boolean" },
          source: { type: "string" },
          source_project: { type: "string" },
          confirmed_by: { type: "string" },
          evidence: { type: "string" },
          visibility: { type: "string", enum: ["private", "shared"] },
          expires_at_ms: { type: "number", description: "Optional expiry (ms since epoch) for time-bound facts." },
        },
        required: ["text"],
        additionalProperties: false,
      },
      method: "memory_save",
      render: (result) =>
        `Saved ${result?.id || ""} to ${result?.scope || ""} (${result?.file || ""})${result?.candidate_id ? `; promotion candidate ${result.candidate_id}` : ""}.`,
    },
    {
      name: "memory_update",
      label: "Update Memory",
      description: "Update an existing memory entry in a writable scope.",
      promptSnippet: "Update an existing memory entry instead of duplicating it",
      parameters: {
        type: "object",
        properties: {
          id: { type: "string" },
          text: { type: "string" },
          title: { type: "string" },
          pinned: { type: "boolean" },
          importance: { type: "number", minimum: 1, maximum: 3 },
          tags: idList,
          status: { type: "string" },
          expires_at_ms: { type: "number" },
        },
        required: ["id"],
        additionalProperties: false,
      },
      method: "memory_update",
      render: () => "Memory updated.",
    },
    {
      name: "memory_forget",
      label: "Forget Memory",
      description: "Remove a memory entry from a writable scope.",
      promptSnippet: "Remove an obsolete or wrong memory entry",
      parameters: {
        type: "object",
        properties: { id: { type: "string" } },
        required: ["id"],
        additionalProperties: false,
      },
      method: "memory_forget",
      render: () => "Memory removed.",
    },
    {
      name: "memory_search",
      label: "Search Memory",
      description:
        "Search memory by keyword within the allowed scope (Personal: global/project:<id>/all/session/archive; project lead: own project + read-only global). Returns compact hits with file:line refs.",
      promptSnippet: "Search long-term memory for preferences, decisions and lessons",
      parameters: {
        type: "object",
        properties: {
          query: { type: "string" },
          scope: { type: "string" },
          kind: { type: "string" },
          limit: { type: "number", minimum: 1, maximum: 20 },
          grant_id: { type: "string" },
          as_of_ms: { type: "number", description: "Optional point-in-time query (ms since epoch), including superseded history." },
        },
        required: ["query"],
        additionalProperties: false,
      },
      method: "memory_search",
      render: (result) => {
        const hits = Array.isArray(result?.hits) ? result.hits : [];
        if (hits.length === 0) return "No memory hits.";
        return headTail(
          hits
            .map(
              (hit) =>
                `- [${hit.scope}] ${hit.heading} (${hit.file}:${hit.line}) ${hit.summary || ""}`.trim(),
            )
            .join("\n"),
          2000,
          400,
        );
      },
    },
    {
      name: "memory_read",
      label: "Read Memory",
      description:
        "Read a memory file or heading within the allowed scope (single read <=1.5k tokens; truncated reads return next_offset).",
      promptSnippet: "Read a memory topic or archive section by file/heading",
      parameters: {
        type: "object",
        properties: {
          file: { type: "string", description: "Relative path in the allowed scope, e.g. topics/interfaces.md or project:<id>/topics/x.md" },
          heading: { type: "string" },
          offset: { type: "number" },
          limit: { type: "number" },
          grant_id: { type: "string" },
        },
        required: ["file"],
        additionalProperties: false,
      },
      method: "memory_read",
      render: (result) =>
        `${result?.text || ""}${result?.truncated && result?.next_offset != null ? `\n(next_offset: ${result.next_offset})` : ""}`,
    },
    {
      name: "memory_topics",
      label: "List Memory Topics",
      description: "List memory topics/entries visible to this session (max 20).",
      promptSnippet: "List available memory topics",
      parameters: {
        type: "object",
        properties: { scope: { type: "string" } },
        additionalProperties: false,
      },
      method: "memory_topics",
    },
    {
      name: "memory_doctor",
      label: "Memory Doctor",
      description:
        "Read-only memory diagnostics: malformed metadata, duplicate ids, broken supersede links, expired-unmarked entries, suspicious secrets, stale index.",
      promptSnippet: "Check long-term memory health without modifying it",
      parameters: {
        type: "object",
        properties: { scope: { type: "string" } },
        additionalProperties: false,
      },
      method: "memory_doctor",
      render: (result) => {
        const issues = Array.isArray(result?.issues) ? result.issues : [];
        if (issues.length === 0) return "Memory is healthy.";
        return headTail(
          issues.map((issue) => `- [${issue.kind}] ${issue.scope || ""} ${issue.file || issue.id || ""} ${issue.line || ""}`.trim()).join("\n"),
          1200,
          400,
        );
      },
    },
    {
      name: "memory_consolidate",
      label: "Consolidate Memory",
      description:
        "Deterministic memory maintenance (no LLM): dry-run reports expired entries, stale pending candidates, stale probation and duplicate active keys; apply=true marks expired entries and stale pending candidates as expired (backed up and audited, never deleted; restore an entry with memory_update status=active).",
      promptSnippet: "Run dry-run memory consolidation to find expired/stale entries",
      parameters: {
        type: "object",
        properties: {
          scope: { type: "string", description: "global | project:<id> | all (Personal default all)" },
          apply: { type: "boolean", description: "Default false (dry-run). true applies expire actions." },
        },
        additionalProperties: false,
      },
      method: "memory_consolidate",
      render: (result) => {
        const summary = result?.summary || {};
        const actions = Array.isArray(result?.actions) ? result.actions.length : 0;
        return `${result?.dry_run ? "Dry-run" : "Applied"}: ${actions} action(s), expired entries=${summary.expired_entries ?? 0}, stale candidates=${summary.stale_candidates ?? 0}, duplicate keys=${summary.duplicate_keys ?? 0}, stale probation=${summary.stale_probation ?? 0}.`;
      },
    },
    {
      name: "memory_candidates",
      label: "List Promotion Candidates",
      description: "Personal only: list pending global promotion candidates (compact, by confidence).",
      promptSnippet: "List promotion candidates for user review",
      parameters: {
        type: "object",
        properties: { limit: { type: "number" }, kind: { type: "string" } },
        additionalProperties: false,
      },
      method: "memory_candidates",
    },
    {
      name: "memory_promote",
      label: "Promote Memory Candidate",
      description:
        "Personal only: write a confirmed candidate into global memory (USER/MEMORY/RULES/topics/lessons/playbook) with provenance, backup and audit. When the same key already exists with different content, pass resolution=\"replace\" to supersede the old entry (history kept); edits can change title/tags/key to avoid a conflict.",
      promptSnippet: "Promote a user-confirmed candidate to global memory",
      parameters: {
        type: "object",
        properties: {
          candidate_id: { type: "string" },
          target: { type: "string" },
          edits: { type: "object" },
          resolution: { type: "string", enum: ["replace"], description: "Supersede the existing global entry with the same key instead of failing with a conflict." },
        },
        required: ["candidate_id"],
        additionalProperties: false,
      },
      method: "memory_promote",
      render: (result) =>
        `Promoted ${result?.candidate_id || ""} to ${result?.file || ""} (${result?.entry_id || ""}).`,
    },
    {
      name: "memory_reject",
      label: "Reject Memory Candidate",
      description: "Personal only: reject a promotion candidate with an optional reason.",
      promptSnippet: "Reject a promotion candidate",
      parameters: {
        type: "object",
        properties: { candidate_id: { type: "string" }, reason: { type: "string" } },
        required: ["candidate_id"],
        additionalProperties: false,
      },
      method: "memory_reject",
      render: () => "Candidate rejected.",
    },
    {
      name: "memory_feedback",
      label: "Memory Feedback",
      description: "Record feedback (helpful/wrong/corrected/outdated/applied) on a memory entry.",
      promptSnippet: "Record whether a memory entry was helpful or wrong",
      parameters: {
        type: "object",
        properties: {
          entry_id: { type: "string" },
          signal: { type: "string", enum: ["helpful", "wrong", "corrected", "outdated", "applied"] },
          note: { type: "string" },
        },
        required: ["entry_id", "signal"],
        additionalProperties: false,
      },
      method: "memory_feedback",
      render: () => "Feedback recorded.",
    },
    {
      name: "memory_demote",
      label: "Demote Memory",
      description: "Personal only: demote a global memory entry to deprecated (kept for history, no longer injected).",
      promptSnippet: "Deprecate a global memory entry",
      parameters: {
        type: "object",
        properties: { entry_id: { type: "string" }, reason: { type: "string" } },
        required: ["entry_id"],
        additionalProperties: false,
      },
      method: "memory_demote",
      render: () => "Memory demoted.",
    },
  ];

  for (const def of rpcTools) registerRpcTool(def);

  pi.registerTool({
    name: "subagent",
    label: "Subagent",
    description:
      "Start a background subagent in its own pi session. The child appears under this session in the copie sidebar. It reports back automatically when it finishes, and you can message it at any time with subagent_send.",
    promptSnippet:
      "Start a background subagent session to work on a task in parallel; returns immediately with its session id",
    promptGuidelines: [
      "Use subagent to delegate a self-contained task to a child pi session. The child runs in the background and reports back to this session automatically when it finishes.",
      "Prefer passing a structured task_brief (goal, scope_in, scope_out, acceptance_criteria, refs, test_commands, risk_level) so the worker receives the rendered brief; keep task as a short label. For verify/review include acceptance_criteria and diff_refs.",
      "Analyze the task first and give the worker a concise task_prompt (identity + required capabilities + task-specific rules) and optional skills list when a specific expertise or procedure decides the outcome; omit them for routine work.",
      "Use subagent_send to send new instructions or questions to a running child, subagent_status to check progress, and subagent_abort to stop it.",
      "When you receive a message from a subagent, decide whether to reply with subagent_send or continue your own work.",
      "Sessions sharing a project tree receive advisory file-activity notices; read the latest file and coordinate instead of overwriting.",
    ],
    parameters: {
      type: "object",
      properties: {
        task: {
          type: "string",
          description: "Complete, self-contained task instructions for the subagent.",
        },
        label: {
          type: "string",
          description: "Short label shown in the sidebar for this subagent.",
        },
        worker_function: {
          type: "string",
          enum: ["dev", "verify", "review", "research", "docs", "general"],
          description:
            "Optional focus for this worker: dev (implement/fix), verify (prove it works), review (independent audit), research (read-only investigation), docs, general. It shapes the prompt and the sidebar tint; every function keeps the full toolset.",
        },
        task_prompt: {
          type: "object",
          description:
            "Optional task-specific role overlay for this worker: {identity, capabilities?, rules?}. Concise and normative, applicable only to this task; appended after the fixed role prompt (identity <=80 chars, <=6 capabilities, <=4 rules).",
          properties: {
            identity: { type: "string" },
            capabilities: { type: "array", items: { type: "string" } },
            rules: { type: "array", items: { type: "string" } },
          },
          required: ["identity"],
          additionalProperties: false,
        },
        skills: {
          type: "array",
          items: { type: "string" },
          description:
            "Optional skills whitelist for this worker (names or keywords, <=8); only the matching catalog entries are shown, bodies stay on demand.",
        },
        task_brief: taskBriefSchema,
      },
      required: ["task"],
      additionalProperties: false,
    },
    defaultActive: false,
    async execute(_toolCallId, params, signal, _onUpdate, ctx) {
      const session = currentSession(ctx);
      if (!session.file) {
        throw new Error("This session has no file, so it cannot own a subagent session.");
      }
      const result = await control(
        "spawn",
        {
          parent_session_id: session.id,
          parent_session_file: session.file,
          cwd: session.cwd,
          task: params.task,
          label: params.label,
          worker_function: params.worker_function,
          task_prompt: params.task_prompt,
          skills: params.skills,
          task_brief: params.task_brief,
        },
        signal,
      );
      return {
        content: [
          {
            type: "text",
            text: `Subagent "${result.label}" started in session ${result.session_id}. It is running in the background and will report back when it finishes. Use subagent_send with this session id to talk to it now.`,
          },
        ],
        details: result,
      };
    },
  });

  pi.registerTool({
    name: "subagent_send",
    label: "Message Subagent",
    description:
      "Send a message to a subagent session you started. It is delivered as a steering instruction if the child is working, or starts a new turn if it is idle.",
    parameters: {
      type: "object",
      properties: {
        session_id: { type: "string", description: "The child session id returned by subagent." },
        message: { type: "string", description: "The message or new instruction for the child." },
        mode: {
          type: "string",
          enum: ["steer", "followUp"],
          description: "Optional delivery mode while the child is streaming.",
        },
      },
      required: ["session_id", "message"],
      additionalProperties: false,
    },
    defaultActive: false,
    async execute(_toolCallId, params, signal, _onUpdate, ctx) {
      const session = currentSession(ctx);
      const result = await control(
        "send",
        {
          parent_session_id: session.id,
          parent_session_file: session.file,
          session_id: params.session_id,
          message: params.message,
          mode: params.mode,
        },
        signal,
      );
      return {
        content: [
          {
            type: "text",
            text: `Message sent to subagent ${params.session_id} (${result.status || "accepted"}).`,
          },
        ],
        details: result,
      };
    },
  });

  pi.registerTool({
    name: "swarm",
    label: "Swarm",
    description:
      "Start up to 4 background subagent sessions at once under this session. Each task runs in its own pi session, appears under this session in the copie sidebar, joins a shared task board, and reports back when it finishes. Use subagent_send, subagent_status, and subagent_abort with the returned session ids to coordinate them.",
    promptSnippet:
      "Start multiple parallel subagent sessions at once; returns their session ids",
    promptGuidelines: [
      "Use swarm to delegate several independent tasks in parallel. Each task becomes a visible child pi session.",
      "Prefer a structured task_brief per task (goal, scope_in, scope_out, acceptance_criteria, refs, test_commands, risk_level) when the task needs explicit scope or verification; keep task as a concise label/summary.",
      "After swarm starts, use subagent_status to check progress and subagent_send to steer individual workers. They report back automatically.",
      "Parallel sessions share the working tree: assign non-overlapping files when possible, and treat file-activity notices as a prompt to re-read and coordinate, not a lock.",
    ],
    parameters: {
      type: "object",
      properties: {
        worker_function: {
          type: "string",
          enum: ["dev", "verify", "review", "research", "docs", "general"],
          description:
            "Optional focus shared by this batch of workers. It shapes the prompt and the sidebar tint; every function keeps the full toolset.",
        },
        tasks: {
          type: "array",
          description: "Tasks to run in parallel. Each task gets its own child pi session; give each one a distinct job, not the same job twice.",
          minItems: 1,
          maxItems: SWARM_MAX_TASKS,
          items: {
            type: "object",
            properties: {
              task: {
                type: "string",
                description: "Short task text/label for this worker (the structured task_brief is authoritative when provided).",
              },
              label: {
                type: "string",
                description: "Short label shown in the sidebar for this worker.",
              },
              task_brief: taskBriefSchema,
            },
            required: ["task"],
            additionalProperties: false,
          },
        },
      },
      required: ["tasks"],
      additionalProperties: false,
    },
    defaultActive: false,
    async execute(_toolCallId, params, signal, _onUpdate, ctx) {
      const session = currentSession(ctx);
      if (!session.file) {
        throw new Error("This session has no file, so it cannot own swarm sessions.");
      }
      const rawTasks = Array.isArray(params.tasks) ? params.tasks : [];
      if (rawTasks.length === 0) {
        throw new Error("swarm requires at least one task.");
      }
      if (rawTasks.length > SWARM_MAX_TASKS) {
        throw new Error(`swarm supports at most ${SWARM_MAX_TASKS} tasks per call.`);
      }
      const tasks = rawTasks.map((item, index) => {
        const value = typeof item === "string" ? { task: item } : item || {};
        const task = String(value.task || "").trim();
        if (!task) {
          throw new Error(`swarm task ${index + 1} is missing task text.`);
        }
        const label = value.label ? String(value.label).trim() : undefined;
        return { task, label: label || undefined, task_brief: value.task_brief };
      });
      const result = await control(
        "swarm",
        {
          parent_session_id: session.id,
          parent_session_file: session.file,
          cwd: session.cwd,
          tasks,
          worker_function: params.worker_function,
        },
        signal,
      );
      const spawned = Array.isArray(result.spawned) ? result.spawned : [];
      const failed = Array.isArray(result.failed) ? result.failed : [];
      const lines = [];
      if (spawned.length > 0) {
        lines.push(
          `Swarm ${result.swarm_id} started ${spawned.length} worker${spawned.length === 1 ? "" : "s"}. Each runs in the background, appears under this session in the sidebar, shares the swarm board, and reports back when it finishes.`,
        );
        for (const child of spawned) {
          lines.push(`- ${child.session_id} "${child.label}"`);
        }
        lines.push(
          "Use subagent_send, subagent_status, and subagent_abort with these session ids to coordinate them.",
        );
      }
      if (failed.length > 0) {
        lines.push(
          `Failed to start ${failed.length} worker${failed.length === 1 ? "" : "s"}:`,
        );
        for (const failure of failed) {
          lines.push(
            `- ${failure.task_id || "task"}${failure.label ? ` ("${failure.label}")` : ""}: ${failure.error}`,
          );
        }
      }
      return {
        content: [{ type: "text", text: lines.join("\n") }],
        details: { swarm_id: result.swarm_id, spawned, failed },
      };
    },
  });

  pi.registerTool({
    name: "subagent_status",
    label: "Subagent Status",
    description:
      "Check the status and latest output of your subagent sessions. Omit session_id to list every child you started.",
    parameters: {
      type: "object",
      properties: {
        session_id: {
          type: "string",
          description: "Optional child session id. Omit to list all children.",
        },
      },
      additionalProperties: false,
    },
    defaultActive: false,
    async execute(_toolCallId, params, signal, _onUpdate, ctx) {
      const session = currentSession(ctx);
      const result = await control(
        "status",
        {
          parent_session_id: session.id,
          session_id: params.session_id,
        },
        signal,
      );
      const rows = result.children || (result.child ? [result.child] : []);
      const boards = Array.isArray(result.boards)
        ? result.boards
        : result.board
          ? [result.board]
          : [];
      const lines = rows.length
        ? rows.map((child) => {
            const output = headTail(child.last_output, 1200, 300);
            return `- ${child.session_id} [${child.status}] ${child.label || "subagent"}${
              output ? `\n  latest: ${output.replace(/\n/g, "\n  ")}` : ""
            }`;
          })
        : ["No subagents have been started from this session."];
      for (const board of boards) {
        lines.push(`Swarm board ${board.swarm_id || ""}:`);
        for (const task of board.tasks || []) {
          const owner = task.owner ? ` owner=${task.owner}` : "";
          const deps =
            Array.isArray(task.dependencies) && task.dependencies.length
              ? ` deps=${task.dependencies.join(",")}`
              : "";
          lines.push(`- ${task.id} [${task.status}] ${task.label || "task"}${owner}${deps}`);
          for (const message of (task.messages || []).slice(-3)) {
            lines.push(
              `  ${message.kind || "note"}: ${compact(message.message, 300).replace(/\n/g, " ")}`,
            );
          }
        }
      }
      const text = headTail(lines.join("\n"), 4000, 600);
      return {
        content: [{ type: "text", text }],
        details: result,
      };
    },
  });

  pi.registerTool({
    name: "subagent_abort",
    label: "Abort Subagent",
    description: "Stop a running subagent session you started.",
    parameters: {
      type: "object",
      properties: {
        session_id: { type: "string", description: "The child session id to stop." },
      },
      required: ["session_id"],
      additionalProperties: false,
    },
    defaultActive: false,
    async execute(_toolCallId, params, signal, _onUpdate, ctx) {
      const session = currentSession(ctx);
      const result = await control(
        "abort",
        {
          parent_session_id: session.id,
          session_id: params.session_id,
        },
        signal,
      );
      return {
        content: [
          {
            type: "text",
            text: `Subagent ${params.session_id}: ${result.status || "requested"}.`,
          },
        ],
        details: result,
      };
    },
  });

  pi.registerTool({
    name: "swarm_post",
    label: "Post To Swarm Board",
    description:
      "Append a progress note, question, blocked status, or result to your task on the shared swarm board.",
    parameters: {
      type: "object",
      properties: {
        message: { type: "string", description: "The note to append to your swarm task." },
        kind: {
          type: "string",
          enum: ["progress", "question", "blocked", "result"],
          description: "Optional note kind. question/blocked also mark the task blocked.",
        },
      },
      required: ["message"],
      additionalProperties: false,
    },
    defaultActive: false,
    async execute(_toolCallId, params, signal, _onUpdate, ctx) {
      if (!SWARM_TASK_ID) {
        throw new Error("This session is not a swarm worker.");
      }
      const session = currentSession(ctx);
      const result = await control(
        "swarm_post",
        {
          session_id: session.id,
          message: params.message,
          kind: params.kind || "progress",
        },
        signal,
      );
      return {
        content: [
          { type: "text", text: `Posted to swarm task ${result.task_id} on board ${result.swarm_id}.` },
        ],
        details: result,
      };
    },
  });

  pi.registerTool({
    name: "subagent_report",
    label: "Report To Parent",
    description:
      "Send a progress update, question, blocked notice, or result to the parent session (project lead or Personal). Results must include real test evidence and test integrity fields; progress/clarify <=400 chars, result summary <=800 chars.",
    promptSnippet: "Report progress, questions, blocked state or a verified result to the parent session",
    promptGuidelines: [
      "Use subagent_report with kind=result to return a verified result: include summary, acceptance_evidence, test_evidence (real command/exit_code/result_summary), test_changes when tests changed, test_integrity (no_gaming, unverified_items, manual_checks) and verification_level.",
      "Never claim pass without real test_evidence; never weaken assertions, skip/delete tests or fake output. Declare skipped tests and unverified items explicitly.",
      "Use subagent_report with kind=question or blocked (with needs_user only as a suggestion) when blocked; do not ask the user directly.",
    ],
    parameters: {
      type: "object",
      properties: {
        message: { type: "string", description: "The update, question or result for the parent session." },
        code_changed: {
          type: "boolean",
          description:
            "Set true when this turn changed repository files. A changed turn must carry test_evidence and test_integrity; an unchanged turn does not.",
        },
        kind: {
          type: "string",
          enum: ["progress", "result", "question", "blocked", "notice", "clarify", "clarify_answer"],
          description: "Report kind.",
        },
        summary: { type: "string", description: "Short summary (<=800 chars for result, <=400 for progress/clarify)." },
        needs_user: { type: "boolean", description: "Suggestion only: this question may need the user; the Bridge decides state." },
        question_id: { type: "string" },
        reply_to: { type: "string" },
        options: { type: "array", items: { type: "object" } },
        recommendation: { type: "string" },
        verification_level: { type: "string", enum: ["low", "medium", "high"] },
        test_evidence: {
          type: "array",
          items: {
            type: "object",
            properties: {
              command: { type: "string" },
              exit_code: { type: "number" },
              result_summary: { type: "string" },
              passed: { type: "number" },
              failed: { type: "number" },
              skipped: { type: "number" },
              refs: { type: "array", items: { type: "string" } },
              log_path: { type: "string" },
            },
            required: ["command", "exit_code", "result_summary"],
            additionalProperties: false,
          },
        },
        test_changes: {
          type: "array",
          items: {
            type: "object",
            properties: {
              files: { type: "array", items: { type: "string" } },
              reason: { type: "string" },
              spec_ref: { type: "string" },
              assertions_changed: { type: "boolean" },
              coverage_preserved: { type: "boolean" },
            },
            required: ["files", "reason", "spec_ref", "assertions_changed", "coverage_preserved"],
            additionalProperties: false,
          },
        },
        test_integrity: {
          type: "object",
          properties: {
            no_gaming: { type: "boolean" },
            skipped_tests_reason: { type: "string" },
            unverified_items: { type: "array", items: { type: "string" } },
            manual_checks: { type: "array", items: { type: "string" } },
          },
          required: ["no_gaming", "unverified_items", "manual_checks"],
          additionalProperties: false,
        },
        acceptance_evidence: {
          type: "array",
          items: {
            type: "object",
            properties: {
              criterion_id: { type: "string" },
              result: { type: "string", enum: ["pass", "fail", "partial"] },
              evidence_type: {
                type: "string",
                enum: ["unit", "integration", "e2e", "manual", "contract", "migration", "screenshot", "refs"],
              },
              evidence: { type: "string" },
            },
            required: ["criterion_id", "result", "evidence_type", "evidence"],
            additionalProperties: false,
          },
        },
        independent_verification: {
          type: "object",
          properties: {
            by_worker_function: { type: "string", enum: ["verify", "review"] },
            worker_id: { type: "string" },
            result: { type: "string" },
            refs: { type: "array", items: { type: "string" } },
          },
          required: ["by_worker_function", "worker_id", "result"],
          additionalProperties: false,
        },
        independent_verification_waiver: { type: "string" },
        memory_suggestions: {
          type: "array",
          maxItems: 2,
          description: "Optional durable facts worth remembering; forwarded to the parent, never written automatically.",
          items: {
            type: "object",
            properties: {
              kind: { type: "string", enum: ["preference", "decision", "rule", "lesson", "pattern", "fact", "note"] },
              text: { type: "string" },
              why: { type: "string" },
            },
            required: ["text"],
            additionalProperties: false,
          },
        },
      },
      required: ["message"],
      additionalProperties: false,
    },
    defaultActive: false,
    async execute(_toolCallId, params, signal, _onUpdate, ctx) {
      if (!PARENT_SESSION_ID) {
        throw new Error("This session was not started as a subagent.");
      }
      const validationError = validateTestIntegrity(params || {});
      if (validationError) {
        throw new Error(validationError);
      }
      const session = currentSession(ctx);
      const payload = {
        parent_session_id: PARENT_SESSION_ID,
        session_id: session.id,
        label: AGENT_LABEL || undefined,
        message: params.message,
        summary: params.summary || undefined,
        kind: params.kind || "progress",
        code_changed: params.code_changed,
        needs_user: params.needs_user,
        question_id: params.question_id,
        reply_to: params.reply_to,
        options: params.options,
        recommendation: params.recommendation,
        verification_level: params.verification_level,
        test_evidence: params.test_evidence,
        test_changes: params.test_changes,
        test_integrity: params.test_integrity,
        acceptance_evidence: params.acceptance_evidence,
        independent_verification: params.independent_verification,
        independent_verification_waiver: params.independent_verification_waiver,
        memory_suggestions: params.memory_suggestions,
      };
      const result = await control("report", payload, signal);
      return {
        content: [{ type: "text", text: "Report delivered to the parent session." }],
        details: result,
      };
    },
  });
}
