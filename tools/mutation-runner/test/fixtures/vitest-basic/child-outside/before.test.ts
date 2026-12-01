import { beforeAll, expect, test } from "vitest";

import { run } from "./run.ts";

beforeAll(() => run("rbefore", "b1"));

test("a", () => expect(true).toBe(true));
