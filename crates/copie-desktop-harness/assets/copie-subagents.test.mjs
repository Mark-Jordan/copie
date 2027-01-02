// Headless round-trip tests for the built-in copie extension.
//
// Each scenario runs in its own node process because the extension reads its
// role environment variables at module load. The fake control channel is a
// real loopback HTTP server speaking the same POST /rpc protocol as the
// Bridge, so the extension's control(), tool execution and hook code paths are
// exercised end to end without pi or a desktop window.
//
// Run directly: node copie-subagents.test.mjs
// The Rust test `extension_headless_roundtrip` (prompts.rs) runs this file.

import assert from "node:assert/strict";
import { createServer } from "node:http";
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const EXTENSION_URL = new URL("./copie-subagents.js", import.meta.url);
const SELF = fileURLToPath(import.meta.url);
const DEFAULT_TOOLS = [
  "read",
  "bash",
  "edit",
  "write",
  "grep",
  "ls",
  "bash_task",
  "codemode",
  "tool_search",
  "mcp__serena__find_symbol",
];

function startServer(handler) {
  return new Promise((resolve) => {
    const server = createServer((req, res) => {
      let body = "";
      req.on("data", (chunk) => (body += chunk));
      req.on("end", () => {
        let payload = {};
        try {
          payload = body ? JSON.parse(body) : {};
        } catch {
          payload = {};
        }
        let reply = {};
        try {
          reply = handler(payload.method, payload.params || {}) || {};
        } catch (error) {
          reply = { error: String(error?.message || error) };
        }
        const status = reply.error ? 400 : 200;
        const out = JSON.stringify(reply.error ? { error: reply.error } : { result: reply.result ?? {} });
        res.writeHead(status, { "content-type": "application/json" });
        res.end(out);
      });
    });
    server.listen(0, "127.0.0.1", () => {
      resolve({ server, port: server.address().port });
    });
  });
}

function fakePi(initialTools) {
  const tools = new Map();
  const handlers = new Map();
  const commands = new Map();
  const sent = [];
  let active = [...initialTools];
  return {
    registerTool(definition) {
      tools.set(definition.name, definition);
    },
    on(event, handler) {
      if (!handlers.has(event)) handlers.set(event, []);
      handlers.get(event).push(handler);
    },
    registerCommand(name, definition) {
      commands.set(name, definition);
    },
    sendMessage(message, options) {
      this.sent.push({ message, options });
    },
    getActiveTools() {
      return [...active];
    },
    setActiveTools(next) {
      active = [...next];
    },
    // Test helpers
    tools,
    handlers,
    commands,
    sent,
    activeTools() {
      return [...active];
    },
    async emit(event, ...args) {
      for (const handler of handlers.get(event) || []) {
        const result = await handler(...args);
        if (result !== undefined) return result;
      }
      return undefined;
    },
  };
}

