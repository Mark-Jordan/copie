// Built-in pi-gui shell handoff extension.
//
// Pi delivers a steering message only after the assistant turn finishes its
// tool calls, so a long shell command blocked every message the user inserted
// while it ran. This extension overrides the built-in shell tools: when a
// steering message arrives during a foreground command, the command is moved
// to the background instead of awaited. The tool result tells the model the
// command is still running, the queued message reaches the model at once, and
// the command's exit is reported in a follow-up message.
//
// Background commands follow the session: pi kills the process trees it
// started when the session ends. A call marked keep_running (the user asked
// for it, or the model judged that the command must outlive the session) is
// spawned detached instead and keeps running.

import { spawn, spawnSync } from "node:child_process";
import {
  closeSync,
  existsSync,
  openSync,
  readSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Type } from "typebox";
import {
  createBashToolDefinition,
  createPowerShellToolDefinition,
} from "@earendil-works/pi-coding-agent";

const KEEP_RUNNING_PARAMETER = {
  type: "boolean",
  description:
    "Keep this command running after the session closes. Set it only when the user explicitly asked to keep the command, or when stopping it would break work that must survive this session.",
};

const MAX_PROGRESS_CHARS = 2000;
const MAX_REPORT_CHARS = 6000;
const POLL_MS = 100;

function truncateTail(text, limit) {
  if (text.length <= limit) return text;
  return `… (${text.length - limit} earlier characters omitted)\n${text.slice(-limit)}`;
}

function updateText(update) {
  if (!update || !Array.isArray(update.content)) return "";
  return update.content
    .map((block) => (block && typeof block.text === "string" ? block.text : ""))
    .join("\n");
}

function withKeepRunning(parameters) {
  return {
    ...parameters,
    properties: {
      ...(parameters?.properties ?? {}),
      keep_running: KEEP_RUNNING_PARAMETER,
    },
  };
}

function bashShell() {
  if (process.platform !== "win32") {
    for (const candidate of [process.env.SHELL, "/bin/bash", "/usr/local/bin/bash", "/usr/bin/bash"]) {
      if (candidate && candidate.includes("bash") && existsSync(candidate)) return candidate;
    }
    return existsSync("/bin/bash") ? "/bin/bash" : "bash";
  }
  for (const root of [process.env.ProgramFiles, process.env["ProgramFiles(x86)"]]) {
    if (!root) continue;
    const candidate = join(root, "Git", "bin", "bash.exe");
    if (existsSync(candidate)) return candidate;
  }
  return "bash";
}

function powershellShell() {
  const root = process.env.ProgramFiles;
  if (root) {
    const pwsh = join(root, "PowerShell", "7", "pwsh.exe");
    if (existsSync(pwsh)) return pwsh;
  }
  return "powershell.exe";
}

function killTree(pid) {
  if (!pid) return;
  if (process.platform === "win32") {
    const taskkill = join(process.env.SystemRoot || "C:\\Windows", "System32", "taskkill.exe");
    try {
      const child = spawn(taskkill, ["/F", "/T", "/PID", String(pid)], {
        stdio: "ignore",
        detached: true,
        windowsHide: true,
      });
      child.once("error", () => {});
    } catch {
      // Ignore failed cleanup; the process may already be gone.
    }
    return;
  }
  try {
    process.kill(-pid, "SIGKILL");
  } catch {
    try {
      process.kill(pid, "SIGKILL");
    } catch {
      // Process already dead.
    }
  }
}

/**
 * Shell operations for keep_running calls: the command runs in its own session
 * with its output in a temp file, so it survives the pi process exiting. The
 * file is polled for live progress while the session is alive.
 */
