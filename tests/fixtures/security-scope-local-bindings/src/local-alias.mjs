import { createWriteStream as openStream } from "node:fs";

export const files = 17;

export function open() {
  const files = openStream;
  return files("/tmp/fixture-example");
}
