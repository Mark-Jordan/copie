// Built-in pi-gui subagent bridge extension.
//
// Loaded into every pi process started by pi-gui. Tools stay inactive until
// the user enables Subagents or Swarm in Settings; child sessions additionally
// receive subagent_report so they can talk back to their parent at any time.

const CONTROL_PORT = process.env.PI_GUI_CONTROL_PORT || "";
const CONTROL_TOKEN = process.env.PI_GUI_CONTROL_TOKEN || "";
const PARENT_SESSION_ID = process.env.PI_GUI_PARENT_SESSION_ID || "";
const AGENT_LABEL = process.env.PI_GUI_AGENT_LABEL || "";
const SWARM_MAX_TASKS = 8;

const TOOL_NAMES = [
  "subagent",
  "swarm",
  "subagent_send",
  "subagent_status",
  "subagent_abort",
  "subagent_report",
];

async function control(method, params = {}, signal) {
  if (!CONTROL_PORT) {
    throw new Error("pi-gui subagent control channel is not available");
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
        "x-pi-gui-token": CONTROL_TOKEN,
      },
      body: JSON.stringify({ method, params }),
      signal: combined,
    });
  } catch (error) {
    throw new Error(`pi-gui control request failed: ${error?.message || error}`);
  }
  const text = await response.text();
  let payload = {};
  try {
    payload = text ? JSON.parse(text) : {};
  } catch {
    payload = {};
  }
  if (!response.ok || payload.error) {
    throw new Error(payload.error || `pi-gui control ${method} failed (${response.status})`);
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

export default function piGuiSubagents(pi) {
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
    const management = ["subagent_send", "subagent_status", "subagent_abort"];
    if (config.subagents) {
      active.add("subagent");
      for (const name of management) active.add(name);
    }
    if (config.swarm) {
      active.add("swarm");
      for (const name of management) active.add(name);
    }
    if (PARENT_SESSION_ID) active.add("subagent_report");
    pi.setActiveTools(Array.from(active));
  }

  pi.on("session_start", async () => {
    await syncTools();
  });

  pi.on("before_agent_start", async () => {
    await syncTools();
  });

  pi.registerTool({
    name: "subagent",
    label: "Subagent",
    description:
      "Start a background subagent in its own pi session. The child appears under this session in the pi-gui sidebar. It reports back automatically when it finishes, and you can message it at any time with subagent_send.",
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
      "Start several background subagent sessions at once under this session. Each task runs in its own pi session, appears under this session in the pi-gui sidebar, and reports back when it finishes. Use subagent_send, subagent_status, and subagent_abort with the returned session ids to coordinate them.",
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
      const settled = await Promise.allSettled(
        tasks.map((task) =>
          control(
            "spawn",
            {
              parent_session_id: session.id,
              parent_session_file: session.file,
              cwd: session.cwd,
              model: session.model,
              thinking: session.thinking,
              task: task.task,
              label: task.label,
            },
            signal,
          ),
        ),
      );
      const spawned = [];
      const failed = [];
      settled.forEach((outcome, index) => {
        if (outcome.status === "fulfilled") {
          spawned.push({ index, ...outcome.value });
        } else {
          failed.push({
            index,
            label: tasks[index].label || "",
            error: String(outcome.reason?.message || outcome.reason),
          });
        }
      });
      const lines = [];
      if (spawned.length > 0) {
        lines.push(
          `Swarm started ${spawned.length} worker${spawned.length === 1 ? "" : "s"}. Each runs in the background, appears under this session in the sidebar, and reports back when it finishes.`,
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
            `- task ${failure.index + 1}${failure.label ? ` ("${failure.label}")` : ""}: ${failure.error}`,
          );
        }
      }
      return {
        content: [{ type: "text", text: lines.join("\n") }],
        details: { spawned, failed },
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
      const text = rows.length
        ? rows
            .map((child) => {
              const output = compact(child.last_output, 1200);
              return `- ${child.session_id} [${child.status}] ${child.label || "subagent"}${
                output ? `\n  latest: ${output.replace(/\n/g, "\n  ")}` : ""
              }`;
            })
            .join("\n")
        : "No subagents have been started from this session.";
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
        content: [{ type: "text", text: `Abort requested for subagent ${params.session_id}.` }],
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
