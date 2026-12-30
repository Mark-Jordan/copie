import { readFileSync } from "node:fs";
import { join } from "node:path";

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


const AUTO_COMPACT_PERCENT = 80;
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
    if (typeof pi.getActiveTools !== "function" || typeof pi.setActiveTools !== "function") {
      return;
    }
    const active = new Set(pi.getActiveTools());
    for (const name of TOOL_NAMES) active.delete(name);
    // Tool matrix:
    // - Root session, subagents enabled: subagent + send/status/abort.
    // - Root session, swarm enabled: swarm + send/status/abort.
    // - Child session: only subagent_report, plus swarm_post when this child
    //   is a swarm worker. Child sessions never receive subagent, swarm, or
    //   management tools, so nesting is impossible from the extension.
    if (PARENT_SESSION_ID) {
      active.add("subagent_report");
      if (SWARM_TASK_ID) active.add("swarm_post");
      pi.setActiveTools(Array.from(active));
      return;
    }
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
  }

  pi.on("session_start", async () => {
    await syncTools();
  });

  pi.on("context", async (event, ctx) => {
    const settings = contextSettings(ctx);
    if (!Number.isInteger(settings.keep_recent_images)) return;
    const messages = pruneRetainedImages(event.messages || [], settings.keep_recent_images);
    if (messages !== event.messages) return { messages };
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
      if (percent < AUTO_COMPACT_PERCENT) return;
      if (usage.tokens === lastContextCompactionTokens) return;
      lastContextCompactionTokens = usage.tokens;
      contextCompactionPending = true;
      ctx.compact({
        onComplete: () => {
          contextCompactionPending = false;
        },
        onError: () => {
          contextCompactionPending = false;
        },
      });
    } catch {
      contextCompactionPending = false;
    }
  });

  pi.on("before_agent_start", async () => {
    await syncTools();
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

  pi.registerTool({
    name: "subagent",
    label: "Subagent",
    description:
      "Start a background subagent in its own pi session. The child appears under this session in the copie sidebar. It reports back automatically when it finishes, and you can message it at any time with subagent_send.",
    promptSnippet:
      "Start a background subagent session to work on a task in parallel; returns immediately with its session id",
    promptGuidelines: [
      "Use subagent to delegate a self-contained task to a child pi session. The child runs in the background and reports back to this session automatically when it finishes.",
      "Use subagent_send to send new instructions or questions to a running child, subagent_status to check progress, and subagent_abort to stop it.",
      "When you receive a message from a subagent, decide whether to reply with subagent_send or continue your own work.",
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
          model: session.model,
          thinking: session.thinking,
          task: params.task,
          label: params.label,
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
      "After swarm starts, use subagent_status to check progress and subagent_send to steer individual workers. They report back automatically.",
    ],
    parameters: {
      type: "object",
      properties: {
        tasks: {
          type: "array",
          description: "Tasks to run in parallel. Each task gets its own child pi session.",
          minItems: 1,
          maxItems: SWARM_MAX_TASKS,
          items: {
            type: "object",
            properties: {
              task: {
                type: "string",
                description: "Complete, self-contained task instructions for this worker.",
              },
              label: {
                type: "string",
                description: "Short label shown in the sidebar for this worker.",
              },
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
        return { task, label: label || undefined };
      });
      const result = await control(
        "swarm",
        {
          parent_session_id: session.id,
          parent_session_file: session.file,
          cwd: session.cwd,
          model: session.model,
          thinking: session.thinking,
          tasks,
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
            const output = compact(child.last_output, 1200);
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
      const text = lines.join("\n");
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
      "Send a progress update, question, or result to the parent session that started this subagent.",
    parameters: {
      type: "object",
      properties: {
        message: { type: "string", description: "The update or question for the parent session." },
        kind: {
          type: "string",
          enum: ["progress", "question", "result"],
          description: "Optional report kind.",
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
      const session = currentSession(ctx);
      const result = await control(
        "report",
        {
          parent_session_id: PARENT_SESSION_ID,
          session_id: session.id,
          label: AGENT_LABEL || undefined,
          message: params.message,
          kind: params.kind || "progress",
        },
        signal,
      );
      return {
        content: [{ type: "text", text: "Report delivered to the parent session." }],
        details: result,
      };
    },
  });
}
