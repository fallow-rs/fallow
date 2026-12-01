import { afterAll, expect, test } from "vitest";

import { run } from "./run.ts";

test("a", () => expect(true).toBe(true));

afterAll(() => run("rlate"));
