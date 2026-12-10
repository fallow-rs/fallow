# fallow-type-aware

Optional TypeScript-Go semantic refinement sidecar for Fallow. It accepts one
versioned JSON request on stdin and writes one JSON response to stdout.

The wire protocol accepts a bounded set of tagged `symbol-use`, `symbol-trace`,
`api-surface`, `symbol-impact`, and `type-coupling` queries. Each selected
TypeScript project creates one Program. Symbol use, trace, and impact queries
share one indexed source traversal per Program.

The one-shot `call-evidence` operation serves the opt-in `constant-parameter`
rule of Fallow. For each candidate parameter with a default, it reports whether
an argument of a call can be `undefined`. For each method of an exported class,
it lists the calls that the checker resolves, or a stable reason why a call can
be invisible. A semantic session does not accept this operation.

Symbol identities include the canonical project-relative path, value or type
namespace, declaration kind, exported and local name, one-based line,
zero-based UTF-8 byte column, and optional owner. Results keep their semantic
assertion separate from `complete`, `partial`, or `unavailable` status. Evidence
and every operation-specific array are deterministic and bounded, with totals,
omissions, reason codes, actions, and truncation reported explicitly.
The request `evidence_limit` is at most 40. A `type-coupling` query and an
`api-surface` query can set their own `evidence_limit` of at most 10,000,
because each result is one report for all requested entry points.
An `api-surface` result reports the status and the owner projects of each
entry point in `data.entry_points`. Each entry names its entry points in
`entry_point_indexes`. Only a ready owner project of an entry point makes the
entries of that entry point.

Structural diagnostics,
unknown identities, missing projects, unsupported syntax, dynamic behavior,
and capacity limits retain syntactic findings or produce an explicit advisory
gap. Required interfaces, abstract members, and overrides are returned as exact
contract evidence. Complete negative evidence carries an exact UTF-8 byte span
and SHA-256 declaration guard, but Fallow owns the final decision and fix
policy. The sidecar does not emit TypeScript compiler diagnostics as Fallow
findings and does not implement generic typed lint rules.

The raw TypeScript-Go host cannot currently expose Svelte virtual-module named
exports. If source code imports or re-exports such a name and checker resolution
has no declaration target, the sidecar returns
`svelte-virtual-module-exports` instead of claiming complete evidence. Run
`svelte-check` for framework diagnostics; Fallow stays fail-closed until a
supported host integration can preserve virtual source identity and mappings.

## Run locally

```sh
npm ci
npm test
./fallow-type-aware.mjs < request.json
```

The package depends on `typescript@7.0.2` because `typescript/unstable/sync`
is an explicitly unstable API. That backend detail is contained behind
Fallow's stable, exact-version protocol. Package version and protocol version
must match Fallow exactly. The backend version must be in the supported range
of the protocol manifest, so a TypeScript 7 release that a package manager
override selects, or a newer tsrs, still works. See
[`docs/type-aware-analysis.md`](../../docs/type-aware-analysis.md)
for the Fallow integration contract, safety policy, and current limitations.

## Release

Publication remains a separate release action. The package is designed to be
installed as an exact-version optional companion and launched through a
verified absolute path supplied by Fallow. It does not search the analyzed
project or arbitrary PATH entries for a backend.
