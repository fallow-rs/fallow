import { expect, it } from "vitest";

import { Badge } from "./badge";

it("exports Badge", () => {
  expect(typeof Badge).toBe("function");
});
