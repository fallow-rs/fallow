import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";

const workspaceCrates = "fallow-*";
const schema = ["schemars", "schemars_derive"];
const companionRules = [
  "fallow-cli",
  "fallow-lsp",
  "fallow-mcp",
  "fallow-connect",
  "fallow-coverage-runner",
  "ureq",
  "rustls",
  "ring",
  "ml-dsa",
  ...schema,
];
const defaultRules = {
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
  "fallow-engine": ["colored", ...schema],
  "fallow-output": ["schemars", "ureq", "rustls"],
  "fallow-coverage-runner": [
    "fallow-cli",
    "fallow-type-aware",
    "fallow-similar",
    "fallow-lsp",
    "fallow-mcp",
  ],
  "fallow-connect": [
    "fallow-cli",
    "fallow-type-aware",
    "fallow-similar",
    "fallow-core",
    "fallow-lsp",
    "fallow-mcp",
  ],
  "fallow-type-aware": companionRules,
  "fallow-similar": companionRules,
  "fallow-cli": schema,
  "fallow-lsp": schema,
  "fallow-node": schema,
};

const directRules = {
  "fallow-cli": [
    "fallow-license",
    "fallow-v8-coverage",
    "fallow-cov-protocol",
    "oxc_coverage_instrument",
    "srcmap-sourcemap",
    "ureq",
    "rustls",
  ],
};

const minimalRules = {
  "fallow-coverage-runner": [
    "fallow-cli",
    "fallow-type-aware",
    "fallow-similar",
    "fallow-core",
    "fallow-lsp",
    "fallow-mcp",
  ],
  "fallow-type-aware": companionRules,
  "fallow-similar": companionRules,
  "fallow-engine": ["ureq", "rustls", "colored", ...schema],
  "fallow-cli": [
    "fallow-connect",
    "fallow-coverage-runner",
    "semver",
    "webpki-roots",
    "rustls-webpki",
    "aws-lc-rs",
    "aws-lc-sys",
    "ureq",
    "rustls",
    "http",
    "httpdate",
    "httparse",
    // The minimal CLI verifies Wire v1 manifests with pure-Rust ed25519-dalek.
    // Keep BoringSSL code from ring and post-quantum ml-dsa out of that build.
    "ring",
    "ml-dsa",
    "fallow-mutation",
    "fallow-mutation-runner",
    "fallow-license",
    "fallow-v8-coverage",
    "fallow-cov-protocol",
    "oxc_coverage_instrument",
    "srcmap-sourcemap",
    "open",
    "tokio",
    ...schema,
  ],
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

function normalTree(crate, flags) {
  // A separate invocation per root keeps Cargo from unifying their features.
  return execFileSync(
    "cargo",
    [
      "tree",
      "--locked",
      ...flags,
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
  return [
    ...checkRules(tree, defaultRules, []),
    ...checkRules(tree, directRules, ["--depth", "1"]),
    ...checkRules(tree, minimalRules, ["--no-default-features"]),
  ];
}

function checkRules(tree, rules, flags) {
  const violations = [];
  for (const [crate, forbidden] of Object.entries(rules)) {
    const [root, ...dependencies] = packageNames(tree(crate, flags));
    if (root !== crate) throw new Error(`Missing root package ${crate} in cargo tree`);
    for (const name of new Set(dependencies)) {
      if (
        forbidden.includes(name) ||
        (forbidden.includes(workspaceCrates) && name.startsWith("fallow-"))
      ) {
        violations.push(`${[crate, ...flags].join(" ")} depends on ${name}`);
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
