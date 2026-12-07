import assert from "node:assert/strict";
import { test } from "node:test";

import { decodeOverlay, encodeOverlay, overlayLookup } from "../src/runtime/overlay-payload.mjs";

const OVERLAY = new Map([
  ["/repo/src/a.ts", { source: "src/a.ts", target: "/run/files/src/a.ts", path: "/repo/src/a.ts" }],
  ["/repo/src/b c.ts", { source: "src/b c.ts", target: "/run/files/src/b c.ts" }],
]);

test("the payload is one string and decodes to the source and target of each entry", () => {
  const payload = encodeOverlay(OVERLAY);
  assert.equal(typeof payload, "string");
  assert.deepEqual(
    [...decodeOverlay(payload)],
    [
      ["/repo/src/a.ts", { source: "src/a.ts", target: "/run/files/src/a.ts" }],
      ["/repo/src/b c.ts", { source: "src/b c.ts", target: "/run/files/src/b c.ts" }],
    ],
  );
});

test("an empty overlay or a missing payload has no entries", () => {
  assert.equal(encodeOverlay(new Map()), "");
  assert.equal(decodeOverlay("").size, 0);
  assert.equal(decodeOverlay(undefined).size, 0);
  assert.equal(overlayLookup(null)("/repo/src/a.ts"), undefined);
});

test("the lookup gives the entry of a real path", () => {
  const lookup = overlayLookup(encodeOverlay(OVERLAY));
  assert.deepEqual(lookup("/repo/src/b c.ts"), {
    source: "src/b c.ts",
    target: "/run/files/src/b c.ts",
  });
  assert.equal(lookup("/repo/src/other.ts"), undefined);
});

test("an entry with a NUL in a path does not move the fields of the next entry", () => {
  const overlay = new Map([
    ["/repo/bad\0path", { source: "src/b.ts", target: "/run/files/src/b.ts" }],
    ["/repo/src/a.ts", { source: "src/a.ts", target: "/run/files/src/a.ts" }],
  ]);
  const lookup = overlayLookup(encodeOverlay(overlay));
  assert.deepEqual(lookup("/repo/src/a.ts"), {
    source: "src/a.ts",
    target: "/run/files/src/a.ts",
  });
});

test("an entry under node_modules is found", () => {
  const overlay = new Map([
    ["/repo/node_modules/lib/x.js", { source: "node_modules/lib/x.js", target: "/run/x.js" }],
  ]);
  assert.deepEqual(overlayLookup(encodeOverlay(overlay))("/repo/node_modules/lib/x.js"), {
    source: "node_modules/lib/x.js",
    target: "/run/x.js",
  });
});
