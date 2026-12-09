// seahelm-pi-extension v3 — managed by seahelm. Do not edit; it is overwritten on launch.
//
// Reports Pi agent lifecycle to seahelm-core so a Pi pane shows precise
// running/idle status, and hands it each run's final reply, where a closing
// `::seahelm-suggest::` line becomes clickable buttons. Fire-and-forget: it
// never blocks or fails the agent, and silently no-ops when not launched
// inside a seahelm pane.
import { createConnection } from "node:net"

// Windows: node:net speaks named pipes, so only the default address differs —
// seahelm-core's per-user pipe, as seahelm-hook computes it.
const SOCK = process.env.SEAHELM_CORE_SOCKET || `\\\\.\\pipe\\seahelm-core-${process.env.USERNAME || "default"}`
// SEAHELM_PANE_ID is seahelm's stable pane id; SEAHELMD_SESSION carries the same
// value for panes created before that export existed.
const PANE = process.env.SEAHELM_PANE_ID || process.env.SEAHELMD_SESSION || ""

// `ctx` is Pi's per-event SessionManager handle. Its own session id/file are
// Pi's real resume handle (`pi --session <id>`) — PANE is only seahelm's pane
// name, not a Pi session Pi itself would recognize, so a resume built from it
// would silently fail to reattach the conversation.
function send(event, data, ctx) {
  if (!PANE) return
  let sessionId = PANE
  let sessionPath
  try {
    if (ctx && ctx.sessionManager) {
      sessionId = ctx.sessionManager.getSessionId?.() || PANE
      sessionPath = ctx.sessionManager.getSessionFile?.()
    }
  } catch {}
  let line
  try {
    line = JSON.stringify({
      jsonrpc: "2.0",
      id: "pi",
      method: "hook",
      params: {
        source: "pi",
        event,
        session_id: sessionId,
        session_path: sessionPath,
        seahelm_pane_id: PANE,
        cwd: process.cwd(),
        data: data || {},
      },
    }) + "\n"
  } catch {
    return
  }
  try {
    const sock = createConnection(SOCK)
    sock.on("error", () => {})            // socket absent / seahelm down — ignore
    sock.on("connect", () => sock.end(line))
    sock.setTimeout(2000, () => sock.destroy())
  } catch {}
}

// An assistant message's text parts joined (thinking and tool calls left
// out); "" for any other message.
function replyText(message) {
  if (!message || message.role !== "assistant") return ""
  const content = message.content
  if (typeof content === "string") return content
  if (!Array.isArray(content)) return ""
  return content
    .filter((part) => part && part.type === "text" && typeof part.text === "string")
    .map((part) => part.text)
    .join("")
}

export default function seahelm(pi) {
  // The run's last assistant text, sent with the stop as Claude Code's Stop
  // sends `last_assistant_message`: the core reads the suggestion line there.
  let lastReply = ""
  // The agent started working on the user's message → running.
  pi.on("agent_start", (_e, ctx) => {
    lastReply = ""
    send("user_prompt", { message: "Working" }, ctx)
  })
  pi.on("message_end", (e) => {
    const text = replyText(e && e.message)
    if (text.trim()) lastReply = text
  })
  // Tool calls keep the pane running and add activity detail.
  pi.on("tool_execution_start", (e, ctx) =>
    send("tool_use_start", { tool_name: (e && e.toolName) || "tool", tool_input: e && e.args }, ctx))
  pi.on("tool_execution_end", (e, ctx) =>
    send((e && e.isError) ? "tool_use_failed" : "tool_use_end", { tool_name: (e && e.toolName) || "tool" }, ctx))
  // Fully settled — no retry, compaction, or queued continuation → idle.
  // A run cut short with Escape offers nothing to click.
  pi.on("agent_settled", (e, ctx) => {
    const data = {}
    if (lastReply && !(e && e.aborted)) data.last_assistant_message = lastReply
    lastReply = ""
    send("agent_stop", data, ctx)
  })
}
