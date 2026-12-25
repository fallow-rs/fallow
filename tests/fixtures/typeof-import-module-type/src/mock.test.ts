import { test, vi } from "vitest";

vi.mock("./mockSpread", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./mockSpread")>()),
  read: 2,
}));

vi.mock("./mockRead", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./mockRead")>();
  return { ...actual, wrapped: actual.read };
});

test("loads the mocks", async () => {
  await import("./mockSpread");
  await import("./mockRead");
});
