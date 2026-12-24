// Run with `bun --preload ./test/bun/preload.mjs ./test/bun/main.mjs`. Bun has
// its own Node-API implementation and loads the addon on its own path.

import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";

import { add } from "./subject.ts";

const path = fileURLToPath(new URL("subject.ts", import.meta.url));
assert.equal(add(1, 2), 3);
assert.deepEqual(globalThis.__coverage__[path].f, { 0: 1 });
assert.equal(globalThis.__fallow_wall_time__[path].f[0].samples, 1);
