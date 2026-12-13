// installed by La Roca
// managed by `roca hooks install opencode`; reinstalling overwrites this file.
// Add your own extensions beside this file instead of editing it.
// ROCA_MANAGED_HOOK=session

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

export const RocaSessionContextPlugin = async ({ directory }) => {
  const bySession = new Map();

  return {
    "experimental.chat.system.transform": async (input, output) => {
      const sessionID = input.sessionID ?? "__global__";
      let body = bySession.get(sessionID);
      if (body === undefined) {
        body = await rocaSessionContext(directory);
        bySession.set(sessionID, body);
      }
      if (body.length === 0) return;
      output.system.push(body);
    },
  };
};
