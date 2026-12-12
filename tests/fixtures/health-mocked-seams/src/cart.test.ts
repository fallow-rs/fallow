import { expect, it } from "vitest";

import { cartTotal } from "./cart";

it("uses the real price", () => {
  expect(cartTotal(3)).toBe(30);
});
