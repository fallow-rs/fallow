import { expect, test } from "vitest";
import { three } from "./__tests__/helpers";
test("sum", () => expect(three()).toBe(3));
