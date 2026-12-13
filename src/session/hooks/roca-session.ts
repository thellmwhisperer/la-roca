// installed by La Roca
// managed by `roca hooks install pi`; reinstalling overwrites this file.
// Add your own extensions beside this file instead of editing it.
// ROCA_MANAGED_HOOK=session
// @ts-nocheck

import { execFile } from "node:child_process";

const ROCA = @ROCA@;
const ROCA_ARGS = @ROCA_ARGS@;

function rocaSessionContext(cwd) {
  return new Promise((resolve) => {
    execFile(
      ROCA,
      ROCA_ARGS,
      { cwd: cwd || process.cwd(), timeout: 15000, maxBuffer: 8 * 1024 * 1024 },
      (error, stdout) => resolve(error ? "" : String(stdout).trim()),
    );
  });
}

export default function (pi) {
  let pending;
  let injected = false;

  pi.on("session_start", (_event, ctx) => {
    injected = false;
    pending = rocaSessionContext(ctx?.cwd);
  });

  // A session's context is injected once, on its first turn: pi has no event
  // that adds a message before the operator has asked for anything.
  pi.on("before_agent_start", async () => {
    if (injected) return;
    injected = true;
    const body = await (pending ?? rocaSessionContext());
    if (!body) return;
    return {
      message: { customType: "roca-session", content: body, display: false },
    };
  });
}
