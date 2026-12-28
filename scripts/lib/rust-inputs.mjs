// The paths that can change the result of cargo fmt, Clippy or cargo-fallow.
// The list has two sources: `rustInputs` in hk.pkl and the `rust` path filter
// of ci.yml. So a push that starts the Rust jobs in CI also runs the Rust
// steps of the pre-push hook.

import { indentedBlock, isIgnoredLine, listedPaths } from "./windows-path-filter.mjs";

// The files that the two sources do not name: the files that define the Rust
// steps of the hook or pin their tools, the other names of the tool configs,
// and the files outside the crates that Rust code includes at build time.
const OTHER_INPUTS = [
  "hk.pkl",
  "mise.toml",
  "**/rust-toolchain",
  "**/rust-toolchain.toml",
  "**/rustfmt.toml",
  "**/.rustfmt.toml",
  "**/clippy.toml",
  "**/.clippy.toml",
  ".cargo/**",
  "contracts/**",
  "docs/backwards-compatibility.md",
  "docs/environment-variables.md",
  "scripts/hook-rust-push.mjs",
  "scripts/hook-cargo-fallow.sh",
  "scripts/lib/gate-pass.mjs",
  "scripts/lib/rust-inputs.mjs",
];

const hookPatterns = (hkPkl) => {
  const list = /^local rustInputs = List\(\n(.*?)^\)$/msu.exec(hkPkl)?.[1] ?? "";
  const patterns = [...list.matchAll(/^ {2}"([^"]+)",?$/gmu)].map(([, pattern]) => pattern);
  if (patterns.length === 0 || patterns.length !== list.split("\n").length - 1)
    throw new Error("hk.pkl has no rustInputs list in the known layout");
  return patterns;
};

/** The paths of the `rust` filter. Throws when one line has another layout. */
const workflowPatterns = (workflow) => {
  const block = indentedBlock(workflow, "rust", 12);
  const items = block.split("\n").slice(1);
  const patterns = listedPaths(block);
  if (patterns.length === 0 || patterns.length !== items.filter((l) => !isIgnoredLine(l)).length)
    throw new Error("ci.yml has no rust path filter in the known layout");
  return patterns;
};

/** Returns a test for a path, or throws on a glob form that it does not know. */
const matcherOf = (pattern) => {
  const has = (text) => /[*?[\]{}!]/u.test(text);
  const anyFolder = pattern.startsWith("**/") ? pattern.slice(3) : null;
  if (anyFolder?.startsWith("*.") && !has(anyFolder.slice(1)))
    return (path) => path.endsWith(anyFolder.slice(1));
  if (anyFolder !== null && !has(anyFolder))
    return (path) => path === anyFolder || path.endsWith(`/${anyFolder}`);
  if (pattern.endsWith("/**") && !has(pattern.slice(0, -3)))
    return (path) => path.startsWith(pattern.slice(0, -2));
  if (!has(pattern)) return (path) => path === pattern;
  throw new Error(`the Rust path filter does not know the glob form ${pattern}`);
};

/** Returns a function that tells if a changed path can affect a Rust gate. */
export const rustInputMatcher = ({ hkPkl, workflow }) => {
  const matchers = [...hookPatterns(hkPkl), ...workflowPatterns(workflow), ...OTHER_INPUTS].map(
    matcherOf,
  );
  return (path) => matchers.some((matches) => matches(path));
};
