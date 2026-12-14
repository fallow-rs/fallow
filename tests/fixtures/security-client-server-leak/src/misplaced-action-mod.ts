import { readFileSync } from "node:fs";
"use server";

// A misplaced "use server" directive after an import is ignored by RSC
// bundlers, so this module stays in the client cone and its node:fs import
// reports a server-only-import finding.
export async function loadTemplate(): Promise<string> {
  return readFileSync("/etc/audit.tmpl", "utf8");
}
