import { expect, test } from "vitest";

import { double } from "./double";

test("reads the text and the url of a source file", async () => {
  const text = await import("./double.ts?raw");
  const url = await import("./double.ts?url");
  expect(double(2)).toBe(4);
  expect(text.default).toBe("export const double = (value: number): number => value * 2;\n");
  expect(url.default).toContain("double.ts");
});
