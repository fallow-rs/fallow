import { describe, expect, it, vi } from "vitest";
import { add, applyDiscount } from "./index";

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

describe("checkout", () => {
  it("applies the discount", () => {
    applyDiscount(100);
  });

  it("only checks mock calls", () => {
    const round = vi.spyOn(Math, "round");
    applyDiscount(100);
    expect(round).toHaveBeenCalledWith(90);
  });

  it("waits on a real timer", async () => {
    await sleep(5);
    expect(applyDiscount(100)).toBe(90);
  });

  it("checks wall-clock elapsed time", () => {
    const start = performance.now();
    applyDiscount(100);
    expect(performance.now() - start).toBeLessThan(100);
  });

  it.each([
    [1, 2, 3],
    [2, 3, 5],
    [1, 2, 3],
  ])("adds %i + %i", (a, b, expected) => {
    expect(add(a, b)).toBe(expected);
  });

  // fallow-ignore-next-line low-signal-test
  it("suppressed smoke test", () => {
    applyDiscount(50);
  });

  it("checks exact value", () => {
    expect(applyDiscount(100)).toBe(90);
  });
});
