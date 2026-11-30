import { expect, test } from "vitest";
import { add } from "../src/math";

// Each test of `b` waits forever when this file ran before it in the same
// worker.
test("sets a global", () => {
  (globalThis as { fallowHangA?: boolean }).fallowHangA = true;
  expect(add(2, 3)).toBe(5);
});
