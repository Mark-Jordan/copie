// Built-in copie Rust tool backend.
//
// Overrides pi's built-in read-only search tools with implementations served
// from the desktop bridge over the control channel. Same tool name, same
// description and parameters (taken from pi's own definition factories), only
// `execute` is replaced, so prompts and model behaviour stay unchanged.
//
// Off by default: only registers when COPIE_RUST_TOOLS=1, which the bridge
// sets from `[agents] rust_tools` in copie's config.

import { createLsToolDefinition } from "@earendil-works/pi-coding-agent";

const ENABLED = (process.env.COPIE_RUST_TOOLS || "") === "1";
const CONTROL_PORT = process.env.COPIE_CONTROL_PORT || "";
const SESSION_TOKEN = process.env.COPIE_SESSION_TOKEN || "";

async function control(method, params, signal) {
  if (!CONTROL_PORT) {
    throw new Error("copie control channel is not available");
  }
  const timeout = AbortSignal.timeout(120000);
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

export default function copieTools(pi) {
  if (!ENABLED) return;
  if (typeof pi.registerTool !== "function") return;
  const cwd = process.cwd();
  let installed = false;

  function install() {
    if (installed) return;
    if (typeof pi.getAllTools === "function") {
      const available = pi.getAllTools().some((tool) => tool?.name === "ls");
      if (!available) return;
    }
    installed = true;
    const definition = createLsToolDefinition(cwd);
    // Registering activates a tool; keep the session's active list as it was.
    const active = typeof pi.getActiveTools === "function" ? pi.getActiveTools() : null;
    pi.registerTool({
      ...definition,
      name: "ls",
      async execute(_toolCallId, params, signal, _onUpdate, ctx) {
        return control(
          "tool_ls",
          {
            path: params?.path,
            limit: params?.limit,
            cwd: ctx?.cwd || cwd,
          },
          signal,
        );
      },
    });
    if (active && typeof pi.setActiveTools === "function") {
      pi.setActiveTools(active);
    }
  }

  pi.on("session_start", () => install());
}
