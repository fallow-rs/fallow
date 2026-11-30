import { expect, test } from "vitest";
import { add } from "../src/math";

// `b` fails when this file ran before it in the same worker. This file
// passes in each order.
test("sets a global", () => {
  (globalThis as { fallowOrderA?: boolean }).fallowOrderA = true;
  expect(add(2, 3)).toBe(5);
});
