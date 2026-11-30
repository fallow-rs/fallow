"use client";
// Several server-only imports. The type-only import comes first and is not a
// server-only import. The first value import names the module.
import type { Stats } from "node:fs";
import { cookies } from "next/headers";
import { execSync } from "node:child_process";

export function Mixed(props: { stats: Stats }) {
  return <p>{String(cookies())}{String(execSync("date"))}{props.stats.size}</p>;
}
