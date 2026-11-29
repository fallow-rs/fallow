import { appendFileSync } from "node:fs";
import { expect, test } from "vitest";
import { add } from "../src/math";

// Slower than fast.test.ts, so the default sequencer runs this file first.
test("slow", async () => {
  appendFileSync(process.env.FALLOW_ORDER_LOG ?? "/dev/null", "slow\n");
  await new Promise((resolve) => setTimeout(resolve, 80));
  expect(add(2, 3)).toBe(5);
});
