#!/usr/bin/env node

import { createHash } from "node:crypto";
import { resolve } from "node:path";
import { parseArgs } from "node:util";

import { readMcpContract } from "./mcp-client.mjs";
import { canonicalJson } from "./mcp-proxy.mjs";

const sha256 = (text) => createHash("sha256").update(text, "utf8").digest("hex");

try {
  const { values, positionals } = parseArgs({
    options: { json: { type: "boolean" } },
    allowPositionals: true,
  });
  if (positionals.length !== 1 || !positionals[0]) {
    throw new Error("Usage: mcp-contract-hash.mjs [--json] <path-to-fallow-mcp>");
  }
  const { toolsListResult, instructions } = await readMcpContract(resolve(positionals[0]));
  if (typeof instructions !== "string") {
    throw new Error("initialize did not return an instructions string");
  }
  const hashes = {
    tools_list_sha256: sha256(canonicalJson(toolsListResult)),
    instructions_sha256: sha256(instructions),
  };
  if (values.json) {
    console.log(JSON.stringify(hashes));
  } else {
    for (const [key, hash] of Object.entries(hashes)) console.log(`${key} ${hash}`);
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
