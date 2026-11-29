import { expect, test } from "vitest";
import { isNode } from "./modes";
import { isRetry } from "./levels";
import { isRound } from "./shapes";

test("modes", () => {
  expect(isNode("node")).toBe(true);
  expect(isRetry(1)).toBe(true);
  expect(isRound("round")).toBe(true);
});
