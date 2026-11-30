import { expect, test } from "vitest";
import { add } from "../src/math";

const waitAfterA = async (): Promise<void> => {
  if ((globalThis as { fallowHangA?: boolean }).fallowHangA) await new Promise(() => {});
};

for (const name of ["first", "second", "third", "fourth"]) {
  test(`waits after a: ${name}`, async () => {
    await waitAfterA();
    expect(add(1, 1)).toBe(2);
  });
}
