# Rule precision

`benchmarks/rule-precision.json` records the measured precision of each rule.
The [summary](../benchmarks/rule-precision-summary.md) shows the same data as a
table. The
script `scripts/rule-precision.mjs` writes the summary from the JSON file. Do
not edit the summary by hand.

Precision is the share of real findings among the real and noise verdicts of
a seeded random sample of the findings of a rule. The sample takes the same
number of findings from each project, so a project with few findings gets a
larger share of its findings sampled. The estimate therefore weights the
precision of each project by its count of findings. The range weights the
exact (Clopper-Pearson) interval of each project at the Bonferroni level
`0.05 / projects`, so it holds with at least 95 percent probability. The range
describes the rule on code in general, so even a rule whose findings were all
reviewed keeps a range. When a project has findings but no real or noise
verdict, the summary shows `n/a` and names the project. A high precision means that a user can act on a finding
without a second look. The ledger does not measure recall. If a rule reports
no findings, its precision is unknown.

Precision is not outcome value. A rule can report only real findings and still
not change agent solve rates or engineering outcomes. The separate outcome
ledger in [`fallow-rs/evals`](https://github.com/fallow-rs/evals) measures
outcome effects with pre-registered studies and governs defaults in agent
surfaces.

## Default security categories

To report a category by default without source evidence, `fallow security`
requires a weighted precision estimate of at least 90% across `"held_out"`
projects. `"tuning"` projects do not count toward this floor. The test in
[`scripts/rule-precision.test.mjs`](../scripts/rule-precision.test.mjs)
checks the estimate for the command without flags. Each held-out project with
findings needs at least one `real` or `noise` verdict.

No sink category meets this floor. `weak-crypto`, `insecure-randomness` and
`postmessage-wildcard-origin` met it until the measurement of 2026-12-31 on new
held-out projects. The noise of `weak-crypto` is mostly a hash that a protocol
requires, such as `Content-MD5`, or a hash with no security purpose, such as an
`ETag`.

For [#6673](https://github.com/fallow-rs/fallow/issues/6673), the v4 run
used `security --candidates` so the default filter could not hide
`server-only-import`. All eight pinned projects reported zero matches.
The same run reproduced the 242 `client-server-leak` findings on Dub.
The ledger records the eight counts and one review of the empty sample.
There were no verdicts, so the summary shows `n/a`. Without an estimate,
`server-only-import` stays opt-in. Use `--candidates` or list
`server-only-import` in `security.candidates`.

## Default errors

A rule can default to `error` only if its weighted precision across `"held_out"`
projects is at least 80% before rounding and its held-out sample has at least
30 real or noise verdicts. `"tuning"` projects do not count toward either check.
Each held-out project with findings must have at least one such verdict. The
test `default_errors_meet_the_precision_floor` checks the default command
without flags, and `node scripts/rule-precision.mjs check` enforces the 30
judged held-out sample minimum. It checks the conditional error for unused
class members against the separate `dead-code --type-aware` row. A high score
alone does not make a team convention an error.

The rules `boundary-violation`, `boundary-coverage` and
`boundary-call-violation` are exceptions to this floor, because the user
declares the rule. They report nothing until the config has `boundaries`, and
then they report only what that config forbids. The test lists each exception
with its reason. Do not add a rule that decides by itself what is wrong.

An explicit `unused-class-members` setting takes precedence over the
type-aware default. To retain automatic promotion, omit the key. A serialized
`RulesConfig` includes all default severities. Loading it as a project config
makes the class member warning explicit.

## Corpus

The `corpus` object of the ledger pins each project to a full commit SHA and
records its `role` and `tuned_by` history:

- `role`: `"held_out"` or `"tuning"`. A `"held_out"` project has never been
  used to tune a rule, so its `tuned_by` array must be empty. A `"tuning"`
  project was used to develop or refine a rule fix, and its `tuned_by` array
  must contain at least one `{ "ref", "date" }` entry.
- `tuned_by`: list of `{ "ref": "<issue or PR URL>", "date": "YYYY-MM-DD" }`
  records that explain when and why a project moved from `"held_out"` to
  `"tuning"`.

The transition from `"held_out"` to `"tuning"` is one-way. Once a project has
been used to tune a rule, it cannot return to `"held_out"`. `sample` refuses
to draw samples for a new row from any `"tuning"` project.

To retire a corpus project after tuning a rule on it, run:

```bash
node scripts/rule-precision.mjs retire <project> \
  --ref https://github.com/fallow-rs/fallow/pull/1234
```

Pass `--date YYYY-MM-DD` to record a specific UTC date; otherwise `retire` uses
today's UTC date. When a fix needs a project for tuning, retire that project
first and add a new `"held_out"` project if needed.

A project with `"default": false` joins a sample only when `--projects` names
it. Such a project holds the findings of rules that the default projects do
not report, for example the rules of one framework. The rows of the other
rules then stay comparable over time, because a new sample of such a rule
takes the same default projects.

## Method

1. Build fallow from the commit that you measure.
2. Take the sample:

   ```bash
   node scripts/rule-precision.mjs sample \
     --fallow-bin target/debug/fallow \
     --corpus-dir ~/Library/Caches/fallow-precision-corpus \
     --out <work dir> \
     --command dead-code
   ```

   The script checks out each project at its pinned commit, in its own clean
   repository. It installs the dependencies from the lockfile once per commit,
   with install scripts off. Then it runs
   `fallow <command> <args> --format json --quiet --no-cache` in the project
   root. `--args="--css --coverage-gaps"` passes flags to fallow, for example
   to turn on opt-in sections or `--type-aware`. `--enable-rules a,b` turns on
   config-only rules at `warn` through a temporary config file outside the
   checkout, so the checkout stays clean. Without `--rules`, `--enable-rules`
   samples only the enabled rules.

   The rule of a finding comes from its finding ID (`dc1:<rule>:...`).
   `health` and `duplication` findings have no finding ID, so the script gives each
   one an ID from its identifying fields: the fingerprint of a clone group,
   the path of an untested file, or the code, path, line and value of a
   styling finding. For each rule and project, the script takes up to 30
   findings (`--sample-size`) in a seeded random order. The seed is the rule,
   the project and the commit, so the same binary gives the same sample.
   `--rules a,b` keeps only some rules. `--projects a,b` runs only the named
   projects.

   For each rule, the script writes these files to `<work dir>/<rule>/`:

   - `sample.json`: the sampled finding IDs and the finding counts;
   - `review.json`: each sampled finding with its file, line and a code excerpt;
   - `contract.txt`: the `fallow explain <rule>` text, which states the claim
     of the rule. A rule without explain text gets a `NO CONTRACT` line and a
     warning: write its claim there, for example from the JSON output schema,
     before the review;
   - `all-findings.json`: the file and line of every finding of the rule, not
     only the sample.
3. Give these files to a reviewer who did not write or tune the rule.
   `scripts/rule-precision/reviewer-brief.md` is the brief: fill in its
   `{PLACEHOLDERS}` for each rule. The
   reviewer opens the code of each finding and judges it against the claim in
   `contract.txt`. A fix that also needs edits at other sites, for example the
   call sites of an unused prop, does not make a finding noise. A file whose
   only importers are also in `all-findings.json` is still unreachable, so the
   reviewer follows the chain to its root. The reviewer does not see the counts
   of earlier rows.
4. Record the verdicts:

   ```bash
   node scripts/rule-precision.mjs record \
     --in <work dir>/<rule> \
     --verdicts <verdicts file>
   ```

   The command refuses a verdict file that misses a sampled finding, has two
   verdicts for one finding, or has a finding that is not in the sample. It
   replaces the earlier row with the same rule, command and flags, so
   `dead-code` and `dead-code --type-aware` keep separate rows, and writes the
   summary again.

   For a rule where one review is not stable, give `--verdicts` once for each
   independent review. The first two reviews cover the whole sample. A third
   review covers the findings where the first two disagree, and the majority
   verdict wins. With no majority, the verdict is `unsure`. The row records the
   count of reviews and the share of findings where the first two agree.
5. Run `node scripts/rule-precision.mjs check`. `npm run test:scripts` runs the
   same check.

## Verdict file

```json
{
  "reviewed_on": "2026-11-25",
  "verdicts": [
    { "project": "plane", "id": "<finding_id>", "verdict": "real" },
    {
      "project": "plane",
      "id": "<finding_id>",
      "verdict": "noise",
      "class": "framework convention export",
      "reason": "Next.js reads generateMetadata from the page file."
    }
  ]
}
```

## Verdicts

Judge the finding against the contract of the command that reported it. For
`dead-code` in the default mode, test files count as users.

- `real`: the claim of the rule is true for the finding. For example, the
  export has no user, so the removal of the `export` keyword changes no
  behavior. A finding stays `real` when the code is like this on purpose:
  two standalone examples that copy each other are still duplicated code.
  For `untested-file` and `untested-export`, a test dependency path is a
  chain of imports from a test file. A browser, HTTP or subprocess test that
  reaches the code only at runtime does not import it, so the claim holds.
  Code that only an end-to-end test runner starts, such as the app of a
  Playwright `webServer`, is not runtime code, so a finding on it is noise.
  A `fallow security` finding is a candidate for verification, not a
  confirmed vulnerability. Its claim is the data flow or reach that the
  explain text and the `evidence` of the finding state. The finding is
  `real` when that flow or reach exists in the code, also when an attack
  needs more steps.
- `noise`: the claim is false, or the fix changes behavior. Give a
  `class` that names the cause, for example "framework convention export",
  "dynamic import by string", or "used by a script outside the source tree".
  Use the same class name for the same cause across rules.
- `unsure`: the code does not decide it, for example a use that only a
  deployment config outside the repository can show. Keep this verdict rare.
  The ratio leaves it out, and the summary shows its count.

## Scope

A row needs a claim that a reviewer can call true or false for one finding.
These `health` outputs have no row:

- complexity findings, file scores and large functions: the claim is a
  computed number above a threshold;
- hotspots and refactoring targets: they rank files, and a rank is not true
  or false.

`fallow duplication` clone groups and mirrored directories have rows, and so do the
`health` coverage gaps, shallow directories and styling findings. Each
`fallow security` category has its own row, with `--command security`.

The sampler skips rules with no findings. For example, `boundary-violation`,
`boundary-call-violation`, `boundary-coverage` and `policy-violation` need a
`boundaries` or `rulePacks` config. No corpus project has one. Most framework
rules also report nothing on the framework projects.

The `server-only-import` row records an explicit check for default visibility.
To repeat it, run `fallow security --candidates --format json --quiet --no-cache`
with the local binary in each pinned checkout and count findings with
`rule` equal to `server-only-import`.

## Rules that read a change

The diff-risk rules of `fallow audit` report a property of a change, so one
pinned commit gives no findings. To measure such a rule, replay the history of
each project:

1. List the first-parent commits that can give a finding, for example the
   commits that add a `.sql` file with a drop or a rename.
2. Check out each commit in a separate worktree, and run
   `fallow audit --base <commit>^1 --gate all --only-analyses architecture`.
   A sparse checkout with the files that the rule reads gives the same
   findings in less time.
3. Take a seeded sample of the findings of each project.
4. Give the sample to a reviewer who did not write or tune the rule, with the
   repository, the commit and its parent.

The ledger pins one commit for each project, so it has no row for a replay.
This section holds the results.

`dropped-mapped-column` was measured on 2026-12-28 with one review. The rule is
`real` when a server that runs the parent commit can send a query that fails, or
that loses a column, after the migrations ran.

| Project | Role | Replayed up to | Findings | Sampled | Real | Noise |
|---|---|---|---|---|---|---|
| documenso | `held_out` | `1af802789101` | 21 | 15 | 14 | 1 |
| dokploy | `held_out` | `e4e60cf64ed7` | 40 | 15 | 15 | 0 |
| formbricks | `held_out` | `2925cf6e69cf` | 80 | 15 | 13 | 2 |
| ghostfolio | `held_out` | `9da10c53518b` | 11 | 11 | 11 | 0 |
| openstatus | `held_out` | `27a5846e25a1` | 13 | 13 | 13 | 0 |
| sim | `held_out` | `d69854a8f450` | 71 | 15 | 13 | 2 |
| homarr | `tuning` | `f35bc6701aa1` | 33 | 15 | 14 | 1 |

The weighted held-out precision is 91%, so the rule defaults to `warn`. homarr
moved to `tuning` after the review: its noise finding led to a fix of the
Drizzle `casing` option. The other tuning projects have no verdicts. A second
replay with the final rule gave the same findings in the six held-out projects,
so the verdicts carry over. The noise findings have these causes:

- no code of the parent commit queries the table (3);
- the migration is not in the Drizzle journal, so Drizzle does not run it (1);
- each query of the table leaves the column out (1);
- the column naming of the project was read wrong (1, fixed).

## Rules that need an ORM schema

The rule `missing-unique-constraint` reads Prisma and Drizzle schemas. The
projects of the ledger give few findings for it, so it was measured on a
separate corpus of public projects. For each project, every finding of
`fallow dead-code --only-rules missing-unique-constraint` was reviewed, not a
sample. One reviewer who did not write the rule judged each finding.

The rule is `real` when two runs of the code at the same time can both create
the row, and a second row with the same fields is not what the code intends. It
is `noise` when a lock or a constraint prevents the second row, or when the
project permits several rows with these fields.

It was measured on 2026-12-28.

| Project | Role | Commit | Findings | Real | Noise | Unsure |
|---|---|---|---|---|---|---|
| Cap | `held_out` | `0f847592ebdb` | 2 | 1 | 1 | 0 |
| blinko | `held_out` | `328ab1074eaf` | 12 | 8 | 4 | 0 |
| documenso | `held_out` | `1af802789101` | 1 | 1 | 0 | 0 |
| dokploy | `held_out` | `e4e60cf64ed7` | 1 | 1 | 0 | 0 |
| dub | `held_out` | `583cebf4b435` | 1 | 1 | 0 | 0 |
| dyad | `held_out` | `f205727bdcb9` | 3 | 2 | 0 | 1 |
| formbricks | `held_out` | `2925cf6e69cf` | 2 | 2 | 0 | 0 |
| jitsu | `held_out` | `0748c603362f` | 5 | 5 | 0 | 0 |
| kaneo | `held_out` | `16b18d3d2c17` | 3 | 2 | 1 | 0 |
| karakeep | `held_out` | `7fb406c24d0f` | 1 | 1 | 0 | 0 |
| linkwarden | `held_out` | `3bfe4e55aeac` | 3 | 3 | 0 | 0 |
| openpanel | `held_out` | `a8ac25a95beb` | 1 | 1 | 0 | 0 |
| postiz-app | `held_out` | `efac24f2103e` | 1 | 1 | 0 | 0 |
| sim | `held_out` | `d69854a8f450` | 2 | 2 | 0 | 0 |

The held-out precision is 84% (31 of 37), so the rule defaults to `warn`. It
stays below `error`, because the estimate depends on few projects: blinko has
almost a third of the findings and scores 67%. Another 23 held-out projects
with a Prisma or Drizzle schema gave no findings.

These projects are `tuning`: cal.com, civitai, homarr, langfuse and trigger.dev
from the start, and midday and openstatus after the first review. That review
found four noise findings in midday and openstatus. In each of them the read has an `orderBy`, because
the project permits several rows and the code takes the newest or the oldest.
The rule now reports nothing for such a read.

The noise findings in the held-out projects have these causes:

- the project permits several rows with these fields (4);
- each caller of the function takes a lock first (2).

## Freshness

Each row records the fallow version and the date of its review. A rule change
that can change the precision needs a new row. The check does not fail on old
rows, because the corpus run costs review time.

To measure a rule again after a fix, take a new sample with the new binary on
the same pinned commits. A finding with the same finding ID as before points at
the same code, so its earlier verdict carries over. Only the new findings in
the sample need a review. `carry` does this split:

```bash
node scripts/rule-precision.mjs carry --in <new rule sample dir> \
  --from <old verdicts.r1.json> --from <old verdicts.r2.json>
```

Give one `--from` for each earlier review, with the full review first. `carry`
writes `carried.0.json`, `carried.1.json` and so on, and `review.new.json` with
the findings that need a review. Merge the new verdicts of each reviewer into
its carried file, then pass each merged file to `record` as one `--verdicts`.
