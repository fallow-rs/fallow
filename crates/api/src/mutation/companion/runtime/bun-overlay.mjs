// Generated from tools/mutation-runner/src/runtime/bun-overlay.mjs. Do not edit.
import { readFileSync } from "node:fs";
import { extname } from "node:path";

import { plugin } from "bun";

import { escapeRegExp, realPath } from "./child.mjs";

const LOADERS = { ".tsx": "tsx", ".jsx": "jsx", ".js": "js", ".mjs": "js", ".cjs": "js" };

/**
 * Serves the instrumented file of each overlay entry through a Bun plugin.
 * `overlay` is the map of `readOverlay`. Gives the set of the source paths
 * that the process loaded.
 */
export const serveBunOverlay = (overlay) => {
  const loaded = new Set();
  // The filter names each overlay file by its real path and by the path in the
  // map, so that no other file goes through the hook.
  const overlayPaths = [
    ...new Set([...overlay].flatMap(([real, entry]) => [real, entry.path ?? real])),
  ];
  if (overlayPaths.length === 0) return loaded;
  const filter = new RegExp(`^(?:${overlayPaths.map(escapeRegExp).join("|")})$`, "u");
  plugin({
    name: "fallow-mutation-overlay",
    setup(build) {
      build.onLoad({ filter }, (args) => {
        const entry = overlay.get(realPath(args.path));
        loaded.add(entry.source);
        return {
          contents: readFileSync(entry.target, "utf8"),
          loader: LOADERS[extname(args.path)] ?? "ts",
        };
      });
    },
  });
  return loaded;
};
