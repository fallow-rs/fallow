import { expect, it, vi } from "vitest";

import { checkout } from "./checkout";

vi.mock("./pricing", () => ({ price: vi.fn(() => 1) }));
vi.mock("./client", () => ({ send: vi.fn() }));
vi.mock("./badge", () => ({ Badge: () => null }));

it("formats the total", () => {
  expect(checkout(2)).toContain("1");
});
