// fallow-ignore-file
// Start each server binary of a folder and wait for the initialize answer.
import { execFileSync, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";

const folder = process.argv[2];
const version = execFileSync(join(folder, "fallow-multicall"), ["--version"], { encoding: "utf8" });
console.log(`fallow-multicall: ${version.trim()}`);
const answer = (name, lsp) =>
  new Promise((resolve, reject) => {
    const child = spawn(join(folder, name), [], { stdio: ["pipe", "pipe", "inherit"] });
    const timer = setTimeout(() => reject(new Error(`${name}: no answer`)), 60_000);
    let output = "";
    child.on("error", reject);
    child.stdout.on("data", (chunk) => {
      output += chunk;
      if (!/"id":1[,}]/u.test(output) || !output.includes('"result"')) return;
      clearTimeout(timer);
      child.kill();
      resolve(`${name}: answers initialize`);
    });
    const params = lsp
      ? { processId: null, rootUri: null, capabilities: {} }
      : { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "p", version: "1" } };
    const body = JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params });
    child.stdin.write(lsp ? `Content-Length: ${body.length}\r\n\r\n${body}` : `${body}\n`);
  });
for (const [name, lsp] of [
  ["fallow-lsp", true],
  ["fallow-mcp", false],
]) {
  if (existsSync(join(folder, name))) console.log(await answer(name, lsp));
}
