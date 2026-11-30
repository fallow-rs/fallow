import { expect, test } from "vitest";
import { sum } from "./sum";

test("sum in a browser", () => {
  expect(sum(2, 2)).toBe(4);
});
