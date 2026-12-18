import assert from "node:assert/strict";
import test from "node:test";

import { namePatternText } from "../src/adapters/child-process.mjs";

test("a NUL before digits is safe in a process argument and matches literally", () => {
  const pattern = namePatternText(["a\u000012", "b\0"]);
  assert.equal(pattern, "a\\u000012\\s*b\\u0000");
  const regex = new RegExp("^" + pattern + "$", "u");
  assert.ok(regex.test("a\u000012 b\0"));
  assert.ok(!regex.test("a12 b"));
});

test("line breaks, regex syntax and literal escape text survive name filtering", () => {
  const title = "a\n\r\u2028\u2029[.]\\u0000/\0";
  const pattern = namePatternText([title]);
  assert.ok(!pattern.includes("\0"));
  assert.ok(new RegExp(pattern, "u").test(title));
});