function detachedOperations(kind) {
  return {
    exec(command, cwd, { onData, signal, timeout, env }) {
      return new Promise((resolve, reject) => {
        const stamp = `${process.pid}-${Date.now()}-${Math.random().toString(36).slice(2)}`;
        const script = join(tmpdir(), `pi-gui-${kind}-${stamp}.${kind === "bash" ? "sh" : "ps1"}`);
        const log = join(tmpdir(), `pi-gui-${kind}-${stamp}.log`);
        writeFileSync(script, command);
        const scriptPath = process.platform === "win32" ? script.replace(/\\/g, "/") : script;
        const { shell, args } =
          kind === "powershell"
            ? {
                shell: powershellShell(),
                args: ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", scriptPath],
              }
            : { shell: bashShell(), args: [scriptPath] };
        let fd = "ignore";
        try {
          fd = openSync(log, "a");
        } catch {
          fd = "ignore";
        }
        let child;
        try {
          child = spawn(shell, args, {
            cwd,
            env,
            detached: true,
            stdio: ["ignore", fd, fd],
            windowsHide: true,
          });
        } catch (error) {
          reject(error);
          return;
        }
        child.unref();
        let offset = 0;
        const flush = () => {
          try {
            const size = statSync(log).size;
            if (size <= offset) return;
            const reader = openSync(log, "r");
            const buffer = Buffer.alloc(size - offset);
            readSync(reader, buffer, 0, buffer.length, offset);
            closeSync(reader);
            offset = size;
            onData?.(buffer.toString("utf8"));
          } catch {
            // The temp log may already be gone during a shutdown.
          }
        };
        const poll = setInterval(flush, POLL_MS);
        let settled = false;
        let timeoutHandle;
        const finish = (settle) => {
          if (settled) return;
          settled = true;
          clearInterval(poll);
          if (timeoutHandle) clearTimeout(timeoutHandle);
          flush();
          try {
            rmSync(script, { force: true });
            rmSync(log, { force: true });
          } catch {
            // Best-effort cleanup only.
          }
          settle();
        };
        const abort = () => {
          killTree(child.pid);
          finish(() => reject(new Error("aborted")));
        };
        if (signal) {
          if (signal.aborted) {
            abort();
            return;
          }
          signal.addEventListener("abort", abort, { once: true });
        }
        if (Number.isFinite(timeout) && timeout > 0) {
          timeoutHandle = setTimeout(() => {
            killTree(child.pid);
            finish(() => reject(new Error(`timeout:${timeout}`)));
          }, timeout * 1000);
        }
        child.once("error", (error) => finish(() => reject(error)));
        child.once("close", (code) => finish(() => resolve({ exitCode: code ?? 1 })));
      });
    },
  };
}

