"use client";
// Type-only imports of server-only modules. TypeScript removes them at build
// time, so no server-only code reaches the client bundle.
import type { Stats } from "node:fs";
import { type Dirent } from "node:fs";

export function FileSize(props: { stats: Stats; entry: Dirent }) {
  return <p>{props.entry.name}: {props.stats.size}</p>;
}
