import { expect, test } from "bun:test";

import { drain, pause, settle, shout, spin, wallSpin } from "../src/faults";

test("settles", () => {
  expect(settle(1)).toBe(1);
});

test("pauses", async () => {
  await pause();
});

test("shouts", () => {
  expect(shout("a")).toBe("A");
});

test("spins", () => {
  expect(spin(3)).toBe(3);
});

test("drains", () => {
  expect(drain(3)).toBe(3);
});

test("wall spins", () => {
  expect(wallSpin()).toBe(1);
});
