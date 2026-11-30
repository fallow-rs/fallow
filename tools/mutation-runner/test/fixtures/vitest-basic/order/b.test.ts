import { expect, test } from "vitest";
import { add } from "../src/math";

test("expects no run of a before it", () => {
  expect((globalThis as { fallowOrderA?: boolean }).fallowOrderA).toBeUndefined();
  expect(add(4, 3)).toBe(7);
});
