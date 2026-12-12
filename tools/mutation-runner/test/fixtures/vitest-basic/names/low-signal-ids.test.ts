import { describe, test } from "vitest";

// No test has an assertion, so each one is a low-signal smoke test. The
// fallow-core low-signal test IDs and a Vitest dry run must both give the
// IDs in low-signal-ids.json.
describe("cart", () => {
  test("adds", () => {});
  test("adds", () => {});
});

// The skipped twin keeps the first number.
test.skip("gone", () => {});
test("gone", () => {});

// Both rows get the title "row"; the second row repeats the first.
test.each([[1], [1]])("row", (n) => {
  void n;
});

test("row", () => {});

// A lone surrogate becomes U+FFFD, so the two titles are equal.
test("lone \uD800", () => {});
test("lone \uD801", () => {});
