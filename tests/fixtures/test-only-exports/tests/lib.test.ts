import { expect, it } from "vitest";
import type { TestPayload } from "../src/barrel";
import { viaBarrel } from "../src/barrel";
import { testOnlyFar } from "../src/lib";
import { sample } from "../src/__fixtures__/sample";
import { renderHelper } from "../src/testing/helpers";
import { toolSeam } from "../src/tool";

it("far", () => {
  const payload: TestPayload = { id: "1" };
  expect([payload.id, testOnlyFar(), sample, renderHelper(), viaBarrel(), toolSeam()]).toBeTruthy();
});