async function loadExtension({ role, env = {}, handler, tools = DEFAULT_TOOLS }) {
  const calls = [];
  const { server, port } = await startServer((method, params) => {
    calls.push({ method, params });
    return handler(method, params);
  });
  process.env.COPIE_CONTROL_PORT = String(port);
  process.env.COPIE_SESSION_TOKEN = "test-token";
  process.env.COPIE_PARENT_SESSION_ID = "";
  process.env.COPIE_SWARM_TASK_ID = "";
  process.env.COPIE_TASK_SEGMENT = "";
  process.env.COPIE_TASK_SEGMENT_FILE = "";
  process.env.COPIE_AGENT_ROLE = "";
  process.env.COPIE_PROJECT_ID = "";
  process.env.COPIE_WORKER_FUNCTION = "";
  if (role) process.env.COPIE_AGENT_ROLE = role;
  for (const [key, value] of Object.entries(env)) {
    if (value === undefined || value === null) delete process.env[key];
    else process.env[key] = String(value);
  }
  const module = await import(`${EXTENSION_URL.href}?scenario=${role || "none"}-${Date.now()}-${Math.random()}`);
  const pi = fakePi(tools);
  module.default(pi);
  return {
    pi,
    calls,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

function testContext(sessionId = "session-1") {
  return {
    sessionManager: {
      getSessionId: () => sessionId,
      getSessionFile: () => `/tmp/${sessionId}.jsonl`,
    },
    cwd: "/repo",
    model: { provider: "provider", id: "model" },
    thinkingLevel: "off",
  };
}

const configReply = (overrides = {}) => ({
  subagents: true,
  swarm: true,
  personal: true,
  background_wake: true,
  project_workers: 3,
  compact_strategy: "summary",
  coordination: true,
  task_token_budget: 0,
  ...overrides,
});

async function scenarioPersonalTools() {
  const { pi, calls, close } = await loadExtension({
    role: "personal",
    env: { COPIE_AGENT_ROLE: "personal" },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  await pi.emit("session_start");
  const active = pi.activeTools();
  for (const denied of [
    "subagent",
    "swarm",
    "subagent_report",
  ]) {
    assert.ok(!active.includes(denied), `personal must not have ${denied}: ${active}`);
  }
  for (const allowed of [
    "read",
    "bash",
    "edit",
    "write",
    "grep",
    "ls",
    "bash_task",
    "codemode",
    "tool_search",
    "mcp__serena__find_symbol",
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
  ]) {
    assert.ok(active.includes(allowed), `personal must have ${allowed}: ${active}`);
  }
  assert.ok(pi.tools.has("ask_user"));
  assert.ok(pi.tools.has("project_dispatch"));
  assert.ok(pi.tools.has("task_dispatch"));
  assert.ok(pi.tools.has("memory_promote"));
  assert.ok(calls.some((call) => call.method === "config"));
  // Personal keeps only skills that fit its coordinator role.
  const event = {
    messageType: "user",
    prompt: "hi",
    systemPromptOptions: {
      sections: {},
      skills: [
        { name: "tdd", description: "test driven development" },
        { name: "memory-management", description: "organize agent memory" },
        { name: "ui-ux-pro-max", description: "landing page design" },
      ],
    },
  };
  await pi.emit("before_agent_start", event, testContext());
  assert.deepEqual(
    event.systemPromptOptions.skills.map((skill) => skill.name),
    ["memory-management"],
  );
  await close();
}

async function scenarioProjectTools() {
  const { pi, close } = await loadExtension({
    role: "project",
    env: { COPIE_PROJECT_ID: "proj-a" },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  await pi.emit("session_start");
  const active = pi.activeTools();
  for (const denied of [
    "ask_user",
    "project_dispatch",
    "project_answer",
    "project_create",
    "question_answer",
    "cross_project_revoke",
    "memory_candidates",
    "memory_promote",
    "memory_reject",
    "memory_demote",
  ]) {
    assert.ok(!active.includes(denied), `project lead must not have ${denied}: ${active}`);
  }
  for (const allowed of [
    "bash",
    "read",
    "edit",
    "write",
    "codemode",
    "tool_search",
    "mcp__serena__find_symbol",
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
  ]) {
    assert.ok(active.includes(allowed), `project lead must have ${allowed}: ${active}`);
  }
  const event = {
    messageType: "user",
    prompt: "status",
    systemPromptOptions: {
      sections: {},
      skills: [
        { name: "tdd", description: "test driven development" },
        { name: "code-review-and-quality", description: "review changes before merge" },
        { name: "writing-plans", description: "plan multi-step work" },
        { name: "pdf", description: "extract text from pdf files" },
      ],
    },
  };
  await pi.emit("before_agent_start", event, testContext());
  assert.deepEqual(
    event.systemPromptOptions.skills.map((skill) => skill.name).sort(),
    ["code-review-and-quality", "writing-plans"],
  );
  await close();
}

async function scenarioWorkerTools() {
  const dev = await loadExtension({
    role: "worker",
    env: { COPIE_PARENT_SESSION_ID: "parent-1", COPIE_WORKER_FUNCTION: "dev" },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  await dev.pi.emit("session_start");
  const devActive = dev.pi.activeTools();
  for (const denied of [
    "subagent",
    "swarm",
    "subagent_send",
    "subagent_status",
    "subagent_abort",
    "swarm_post",
    "project_list",
    "project_dispatch",
    "ask_user",
    "memory_save",
    "memory_search",
    "memory_promote",
  ]) {
    assert.ok(!devActive.includes(denied), `worker.dev must not have ${denied}: ${devActive}`);
  }
  for (const allowed of ["read", "bash", "edit", "write", "subagent_report", "codemode", "tool_search", "mcp__serena__find_symbol"]) {
    assert.ok(devActive.includes(allowed), `worker.dev must have ${allowed}: ${devActive}`);
  }
  const devEvent = {
    messageType: "user",
    prompt: "work",
    systemPromptOptions: {
      sections: {},
      skills: [
        { name: "tdd", description: "test driven development" },
        { name: "pdf", description: "extract text from pdf files" },
        { name: "systematic-debugging", description: "debug failures" },
      ],
    },
  };
  await dev.pi.emit("before_agent_start", devEvent, testContext());
  assert.deepEqual(
    devEvent.systemPromptOptions.skills.map((skill) => skill.name).sort(),
    ["systematic-debugging", "tdd"],
    "a dev worker keeps relevant skills and drops unrelated ones",
  );
  await dev.close();

  const verify = await loadExtension({
    role: "worker",
    env: { COPIE_PARENT_SESSION_ID: "parent-1", COPIE_WORKER_FUNCTION: "verify" },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  await verify.pi.emit("session_start");
  const verifyActive = verify.pi.activeTools();
  // A function is a bias, not a permission: a verifier that cannot edit cannot
  // fix the one-line bug it just reproduced.
  for (const kept of ["edit", "write", "bash", "subagent_report"]) {
    assert.ok(verifyActive.includes(kept), `a verify worker keeps ${kept}: ${verifyActive}`);
  }
  await verify.close();

  const review = await loadExtension({
    role: "worker",
    env: { COPIE_PARENT_SESSION_ID: "parent-1", COPIE_WORKER_FUNCTION: "review" },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  await review.pi.emit("session_start");
  const reviewActive = review.pi.activeTools();
  for (const kept of ["edit", "write", "bash", "subagent_report"]) {
    assert.ok(reviewActive.includes(kept), `a review worker keeps ${kept}: ${reviewActive}`);
  }
  await review.close();

  const research = await loadExtension({
    role: "worker",
    env: { COPIE_PARENT_SESSION_ID: "parent-1", COPIE_WORKER_FUNCTION: "research" },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  await research.pi.emit("session_start");
  const researchActive = research.pi.activeTools();
  for (const kept of ["edit", "write", "bash", "subagent_report"]) {
    assert.ok(researchActive.includes(kept), `a research worker keeps ${kept}: ${researchActive}`);
  }
  await research.close();

  const docs = await loadExtension({
    role: "worker",
    env: { COPIE_PARENT_SESSION_ID: "parent-1", COPIE_WORKER_FUNCTION: "docs" },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  await docs.pi.emit("session_start");
  const docsActive = docs.pi.activeTools();
  assert.ok(docsActive.includes("edit"));
  assert.ok(docsActive.includes("write"));
  await docs.close();
}

async function scenarioLegacyTools() {
  const root = await loadExtension({
    role: "",
    env: {},
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  await root.pi.emit("session_start");
  const rootActive = root.pi.activeTools();
  for (const allowed of ["subagent", "swarm", "subagent_send", "subagent_status", "subagent_abort", "edit"]) {
    assert.ok(rootActive.includes(allowed), `legacy root must have ${allowed}: ${rootActive}`);
  }
  for (const denied of ["project_list", "memory_save", "ask_user", "subagent_report"]) {
    assert.ok(!rootActive.includes(denied), `legacy root must not have ${denied}: ${rootActive}`);
  }
  await root.close();

  const child = await loadExtension({
    role: "",
    env: { COPIE_PARENT_SESSION_ID: "parent-1", COPIE_SWARM_TASK_ID: "task-1" },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  await child.pi.emit("session_start");
  const childActive = child.pi.activeTools();
  assert.ok(childActive.includes("subagent_report"));
  assert.ok(childActive.includes("swarm_post"));
  assert.ok(!childActive.includes("subagent"));
  assert.ok(childActive.includes("edit"), "legacy child keeps coding tools");
  await child.close();
}

async function scenarioDynamicSections() {
  const sections = {};
  const { pi, calls, close } = await loadExtension({
    role: "personal",
    handler: (method, params) => {
      if (method === "config") return { result: configReply() };
      if (method === "prompt_dynamic") {
        assert.equal(params.role, "personal");
        assert.equal(params.prompt, "你好");
        return {
          result: {
            sections: {
              copie_projects: "- proj-a [idle] auth",
              copie_memory: "### 核心记忆\n回答先给结论",
              copie_memory_recall: "## 自动召回\n- 发布前先跑 smoke 测试",
              copie_budget: "",
            },
          },
        };
      }
      return { result: {} };
    },
  });
  const event = { messageType: "user", prompt: "你好", systemPromptOptions: { sections } };
  await pi.emit("before_agent_start", event, testContext());
  assert.equal(sections.copie_projects, "- proj-a [idle] auth");
  assert.equal(sections.copie_memory, "### 核心记忆\n回答先给结论");
  assert.equal(sections.copie_memory_recall, "## 自动召回\n- 发布前先跑 smoke 测试");
  assert.ok(!("copie_budget" in sections), "empty section must be removed");
  assert.ok(calls.some((call) => call.method === "prompt_dynamic"));

  // Next turn with empty dynamic context clears stale sections.
  const cleared = {};
  const nextPi = pi;
  nextPi.handlers.set("before_agent_start", [
    async (ev) => {
      const mod = { sections: ev.systemPromptOptions.sections };
      return mod;
    },
  ]);
  await close();

  const worker = await loadExtension({
    role: "worker",
    env: { COPIE_PARENT_SESSION_ID: "parent-1", COPIE_WORKER_FUNCTION: "dev" },
    handler: (method) =>
      method === "config"
        ? { result: configReply() }
        : method === "prompt_dynamic"
          ? { result: { sections: { copie_parallel: "- lead (running) — last edit: src/lib.rs" } } }
          : { result: {} },
  });
  const workerSections = { copie_projects: "stale" };
  await worker.pi.emit(
    "before_agent_start",
    { messageType: "user", prompt: "hi", systemPromptOptions: { sections: workerSections } },
    testContext(),
  );
  assert.ok(
    worker.calls.some((call) => call.method === "prompt_dynamic"),
    "workers receive parallel/budget dynamic context",
  );
  assert.ok(!("copie_projects" in workerSections), "worker clears stale project context");
  assert.equal(workerSections.copie_parallel, "- lead (running) — last edit: src/lib.rs");
  await worker.close();
}

async function scenarioPromptSections() {
  const { pi, close } = await loadExtension({
    role: "personal",
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  const sections = {};
  const options = {
    sections,
    selectedTools: ["read", "bash", "edit", "write"],
    hiddenTools: ["bash_task"],
    toolSnippets: {
      read: "Read file contents",
      bash: "Execute bash commands",
      edit: "Make exact text replacements",
      write: "Create or overwrite files",
      bash_task: "List background shell commands",
    },
  };
  await pi.emit(
    "before_agent_start",
    { messageType: "user", prompt: "fix it", systemPromptOptions: options },
    testContext(),
  );
  const tools = String(sections.tools || "");
  for (const name of ["read", "bash", "edit", "write"]) {
    assert.ok(tools.includes(`- ${name}:`), `tool listed: ${name}`);
  }
  assert.ok(!tools.includes("bash_task"), `hidden tool dropped: ${tools}`);
  assert.ok(
    !tools.includes("Additional tools may be available"),
    `must not tell the model more tools can load: ${tools}`,
  );
  assert.ok(
    /already loaded and callable/.test(tools),
    `states that every tool is callable now: ${tools}`,
  );
  // The packaged app ships no pi docs; the section must not point at them.
  assert.ok(
    /not bundled with this app/.test(String(sections.docs || "")),
    `docs section stops pointing at missing files: ${sections.docs}`,
  );
  await close();
}

async function scenarioTaskSegment() {
  const { pi, close } = await loadExtension({
    role: "worker",
    env: {
      COPIE_PARENT_SESSION_ID: "parent-1",
      COPIE_WORKER_FUNCTION: "dev",
      COPIE_TASK_SEGMENT: "## 任务 brief（task-1 / dev）\n目标：修 bug",
    },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  const first = await pi.emit(
    "before_agent_start",
    { messageType: "user", prompt: "start", systemPromptOptions: { sections: {} } },
    testContext(),
  );
  assert.ok(first && first.message, "task segment is injected as a task context message");
  assert.equal(first.message.customType, "copie-task-brief");
  assert.ok(first.message.content.includes("## 任务 brief"));
  const second = await pi.emit(
    "before_agent_start",
    { messageType: "user", prompt: "next", systemPromptOptions: { sections: {} } },
    testContext(),
  );
  assert.equal(second, undefined, "task segment is injected only once");
  await close();
}

async function scenarioCompactionHooks() {
  const { pi, calls, close } = await loadExtension({
    role: "project",
    env: { COPIE_PROJECT_ID: "proj-a" },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  await pi.emit("session_before_compact", {
    preparation: {
      messagesToSummarize: [{ role: "user", content: "first" }],
      turnPrefixMessages: [{ role: "assistant", content: "second" }],
    },
  }, testContext("project-session"));
  const archive = calls.find((call) => call.method === "memory_archive");
  assert.ok(archive, "session_before_compact archives to the Bridge");
  assert.equal(archive.params.messages.length, 2);
  assert.equal(archive.params.session_id, "project-session");

  await pi.emit("session_compact", { compactionEntry: { summary: "摘要内容" } }, testContext("project-session"));
  const summary = calls.find((call) => call.method === "memory_summary");
  assert.ok(summary, "session_compact records the summary");
  assert.equal(summary.params.summary, "摘要内容");

  // Compaction failure resets the retry guard without throwing.
  await pi.emit("session_compact_failed", { reason: "threshold" }, testContext("project-session"));
  await close();

  const worker = await loadExtension({
    role: "worker",
    env: { COPIE_PARENT_SESSION_ID: "parent-1", COPIE_WORKER_FUNCTION: "dev" },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  await worker.pi.emit("session_before_compact", {
    preparation: { messagesToSummarize: [{ role: "user", content: "x" }] },
  }, testContext());
  assert.ok(
    !worker.calls.some((call) => call.method === "memory_archive"),
    "workers do not write long-term memory archives",
  );
  await worker.close();
}

async function scenarioCompactThreshold() {
  const makeCtx = (tokens, contextWindow, onCompact) => ({
    ...testContext("compact-session"),
    getContextUsage: () => ({ tokens, contextWindow }),
    compact: onCompact,
  });

  // The configured compact_percent controls when the extension compacts.
  const configured = await loadExtension({
    role: "project",
    env: { COPIE_PROJECT_ID: "proj-a" },
    handler: (method) => (method === "config" ? { result: configReply({ compact_percent: 50 }) } : { result: {} }),
  });
  let compacted = 0;
  await configured.pi.emit("session_start");
  await configured.pi.emit("agent_settled", {}, makeCtx(55, 100, () => { compacted += 1; }));
  assert.equal(compacted, 1, "compact_percent=50 compacts at 55%");
  await configured.close();

  // The default 80% threshold leaves the same usage alone.
  const defaulted = await loadExtension({
    role: "project",
    env: { COPIE_PROJECT_ID: "proj-a" },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  let defaultCompacted = 0;
  await defaulted.pi.emit("session_start");
  await defaulted.pi.emit("agent_settled", {}, makeCtx(55, 100, () => { defaultCompacted += 1; }));
  assert.equal(defaultCompacted, 0, "default 80% threshold does not compact at 55%");
  await defaulted.close();
}

async function scenarioFileTouch() {
  const { pi, calls, close } = await loadExtension({
    role: "project",
    env: { COPIE_PROJECT_ID: "proj-a" },
    handler: (method) => {
      if (method === "config") return { result: configReply() };
      if (method === "file_check") {
        return {
          result: {
            notice: "File activity: worker edited src/lib.rs (2m ago). Read the latest file and coordinate before editing; this is a notice, not a lock.",
          },
        };
      }
      if (method === "file_touch") return { result: { ok: true, notified: 1, notice: null } };
      return { result: {} };
    },
  });
  await pi.emit("session_start");
  await pi.emit(
    "tool_call",
    { toolName: "edit", input: { path: "src/lib.rs" } },
    testContext("lead-1"),
  );
  const check = calls.find((call) => call.method === "file_check");
  assert.ok(check, "edit calls file_check before modifying");
  assert.equal(check.params.path, "src/lib.rs");
  assert.equal(check.params.op, "edit");
  assert.equal(check.params.session_id, "lead-1");
  assert.equal(pi.sent.length, 1, "precheck notice is delivered as a steer message");
  assert.equal(pi.sent[0].message.customType, "copie-file-activity");
  assert.ok(pi.sent[0].message.content.includes("worker edited src/lib.rs"));
  assert.equal(pi.sent[0].options.deliverAs, "steer");
  assert.equal(pi.sent[0].options.triggerTurn, false);

  await pi.emit(
    "tool_result",
    { toolName: "edit", input: { path: "src/lib.rs" }, isError: false },
    testContext("lead-1"),
  );
  assert.ok(calls.some((call) => call.method === "file_touch"), "successful edit reports file_touch");
  const touchesBefore = calls.filter((call) => call.method === "file_touch").length;
  await pi.emit(
    "tool_result",
    { toolName: "edit", input: { path: "src/lib.rs" }, isError: true },
    testContext("lead-1"),
  );
  assert.equal(
    calls.filter((call) => call.method === "file_touch").length,
    touchesBefore,
    "failed edits are not recorded",
  );
  await pi.emit("tool_call", { toolName: "read", input: { path: "README.md" } }, testContext("lead-1"));
  assert.equal(calls.filter((call) => call.method === "file_check").length, 1, "reads do not trigger checks");
  await close();

  // Disabled coordination skips all hooks.
  const disabled = await loadExtension({
    role: "project",
    env: { COPIE_PROJECT_ID: "proj-a" },
    handler: (method) =>
      method === "config" ? { result: configReply({ coordination: false }) } : { result: {} },
  });
  await disabled.pi.emit("session_start");
  await disabled.pi.emit(
    "tool_call",
    { toolName: "edit", input: { path: "src/lib.rs" } },
    testContext("lead-1"),
  );
  await disabled.pi.emit(
    "tool_result",
    { toolName: "edit", input: { path: "src/lib.rs" }, isError: false },
    testContext("lead-1"),
  );
  assert.ok(!disabled.calls.some((call) => call.method === "file_check"));
  assert.ok(!disabled.calls.some((call) => call.method === "file_touch"));
  await disabled.close();
}

async function scenarioCompactFresh() {
  const { pi, calls, close } = await loadExtension({
    role: "project",
    env: { COPIE_PROJECT_ID: "proj-a" },
    handler: (method) =>
      method === "config"
        ? { result: configReply({ compact_strategy: "fresh" }) }
        : { result: {} },
  });
  await pi.emit("session_start");
  const result = await pi.emit(
    "session_before_compact",
    {
      preparation: {
        messagesToSummarize: [{ role: "user", content: "修登录 bug" }],
        turnPrefixMessages: [
          { role: "assistant", content: [{ type: "text", text: "已定位 auth.rs" }] },
        ],
        fileOps: {
          edited: new Set(["src/auth.rs"]),
          written: new Set(),
          read: new Set(["README.md"]),
        },
        tokensBefore: 1234,
      },
    },
    testContext("project-session"),
  );
  assert.ok(result && result.compaction, "fresh strategy returns a deterministic compaction");
  assert.equal(result.compaction.tokensBefore, 1234);
  assert.ok(
    !("firstKeptEntryId" in result.compaction),
    "fresh window keeps no old entries by omitting firstKeptEntryId",
  );
  assert.ok(result.compaction.summary.includes("修登录 bug"));
  assert.ok(result.compaction.summary.includes("已定位 auth.rs"));
  assert.ok(result.compaction.summary.includes("src/auth.rs"));
  assert.ok(result.compaction.summary.includes("Fresh context window"));
  assert.ok(calls.some((call) => call.method === "memory_archive"));
  await close();

  const summary = await loadExtension({
    role: "project",
    env: { COPIE_PROJECT_ID: "proj-a" },
    handler: (method) =>
      method === "config" ? { result: configReply({ compact_strategy: "summary" }) } : { result: {} },
  });
  await summary.pi.emit("session_start");
  const defaulted = await summary.pi.emit(
    "session_before_compact",
    { preparation: { messagesToSummarize: [{ role: "user", content: "x" }] } },
    testContext("project-session"),
  );
  assert.equal(defaulted, undefined, "summary strategy leaves compaction to pi");
  await summary.close();
}

async function scenarioToolCalls() {
  const { pi, calls, close } = await loadExtension({
    role: "personal",
    handler: (method, params) => {
      if (method === "config") return { result: configReply() };
      if (method === "project_send") return { result: { accepted: true, delivery: "queued", grant_ids: ["grant-1"] } };
      if (method === "ask_user") return { result: { question_id: "q-1", state: "awaiting_user" } };
      if (method === "memory_save") return { result: { id: "gl-1", scope: "global", file: "topics/preferences.md" } };
      if (method === "memory_search") {
        return { result: { hits: [{ scope: "global", heading: "语言偏好", file: "topics/preferences.md", line: 1, summary: "中文回复" }] } };
      }
      if (method === "memory_read") return { result: { file: "topics/preferences.md", text: "中文回复", truncated: false } };
      return { result: {} };
    },
  });
  const ctx = testContext("personal-1");
  const dispatch = await pi.tools.get("project_dispatch").execute(
    "call-1",
    {
      project_id: "proj-a",
      task: "改登录页",
      intent: {
        goal: "让登录页支持记住我",
        scope_in: ["登录页"],
        scope_out: ["注册页"],
        acceptance_criteria: ["勾选后重启仍保持登录"],
        refs: ["src/login.rs"],
      },
      involved_projects: ["proj-a"],
      ops: ["read", "write"],
    },
    undefined,
    undefined,
    ctx,
  );
  const dispatchCall = calls.find((call) => call.method === "project_send");
  assert.ok(dispatchCall, "project_dispatch uses project_send");
  assert.equal(dispatchCall.params.kind, "dispatch");
  assert.equal(dispatchCall.params.project_id, "proj-a");
  assert.equal(dispatchCall.params.intent.goal, "让登录页支持记住我");
  assert.deepEqual(dispatchCall.params.involved_projects, ["proj-a"]);
  assert.ok(dispatch.content[0].text.includes("accepted"));

  await pi.tools.get("project_answer").execute(
    "call-2",
    { project_id: "proj-a", answer: "用现有 session", basis: "project_decision", question_id: "q-2" },
    undefined,
    undefined,
    ctx,
  );
  const answerCall = calls.filter((call) => call.method === "project_send").at(-1);
  assert.equal(answerCall.params.kind, "answer");
  assert.equal(answerCall.params.basis, "project_decision");

  await pi.tools.get("ask_user").execute(
    "call-3",
    { background: "需要确认范围", question: "是否包含注册流程？" },
    undefined,
    undefined,
    ctx,
  );
  assert.ok(calls.some((call) => call.method === "ask_user"));

  const saved = await pi.tools.get("memory_save").execute(
    "call-4",
    { text: "回答先给结论", topic: "preferences", title: "语言偏好" },
    undefined,
    undefined,
    ctx,
  );
  const saveCall = calls.find((call) => call.method === "memory_save");
  assert.equal(saveCall.params.text, "回答先给结论");
  assert.ok(saved.content[0].text.includes("gl-1"));

  const searched = await pi.tools.get("memory_search").execute(
    "call-5",
    { query: "结论" },
    undefined,
    undefined,
    ctx,
  );
  assert.ok(searched.content[0].text.includes("topics/preferences.md:1"));
  assert.ok(searched.content[0].text.includes("中文回复"));

  const read = await pi.tools.get("memory_read").execute(
    "call-6",
    { file: "topics/preferences.md" },
    undefined,
    undefined,
    ctx,
  );
  assert.equal(read.content[0].text, "中文回复");
  await close();
}

async function scenarioIntegrityChecks() {
  const { pi, calls, close } = await loadExtension({
    role: "worker",
    env: { COPIE_PARENT_SESSION_ID: "parent-1", COPIE_WORKER_FUNCTION: "dev" },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: { ok: true } }),
  });
  const ctx = testContext("worker-1");
  const report = pi.tools.get("subagent_report");
  const base = { message: "完成", kind: "result", summary: "完成", code_changed: true };
  const evidence = [
    { command: "cargo test -p demo", exit_code: 0, result_summary: "3 passed", passed: 3, failed: 0, skipped: 0 },
  ];
  const integrity = { no_gaming: true, unverified_items: [], manual_checks: ["手动点过登录页"] };

  await assert.rejects(
    () => report.execute("c1", { ...base }, undefined, undefined, ctx),
    /E_TEST_EVIDENCE_REQUIRED/,
    "missing test evidence is rejected",
  );
  await assert.rejects(
    () => report.execute("c2", { ...base, test_evidence: evidence }, undefined, undefined, ctx),
    /E_TEST_EVIDENCE_REQUIRED/,
    "missing test_integrity is rejected",
  );
  await assert.rejects(
    () => report.execute("c3", { ...base, test_evidence: [{ command: "", exit_code: 0, result_summary: "" }], test_integrity: integrity }, undefined, undefined, ctx),
    /E_TEST_EVIDENCE_REQUIRED/,
    "empty evidence fields are rejected",
  );
  await assert.rejects(
    () =>
      report.execute(
        "c4",
        {
          ...base,
          test_evidence: evidence,
          test_integrity: integrity,
          test_changes: [{ files: ["tests/a.rs"], reason: "", spec_ref: "AC1", assertions_changed: false, coverage_preserved: true }],
        },
        undefined,
        undefined,
        ctx,
      ),
    /E_TEST_INTEGRITY/,
    "test changes without reason are rejected",
  );
  await assert.rejects(
    () =>
      report.execute(
        "c5",
        {
          ...base,
          test_evidence: [{ ...evidence[0], skipped: 2 }],
          test_integrity: integrity,
        },
        undefined,
        undefined,
        ctx,
      ),
    /E_TEST_INTEGRITY/,
    "skipped tests need a declared reason",
  );
  await assert.rejects(
    () =>
      report.execute(
        "c6",
        { ...base, verification_level: "high", test_evidence: evidence, test_integrity: integrity },
        undefined,
        undefined,
        ctx,
      ),
    /E_TEST_EVIDENCE_REQUIRED/,
    "high risk needs acceptance_evidence",
  );
  await assert.rejects(
    () =>
      report.execute(
        "c7",
        {
          ...base,
          verification_level: "high",
          test_evidence: evidence,
          test_integrity: integrity,
          acceptance_evidence: [{ criterion_id: "AC1", result: "pass", evidence_type: "e2e", evidence: "登录流程通过" }],
        },
        undefined,
        undefined,
        ctx,
      ),
    /E_TEST_EVIDENCE_REQUIRED/,
    "high risk needs independent verification or a waiver",
  );
  assert.equal(
    calls.filter((call) => call.method === "report").length,
    0,
    "rejected reports never reach the Bridge",
  );

  const accepted = await report.execute(
    "c8",
    {
      ...base,
      verification_level: "high",
      test_evidence: evidence,
      test_integrity: integrity,
      test_changes: [{ files: ["tests/a.rs"], reason: "需求变更", spec_ref: "AC2", assertions_changed: true, coverage_preserved: true }],
      acceptance_evidence: [{ criterion_id: "AC1", result: "pass", evidence_type: "e2e", evidence: "登录流程通过" }],
      independent_verification: { by_worker_function: "verify", worker_id: "worker-2", result: "pass", refs: ["sess-2"] },
    },
    undefined,
    undefined,
    ctx,
  );
  const delivered = calls.filter((call) => call.method === "report").at(-1);
  assert.ok(delivered, "valid report reaches the Bridge");
  assert.equal(delivered.params.test_evidence.length, 1);
  assert.equal(delivered.params.test_integrity.no_gaming, true);
  assert.equal(delivered.params.acceptance_evidence.length, 1);
  assert.equal(delivered.params.independent_verification.worker_id, "worker-2");
  assert.ok(accepted.content[0].text.includes("delivered"));
  await close();

  // Whether code changed decides the evidence rule, not the worker's label.
  const verify = await loadExtension({
    role: "worker",
    env: { COPIE_PARENT_SESSION_ID: "parent-1", COPIE_WORKER_FUNCTION: "verify" },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: { ok: true } }),
  });
  await assert.rejects(
    () =>
      verify.pi.tools
        .get("subagent_report")
        .execute("c9", { message: "改了一行", kind: "result", code_changed: true }, undefined, undefined, testContext("worker-2")),
    /E_TEST_EVIDENCE_REQUIRED/,
    "a verify worker that changed code owes the same evidence as dev",
  );
  const verifyResult = await verify.pi.tools.get("subagent_report").execute(
    "c10",
    { message: "验证通过", kind: "result", summary: "验证通过" },
    undefined,
    undefined,
    testContext("worker-2"),
  );
  assert.ok(verifyResult.content[0].text.includes("delivered"));
  await verify.close();
}

async function scenarioStatusOutputCap() {
  const longOutput = `${"A".repeat(6000)}TAILMARK`;
  const { pi, close } = await loadExtension({
    role: "project",
    env: { COPIE_PROJECT_ID: "proj-a" },
    handler: (method) => {
      if (method === "config") return { result: configReply() };
      if (method === "status") {
        return {
          result: {
            children: [
              { session_id: "child-1", status: "running", label: "worker", last_output: longOutput },
            ],
          },
        };
      }
      return { result: {} };
    },
  });
  const result = await pi.tools.get("subagent_status").execute(
    "call-1",
    {},
    undefined,
    undefined,
    testContext("project-1"),
  );
  const text = result.content[0].text;
  assert.ok(text.includes("chars omitted"), "long output is elided in the middle");
  assert.ok(text.includes("TAILMARK"), "tail is kept");
  assert.ok(text.length < 3000, `status output stays bounded (${text.length})`);
  await close();
}

async function scenarioWriteLease() {
  const replies = [
    { granted: true, lease_id: "lease-1", stale: false, waited_ms: 0 },
    {
      granted: true,
      lease_id: "lease-2",
      stale: true,
      reason:
        "File activity: worker edited src/b.rs (just now). It changed after you last read it; read it again, then retry this edit.",
    },
    {
      granted: false,
      timeout: true,
      notice:
        "File activity: waited for worker to finish writing src/c.rs, then continued without the write lease.",
    },
  ];
  let reply = 0;
  const { pi, calls, close } = await loadExtension({
    role: "project",
    env: { COPIE_PROJECT_ID: "proj-a" },
    handler: (method) => {
      if (method === "config") return { result: configReply() };
      if (method === "file_check") return { result: { notice: null } };
      if (method === "file_lease") return { result: replies[reply++] };
      if (method === "file_touch" || method === "file_seen" || method === "file_release") {
        return { result: { ok: true, released: true } };
      }
      return { result: {} };
    },
  });
  await pi.emit("session_start");

  // A granted lease is released after the edit, and only after the touch lands.
  await pi.emit(
    "tool_call",
    { toolCallId: "call-1", toolName: "edit", input: { path: "src/a.rs" } },
    testContext("lead-1"),
  );
  const leaseCall = calls.find((call) => call.method === "file_lease");
  assert.ok(leaseCall, "edit asks for a write lease");
  assert.equal(leaseCall.params.path, "src/a.rs");
  assert.equal(typeof leaseCall.params.wait_ms, "number");
  assert.equal(leaseCall.params.session_id, undefined, "identity comes from the token, not params");
  await pi.emit(
    "tool_result",
    { toolCallId: "call-1", toolName: "edit", input: { path: "src/a.rs" }, isError: false },
    testContext("lead-1"),
  );
  const order = calls
    .map((call) => call.method)
    .filter((method) => method === "file_touch" || method === "file_release");
  assert.deepEqual(order, ["file_touch", "file_release"], "touch before release");
  assert.equal(
    calls.find((call) => call.method === "file_release").params.lease_id,
    "lease-1",
  );

  // A stale grant blocks the write and immediately gives the lease back.
  const blocked = await pi.emit(
    "tool_call",
    { toolCallId: "call-2", toolName: "write", input: { path: "src/b.rs" } },
    testContext("lead-1"),
  );
  assert.equal(blocked?.block, true, "a write after a stale read is refused");
  assert.ok(blocked.reason.includes("read it again"), blocked.reason);
  const releases = calls.filter((call) => call.method === "file_release");
  assert.equal(releases.at(-1).params.lease_id, "lease-2", "the stale lease is released");
  await pi.emit(
    "tool_execution_end",
    { toolCallId: "call-2", toolName: "write", args: { path: "src/b.rs" }, isError: true },
    testContext("lead-1"),
  );

  // A timeout never blocks; the tool runs and the model is told why.
  const sentBefore = pi.sent.length;
  const timedOut = await pi.emit(
    "tool_call",
    { toolCallId: "call-3", toolName: "edit", input: { path: "src/c.rs" } },
    testContext("lead-1"),
  );
  assert.equal(timedOut, undefined, "a wait timeout fails open");
  assert.equal(pi.sent.length, sentBefore + 1);
  assert.ok(pi.sent.at(-1).message.content.includes("without the write lease"));
  await pi.emit(
    "tool_execution_end",
    { toolCallId: "call-3", toolName: "edit", args: { path: "src/c.rs" }, isError: false },
    testContext("lead-1"),
  );

  // A successful read reports file_seen so a later change counts as stale.
  await pi.emit(
    "tool_result",
    { toolCallId: "read-1", toolName: "read", input: { path: "src/a.rs" }, isError: false },
    testContext("lead-1"),
  );
  assert.ok(
    calls.some((call) => call.method === "file_seen" && call.params.path === "src/a.rs"),
    "a successful read reports file_seen",
  );
  await close();
}

async function scenarioTaskDispatchAndSelfGuard() {
  const { pi, calls, close } = await loadExtension({
    role: "personal",
    handler: (method) => {
      if (method === "config") return { result: configReply() };
      if (method === "task_dispatch") {
        return {
          result: {
            session_id: "worker-9",
            label: "fix parser",
            status: "running",
            worker_function: "dev",
            cwd: "/repo",
            project_id: null,
          },
        };
      }
      return { result: {} };
    },
  });
  await pi.emit("session_start");
  assert.ok(pi.activeTools().includes("task_dispatch"));
  assert.ok(pi.activeTools().includes("subagent_send"));

  const ctx = testContext("personal-1");
  const dispatched = await pi.tools.get("task_dispatch").execute(
    "call-1",
    {
      cwd: "/repo",
      task: "fix parser",
      label: "fix parser",
      worker_function: "dev",
      goal: "fix the parser edge case",
      scope_in: ["src/parser.rs"],
      scope_out: ["tests"],
      acceptance_criteria: ["cargo test -p parser passes"],
      refs: ["src/parser.rs:10"],
      risk_level: "medium",
      test_commands: ["cargo test -p parser"],
      task_prompt: { identity: "parser edge-case engineer", rules: ["only edit parser.rs"] },
      skills: ["tdd", "systematic-debugging"],
    },
    undefined,
    undefined,
    ctx,
  );
  const call = calls.find((entry) => entry.method === "task_dispatch");
  assert.ok(call, "task_dispatch forwards to the bridge");
  assert.equal(call.params.cwd, "/repo");
  assert.equal(call.params.goal, "fix the parser edge case");
  assert.deepEqual(call.params.refs, ["src/parser.rs:10"]);
  assert.equal(call.params.risk_level, "medium");
  assert.deepEqual(call.params.test_commands, ["cargo test -p parser"]);
  assert.deepEqual(call.params.task_prompt, { identity: "parser edge-case engineer", rules: ["only edit parser.rs"] });
  assert.deepEqual(call.params.skills, ["tdd", "systematic-debugging"]);
  assert.ok(dispatched.content[0].text.includes("worker-9"));

  // Self-work limit: one small file edit is allowed in a turn.
  const allowed = await pi.emit(
    "tool_call",
    { toolCallId: "e1", toolName: "edit", input: { path: "src/a.rs" } },
    ctx,
  );
  assert.equal(allowed, undefined, "a single small edit is allowed");
  // A second file in the same turn is blocked with a dispatch hint.
  const second = await pi.emit(
    "tool_call",
    { toolCallId: "e2", toolName: "edit", input: { path: "src/b.rs" } },
    ctx,
  );
  assert.equal(second?.block, true, "a second file must be dispatched");
  assert.ok(second.reason.includes("task_dispatch"), second.reason);
  // Build/test commands after an edit are worker work.
  const testRun = await pi.emit(
    "tool_call",
    { toolCallId: "b1", toolName: "bash", input: { command: "cargo test -p parser" } },
    ctx,
  );
  assert.equal(testRun?.block, true, "build/test after an edit is worker work");
  assert.ok(testRun.reason.includes("task_dispatch"), testRun.reason);
  // A read-only shell command is still allowed.
  const readOnly = await pi.emit(
    "tool_call",
    { toolCallId: "b2", toolName: "bash", input: { command: "git status --short" } },
    ctx,
  );
  assert.equal(readOnly, undefined);
  // The self-work budget resets on the next turn.
  await pi.emit(
    "before_agent_start",
    { messageType: "user", prompt: "next", systemPromptOptions: { sections: {}, skills: [] } },
    ctx,
  );
  const nextTurn = await pi.emit(
    "tool_call",
    { toolCallId: "e3", toolName: "edit", input: { path: "src/c.rs" } },
    ctx,
  );
  assert.equal(nextTurn, undefined, "the self-work budget resets per turn");
  await close();
}

async function scenarioSkillFilter() {
  // Explicit dispatcher allowlist is always kept and wins over the default cap.
  const worker = await loadExtension({
    role: "worker",
    env: {
      COPIE_PARENT_SESSION_ID: "parent-1",
      COPIE_WORKER_FUNCTION: "verify",
      COPIE_TASK_SKILLS: "verify-db-migration,tdd",
    },
    handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
  });
  const event = {
    messageType: "user",
    prompt: "verify migrations",
    systemPromptOptions: {
      sections: {},
      skills: [
        { name: "playwright", description: "drive a browser for e2e testing" },
        { name: "verify-db-migration", description: "check migration safety" },
        { name: "tdd", description: "test driven development" },
        { name: "pdf", description: "extract text from pdf files" },
      ],
    },
  };
  await worker.pi.emit("before_agent_start", event, testContext());
  const names = event.systemPromptOptions.skills.map((skill) => skill.name);
  assert.ok(names[0] === "verify-db-migration" || names[0] === "tdd", `explicit first: ${names}`);
  assert.ok(names.includes("verify-db-migration"), `explicit skill kept: ${names}`);
  assert.ok(names.includes("tdd"), `explicit keyword kept: ${names}`);
  assert.ok(names.includes("playwright"), `relevant skill kept: ${names}`);
  assert.ok(!names.includes("pdf"), `unrelated skill dropped: ${names}`);
  assert.ok(names.length <= 6, `filtered list stays bounded: ${names}`);
  await worker.close();
}

async function scenarioContextMaintenance() {
  const directory = mkdtempSync(join(tmpdir(), "copie-overflow-"));
  try {
    const { pi, close } = await loadExtension({
      role: "worker",
      env: {
        COPIE_PARENT_SESSION_ID: "parent-1",
        COPIE_WORKER_FUNCTION: "dev",
        COPIE_TOOL_OVERFLOW_DIR: directory,
      },
      handler: (method) => (method === "config" ? { result: configReply() } : { result: {} }),
    });
    const longOutput = `HEAD-MARK\n${"line of tool output\n".repeat(600)}TAIL-MARK`;
    const mediumOutput = `MEDIUM-FIRST-LINE\n${"detail\n".repeat(80)}`;
    const messages = [{ role: "user", content: "run the checks" }];
    for (let turn = 0; turn < 6; turn += 1) {
      const callId = `call-${turn}`;
      messages.push({
        role: "assistant",
        content: [
          {
            type: "toolCall",
            id: callId,
            name: "bash",
            arguments: { command: `cargo test --case ${turn}` },
          },
        ],
      });
      let output = `turn ${turn} ok output\n${"small\n".repeat(turn === 4 ? 2 : 40)}`;
      let isError = false;
      if (turn === 0) output = longOutput;
      if (turn === 1) output = mediumOutput;
      if (turn === 1) isError = true;
      if (turn === 5) output = longOutput;
      messages.push({
        role: "toolResult",
        toolCallId: callId,
        toolName: "bash",
        content: [{ type: "text", text: output }],
        isError,
        details: { exitCode: isError ? 1 : 0 },
      });
    }
    const event = await pi.emit("context", { messages }, testContext("overflow-session"));
    assert.ok(event && Array.isArray(event.messages), "context hook rewrites long/old tool results");
    const next = event.messages;
    // Old turn 0 long output: saved to disk, context keeps head/tail + path.
    const oldLong = next[2].content[0].text;
    assert.ok(oldLong.startsWith("[copie tool overflow]"), oldLong.slice(0, 120));
    assert.ok(oldLong.includes("HEAD-MARK") && oldLong.includes("TAIL-MARK"), "head and tail kept");
    const longPath = oldLong.match(/saved to (\S+)/)?.[1];
    assert.ok(longPath && existsSync(longPath), `overflow file exists: ${longPath}`);
    assert.equal(readFileSync(longPath, "utf8"), longOutput, "overflow file keeps the full output");
    // Old turn 1 medium output: deterministic summary with command/status/first line/exit.
    const oldSummary = next[4].content[0].text;
    assert.ok(oldSummary.startsWith("[copie tool summary]"), oldSummary);
    assert.ok(oldSummary.includes("bash") && oldSummary.includes("cargo test --case 1"), oldSummary);
    assert.ok(oldSummary.includes("=> error") && oldSummary.includes("exit: 1"), oldSummary);
    assert.ok(oldSummary.includes("head: MEDIUM-FIRST-LINE"), oldSummary);
    assert.ok(oldSummary.includes("tail: detail"), oldSummary);
    const summaryPath = oldSummary.match(/full output: (\S+)/)?.[1];
    assert.ok(summaryPath && existsSync(summaryPath), `old summary output is saved: ${summaryPath}`);
    assert.equal(readFileSync(summaryPath, "utf8"), mediumOutput, "old summary keeps the full output retrievable");
    // Recent turn 4 small output is untouched.
    assert.equal(next[10].content[0].text, messages[10].content[0].text, "recent small output unchanged");
    // Recent turn 5 long output is overflowed too, but not summarized.
    const recentLong = next[12].content[0].text;
    assert.ok(recentLong.startsWith("[copie tool overflow]"), recentLong.slice(0, 120));
    // Idempotent: a second context pass leaves already-rewritten messages alone.
    const second = await pi.emit("context", { messages: next }, testContext("overflow-session"));
    assert.equal(second, undefined, "already-maintained messages are not rewritten again");
    await close();
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

async function scenarioStructuredBrief() {
  const { pi, calls, close } = await loadExtension({
    role: "project",
    env: { COPIE_PROJECT_ID: "proj-a" },
    handler: (method) => {
      if (method === "config") return { result: configReply() };
      if (method === "spawn") {
        return { result: { session_id: "worker-7", label: "fix parser", status: "running" } };
      }
      if (method === "swarm") {
        return {
          result: {
            swarm_id: "swarm-1",
            spawned: [
              { session_id: "worker-8", label: "one" },
              { session_id: "worker-9", label: "two" },
            ],
            failed: [],
          },
        };
      }
      return { result: {} };
    },
  });
  await pi.emit("session_start");
  const ctx = testContext("lead-1");
  const brief = {
    goal: "fix the parser edge case",
    scope_in: ["src/parser.rs"],
    scope_out: ["tests"],
    acceptance_criteria: ["cargo test -p parser passes"],
    refs: ["src/parser.rs:10"],
    test_commands: ["cargo test -p parser"],
    risk_level: "high",
  };
  const single = await pi.tools.get("subagent").execute(
    "s1",
    { task: "fix parser", label: "fix parser", worker_function: "dev", task_brief: brief },
    undefined,
    undefined,
    ctx,
  );
  const spawnCall = calls.find((entry) => entry.method === "spawn");
  assert.ok(spawnCall, "subagent calls control spawn");
  assert.deepEqual(spawnCall.params.task_brief, brief, "subagent forwards the structured brief");
  assert.ok(single.content[0].text.includes("worker-7"));

  const multiple = await pi.tools.get("swarm").execute(
    "s2",
    {
      worker_function: "dev",
      tasks: [
        { task: "one", label: "one", task_brief: { ...brief, goal: "one" } },
        { task: "two", label: "two", task_brief: { ...brief, goal: "two", risk_level: "low" } },
      ],
    },
    undefined,
    undefined,
    ctx,
  );
  const swarmCall = calls.find((entry) => entry.method === "swarm");
  assert.ok(swarmCall, "swarm calls control swarm");
  assert.equal(swarmCall.params.tasks.length, 2);
  assert.equal(swarmCall.params.tasks[0].task_brief.goal, "one");
  assert.equal(swarmCall.params.tasks[1].task_brief.risk_level, "low");
  assert.equal(swarmCall.params.tasks[1].task_brief.test_commands[0], "cargo test -p parser");
  assert.ok(multiple.content[0].text.includes("worker-8"));
  await close();
}

const SCENARIOS = {
  "personal-tools": scenarioPersonalTools,
  "project-tools": scenarioProjectTools,
  "worker-tools": scenarioWorkerTools,
  "legacy-tools": scenarioLegacyTools,
  "dynamic-sections": scenarioDynamicSections,
  "prompt-sections": scenarioPromptSections,
  "task-segment": scenarioTaskSegment,
  "compaction-hooks": scenarioCompactionHooks,
  "compact-threshold": scenarioCompactThreshold,
  "compact-fresh": scenarioCompactFresh,
  "file-touch": scenarioFileTouch,
  "write-lease": scenarioWriteLease,
  "task-dispatch": scenarioTaskDispatchAndSelfGuard,
  "tool-calls": scenarioToolCalls,
  "integrity-checks": scenarioIntegrityChecks,
  "status-output-cap": scenarioStatusOutputCap,
  "skill-filter": scenarioSkillFilter,
  "context-maintenance": scenarioContextMaintenance,
  "structured-brief": scenarioStructuredBrief,
};

async function main() {
  const selected = process.argv[2];
  if (selected) {
    const scenario = SCENARIOS[selected];
    if (!scenario) throw new Error(`unknown scenario: ${selected}`);
    await scenario();
    return;
  }
  const failures = [];
  for (const name of Object.keys(SCENARIOS)) {
    try {
      execFileSync(process.execPath, [SELF, name], { stdio: "pipe", env: { ...process.env } });
      console.log(`ok - ${name}`);
    } catch (error) {
      const stderr = String(error?.stderr || error?.message || error);
      console.error(`not ok - ${name}\n${stderr}`);
      failures.push(name);
    }
  }
  if (failures.length > 0) {
    throw new Error(`extension scenarios failed: ${failures.join(", ")}`);
  }
  console.log(`extension headless roundtrip: ${Object.keys(SCENARIOS).length} scenarios passed`);
}

main().catch((error) => {
  console.error(error?.stack || String(error));
  process.exit(1);
});
