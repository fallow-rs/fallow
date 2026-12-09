import { describe, it } from "vitest";
import { verifyToken } from "./critical";

describe("auth", () => {
  it("smoke checks critical module", () => {
    verifyToken("abc");
  });
});
