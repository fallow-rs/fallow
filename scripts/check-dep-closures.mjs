import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";

const workspaceCrates = "fallow-*";
const rules = {
  "fallow-types": ["tempfile", "rustix", "windows-sys"],
  "fallow-io": [workspaceCrates],
  "fallow-process": [
    workspaceCrates,
    "serde",
    "serde_json",
    "sha2",
    "tokio",
    "ed25519-dalek",
    "ml-dsa",
  ],
  "fallow-report-protocol": [workspaceCrates],
  "fallow-mutation": [workspaceCrates],
  "fallow-config": ["ureq", "rustls", "schemars"],
  "fallow-core": ["indicatif", "ureq", "rustls", "schemars"],
  "fallow-engine": ["colored", "schemars"],
  "fallow-output": ["schemars", "ureq", "rustls"],
};

// Cargo can exit successfully with empty stdout for a dev-only inverse query.
// Read package names from the flat forward tree. Ignore versions, paths and repeats.
export function packageNames(stdout) {
  return stdout
    .split(/\r?\n/u)
    .filter(Boolean)
    .map((line) => {
      const match = /^(\S+) v\d/u.exec(line);
      if (!match) throw new Error(`Unexpected cargo tree line: ${line}`);
      return match[1];
    });
}

function normalTree(crate) {
  // A separate invocation per root keeps Cargo from unifying their features.
  return execFileSync(
    "cargo",
    [
      "tree",
      "--locked",
      "-p",
      crate,
      "-e",
      "normal",
      "--target",
      "all",
      "--prefix",
      "none",
      "--color",
      "never",
    ],
    { cwd: new URL("../", import.meta.url), encoding: "utf8" },
  );
}

export function checkClosures(tree = normalTree) {
  const violations = [];
  for (const [crate, forbidden] of Object.entries(rules)) {
    const [root, ...dependencies] = packageNames(tree(crate));
    if (root !== crate) throw new Error(`Missing root package ${crate} in cargo tree`);
    for (const name of new Set(dependencies)) {
      if (
        forbidden.includes(name) ||
        (forbidden.includes(workspaceCrates) && name.startsWith("fallow-"))
      ) {
        violations.push(`${crate} depends on ${name}`);
      }
    }
  }
  return violations;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const violations = checkClosures();
  if (violations.length) {
    console.error(`Forbidden normal dependencies:\n  ${violations.join("\n  ")}`);
    process.exitCode = 1;
  }
}
