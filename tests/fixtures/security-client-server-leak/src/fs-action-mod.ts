"use server";
import { readFileSync } from "node:fs";

function createAction<T extends (...args: never[]) => Promise<unknown>>(fn: T): T {
  return fn;
}

// A top-level "use server" module with a wrapped action export (as in
// next-safe-action) that imports node:fs and reads a secret env var. Next.js
// replaces client imports of "use server" modules with RPC stubs, so this
// module stops both server-only-import and client-server-leak reachability.
export const saveAudit = createAction(async (entry: string): Promise<string> => {
  const template = readFileSync("/etc/audit.tmpl", "utf8");
  return `${template}:${entry}:${process.env.AUDIT_SECRET ?? ""}`;
});
