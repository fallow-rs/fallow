# Security Policy

## Reporting a Vulnerability

If you discover a security vulnerability in fallow, please report it responsibly via [GitHub's private vulnerability reporting](https://github.com/fallow-rs/fallow/security/advisories/new) instead of opening a public issue. If you cannot use GitHub, send the report by email to [security@fallow.tools](mailto:security@fallow.tools).

You should receive a response within 48 hours. Please include:

- A description of the vulnerability
- Steps to reproduce it
- Any relevant version or configuration information

## Supported versions

Only the latest minor release of fallow receives security fixes. A fix ships as a patch release of that minor. When a new minor release ships, the previous minor no longer receives security fixes. To get a fix, upgrade to the latest release.

## Code scanning policy

CodeQL analyzes every pull request and every push to `main`. The `Analyze` checks are required on `main`, so a pull request cannot merge while CodeQL reports a new high or critical finding.

- High and critical findings block the merge. The author fixes them before the pull request merges.
- Medium findings are fixed, or dismissed with a written reason, within 30 days.
- Low findings are fixed or dismissed during routine maintenance.
- A dismissal always states the reason in the alert, for example "false positive" or "used in tests only".

## Vulnerability exploitability (VEX)

The file [`.vex/openvex.json`](.vex/openvex.json) is an OpenVEX document. It states that fallow is not affected by each advisory that the repository ignores in its `osv-scanner.toml` files, with the reason for each. Run `node scripts/generate-vex.mjs` to regenerate it after you change an ignore entry. The `osv-scanner ignores` workflow runs `node scripts/check-osv-ignores.mjs` on each push to `main` and every week. A release waits for it to pass. It fails when an ignore entry matches no advisory in the lockfile next to it, for example after a dependency bump fixed the advisory. The `deny.toml` file ignores no advisories.

## Software bill of materials

Each release publishes one CycloneDX SBOM per target platform on the GitHub Release, named `fallow-<target>.cdx.json`.

## Scope

Loading a static JSON or TOML config never starts a JavaScript runtime. fallow analyzes source files and `package.json` without running project code unless a host explicitly opts in to a JavaScript or TypeScript code config (`fallow.config.{ts,mts,js,mjs}`). Analysis can write caches and requested reports; `fallow fix` edits files only in the analyzed project and refuses automatic edits to code configs. Ordinary analysis makes no config network requests. A host must explicitly trust remote config inheritance with `--allow-remote-extends` or the typed `ConfigLoadOptions` API before fallow fetches an `https://` extends target.

The analysis crates (`fallow-core`, `fallow-extract`, `fallow-graph`) use `#![cfg_attr(not(test), deny(clippy::disallowed_methods))]` to prohibit `std::process::Command::new`. They and `fallow-config` cannot depend on `fallow-code-mode`, enforced by the `static-analysis-crates-do-not-depend-on-code-mode` workspace boundary rule. Git operations run from `fallow-engine` with a scrubbed environment (`git_env::clear_ambient_git_env`). These operations use `git` for `--changed-since`, churn history, and repository-state queries. Optional type-aware, similar-code, and opt-in code-config evaluation launch worker or companion programs through the engine and API layer.

A `package.json` lifecycle script is read as data and never run. The regression test `safe_analysis` asserts that a `postinstall` sentinel never fires during analysis.

With `--runtime-coverage`, fallow finds the `fallow-cov` sidecar in fixed install locations only, and it starts no package manager or other program for this lookup. A package manager reads config from the analyzed root (for example `.yarnrc` `yarn-path` or `.pnpmfile.cjs`), so starting one would run project code. Fallow verifies the Ed25519 signature of the sidecar before it starts it. The integration test `sidecar_discovery_spawn_tests` puts fake package managers first on `PATH` and asserts that none of them starts. The unit test `runtime_coverage_module_spawns_only_the_verified_sidecar` asserts that the sidecar is the only program that `crates/coverage-runner/src/health/coverage.rs` starts. `fallow coverage setup` runs the project's package manager only to install the sidecar, after the user accepts the prompt or passes `--yes`. That install runs in the project and can run its config and install scripts, as the same command typed by hand does.

## Threat model

The primary security boundary is the project root passed via `--root` (or the discovered config's directory). fallow walks files under that root and reads `package.json`, source files, lockfiles, and CI configs found within it.

Config-sourced glob patterns (`entry`, `ignorePatterns`, `dynamicallyLoaded`, `duplication.ignore`, `health.ignore`, `overrides[].files`, `ignoreExports[].file`, `ignoreCatalogReferences[].consumer`, `boundaries.zones[].{patterns, root, autoDiscover}`) are validated against absolute paths, `..` traversal segments, and invalid glob syntax at config load time. The same validation applies to every glob-bearing field on inline `framework[]` plugin definitions and on external plugin files discovered from `.fallow/plugins/`, root-level `fallow-plugin-*.{toml,json,jsonc}`, or paths listed in the `plugins:` config field, including patterns nested inside `detection` combinators (`all`, `any`). Invalid patterns cause `fallow` to exit with code 2 before walking the filesystem, so a malicious `.fallowrc.json` or plugin file shipped in a PR cannot smuggle absolute or traversal globs into a CI run. See issue [#463](https://github.com/fallow-rs/fallow/issues/463) for the original report.

The config keys that name one file (`codeowners`, `health.coverage`, `baselines.deadCode`, `baselines.health` and `baselines.duplication`) take a relative path from the project root, or an absolute path. A `..` segment is allowed, so the config of a monorepo package can name a file at the repository root. The project load walks each path on disk and refuses a path that leaves the project scope base, by text or through a link, also with exit code 2. The scope base is the git top level of the root. A top level above the root at the home directory or above it does not count. Without a git checkout, the scope base is the nearest workspace root above the root that lists the root as a member (a `pnpm-workspace.yaml`, or a `package.json` with `workspaces`), below the home directory. Else it is the root itself. The CLI flags and environment variables that override these keys come from the user, and fallow does not check them.

Workspace globs from `package.json` `workspaces`, `pnpm-workspace.yaml` `packages`, `deno.json` `workspace`, and the fallow config `workspaces.patterns` get a similar check. An entry that is absolute, or whose `..` segments lead above the project root, is skipped before fallow reads the disk, so fallow does not expand it outside the root. npm, pnpm, and yarn accept a `../` workspace entry, so such an entry does not cause exit code 2. A `workspace-glob-outside-root` diagnostic names the entry and the file that declares it, never a path outside the root. A `..` that stays inside the root, as in `packages/../libs/*`, is kept. A symlinked directory inside the root that points outside is never added as a workspace, because each workspace directory must canonicalize to a path under the root.

Fallow refuses remote config inheritance by default, including for configs it finds in a repository. Trusted CLI callers can permit it for one invocation with `--allow-remote-extends`. API, NAPI, and LSP hosts apply the same policy per call. An environment variable or a process-wide setting cannot grant permission. Sealed configs always reject remote URLs and `npm:` references.

After opt-in, `fallow-engine` supplies the default HTTPS fetcher for the CLI and other engine callers. This fetcher enforces HTTPS on redirects, limits the response size, and applies the timeout from `FALLOW_EXTENDS_TIMEOUT_SECS`. Direct `fallow-config` callers must supply a `RemoteExtendsFetcher` with `ConfigLoadOptions::new(true).with_remote_fetcher(fetcher)`. A custom fetcher must enforce HTTPS on redirects and respect the time limit.

Rule packs (the `rulePacks` config key) are pure declarative data: loading a pack never executes project code, pack paths must resolve inside the project root, and rule globs go through the same validation as config-sourced globs (exit 2 on any invalid pack before analysis). If a future version ever adds executable checks to rule packs, they will sit behind an explicit trust opt-in, never default-on.

### JavaScript and TypeScript code configs

JavaScript and TypeScript config files (`fallow.config.ts`, `fallow.config.mts`, `fallow.config.js`, `fallow.config.mjs`) execute arbitrary project code when evaluated, so fallow never executes them by default.

- **CLI (`Surface::Cli`)**: default trust is unset. Unset skips discovered code configs with a notice, continues searching for static configs, and refuses explicit `--config fallow.config.{ts,mts,js,mjs}` with exit code 2 (`FALLOW_CODE_CONFIG_UNTRUSTED`). Opt in with `--code-config allow` or `FALLOW_CODE_CONFIG=allow`, or fail closed with `--code-config deny` or `FALLOW_CODE_CONFIG=deny`. Without a repository marker (`.git`, `.hg`, `.svn`), discovery accepts a code config only in the analysis root itself and never climbs parent directories.
- **LSP and VS Code (`Surface::Lsp`)**: default trust is `deny`. A denied or failing code config publishes one diagnostic on the config file and emits zero analysis diagnostics without falling back to defaults. The VS Code settings `fallow.lspPath`, `fallow.codeConfig`, and `fallow.allowRemoteExtends` use `machine` scope, appear in `restrictedConfigurations`, and read `globalValue` only. Both `fallow.codeConfig` and `fallow.allowRemoteExtends` require VS Code Workspace Trust. `fallow.setBaselineAtHead` requires VS Code Workspace Trust, scrubs `GIT_*` environment variables, and passes hardened Git flags. `findBinaryInPath` skips relative `PATH` entries and directories inside untrusted workspaces, and workspace-local binaries are skipped in Restricted Mode. Every analysis, fix, and license CLI subprocess the extension spawns receives the case-insensitively scrubbed `FALLOW_CODE_CONFIG` policy and drops CLI-only environment variables; license commands run in the home directory with `FALLOW_CODE_CONFIG=deny`.
- **MCP (`Surface::Mcp`)**: default trust is `deny`, and tool schemas expose no trust parameter. A host can opt in only via `FALLOW_CODE_CONFIG=allow` in the server environment. Even with `FALLOW_CODE_CONFIG=allow` and `FALLOW_MCP_ALLOW_ANY_ROOT=1`, the server refuses both explicit and discovered code configs outside the allowed root scope.
- **Node and Rust APIs (`Surface::Node`, `Surface::Api`)**: default trust is `deny`. Callers opt in per call with `codeConfig: "allow"` or `AnalysisOptions::code_config = Some(CodeConfigTrust::Allow)`.
- **Bundled CI integrations**: the GitHub Action and GitLab template force `FALLOW_CODE_CONFIG=deny` before the first `fallow` invocation and reject explicit `--code-config allow` arguments on untrusted events (`pull_request_target`, `issue_comment`, `workflow_run`, and fork merge requests running in the target project).
- **Worker execution can include both revisions.** With `allow`, Fallow runs the config in a separate process with the rights of the user. When Fallow compares revisions, it can also run the config from the base revision if the config or its inputs differ. An MCP caller can select that revision. Trust both revisions before you enable code configs.
- **A config can read files that the user can read.** Fallow searches absolute entries on `PATH` for Node.js 22.6 or later, Bun 1.1 or later, or Deno 2.0 or later. Fallow sets no permission restrictions for Node.js or Bun. It adds `--experimental-strip-types` for Node.js 22.6 through 22.17 and 23.0 through 23.5. It starts Deno with `run --allow-read --allow-env --allow-sys --no-prompt`.
- **Fallow limits the worker environment.** Fallow passes only `PATH`, `HOME`, `USERPROFILE`, `TMPDIR`, `TEMP` and `TMP` from the parent environment. On Windows it also passes `SYSTEMROOT`. Coverage builds also pass `LLVM_PROFILE_FILE`. Fallow uses the same environment to check the runtime version. Both `process.env` and `ctx.env.get` see the worker environment. The runtime or the config can add variables.
- **Node.js starts without the parent's `NODE_OPTIONS`.** Yarn Plug'n'Play imports can fail if they require a loader from this variable. Use relative imports or install dependencies in `node_modules`.
- **Fallow validates the result.** It checks the returned JSON against the same schema and glob rules as a static config. It rejects `extends` chains that refer to code configs (`FALLOW_CODE_CONFIG_EXTENDS`).

On `fallow-rs/fallow`'s own GitHub Actions setup, the `approval_policy: first_time_contributors` setting requires maintainer approval before a first-time contributor's PR runs CI, which further narrows the realistic attack window. Self-hosted forks should configure a similar approval policy when running `fallow` on untrusted PR content.

## Build-time trust boundary

The threat model above covers fallow at runtime (analyzing a project). A separate boundary applies when *building* fallow itself. Cargo build scripts (`build.rs`) and procedural macros execute arbitrary code at build time, on CI and on the release runner that holds the binary-signing key. This is a distinct, higher-stakes surface from the runtime one, and `npm --ignore-scripts` (which guards the npm-wrapper install) does nothing for it.

The Cargo dependency graph is gated by `cargo-deny` (`deny.toml`, run in CI):

- RUSTSEC advisories deny by default (cargo-deny v2), and `yanked = "deny"` rejects yanked crates, an early signal of a withdrawn or compromised release.
- `[bans] wildcards = "deny"` forbids `*` version requirements; `[sources]` denies unknown registries and git sources, so a dependency cannot be pulled from an unexpected origin.
- Every `advisories.ignore` entry must carry a written justification, so suppressions are auditable rather than silent.

Dependency updates flow through Dependabot with a 7-day cooldown and non-major-only auto-merge, so a freshly-published (possibly compromised) version is not pulled into a build the day it lands.

The advisory gates above catch only known issues. [Socket](https://socket.dev) closes the gap for new malicious releases. Its GitHub App checks every pull request that changes an npm or Cargo manifest or lockfile for malware, install scripts, typosquats, and unexpected network or shell access. Its pull request check is required on `main`, so a Dependabot update does not auto-merge while Socket reports a blocking alert. `socket.yml` excludes test fixtures and example projects, because those manifests are analysis inputs and not fallow dependencies.

### Publication path

Registries are published from `.github/workflows/release.yml` over OIDC trusted publishing; no long-lived npm or crates.io token exists in the repository. Every credential-bearing job runs in the `release` GitHub environment, whose deployment branch policy admits `main` only, so a copy of the workflow dispatched from another ref is refused before it starts.

The `fallow` npm root is the one package the workflow cannot make installable. Its trusted publisher grants stage publish only: CI runs `npm stage publish`, npm holds the tarball privately, and the maintainer approves the stage with npm two-factor authentication from their own machine after comparing the staged bytes with the tarball the run built. A direct `npm publish` of `fallow` over OIDC is refused by npm. Because `fallow` pins its `@fallow-cli/*` platform packages to the exact release version, a new version of those reaches users only through a root the maintainer approved. A project installs the `fallow-type-aware` companion itself, and the launcher accepts it only at the exact version of that approved root. The maintainer-side rules live in `docs/development/release-security.md`.

Every fallow release publishes signed `fallow`, `fallow-lsp`, and `fallow-mcp` binaries through GitHub Releases. The `fallow` binary is the multicall binary: it is the CLI, and it starts the LSP or MCP server when the first argument is `lsp-server` or `mcp-server`. The `@fallow-cli/*` npm platform packages and the bundled `fallow-rs/fallow@v4` GitHub Action use only this signed per-platform multicall `fallow` binary, which the npm package exposes through the `fallow`, `fallow-lsp`, and `fallow-mcp` launchers. At release time the `sign` job in `.github/workflows/release.yml` signs every build artifact twice: with the Ed25519 private key (`ED25519_BINARY_SIGNING_PRIVATE_KEY`) into `<file>.sig`, and with the ML-DSA-65 private key (`MLDSA65_BINARY_SIGNING_PRIVATE_KEY`) into `<file>.mldsa65.sig`. Both secrets live in the `release` environment. The job uploads the standalone signatures alongside their GitHub Release binaries, and publishes npm tarballs with `npm publish --provenance --ignore-scripts`. The same workflow embeds the multicall binary's SHA-256 digest in the platform package's `package.json` under `fallowDigests`, so npm and Action verification runs locally without a network round-trip.

The matching public key is `12 bytes of SPKI DER header + 32 raw bytes of Ed25519 public key`. The 32-byte raw key is hardcoded into every consumer (the VS Code extension at `editors/vscode/src/download.ts`, the npm wrapper at `npm/fallow/scripts/verify-binary.js`) so the Ed25519 layer of verification works fully offline and cannot be silently downgraded by network-path tampering. The SHA-256 layer reads the embedded `fallowDigests` field from the platform package's `package.json`; platform packages predating v2.78.1 (which introduced the field, see issue #597) cannot be lazily verified and surface an actionable `npm install fallow@latest` error.

On the npm wrapper specifically, verification runs at first invocation of `fallow`, `fallow-lsp`, or `fallow-mcp` rather than during `npm install`'s postinstall hook. A small JSON sentinel file is written only in a user-private (`0700` on POSIX) cache directory outside `node_modules` (`$FALLOW_VERIFY_CACHE_DIR`, or `$XDG_CACHE_HOME/fallow/sentinels/`, `%LOCALAPPDATA%\fallow\sentinels\`, or `~/.cache/fallow/sentinels/`). The wrapper never stores or trusts a sentinel inside `node_modules` or `<platform-pkg-dir>`. On a cache hit, the wrapper reads the binary once, verifies its Ed25519 signature directly against the embedded public key on that in-memory buffer, and compares the buffer's SHA-256 against the sentinel (which caches the ML-DSA-65 verification result). The sentinel binds the resolved platform-package directory, package name, package version, and binary SHA-256 so two installs of the same package version cannot share verified state and a forged sentinel cannot bypass Ed25519 verification. This design preserves the cryptographic property while removing the dependency on npm install scripts ahead of [npm RFC 868](https://github.com/npm/rfcs/pull/868) (`npm/cli#9360`) Phase 2, which will block postinstall hooks unless consumers explicitly add fallow to their `package.json#allowScripts`. The GitHub Action installer runs its own independent verification step that does not depend on the npm wrapper's first-run path.

**Public key fingerprint (raw 32-byte Ed25519, hex):**

```
834e6fd77333e6eedf779347c710acb403d2d8234d559f5ed7c87e552ade0bd1
```

You can copy this value out-of-band (a release blog post, this file at a tag you trust, a Git commit you trust) and compare it against the embedded copy in any version of fallow you have installed.

### ML-DSA-65 signature

Each release artifact after 3.53.0 also carries a post-quantum signature in `<file>.mldsa65.sig`. The signature is pure ML-DSA-65 (FIPS 204) with an empty context string, as 3309 raw bytes. It protects the artifacts against a future attacker who can forge Ed25519 signatures. Every verifier holds the raw 1952-byte ML-DSA-65 public key next to the Ed25519 key. The verifiers are the VS Code extension, the Zed extension, the npm wrappers, the GitHub Action, and the Rust checks of the type-aware bundle and the similar-code provider. The runtime coverage add-on has its own signing key and checks its Ed25519 signature only.

**ML-DSA-65 public key fingerprint (SHA-256 of the raw 1952-byte key, hex):**

```
93234b48a357ab9250bdb8a3d392246fcbedf2e2da94fb3c142a98c6c9ecfa54
```

Every verifier applies the same policy:

- When `<file>.mldsa65.sig` exists, it must verify. The Ed25519 signature must also verify. Any failure refuses the artifact.
- When `<file>.mldsa65.sig` is missing, a verifier refuses the artifact when it knows the version. The verifier does not trust a version label in the artifact to skip the check.
- The Zed and VS Code extensions refuse a missing `<file>.mldsa65.sig` without exception, including when no version marker exists.
- The GitHub Action accepts a missing `<file>.mldsa65.sig` only for an exact pin of 3.53.0 or older. The pin comes from the workflow: the `version` input, or the `fallow` dependency in the project `package.json` or its catalog. A range never qualifies.
- The npm wrappers and the GitHub Action use `node:crypto` when the Node.js runtime supports ML-DSA-65. On an older runtime, such as the Node.js 22 line, they use a bundled pure JavaScript ML-DSA implementation. So they check ML-DSA-65 on every supported Node.js version.
- The VS Code extension bundles the same pure JavaScript ML-DSA implementation, so it checks ML-DSA-65 on every VS Code version.

### Verification surfaces

| Channel | When verification runs | What it verifies | Failure mode |
|:--------|:-----------------------|:-----------------|:-------------|
| VS Code extension | After downloading the binary from the GitHub Release | Ed25519 and ML-DSA-65 signatures over the binary bytes; a release without a `.sig` is refused | Refuses to launch and deletes the partial download |
| `fallow`, `fallow-lsp`, `fallow-mcp` invocation | On every run: verifies Ed25519 directly over the binary bytes; caches ML-DSA-65 verification in a sentinel file inside a user-private (`0700`) cache directory (`$FALLOW_VERIFY_CACHE_DIR`, `$XDG_CACHE_HOME/fallow/sentinels/`, `%LOCALAPPDATA%\fallow\sentinels\`, or `~/.cache/fallow/sentinels/`), never inside `node_modules` | Ed25519 and ML-DSA-65 signatures over the multicall `fallow` binary in the resolved `@fallow-cli/<platform>` package, version lockstep with the wrapper package, symlink rejection on binary and manifest, and SHA-256 of its bytes against the platform package's `fallowDigests` field. The LSP and MCP launchers prepend their server subcommand. | Refuses to start the binary, prints `fallow: binary verification failed: ...` with a specific failure code (`sig-invalid`, `digest-mismatch`, `binary-missing`, `sig-missing`, `digest-unavailable`, `symlink-rejected`), exits 1 |
| `fallow --version` | On every invocation (already runs the lazy verify path) | Adds a trailing `verified: yes (<sentinel-path>)` / `verified: skipped (<reason>)` line so procurement teams and CI scripts can confirm the integrity posture in one command | Prints `verified: no (<code>)` and exits 1 |
| `fallow-rs/fallow@v4` GitHub Action installer | After `npm install -g --ignore-scripts fallow@<spec>` | Same as above, but the verifier code is loaded from the checked-out Action tree rather than the installed package so a tampered installer cannot self-validate | Aborts the action step with a `::error::` annotation |
| `npm install fallow` (`postinstall`) | **REMOVED 2026-Q2.** Previously aborted the install on verification failure. Removed for [npm RFC 868](https://github.com/npm/rfcs/pull/868) (`npm/cli#9360`) readiness: Phase 2 of the RFC will block postinstall hooks by default unless consumers add fallow to their `package.json#allowScripts`, which would silently no-op the install-time check. The cryptographic property is preserved bit-for-bit by the lazy first-run path (row above). | n/a (no longer runs) |

Fallow's Ed25519 and ML-DSA-65 signature checks use keys the project controls; provenance attestations from `npm publish --provenance` and the npm registry shasum are complementary signals, not the trust root.

### Signed-binary epoch: versions before 2.77.0

Signed platform binaries ship from **fallow 2.77.0 onward**. The Ed25519 signing step, the `.sig` files inside each `@fallow-cli/<platform>` package, and the verifier itself all landed together and first released in 2.77.0; every release before that predates signed binaries and has no `.sig` to verify (and never will, since published npm versions are immutable).

This matters when the verifier (2.77.0+, including the GitHub Action) runs against an *older resolved CLI*. The resolved CLI version comes from your project's `fallow` dependency pin, not from the Action ref in your workflow, so pinning `fallow` to 2.76.0 or earlier while using a current Action produces a `sig-missing` failure. The error distinguishes the two causes:

- **Resolved version below 2.77.0** (predates signing): expected. Bump the `fallow` dependency in your project's `package.json` to >=2.77.0 (`npm install fallow@latest`). This is the fix; do not reach for the escape hatch below unless you must stay on a pre-signing version for an unrelated reason.
- **Resolved version 2.77.0 or newer but the signature is absent**: unexpected, and treated as a possible tampering or incomplete-install signal. Reinstall, and report it (see "Reporting binary tampering" below) if it persists on a clean install. Do not bypass verification to work around it.

### Out-of-band verification recipe

To verify a binary manually, download both the binary and its `.sig` from a GitHub Release (e.g. `fallow-aarch64-apple-darwin` + `fallow-aarch64-apple-darwin.sig`) and run the workflow's verification script with the public key set in env:

```sh
ED25519_BINARY_SIGNING_PUBLIC_KEY=g05v13Mz5u7fd5NHxxCstAPS2CNNVZ9e18h+VSreC9E= \
  node .github/scripts/verify-binary.mjs fallow-aarch64-apple-darwin fallow-aarch64-apple-darwin.sig
```

The base64 form of the public key above (`g05v13Mz5u7fd5NHxxCstAPS2CNNVZ9e18h+VSreC9E=`) decodes to the same 32 bytes shown in the fingerprint section.

For the ML-DSA-65 signature, download `<file>.mldsa65.sig` too. The verification script reads the public key as base64 SPKI DER. A checkout prints that form from the committed key:

```sh
MLDSA65_BINARY_SIGNING_PUBLIC_KEY="$(node scripts/signing-key-parity.mjs --print-mldsa65-spki)" \
  node .github/scripts/verify-binary-mldsa.mjs fallow-aarch64-apple-darwin fallow-aarch64-apple-darwin.mldsa65.sig
```

The script needs a Node.js release with ML-DSA support in `node:crypto`. OpenSSL 3.5 or later can verify the signature too:

```sh
node -e 'process.stdout.write("-----BEGIN PUBLIC KEY-----\n" + process.argv[1].match(/.{1,64}/g).join("\n") + "\n-----END PUBLIC KEY-----\n")' \
  "$(node scripts/signing-key-parity.mjs --print-mldsa65-spki)" > mldsa65.pem
openssl pkeyutl -verify -pubin -inkey mldsa65.pem -rawin \
  -in fallow-aarch64-apple-darwin -sigfile fallow-aarch64-apple-darwin.mldsa65.sig
```

The SHA-256 of the last 1952 bytes of that SPKI key must equal the ML-DSA-65 fingerprint above.

For the SHA-256 half, compare the local binary hash with the digest embedded in the matching `@fallow-cli/<platform>` package's `package.json`:

```sh
shasum -a 256 node_modules/@fallow-cli/linux-x64-gnu/fallow
node -p 'require("@fallow-cli/linux-x64-gnu/package.json").fallowDigests.fallow'
```

Both lines should print the same hex digest (the second carries a `sha256:` prefix). For platform packages published before v2.78.1 that do not yet ship `fallowDigests`, compare against the GitHub Release asset digest instead:

```sh
gh release view v2.76.0 --repo fallow-rs/fallow --json assets \
  --jq '.assets[] | select(.name=="fallow-aarch64-apple-darwin") | .digest'
```

### The `FALLOW_SKIP_BINARY_VERIFY` escape hatch

Set `FALLOW_SKIP_BINARY_VERIFY=1` (or `true` or `yes`) in the environment to skip Ed25519 and SHA-256 verification at first-run inside `fallow`, `fallow-lsp`, `fallow-mcp` and during the GitHub Action installer step. This emits a warning so the skip is visible in CI logs and lands as a `verified: skipped (FALLOW_SKIP_BINARY_VERIFY is set)` line in `fallow --version` output.

**Enterprise audit-log note.** Setting `FALLOW_SKIP_BINARY_VERIFY=1` at the organization or container level (Docker base image, Kubernetes ConfigMap, org-wide CI variable) silences binary verification for every consumer downstream. Record the rationale in your supply-chain audit trail before doing so. The `verified: skipped` line in `fallow --version` output is the recommended evidence channel for vendor questionnaires.

Use this ONLY when you deliberately replace the published binary, for example:

- You build fallow from source and patch the binary into the platform package after install.
- You mirror npm through a private registry that re-signs or repacks artifacts.
- You run fallow inside an airgapped environment with a locally-built binary.

Do NOT set this flag in regular CI configurations or on machines that are expected to consume the upstream release. An attacker who can set environment variables on your install host can use the same flag to bypass verification; the flag exists for legitimate replacement workflows, not as a noise-reducer.

### Reporting binary tampering

If the first run after `npm install fallow` or the `fallow-rs/fallow` action aborts with `binary verification failed` on a fresh, unmodified install, report it via the [private vulnerability reporting link](https://github.com/fallow-rs/fallow/security/advisories/new) above and include the full error message and the platform package version. False positives on this path are rare; a sustained failure on a clean install is treated as a P0 supply-chain incident.

### Signing-key rotation and compromise response

Fallow has two binary-signing key pairs, Ed25519 and ML-DSA-65. Each is asymmetric and split across two surfaces:

- **Private keys:** the `ED25519_BINARY_SIGNING_PRIVATE_KEY` and `MLDSA65_BINARY_SIGNING_PRIVATE_KEY` Actions secrets in the `release` environment. Only the `sign` and `type-aware-bundle-sign` jobs in `.github/workflows/release.yml` read them, to sign each artifact at release time.
- **ML-DSA-65 public key:** the raw 1952 bytes are hardcoded as hex into every verifier, and the `MLDSA65_BINARY_SIGNING_PUBLIC_KEY` variable of the `release` environment holds the base64 SPKI DER form. `scripts/signing-key-parity.mjs` asserts that every copy and the fingerprint above agree, and the release compares the variable with the committed key before it signs.
- **Public key:** the raw 32 bytes are hardcoded into every consumer that verifies a binary, `editors/vscode/src/download.ts` and `npm/fallow/scripts/verify-binary.js`, and the hex fingerprint is documented in the "Build-time trust boundary" section above. Repository policy tests assert that both consumer copies, the fingerprint, and the documented base64 form agree. Before signing, the release build also compares the public repository variable with that committed key. Treat all copies as one unit on any key change.

**Key selection on upgrade.** The npm wrapper resolves its matching `@fallow-cli/*` platform package, and the VS Code extension downloads the binary for its bundled version. Each verifies with the public key embedded in that release. Existing installations retain their embedded key until they upgrade.

The GitHub Action selects the CLI version independently of the Action ref. It uses the explicit version input, the project dependency, or the latest release, in that order. Its installer verifies the selected binary with the public key bundled in the Action checkout. A rotation must account for workflows that select a CLI signed with a different key from their pinned Action.

**Scheduled / maintainer-change rotation.** Do it as one ordinary release:

1. Generate a new Ed25519 keypair offline.
2. Replace the `ED25519_BINARY_SIGNING_PRIVATE_KEY` secret in the `release` environment (read from stdin, never `--body -`; see the release-workflow rules), and delete any repository-level copy in the same pass.
3. Update the hardcoded raw public key in BOTH `editors/vscode/src/download.ts` and `npm/fallow/scripts/verify-binary.js`, and update the hex fingerprint block in this file, in the same commit.
4. Ship a normal release through `/fallow-release`. The new release's binaries are signed with the new key and its consumers verify against it.
5. Confirm a fresh `npm install fallow@<new>` and a clean VS Code extension download both verify without error.

**Compromise response (private key suspected leaked).** The danger is that whoever holds the leaked key can sign a malicious binary that any consumer still pinned to the matching public key would accept. Move fast:

1. Rotate immediately via a patch release using the steps above. After users upgrade to the new release, their verifiers no longer trust the compromised key.
2. File a GitHub Security Advisory ([new advisory](https://github.com/fallow-rs/fallow/security/advisories/new)) describing the exposure window and the fixed version.
3. Consider deprecating (`npm deprecate`) the versions published during the exposure window so installs steer to the rotated release. Do NOT force-rewrite their git tags (tag tombstones are permanent); the rotation is forward-only.
4. Rotate any other secret that shared the exposure path (a leaked Actions secret rarely leaks alone): `VSCE_PAT`, `OVSX_PAT`, and any bootstrap `NPM_TOKEN` that happened to exist at the time. npm and crates.io publish over OIDC, so there is no registry token to rotate; review the trusted publisher configurations instead.

## Agent-instruction surface

AI coding agents read instruction files (`CLAUDE.md` and `AGENTS.md` in any folder, `.cursorrules`, `.agents/**`, `.claude/**`, `.codex/**`, `.cursor/**`, MCP config) as trusted context. A dependency install hook, or a pasted "fix", can plant hidden instructions in one of these files for the next agent session to execute. `scripts/scan-hidden-unicode.py` guards two surfaces against this:

- **Committed surface (blocking):** the pre-commit hook and a CI step scan tracked text files for zero-width, bidirectional-control, invisible-operator and Unicode Tag code points (emoji ZWJ sequences are allowlisted). The hook reads the staged content, not the working tree. These have no legitimate place in source, so a hit fails the commit / CI.
- **Local agent surface (advisory):** a Claude Code `SessionStart` hook scans the agent-instruction allowlist, including untracked and gitignored files that never reach a pull request. Hidden code points are reported; on the un-reviewed (untracked) files only, shell-exec injection shapes (`curl | sh`, `base64 -d | sh`, `eval`, `node -e`) are flagged as advisory warnings.

This is defense-in-depth, not a trust boundary: it raises the cost of agent-context poisoning and surfaces the most common shapes, but a determined attacker who can write these files can also edit the hook. Agent-instruction files are untrusted by default; never run a pasted remediation without reading the patch, the URLs, and the package names first.

## Acknowledgments

Thanks to the people who reported vulnerabilities in fallow:

- presendapp (https://github.com/presendapp) reported that the MCP setup snippet `npx fallow-mcp` could resolve to an unclaimed npm package name (GHSA-pp5v-xh6f-qgfx). Fixed in 3.32.0: the snippet now names the `fallow` package, and `fallow-mcp` is reserved on npm.
