import { afterAll, expect, test } from "vitest";

// The observer of `a > b` with the `>=` mutant, as the observe pass calls it.
const above = (a: number, b: number): boolean =>
  globalThis.__fallowMutation.o(a > b, () => [a, b], ["m9", () => a >= b]);

test("a", () => expect(above(0, 1)).toBe(false));

afterAll(() => {
  above(1, 1);
});
