import { appendFileSync } from "node:fs";
import { expect, test } from "vitest";
import { isPositive } from "../src/math";

test("fast", () => {
  appendFileSync(process.env.FALLOW_ORDER_LOG ?? "/dev/null", "fast\n");
  expect(isPositive(1)).toBe(true);
});
