import { describe, it } from "vitest";
import { applyDiscount } from "./index";

describe("checkout", () => {
  it("applies the discount", () => {
    applyDiscount(100);
  });
});
