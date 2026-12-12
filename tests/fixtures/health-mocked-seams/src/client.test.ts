import { expect, it } from "vitest";

import { send } from "./client";

it("exports send", () => {
  expect(typeof send).toBe("function");
});