export default function piGuiBash(pi) {
  const tasks = new Map();
  let nextId = 1;

  function startTask(kind, params) {
    const task = {
      id: `shell-${nextId++}`,
      kind,
      command: String(params.command ?? ""),
      startedAt: Date.now(),
      controller: new AbortController(),
      running: true,
      background: false,
      detach: null,
    };
    task.detachSignal = new Promise((resolve) => {
      task.detach = resolve;
    });
    task.moveToBackground = (reason) => {
      if (!task.running) return;
      task.running = false;
      task.background = true;
      task.detach({ detached: true, reason });
    };
    task.kill = () => {
      try {
        task.controller.abort();
      } catch {
        // Already finished.
      }
    };
    return task;
  }

  function movedResult(task, reason, lastText) {
    const parts = [`Command moved to the background ${reason} and is still running (${task.id}).`];
    const progress = lastText.trim();
    if (progress) parts.push(`Output so far:\n${truncateTail(progress, MAX_PROGRESS_CHARS)}`);
    parts.push(
      `Answer the user now and do not start this command again. Its result arrives in a follow-up message when ${task.id} exits. Use bash_task with action "kill" and id "${task.id}" to stop it.`,
    );
    return {
      content: [{ type: "text", text: parts.join("\n\n") }],
      details: { backgroundTaskId: task.id, command: task.command },
    };
  }

  function backgroundFinished(task, outcome) {
    tasks.delete(task.id);
    const seconds = ((Date.now() - task.startedAt) / 1000).toFixed(1);
    let body;
    if (outcome.error) {
      body = `error: ${outcome.error?.message || outcome.error}`;
    } else {
      const text = (outcome.result?.content ?? [])
        .map((block) => (typeof block?.text === "string" ? block.text : ""))
        .join("\n")
        .trim();
      body = truncateTail(text, MAX_REPORT_CHARS) || "(no output)";
    }
    const content = `[Background command ${task.id} (${task.kind} ${task.command}) finished after ${seconds}s]\n\n${body}`;
    try {
      pi.sendMessage(
        { customType: "pi-gui-bash", content, display: true },
        { deliverAs: "steer", triggerTurn: true },
      );
    } catch {
      // The session is shutting down.
    }
  }

  function registerShellTool(name, createDefinition) {
    const available = typeof pi.getAllTools === "function"
      ? pi.getAllTools().some((tool) => tool?.name === name)
      : name === "bash";
    if (!available) return;
    const normal = createDefinition(process.cwd());
    const keep = createDefinition(process.cwd(), { operations: detachedOperations(name) });
    // Registering activates a tool. Keep the session's active list as it was,
    // so a setup that leaves a shell tool out does not get it back.
    const active = typeof pi.getActiveTools === "function" ? pi.getActiveTools() : null;
    pi.registerTool({
      ...normal,
      name,
      parameters: withKeepRunning(normal.parameters),
      async execute(toolCallId, params, signal, onUpdate, ctx) {
        const keepRunning = params.keep_running === true;
        const definition = keepRunning ? keep : normal;
        const task = startTask(name, params);
        tasks.set(task.id, task);
        const args = { command: params.command };
        if (params.timeout !== undefined) args.timeout = params.timeout;
        const abort = () => task.kill();
        // A keep_running command must outlive the session, and pi aborts every
        // running tool when the session ends, so it ignores the run's signal.
        if (!keepRunning && signal) {
          if (signal.aborted) abort();
          else signal.addEventListener("abort", abort, { once: true });
        }
        let lastText = "";
        const forward = (update) => {
          lastText = updateText(update);
          if (task.running) onUpdate?.(update);
        };
        const run = definition.execute(toolCallId, args, task.controller.signal, forward, ctx);
        let outcome;
        try {
          outcome = await Promise.race([
            run.then(
              (result) => ({ result }),
              (error) => ({ error }),
            ),
            task.detachSignal,
          ]);
        } finally {
          task.running = false;
          signal?.removeEventListener?.("abort", abort);
        }
        if (outcome.detached) {
          run.then(
            (result) => backgroundFinished(task, { result }),
            (error) => backgroundFinished(task, { error }),
          );
          return movedResult(task, outcome.reason, lastText);
        }
        tasks.delete(task.id);
        if (outcome.error) throw outcome.error;
        return outcome.result;
      },
    });
    if (active && typeof pi.setActiveTools === "function") pi.setActiveTools(active);
  }

  // Steering input only: a follow-up is meant to wait for the turn to finish.
  pi.on("input", (event) => {
    if (event?.source === "extension") return;
    if (event?.streamingBehavior !== "steer") return;
    for (const task of Array.from(tasks.values())) {
      task.moveToBackground("because a new user message arrived");
    }
    return { action: "continue" };
  });

  pi.registerTool({
    name: "bash_task",
    label: "bash tasks",
    description:
      "List shell commands that are still running, or stop one of them. Commands moved to the background while you answered the user stay here.",
    promptSnippet: "List or stop background shell commands",
    parameters: Type.Object({
      action: Type.Union([Type.Literal("list"), Type.Literal("kill")]),
      id: Type.Optional(Type.String({ description: "Task id to stop, for action kill" })),
    }),
    async execute(_toolCallId, params) {
      if (params.action === "list") {
        const rows = Array.from(tasks.values()).map(
          (task) => `${task.id}: ${task.background ? "background" : "foreground"} ${task.command}`,
        );
        return {
          content: [{ type: "text", text: rows.length ? rows.join("\n") : "No shell commands are running." }],
        };
      }
      const task = tasks.get(String(params.id ?? ""));
      if (!task) {
        return {
          content: [{ type: "text", text: `No shell task named ${params.id}.` }],
          isError: true,
        };
      }
      task.kill();
      return { content: [{ type: "text", text: `Stopped ${task.id}.` }] };
    },
  });

  let installed = false;
  pi.on("session_start", () => {
    if (installed) return;
    installed = true;
    registerShellTool("bash", createBashToolDefinition);
    if (process.platform === "win32") {
      registerShellTool("powershell", createPowerShellToolDefinition);
    }
  });
}
