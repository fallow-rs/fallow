import { describe, test } from "vitest";

// No test has an assertion, so each one is a low-signal smoke test. In each
// case the runner ID of the later test can differ from its place in the
// source, so fallow-core must not mark its test ID as exact.

// The formatted row has the runner title "row 1".
test.each([[1]])("row %i", () => {});
test("row 1", () => {});

// The branch registers its test only when the variable is set.
if (process.env.FALLOW_LOW_SIGNAL_UNSET_FLAG) test("conditional", () => {});
test("conditional", () => {});

// The rule does not read `skipIf`, but Vitest counts the skipped test.
test.skipIf(true)("x", () => {});
test("x", () => {});

// The helper registers its test where it is called.
const later = () => test("helper", () => {});
test("helper", () => {});
later();

// Vitest collects the test of a skipped suite.
describe.skip("skipped", () => {
  test("sub", () => {});
});
test("skipped > sub", () => {});

test("plain", () => {});
