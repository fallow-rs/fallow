### Fixed

- **`fallow mutation` on Node 22.18 to 22.22 now loads plain CommonJS files in child processes that register async module loader hooks.** Before, when a child command started async loader hooks (for example a path alias loader with `node --import ./loader.mjs child.js`), the overlay `load` hook failed with `ERR_INVALID_RETURN_PROPERTY_VALUE`. Now the overlay hook reads the CommonJS file from disk and serves the mutant or the original file. On these Node versions, a child that uses `require` for JSON, uses `require.cache`, or uses `require` for a file that a loader such as tsx compiles still fails. Use Node 22.23 or later for these children.
  (Closes [#5877](https://github.com/fallow-rs/fallow/issues/5877))
  Thanks [@GGGODLIN](https://github.com/GGGODLIN) for the patch in [#5880](https://github.com/fallow-rs/fallow/pull/5880).
