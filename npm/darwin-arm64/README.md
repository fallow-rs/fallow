# @fallow-cli/darwin-arm64

This package contains the macOS ARM64 (Apple Silicon) binaries of the [`fallow`](https://npmx.dev/package/fallow) CLI. Fallow keeps TypeScript and JavaScript codebases clean: dead code, duplication, architecture rules, import cycles, complexity, styling drift, and PR gates.

## Install

Do not install this package directly. Install `fallow`. Your package manager then installs the platform package for your system from the `optionalDependencies` of `fallow`.

```bash
npm install --save-dev fallow
```

## Verification

Before the first run, the `fallow` package checks the Ed25519 signature (`fallow.sig`), the ML-DSA-65 signature (`fallow.mldsa65.sig`) and the SHA-256 digest (`fallowDigests` in `package.json`) of the binary. When a check fails, `fallow` does not run the binary.

## Links

- Documentation: https://fallow.tools/docs/
- Source code: https://github.com/fallow-rs/fallow
- Security policy: https://github.com/fallow-rs/fallow/blob/main/SECURITY.md

## License

MIT. See `LICENSE`.
