# Release procedure

Maintainer-only procedure for publishing a Fallow release: version, changelog,
generated contracts, companion repositories, registry publication, and
post-release verification. The policy tests under `scripts/` assert the
invariants in this file.

The steps below publish a stable release. A release candidate
(`vX.Y.Z-rc.N`) uses the same steps with the differences in
[Release candidates](#release-candidates).

## Preflight

1. Read `docs/development/quality-gates.md`, the release row in
   `docs/development/task-context-map.md`, and
   `docs/development/release-security.md`.
2. Confirm `main` is clean, current with `origin/main`, reviewed, and green.
   Check that the planned version tag is absent remotely and that no
   unresolved draft release or concurrent release is in progress.
3. Require repository release immutability to be enabled. The release workflow
   cannot check this: the endpoint needs the Administration read permission,
   which is not a grantable workflow token scope. Verify it here, with
   maintainer credentials, as the only gate:

   ```bash
   enabled="$(gh api -H "X-GitHub-Api-Version: 2026-03-10" \
     repos/fallow-rs/fallow/immutable-releases --jq '.enabled')"
   [ "$enabled" = "true" ] || { echo "Release immutability is not enabled" >&2; exit 1; }
   ```

   Require the `release`, `windows-signing` and `release-approval`
   environments to admit `main` only. Require a reviewer on
   `release-approval`. The other two environments have no reviewer: every job
   in them needs the `release-approval` job of its workflow. Check where each
   publication secret lives. GitHub's API never returns a secret value. A
   secret can be entered again at rotation. The existing signing key can also
   move through a reviewed, one-time ciphertext-only transfer. Require an
   independently checked signature proof from the protected environment before
   retiring the repository copy. The transfer must preserve the key and its
   consumers. Until retirement, the repository copy remains readable by a
   workflow on any ref; the environment does not protect it. The preflight
   names those copies and fails on duplicates, so complete the verified
   transfer before running it. A missing secret fails only when its active
   mode requires it.
   Run this block with Bash and stop on any failed command:

   ```bash
   set -euo pipefail
   custom="$(gh api repos/fallow-rs/fallow/environments/release \
     --jq '.deployment_branch_policy.custom_branch_policies')"
   [ "$custom" = "true" ] || { echo "release environment has no custom branch policy" >&2; exit 1; }
   branches="$(gh api repos/fallow-rs/fallow/environments/release/deployment-branch-policies \
     --jq '[.branch_policies[].name] | join(",")')"
   [ "$branches" = "main" ] || { echo "release environment admits: ${branches:-nothing}" >&2; exit 1; }
   signing_branches="$(gh api repos/fallow-rs/fallow/environments/windows-signing/deployment-branch-policies \
     --jq '[.branch_policies[].name] | join(",")')"
   [ "$signing_branches" = "main" ] || { echo "windows-signing environment admits: ${signing_branches:-nothing}" >&2; exit 1; }
   approval_branches="$(gh api repos/fallow-rs/fallow/environments/release-approval/deployment-branch-policies \
     --jq '[.branch_policies[] | "\(.name):\(.type)"] | join(",")')"
   [ "$approval_branches" = "main:branch" ] || { echo "release-approval environment admits: ${approval_branches:-nothing}" >&2; exit 1; }
   approval_reviewers="$(gh api repos/fallow-rs/fallow/environments/release-approval \
     --jq '[.protection_rules[] | select(.type == "required_reviewers") | .reviewers[]] | length')"
   [ "$approval_reviewers" -gt 0 ] || { echo "release-approval environment has no required reviewer" >&2; exit 1; }
   approval_bypass="$(gh api repos/fallow-rs/fallow/environments/release-approval --jq '.can_admins_bypass')"
   [ "$approval_bypass" = "false" ] || { echo "release-approval environment lets administrators bypass the review" >&2; exit 1; }
   approval_values="$(gh secret list --repo fallow-rs/fallow --env release-approval --json name --jq '.[].name')$(gh variable list --repo fallow-rs/fallow --env release-approval --json name --jq '.[].name')"
   [ -z "$approval_values" ] || { echo "release-approval environment holds a secret or variable: $approval_values" >&2; exit 1; }
   signing_vars="$(gh variable list --repo fallow-rs/fallow --env windows-signing --json name,value)"
   signing_mode="$(jq -r '.[] | select(.name == "WINDOWS_SIGNING_MODE") | .value' <<<"$signing_vars")"
   case "${signing_mode:-off}" in
     authenticode|off) ;;
     *) echo "Unsupported WINDOWS_SIGNING_MODE: $signing_mode" >&2; exit 1 ;;
   esac
   [ "${signing_mode:-off}" = authenticode ] || echo "NOTE: Windows binaries ship without an Authenticode signature" >&2
   repo_secrets="$(gh secret list --repo fallow-rs/fallow --json name --jq '.[].name')"
   env_secrets="$(gh secret list --repo fallow-rs/fallow --env release --json name --jq '.[].name')"
   repo_vars="$(gh variable list --repo fallow-rs/fallow --json name,value)"
   env_vars="$(gh variable list --repo fallow-rs/fallow --env release --json name,value)"
   auth_vars="$(jq -cn --argjson repo "$repo_vars" --argjson env "$env_vars" \
     '$repo + $env | map({key: .name, value: .value}) | from_entries')"
   vsce_mode="$(jq -r '.VSCE_AUTH_MODE // "pat" | if . == "" then "pat" else . end' <<<"$auth_vars")"
   ovsx_mode="$(jq -r '.OVSX_AUTH_MODE // "pat" | if . == "" then "pat" else . end' <<<"$auth_vars")"
   case "$vsce_mode" in
     pat|oidc) ;;
     azure)
       azure_id_pattern='^[[:xdigit:]]{8}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{12}$'
       for variable in VSCE_AZURE_CLIENT_ID VSCE_AZURE_TENANT_ID; do
         value="$(jq -r --arg name "$variable" '.[] | select(.name == $name) | .value' <<<"$env_vars")"
         [[ "$value" =~ $azure_id_pattern ]] || { echo "$variable is invalid or absent from release" >&2; exit 1; }
       done
       ;;
     *) echo "Unsupported VSCE_AUTH_MODE: $vsce_mode" >&2; exit 1 ;;
   esac
   case "$ovsx_mode" in
     pat|oidc) ;;
     *) echo "Unsupported OVSX_AUTH_MODE: $ovsx_mode" >&2; exit 1 ;;
   esac
   for name in VSCE_PAT OVSX_PAT ED25519_BINARY_SIGNING_PRIVATE_KEY MLDSA65_BINARY_SIGNING_PRIVATE_KEY; do
     required=1
     [ "$name" != VSCE_PAT ] || [ "$vsce_mode" = pat ] || required=0
     [ "$name" != OVSX_PAT ] || [ "$ovsx_mode" = pat ] || required=0
     in_repo=0; in_env=0
     grep -qx "$name" <<<"$repo_secrets" && in_repo=1
     grep -qx "$name" <<<"$env_secrets" && in_env=1
     case "${in_env}${in_repo}" in
       10) ;;
       11) echo "$name exists at both levels; delete the repository copy" >&2; exit 1 ;;
       01) echo "NOTE: $name is a repository secret, unprotected by the release environment; move it into the protected environment after verification" >&2 ;;
       00) [ "$required" = 0 ] || { echo "$name is missing" >&2; exit 1; } ;;
     esac
   done
   ```
   Marketplace's optional `azure` mode requires the protected release variables
   `VSCE_AZURE_CLIENT_ID` and `VSCE_AZURE_TENANT_ID`, the exact app federation and
   publisher Contributor membership described in `release-security.md`. Leave
   `VSCE_AUTH_MODE` unset or at `pat` until owner verification is complete.
   After approved integration and app/federation setup, separately approve the
   manual `verify-marketplace-identity.yml` run on `main` to obtain its validated
   global profile ID. This read-only path requests no signing/PAT secret and
   performs no publication. The publisher owner adds that ID as a Contributor
   and verifies the member before authorizing Azure-mode activation. When
   `azure` or direct `oidc` is active, the check permits an absent `VSCE_PAT`.
   Open VSX `oidc` permits an absent `OVSX_PAT`. Confirm each provider binding
   and permission as described in `release-security.md`; variable validation
   alone does not prove provider access. The check still reports retained
   repository PATs and rejects duplicate copies. Repository-copy retirement and
   provider token revocation require separate approval. No subscription purchase,
   organization directory reconnection or end-user login change is a release
   prerequisite for the prepared Entra workflow.

   Dispatch the identity checks only when one of these changed since the
   previous release:

   - a publisher binding, for example publisher membership or a profile role;
   - a trusted-publisher configuration on npm, crates.io, Marketplace, or
     Open VSX;
   - an environment secret or variable of the `release` environment;
   - a release credential, for example a PAT rotation or a signing-key
     transfer.

   Also dispatch them when the previous release run had an authentication
   failure. Otherwise, skip both checks. The identity checks are the
   `release.yml` run with `auth_check=true`, `tag=auth-check`, and
   `pgo=false`, and the `verify-marketplace-identity.yml` run:

   ```bash
   gh workflow run release.yml --ref main \
     -f auth_check=true -f tag=auth-check -f pgo=false
   ```

   A waiting `auth_check` run holds the `release` concurrency group. A release
   dispatch then waits behind it and does not start. Thus, approve or cancel it
   before the publication dispatch.

   Run `node scripts/check-release-crates.mjs`. Trusted publishing cannot
   create a crate. For each name that the script reports, the maintainer
   publishes a first version by hand. The maintainer then adds the trusted
   publisher (`fallow-rs/fallow`, `release.yml`, environment `release`) and
   requires trusted publishing. `release.yml` runs the same script before it
   builds or publishes.

4. Derive the semantic-version bump from every commit since the prior release
   unless the user supplied an explicit bump. Confirm a major bump before
   mutating versions unless the user explicitly requested it.
5. Read the result of the last nightly `Release Validation` run on `main`. Do
   not start a validation round of your own before the release pull request:

   ```bash
   gh run list -R fallow-rs/fallow --workflow release-validation.yml \
     --branch main --event schedule --limit 1
   ```

   Require `success`. Repair each failure on `main` first, because the same
   failure stops the release pull request. The nightly run includes the
   similar-code sidecar dependency audit and the CLI size check.

   The complete validation runs on the release pull request (step 9), at the
   release version. It runs the test suite (`arm64-verify`) and the NAPI smoke
   test (`arm64-napi`) natively on Linux arm64 and Apple Silicon. The release
   cross-compiles the Linux arm64 binaries and never runs the test suite on
   them, and no other job runs the suite on Apple Silicon.
   The Windows checks are six jobs: `Windows tests (1/4)` to
   `Windows tests (4/4)`, `Windows NAPI package` and
   `Windows lint and contracts`.
   The macOS and Windows NAPI jobs test the addon code with a fast build, and
   `build-napi` tests the addon file that it uploads in the release run. It
   tests the Windows addon before its Authenticode signature. The Linux arm64
   NAPI job uses the shipped profile, because `build-napi` cannot load that
   addon. See "Release validation jobs" in `ci-placement.md`.

## Prepare

6. Create a release branch from the verified `main` before changing files:
   `git switch -c "chore/release-v${VERSION}"`. Keep `main` protected, including
   administrator enforcement and required pull requests.
   Run `node scripts/changelog-fragments.mjs collect`. It moves every
   fragment in `changelog.d/` into `[Unreleased]` and deletes the fragment
   files. Pull requests write fragments instead of `CHANGELOG.md`, so a merge
   of one pull request cannot make another conflict in the changelog.
   Commit the `collect` result only together with the new version heading,
   because the `changelog-fragments` hook and CI step fail an emptied or
   changed `[Unreleased]` section without it.
   Verify the complete `[Unreleased]` changelog against the commit range,
   issues, discussions, and external contributors since the prior tag. Ground
   public names, flags, rule IDs, and contributor handles in source or GitHub,
   not memory. `collect` gives each `###` heading once; check that no
   repeated heading is left.
7. Draft curated public GitHub release notes before starting the publication
   workflow. They must:

   - explain user-visible value rather than repeat commit subjects;
   - cover every material changelog entry and any breaking or migration detail;
   - use only public, generic examples;
   - name no competing or upstream third-party project;
   - contain no em-dash characters in the title or the body;
   - verify contributor attribution;
   - end with the exact full-changelog comparison URL.

   The published release is immutable, so every one of these is a
   pre-publication gate, not something to repair afterwards.

   Store the notes outside the repository, for example
   `/tmp/fallow-release-vX.Y.Z.md`, and require the file to be non-empty.

   `scripts/verify-release-metadata.mjs` enforces the machine-checkable rules
   in this list. It checks the changelog at dispatch and the release after
   publication:

   - `release.yml` runs it at dispatch against `CHANGELOG.md`, the source the
     notes are drafted from. It requires one dated `## [X.Y.Z]` section with a
     non-empty body and no em-dash, no `###` heading more than once in that
     section, the matching compare-link definition back to the previous
     released version, an empty `[Unreleased]` section and no fragment left
     in `changelog.d/`, so nothing ships uncredited. Publication cannot start
     without it.
   - `release-published.yml` runs it again on the `release: published` event,
     the first moment a title and body exist, against the title prefix, the
     non-empty body, the comparison URL, em-dashes, and third-party names.
     It reads the default branch, which keeps moving while a release
     publishes, so it re-checks only the released section, which is frozen.
     The empty-`[Unreleased]` rule is a dispatch-time rule: anything merged
     during the publish would otherwise fail a correct release.

   The gate accepts repeated headings in `[Unreleased]`, because step 6
   merges them before `[Unreleased]` becomes the new version. The gate checks only the
   section of the version under release, so sections that shipped with a
   repeat stay as they are. The error names each repeated heading and its
   line numbers.

   The changelog gate deliberately omits the third-party-name rule: changelog
   entries legitimately name a migration source or a documented parity gap,
   while the public release surface does not.
8. Apply version changes transactionally. Regenerate every public contract,
   adapter, packaged skill, and version-bearing artifact. Prepare and review
   `fallow-docs` changes from their canonical sources. Defer the final
   `fallow-skills` synchronization to step 10: its source pin must already be
   on `origin/main`, so it cannot pin the unmerged release branch.

   Review and validate the candidate generated contract locally. Synchronize
   its merged content after the protected merge. The `Public skills contract`
   job of CI only warns about drift, on the pull request and on `main`. The
   job with the same name in release validation fails on drift, on the
   release pull request and in `release.yml`. Do not bypass that check. The
   `skills-companion-sync.yml` workflow opens the companion pull request
   when its credential is set.

   Three version-bearing manifests sit outside the workspace bump.
   `scripts/sync-npm-versions.sh` rewrites each of them and is wired to no
   workflow, so a release can skip it silently.

   - `tools/type-aware-sidecar` bumps in lockstep with the CLI, inside the
     release commit. The CLI refuses a companion whose version differs from the
     binary, so a skipped bump turns `main` red on Windows validation rather
     than at publish time.
   - `packaging/crates-io/fallow` bumps in lockstep with the CLI, inside the
     release commit, together with its exact `fallow-cli` requirement. The
     publish step publishes it after `fallow-cli`. `cargo install` skips an
     installed version, so a skipped bump leaves users on the old CLI.
   - `crates/napi` and its `@fallow/*` platform manifests stay at the last
     published version through the release commit, keeping any dependabot bump
     that landed on top. Their platform packages do not exist on npm at the new
     version until publish runs, so bumping them early leaves a lockfile with
     unresolvable entries and `npm ci` fails. They sync in the post-publish
     catch-up step.

   Version-string assertions do not catch the second case. Verify a touched
   lockfile with `cd crates/napi && rm -rf node_modules && npm ci`.

   The `Type-aware corpus evidence` job of release validation runs the
   machine phases of the type-aware corpus. When its error ends with the
   instruction to run the full gate, the analyzer output no longer matches
   the reviewed evidence: regenerate the gate before the release. Any other
   error is a setup or runtime failure of the job. The age of the tracked
   evidence is not a gate. The full gate reports the runtime overhead of the
   type-aware pass for information only, so a busy machine cannot block a
   release.

   The comparative performance numbers are the one artifact a version bump
   cannot regenerate: `benchmarks/compare.mjs` is the only script that runs
   both fallow and knip. Refresh
   them deliberately, not every release:

   - Re-run `node benchmarks/compare.mjs` on the same class of hardware named
     in the `BENCHMARKS.md` environment line, so the numbers stay comparable
     with the ones they replace.
   - Update the Reference Results tables, the environment line, and the README
     Performance paragraph in the same commit. `scripts/repository-policy.test.mjs`
     fails when the README quotes a number or a measurement vintage that the
     environment line no longer carries.

   A release is never blocked on a re-measurement. A stale but internally
   consistent capture is correct; a README that quotes numbers no benchmark
   run produced is not.

   One more constant is version-bearing and no generator touches it:
   `RELEASED_TAG` in `scripts/repository-policy.test.mjs`. It names the
   published release the required-field schema policy compares against. Set it
   to the tag just published, in the first commit after the release. Left
   stale, the policy still runs but weakens: an envelope that bumped in an
   earlier release satisfies it for a field dropped in a later one.
9. Run package dry-runs, generated-contract checks, companion-repository
   checks, and the repository's full release gates. Review the exact staged
   paths before creating a signed release commit with the subject
   `chore: release vX.Y.Z`. The release workflow checks this subject: the
   push workflows exempt it from cancellation, and the CI gate needs its runs.
   Push only the release branch and open a ready pull request against `main`.
   The pull request starts `pgo-release-profile.yml`, which trains the PGO
   profiles before the release starts. See "Profile from the release pull
   request" under "Profile-guided optimization".
   The pull request also starts `release-validation.yml`, which runs every
   validation job on the head commit. Require a successful run, and read
   "Validation of the release pull request" below.
   Require review and every required pull request check. Do not create the
   version tag yet. The local signed commit is preparation evidence; the
   protected squash merge below creates the actual release SHA.

### Validation of the release pull request

`release-validation.yml` runs on the head commit of a pull request from a
`chore/release-v*` branch of this repository. It holds no credential. A new push
cancels the run of the previous head and starts a complete run.

The release accepts this result only for the same files. `validation-plan` in
`release.yml` runs `scripts/release-validation-plan.mjs`. The script accepts a
run as proof only when all of these are true:

- it is a run of `release-validation.yml`, and its repository and head
  repository are this repository;
- its event is `pull_request` or `workflow_dispatch`;
- its head commit has the Git tree of the release commit;
- it has exactly the jobs that the workflow file of the release commit
  defines, and each job of the last attempt ended with `success`;
- no newer run on that tree failed, was cancelled or still runs.

A `ledger` or `check_size` run skips most jobs, so it is never a proof. A rerun
of a failed job counts when it ends with success.

With proof, `validate` runs only `Similar-code sidecar dependency audit` and
`Public skills contract`. Their result depends on the day and not only on the
tree. Without proof, or after an API error, `validate` runs every job, which
adds one validation round to the release.

To get a proof:

1. Keep the branch current with `main` until the merge. When `main` moves, the
   squash commit has another tree than the tested head.
2. Wait until every validation job of the last head is green. To repair an
   infrastructure failure, rerun the failed jobs of that run.
3. Before the release dispatch, ask the script for its answer. Require
   `Validation mode: reuse`:

   ```bash
   GH_TOKEN="$(gh auth token)" node scripts/release-validation-plan.mjs \
     --repo fallow-rs/fallow --sha "$RELEASE_COMMIT"
   ```

When the answer is `run`, dispatch the release as usual. The release then
validates the tree itself. Do not merge another pull request to get a proof.

#### CLI size at the release version

The size jobs measure the CLI at the new version. A version change alone can
move the size: it changes the symbol hashes, and then the compiler makes other
choices. In v4.3.0 the default build grew by 45,056 bytes. The check
fails when a stripped file is more than 4,096 bytes above its budget. Do not
raise that tolerance, because it would hide real growth in each pull request.

When `CLI size (Linux x86_64 musl)` fails above the budget:

1. Find the cause. Only the version change is the cause when the last nightly
   size check on `main` passed and no Rust source changed between that commit
   and the head of the release branch. In all other cases, reduce the size on
   `main` first.
2. Download the refreshed budgets. The failed job made them from its own
   measurement with `--write --update-budgets`:

   ```bash
   budgets="$(mktemp -d)"
   gh run download "$VALIDATION_RUN" -R fallow-rs/fallow \
     --name binary-size --dir "$budgets"
   cp "$budgets/binary-size.json" benchmarks/ledger/binary-size.json
   git diff benchmarks/ledger/binary-size.json
   ```

3. Review each budget change. Commit the file to the release branch, and give
   the reason in the pull request.
4. The push starts a complete validation run, because the file is part of the
   release tree.

## Publish

10. Squash-merge the reviewed release pull request through branch protection.
    Verify squash merging is enabled with
    `gh api repos/fallow-rs/fallow --jq '.allow_squash_merge'` and require `true`.
    Set `RELEASE_PR` to the ready release pull request and `REVIEWED_HEAD` to
    its exact reviewed head SHA. Set `VERSION` to the prepared version, and
    set `MIN_CHECKS` to the check count of a recent release pull request.
    Right after the push, `gh pr checks --watch` can see no check yet and
    return at once, so wait with the count guard:

    ```bash
    set -euo pipefail
    node scripts/ship-wait-checks.mjs --pr "$RELEASE_PR" \
      --head "$REVIEWED_HEAD" --min-checks "$MIN_CHECKS"
    gh pr merge "$RELEASE_PR" --squash --match-head-commit "$REVIEWED_HEAD" \
      --subject "chore: release v${VERSION}"
    test "$(gh pr view "$RELEASE_PR" --json state --jq '.state')" = MERGED
    RELEASE_COMMIT="$(gh pr view "$RELEASE_PR" --json mergeCommit --jq '.mergeCommit.oid')"
    git fetch origin main
    git switch main
    git merge --ff-only origin/main
    test "$(git rev-parse HEAD)" = "$RELEASE_COMMIT"
    test "$(git log -1 --format=%s)" = "chore: release v${VERSION}"
    ```

    Do not use a normal merge commit or a default squash title with a pull
    request suffix. `release-context` requires the exact subject
    `chore: release vX.Y.Z`; its release-specific concurrency group also
    depends on that subject. Never bypass protection or push directly to
    `main`. Capture the actual merged SHA, not the signed local commit or
    pull request head.

    Synchronize `fallow-skills` against that merged tree. When the release
    commit changes the released skills and the `skills-companion-sync.yml`
    workflow has its credential, the workflow opens the companion pull
    request: review and merge it. Otherwise run
    `node scripts/sync-skills-companion.mjs --pin "$RELEASE_COMMIT"`.
    The helper reads committed content, checks that the pin is on
    `origin/main`, and prepares a companion commit only when released skill
    content differs. An unchanged contract is a successful no-op; do not
    invent a new companion version or force a repin. For changed content,
    publish the prepared companion commit through its normal reviewed flow
    and require its validation. Its `source-lock.json` names the actual
    merged SHA, and its source-contract validator checks that exact checkout
    as well as content. The `Public skills contract` job of release validation
    compares content. It runs in each release, also when the release reuses the
    validation of the pull request. Merge the companion update before you
    dispatch the release workflow. In CI, the same check gives only a warning, so a
    green CI run does not prove the synchronization. Before the dispatch, run
    `node scripts/vendor-skills.mjs --check` on the release commit against an
    updated `fallow-skills` checkout, and require exit code 0. Require all
    companion-repository checks from step 9 to pass.

    Do not wait for CI on the release commit. The `release-ci` job of the
    release workflow waits for it while the build jobs run. Path filters can
    skip some required workflows on a release commit, for example the
    benchmarks, fuzz, cross-architecture, ecosystem, and protocol parity
    workflows. Start these workflows first:

    ```bash
    node scripts/verify-release-ci.mjs --sha "$RELEASE_COMMIT" \
      --dispatch-missing --no-wait --missing-grace-minutes 1
    ```

    The script gives the push runs one minute to appear. Then it starts each
    workflow that has no run once with `gh workflow run <file> --ref main`,
    and exits 0 without a wait for the results. It exits 1 when a run already
    failed, when `main` on GitHub is not the release commit, or when a missing
    workflow has no `workflow_dispatch` trigger. Do not dispatch the release
    after an exit 1. Locally, the token comes from `gh auth token` and the
    repository from the `origin` remote.

    Dispatch the release workflow directly after that command. `origin/main`
    must still be the release commit, and the version tag must be absent.
    Dispatch from `main` with the planned tag:

    ```bash
    set -euo pipefail
    # Use the verified values established during release preparation.
    TAG="v${VERSION}"
    TITLE="${TAG}: ${SUMMARY}"
    NOTES_FILE="/tmp/fallow-release-${TAG}.md"
    # RELEASE_COMMIT is the actual squash-merged SHA captured above.

    test -s "$NOTES_FILE"
    grep -qF "https://github.com/fallow-rs/fallow/compare/${PREVIOUS_TAG}...${TAG}" "$NOTES_FILE"

    # release.yml gates the changelog section these notes are drafted from, but
    # the release does not exist while it runs, so the title and the notes file
    # are checked here, before the dispatch that publishes every registry.
    case "$TITLE" in
     "${TAG}: "?*) ;;
     *) echo "release title must be '${TAG}: <summary>'" >&2; exit 1 ;;
    esac
    EM_DASH="$(printf '\xe2\x80\x94')"
    if printf '%s' "$TITLE" | grep -qF "$EM_DASH" || grep -qF "$EM_DASH" "$NOTES_FILE"; then
     echo "release title or notes contain an em-dash" >&2
     exit 1
    fi

    git fetch origin main
    if [ "$(git rev-parse origin/main)" != "$RELEASE_COMMIT" ]; then
     echo "origin/main moved away from the prepared release commit" >&2
     exit 1
    fi
    remote_tag="$(git ls-remote --tags origin "refs/tags/${TAG}")"
    if [ -n "$remote_tag" ]; then
     echo "release tag already exists: ${TAG}" >&2
     exit 1
    fi

    gh workflow run release.yml --ref main \
     -f tag="$TAG"
    ```

    Read back the dispatched run and require its `headSha` to equal
    `$RELEASE_COMMIT`. A concurrent merge can race the final branch check;
    stop if the run points elsewhere. Do not dispatch from a feature branch
    or substitute a local SHA.

    Then approve the `release-approval` review of the run. This is the only
    environment review of the release. It starts no job by itself, but every
    signing and publication job needs it. The build jobs run while the review
    waits, so approve it soon after the dispatch. Reject it when the run
    points to another commit: no credential job then starts.

    The `release-ci` job is the CI gate. It runs
    `scripts/verify-release-ci.mjs` against the release commit after
    `release-context` passes, in parallel with the build jobs. No job signs or
    publishes before `release-ci` passes. Pull requests run only part of CI,
    and the other checks run on push to `main`. Thus the gate waits for the
    push runs on the release commit, for up to 150 min. It fails when:

    - a workflow in `REQUIRED_WORKFLOWS` has no run on the release commit;
    - a workflow in `REQUIRED_WORKFLOWS` did not end with success;
    - any other push run on the release commit failed, was cancelled, or
      timed out;
    - a run is still queued or in progress after the timeout.

    A red CI run fails `release-ci` after the build jobs used runner minutes.
    Nothing is signed or published then. When the release commit stays the
    same, fix the CI runs first. After the release run ends, rerun its failed
    jobs with `gh run rerun <release run id> --failed`. This starts
    `release-ci` and the jobs that wait for it, and it keeps the build
    artifacts. When the fix needs a new release commit, cancel the release run
    with `gh run cancel <release run id>`, because it holds the `release`
    concurrency group.

    Each problem prints one `::error::` line with the fix:

    - A missing run: a path filter did not match the release commit, or the
      run did not start. When the workflow has a `workflow_dispatch`
      trigger, and `origin/main` is still the release commit, start it with
      `gh workflow run <file> --ref main`, or run the local gate with
      `--dispatch-missing`. Then rerun the failed jobs of the release run.
      `ci.yml` and `commitlint.yml` have no `workflow_dispatch` trigger. For
      these, prepare a new signed release commit on a branch and use the
      protected pull request and squash-merge flow above. The error line
      tells you which fix applies.
    - A failed run: open the run from the error line. For a flaky failure,
      re-run it with `gh run rerun <id> --failed`. The gate reads the latest
      attempt. Then rerun the failed jobs of the release run. For a real
      failure, fix it through a reviewed pull request, then prepare a new
      release commit through the protected flow above.
    - A cancelled run: on `main`, a newer push cancels an older push run of
      the same workflow. The release commit is the exception: a commit whose
      message starts with `chore: release v` gets a concurrency group of its
      own, so a later merge cannot cancel its runs. When the release commit
      has another message, its runs can be cancelled. Re-run a cancelled run
      with `gh run rerun <id>`, or prepare the release again with the correct
      commit message. A re-run of an ordinary `CI` push run joins the shared
      push group, so it replaces a newer `CI` run that waits in the queue.
    - A timeout: the runner queue was too long. Wait until the runs finish,
      then rerun the failed jobs of the release run. The runs of the release
      commit keep their state.
    - A `Benchmarks` run that waits on a CodSpeed macro runner: the push run
      of the release commit has walltime jobs, and these jobs wait when
      CodSpeed has no free macro runner minutes or an outage. Start a plain
      run with `gh workflow run bench.yml --ref main`. That run skips the
      walltime jobs. The gate reads the newest run of each workflow, so the
      new run replaces the waiting run. Then cancel the waiting run with
      `gh run cancel <id>`.

    When you add a workflow that runs on push to `main`, or move a check from
    pull requests to `main`, update `REQUIRED_WORKFLOWS` in
    `scripts/verify-release-ci.mjs`.

    The workflow deliberately has no tag trigger and never creates a tag or
    GitHub Release. It validates and builds the release, stores the complete
    flattened GitHub asset bundle as the `release-assets` Actions artifact, and
    publishes registries while the tag remains absent. The `fallow` npm root is
    the exception: the workflow stages it and step 11 approves it. The VS Code release is
    published by separate Marketplace and Open VSX jobs. A credential-free
    public verifier checks every exact target before the final release gate.
    A separate job publishes `server.json` to the MCP Registry after the
    approved `fallow` root is public.
11. The run pauses for the npm approval, and the maintainer approval is
    what lets it continue. `Publish to npm` and `Publish Rust crates` start
    together after the release checks pass. Monitor the run until
    the `Publish to npm` job has completed successfully; the crates publish in
    parallel. The job `Wait for the approved fallow root` is then running. It
    is the only job that waits for the npm approval. If `Publish to npm`
    fails, the VSIX publishers do not start. Rerun the failed jobs.

    The job stages the `fallow` root only after every other package is public,
    because the root pins them. If one package fails, the job exits without a stage.
    Sigstore sometimes answers a provenance entry with
    `TLOG_CREATE_ENTRY_ERROR` and `(409)`, and npm then does not publish the
    package. The job retries that error twice, after 20 and 40 seconds. Before
    each retry it checks if the version is already on npm. Other errors do not
    retry. If the retries fail, rerun the failed job. The rerun skips every
    package that is already public.

    The workflow stages the `fallow` npm root instead of publishing it. Its
    trusted publisher grants stage publish only, so the version becomes
    installable only when the maintainer approves the stage with npm 2FA. The
    VSIX publishers wait for that approval because the VS Code extension
    downloads its binary from the GitHub Release of its own version, and that
    release is created after the approval. Before approving, prove that the
    staged bytes are the tarball this exact run built. Two modes support
    approval:

    - **Approve on npmjs.com (preferred):** run `--verify-only` (no 2FA), then
      approve the stage on
      `https://www.npmjs.com/package/fallow?activeTab=versions`:

      ```bash
      node scripts/approve-npm-stage.mjs --verify-only --version "$VERSION" \
        --run "$RUN_ID" --commit "$RELEASE_COMMIT"
      ```

      With an active npm CLI login, `--verify-only` runs steps 1 to 3 and
      proves the staged bytes match the `npm-tarballs` artifact. Without an
      active npm CLI login (`ENEEDAUTH` or `E401` from `npm whoami`), it skips
      step 2 and the staged-bytes comparison, runs step 1, computes the built
      tarball sha256 from `npm-tarballs`, waits up to `--wait-minutes` for all
      pinned platform packages to become public, and prints a warning that the
      staged tarball, its tag, and its actor were not verified (and that the
      stage may not exist yet until `Publish to npm` finishes). Compare the
      stage on `npmjs.com` against that sha256 before approving, or run
      `npm login` and rerun to verify the staged bytes automatically.

    - **Approve in the terminal:** omit `--verify-only` to run steps 1 to 5,
      including `npm stage approve` (npm asks for 2FA) and public provenance
      verification:

      ```bash
      node scripts/approve-npm-stage.mjs --version "$VERSION" --run "$RUN_ID" \
        --commit "$RELEASE_COMMIT"
      ```

    `$RUN_ID` is the run that the dispatch started. Terminal approval requires
    an active `npm login` session (`npm whoami`). Start the script when the
    `Publish to npm` job starts. When logged in, the script waits until npm
    lists a stage of `fallow`, for 90 minutes at most. Then it does these
    steps:

    1. It requires that `$RUN_ID` is a `Release` dispatch on `main` with
       `$RELEASE_COMMIT` and `$VERSION`.
    2. It requires exactly one stage of `fallow`, at `$VERSION` and the
       dist-tag of the release channel, staged by GitHub Actions. The dist-tag
       is `latest` for a stable release and `next` for a release candidate.
       npm fixes it at the stage, so the approval cannot change it. It waits while npm shows the
       stage as `validating`, and it requires the status `staged`.
    3. It downloads the `npm-tarballs` artifact of `$RUN_ID` and the staged
       tarball, and requires equal sha256 digests. It waits up to 15 minutes
       until each platform package that the root pins is public on npm.
    4. It runs `npm stage approve` in the terminal. npm asks for 2FA.
    5. It requires `fallow@$VERSION` on npm with SLSA provenance
       (`https://slsa.dev/provenance/v1`). For a release candidate it also
       requires that `latest` did not move.

    The script stops before step 4 when a check fails, and it deletes its
    downloads. It runs each npm command outside the repository, so a tool
    version manager cannot select an npm without `npm stage`.

    A digest mismatch, a second stage, or a stage at another version or tag means the
    stage did not come from this run: reject it with `npm stage reject` and
    investigate before anything else. A rejected version can be staged again, so
    recovery is a rerun of the `Publish to npm` job, which skips every package
    that already landed. The version tag remains available for the recovered run.

    After the approval the wait job downloads the public tarball and requires
    its sha256 to equal the digest of the staged tarball. Then both VSIX
    publishers and `Publish to the MCP Registry` start. The MCP Registry job
    publishes `server.json` with GitHub OIDC. The registry requires the public
    `fallow` package of the version, so this job cannot start earlier. A rerun
    of the job passes at once when the registry already lists the version. Each VSIX publisher checks
    the public tarball against its own copy of the staged digest again. Only
    then does it upload; a public tarball with other bytes fails the run
    instead. The
    wait gives up after a bounded time with the recovery in its message:
    approve, then rerun the failed jobs of the same run. Monitor the run through
    `status=completed` and `conclusion=success`; a successful watch command
    alone is not sufficient evidence. Require `similar-code-conformance` to have
    validated the exact Linux x64, macOS arm64, and macOS x64 sidecar
    artifacts against the committed F32 Candle baseline before
    `release-verified`. Also require both `musl smoke`
    legs to pass before `release-verified` (see [musl smoke](#musl-smoke)),
    and require `type-aware-bundle-sign` to pass before `release-verified`
    (see [Type-aware bundles](#type-aware-bundles)),
    and require the `Publish VS Code Marketplace
    targets`, `Publish Open VSX targets`, `Verify public VS Code registry
    targets`, `Publish to the MCP Registry`, and `Release ready for signed
    tag` jobs to pass. The
    public verifier requires the exact universal plus six platform tuples and
    normalized payloads from both registries, without accepting a universal
    fallback.

    Download the `release-assets` artifact from that exact run and confirm it
    is non-empty. Confirm it contains the seven target VSIX files,
    `inventory.json`, `SHA256SUMS`, and the four
    `fallow-type-aware-<platform>-<arch>.tar.gz` bundles with their `.sig`
    and `.mldsa65.sig` files. Only then create and push the signed tag
    and create the immutable GitHub Release. Do this right after
    `release-ready` without other work in between: from the moment the VSIX is
    public until the GitHub Release exists, an extension that updates cannot
    fetch its binary.

    The push of the tag starts the pre-push hook. Its `file-length` step needs
    `target/debug/fallow`, or an installed `fallow` with the major version of
    this release. Without one of them, the step prints a note and skips.

    ```bash
    ASSET_DIR="$(mktemp -d)"
    gh run download "$RUN_ID" \
      --name release-assets \
      --dir "$ASSET_DIR"
    test -n "$(find "$ASSET_DIR" -maxdepth 1 -type f -print -quit)"
    test "$(find "$ASSET_DIR" -maxdepth 1 -name 'fallow-vscode-*.vsix' -type f | wc -l | tr -d ' ')" -eq 7
    test -f "$ASSET_DIR/inventory.json"
    test -f "$ASSET_DIR/SHA256SUMS"

    if git ls-remote --exit-code --tags origin "refs/tags/${TAG}" >/dev/null 2>&1; then
      echo "release tag appeared before publication completed: ${TAG}" >&2
      exit 1
    fi

    git tag -s "$TAG" "$RELEASE_COMMIT" -m "Fallow ${VERSION}"
    git verify-tag "$TAG"
    git push origin "$TAG"

    # A release candidate is a prerelease and never the latest release.
    CHANNEL="$(node scripts/release-channel.mjs outputs --tag "$TAG" | sed -n 's/^channel=//p')"
    case "$CHANNEL" in
      stable) CHANNEL_FLAGS=(--prerelease=false) ;;
      rc) CHANNEL_FLAGS=(--prerelease --latest=false) ;;
      *) echo "no release channel for ${TAG}" >&2; exit 1 ;;
    esac

    gh release create "$TAG" "$ASSET_DIR"/* \
      --repo fallow-rs/fallow \
      --verify-tag \
      --title "$TITLE" \
      --notes-file "$NOTES_FILE" \
      "${CHANNEL_FLAGS[@]}"
    ```

    GitHub CLI creates a draft internally, uploads every asset, and only then
    publishes it, matching GitHub's immutable-release guidance. If the workflow
    fails, repair and rerun it without burning a tag. If release creation fails
    after tag push, keep the signed tag, remove only an incomplete draft if one
    exists, and retry release creation. Never recreate or move the signed tag.

    Then move the rolling Action tag with maintainer credentials. Do not do
    this for a release candidate: the block stops when `TAG` is not a stable
    release.

    - The rolling tag is `v<major>` of the released version. For `v4.0.0` it
      is `v4`. The first release of a major creates the tag.
    - A tag of an older major never moves. `v1` and `v3` stay at `v3.59.1`.
      At the next major, add `refs/tags/v4` to `OLDER_TAGS`.
    - A branch `v4` can exist next to the tag `v4`. Each command names the
      full ref, so that it never reads or writes the branch.

    The block uses `TAG` and `RELEASE_COMMIT` of this release. It
    stops before the push in these cases:

    - the `release-published.yml` run of this tag and commit is not complete
      and green;
    - the commit of the current rolling tag is not an ancestor of
      `RELEASE_COMMIT`, for example on a retry after a newer release.

    ```bash
    set -euo pipefail
    CHANNEL="$(node scripts/release-channel.mjs outputs --tag "$TAG" | sed -n 's/^channel=//p')"
    if [ "$CHANNEL" != stable ]; then
      echo "only a stable release moves the rolling tag: ${TAG}" >&2
      exit 1
    fi
    MAJOR_REF="refs/tags/${TAG%%.*}"
    OLDER_TAGS=(refs/tags/v1 refs/tags/v2 refs/tags/v3)

    PUBLISHED_RUN="$(gh run list --repo fallow-rs/fallow \
      --workflow release-published.yml --event release \
      --branch "$TAG" --commit "$RELEASE_COMMIT" \
      --json status,conclusion --jq '.[0] | "\(.status) \(.conclusion)"')"
    if [ "$PUBLISHED_RUN" != "completed success" ]; then
      echo "release-published.yml is not green for ${TAG}: ${PUBLISHED_RUN}" >&2
      exit 1
    fi

    RELEASE_OBJECT="$(git rev-parse --verify "refs/tags/${TAG}")"
    OLDER_BEFORE="$(git ls-remote origin "${OLDER_TAGS[@]}")"
    PREVIOUS_OBJECT="$(git ls-remote origin "$MAJOR_REF" | cut -f1)"

    if [ -z "$PREVIOUS_OBJECT" ]; then
      # The first release of a major. Without force, the push fails when the
      # tag exists.
      git push origin "refs/tags/${TAG}:${MAJOR_REF}"
    elif [ "$PREVIOUS_OBJECT" != "$RELEASE_OBJECT" ]; then
      git fetch --no-tags origin "$MAJOR_REF"
      if ! git merge-base --is-ancestor "${PREVIOUS_OBJECT}^{commit}" "$RELEASE_COMMIT"; then
        echo "${MAJOR_REF} is not older than ${TAG}; do not move it" >&2
        exit 1
      fi
      # The lease rejects the push when the tag moved after the read above.
      git push origin "refs/tags/${TAG}:${MAJOR_REF}" \
        "--force-with-lease=${MAJOR_REF}:${PREVIOUS_OBJECT}"
    fi

    REMOTE_OBJECT="$(git ls-remote origin "$MAJOR_REF" | cut -f1)"
    REMOTE_COMMIT="$(git ls-remote origin "${MAJOR_REF}^{}" | cut -f1)"
    OLDER_AFTER="$(git ls-remote origin "${OLDER_TAGS[@]}")"
    if [ "$REMOTE_OBJECT" != "$RELEASE_OBJECT" ] || [ "$REMOTE_COMMIT" != "$RELEASE_COMMIT" ]; then
      echo "${MAJOR_REF} does not point to the signed tag ${TAG}" >&2
      exit 1
    fi
    if [ "$OLDER_AFTER" != "$OLDER_BEFORE" ]; then
      echo "a rolling tag of an older major changed" >&2
      exit 1
    fi
    ```

    When the block stops after the push, do not push again. First find who
    changed the tag.

## Release candidates

A release candidate lets users test a release before it is final. It must
reach only the users who ask for it. `scripts/release-channel.mjs` reads the
channel from the tag, and every job and script reads it from there.

| Surface | Stable `vX.Y.Z` | Release candidate `vX.Y.Z-rc.N` |
|---|---|---|
| npm, all 28 packages | dist-tag `latest` | dist-tag `next` |
| GitHub Release | latest release | prerelease, not latest |
| crates.io | published | skipped |
| VS Code Marketplace and Open VSX | published | skipped |
| MCP Registry | published | skipped |
| Rolling tag `v<major>` | moved | not moved |
| Docker pins, `crates/napi` catch-up, `RELEASED_TAG` | updated | not changed |
| `fallow-skills` plugin release | updated | not changed |

N starts at 1. All build, signing, smoke-test and validation jobs run for both
channels, and `release-approval` and the npm 2FA approval stay the same.
`release-ready` requires that each skipped job is `skipped` and that every
other job passed. On a stable release, a skipped publication job fails it.

Two checks keep `latest` in place. Before the first publish, `npm-publish`
requires the dist-tag of the channel and records the current `latest` of each
package. After the direct publishes, and again after the approval of the root,
the run requires that `latest` did not move.

### Prepare a release candidate

Do steps 1 to 9 with `VERSION=X.Y.Z-rc.N` and the branch
`chore/release-vX.Y.Z-rc.N`. These parts differ:

1. Set the version with these commands. `OLD` is the version on `main`.
   `cargo release version` cannot do this step, because it refuses a lower
   version, and `X.Y.Z-rc.N` is lower than `X.Y.Z`.

   ```bash
   set -euo pipefail
   export OLD=4.0.0 NEW=4.0.0-rc.1
   perl -pi -e 's/"\Q$ENV{OLD}\E"/"$ENV{NEW}"/ if /^version = / || /^fallow-[a-z0-9-]+ = \{ version = /' \
     Cargo.toml crates/*/Cargo.toml
   # No Cargo requirement accepts both a published engine and a release
   # candidate, so this entry has one form for each channel.
   case "$NEW" in
     *-rc.*) export ENGINE_REQ="$NEW" ;;
     *) export ENGINE_REQ=">=3.58.0" ;;
   esac
   perl -pi -e 's/^(fallow-engine = \{ version = ")[^"]+/$1$ENV{ENGINE_REQ}/' \
     crates/core/Cargo.toml
   bash scripts/sync-npm-versions.sh --skip-napi "$OLD" "$NEW"
   cargo update --workspace --offline
   npm run generate:contracts
   npm run generate:agent-adapters
   ```

2. Write the changelog section `## [X.Y.Z-rc.N] - YYYY-MM-DD`. When `main`
   already has a `## [X.Y.Z]` section that is not published, delete that
   heading and its link definition first. Its entries then belong to
   `[Unreleased]`. Run `node scripts/changelog-fragments.mjs collect`, which
   also merges repeated `###` headings. Then add the new heading below
   `## [Unreleased]`.
3. Set the compare link of `[X.Y.Z-rc.N]` to the release section directly below
   it: the previous release candidate, or the previous stable release for
   `rc.1`. Start `[Unreleased]` at `vX.Y.Z-rc.N`.
4. Do not change the pinned versions in the README, the Docker files or
   `RELEASED_TAG`.
5. Tell the testers in the release notes how to install the release candidate.
   No default selects it:

   - npm: `npm install --save-dev fallow@next`, or the exact version. Install
     `fallow-type-aware` at the same version.
   - GitHub Action: `uses: fallow-rs/fallow@vX.Y.Z-rc.N` with
     `version: X.Y.Z-rc.N`. The default range `^4` never selects a release
     candidate, so the `version` input is necessary.
   - GitLab: the template at the tag `vX.Y.Z-rc.N` with
     `FALLOW_VERSION: "X.Y.Z-rc.N"`.
   - VS Code: the VSIX file from the GitHub Release.

### Publish a release candidate

Do steps 10 to 13 with these differences:

- The commit subject is `chore: release vX.Y.Z-rc.N`, and the dispatch input is
  `tag=vX.Y.Z-rc.N`.
- `PREVIOUS_TAG` is the tag in the compare link of the changelog section.
- These jobs show as skipped: `Publish Rust crates`, `Publish VS Code
  Marketplace targets`, `Publish Open VSX targets`, `Verify public VS Code
  registry targets` and `Publish to the MCP Registry`. The job `Verify the npm
  dist-tags of the release candidate` runs only for a release candidate.
- Create the signed tag and the GitHub Release with the commands of step 11.
  They add `--prerelease --latest=false`.
- Do not move the rolling tag, and do not do the Docker and NAPI follow-ups of
  step 13.

When a check reports that `latest` moved, restore it at once with
`npm dist-tag add <package>@<old version> latest` for each package that the
error names. Then find the cause before the next run.

### Go from a release candidate to the final release

1. Create the branch `chore/release-vX.Y.Z` from `main`. Set `OLD` to the last
   release candidate and `NEW` to `X.Y.Z`, and run the version commands above.
2. Delete the heading and the link definition of each `## [X.Y.Z-rc.N]`
   section, so that their entries join `[Unreleased]`. Run
   `node scripts/changelog-fragments.mjs collect`, and add the heading
   `## [X.Y.Z] - YYYY-MM-DD`. The final section holds every change since the
   previous stable release. The release metadata check fails while a section of
   a release candidate of this version remains.
3. Set the compare link to `vPREVIOUS...vX.Y.Z`, where `vPREVIOUS` is the
   previous stable release. Start `[Unreleased]` at `vX.Y.Z`.
4. Do the full stable procedure. No result of the release candidate run counts
   for the final release, because the release commit is another commit:

   | Evidence | For the final release |
   |---|---|
   | PGO profiles | Run again. The version is part of each symbol name, and the release accepts only a profile of the same Git tree. The pull request of `chore/release-vX.Y.Z` starts the training. |
   | Release validation (step 9) | Runs again on the pull request of `chore/release-vX.Y.Z`. The version change gives another Git tree, so no run of the release candidate is a proof. |
   | `validate` in `release.yml` | Always runs the dependency audit and the skills contract check. It runs every other job when `validation-plan` finds no proof. No input skips it. |
   | CI on the release commit | Runs again. `release-ci` waits for it. |
   | `release-approval` and the npm 2FA approval | Give both again. |

   To save time, open the release pull request as soon as its last change is
   ready. Validation and PGO training then run at the same time.
5. After the final release is public, remove `next` from each package, so that
   `fallow@next` does not install the old release candidate. No workflow job
   does this. Run this block with an npm login and 2FA. When it stops, run it
   again: it skips a package that has no `next`.

   ```bash
   set -euo pipefail
   awk '/expected_names=\(/{on=1; next} on && /\)/{exit} on{gsub(/[" ]/, ""); print}' \
     .github/workflows/release.yml |
     while read -r name; do
       tags="$(npm dist-tag ls "$name" </dev/null)"
       case $'\n'"$tags" in
         *$'\n'"next: "*) npm dist-tag rm "$name" next </dev/tty ;;
       esac
     done
   ```

## Type-aware bundles

`fallow setup type-aware setup` installs the type-aware companion for a binary that
did not come from npm. It downloads
`fallow-type-aware-<platform>-<arch>.tar.gz`, its `.sig` file and its
`.mldsa65.sig` file from the GitHub release of its own version. The platforms are the Node platforms
`darwin-arm64`, `darwin-x64`, `linux-arm64` and `linux-x64`.

Two release jobs make the bundles:

1. `type-aware-bundle` runs `node scripts/type-aware-bundle.mjs --out
   unsigned-type-aware`. The script reads the `typescript` package and the
   TypeScript platform packages from
   `tools/type-aware-sidecar/package-lock.json`, downloads each tarball, and
   stops when its integrity differs from the lockfile. It writes a
   reproducible archive: sorted paths, zero times and owners, regular files
   only. The launcher loads `platform-check.cjs` before the companion, so a
   `node` of another platform or architecture than the bundle stops with a
   clear message. The job then unpacks the linux-x64 bundle and checks that the
   companion answers a `status` request with the release version.
2. `type-aware-bundle-sign` signs each bundle with the Ed25519 and ML-DSA-65
   binary signing keys, checks both signatures with the public keys, and
   uploads the bundles as `fallow-type-aware-bundles`. `release-assets` takes them into the GitHub
   asset bundle.

To build a bundle on a local machine, run the script with one platform:

```bash
node scripts/type-aware-bundle.mjs --out /tmp/bundles --platform darwin-arm64
```

A local bundle has no release signature. A debug build with the
`test-sidecar-key` feature accepts a bundle that the Ed25519 and ML-DSA-65
keys of the public test seed `[0xAA; 32]` signed, so `fallow setup type-aware setup --yes --from <file>` can run
end to end without a release.

## musl smoke

The `build` job checks the musl binaries only statically, with `readelf`.
The `musl-smoke` job in `release.yml` executes them before publication. It
has two legs:

| Leg | Runner | Container platform |
|---|---|---|
| `linux-x64-musl` | `ubuntu-26.04` | `linux/amd64` |
| `linux-arm64-musl` | `ubuntu-24.04-arm` | `linux/arm64` |

Each leg downloads the exact `unsigned-binaries-<platform>` artifact of its
target. Signing does not change the bytes, so these are the binaries that the
GitHub release and the npm musl packages ship. The leg mounts the binaries,
the `tests/fixtures/basic-project` fixture, and `scripts/musl-smoke.sh`
read-only into an Alpine container. The image is pinned by its multi-arch
index digest, and the container has no network. The script does these
checks:

1. `fallow --version` shows the release version.
2. `fallow dead-code --format json --quiet` on a copy of the fixture exits
   with 0 or 1 and reports the unused fixture file `src/orphan.ts`.
3. `fallow-mcp --version` and `fallow-lsp --version` show the release
   version.
4. The multicall binary, which npm ships as `fallow`, does the same analysis
   and answers `--version`, `mcp-server --version`, and
   `lsp-server --version`.
5. `fallow-similar-code --version` shows the release version, and
   `fallow-similar-code status --json` with an empty cache exits with success
   and reports `model_ready` false. It needs no model and no network.

Alpine has no JSON parser, so the job parses each report with `jq` on the
runner. `release-verified` needs `musl-smoke`, so a failed leg blocks every
publication job. The job has `contents: read` only and no secrets.

The aarch64 leg is the important one. It is the only build that links with
`cargo zigbuild`, it compiles C code (mimalloc, and QuickJS in MCP and
multicall), and it has no PGO profile.

To run the script outside Actions, download the musl assets of a release and
run the script in the pinned image for each platform. The GitHub release has
no asset with the name `fallow-multicall-<platform>`, so set
`FALLOW_SMOKE_SKIP_MULTICALL=1`. To run the multicall checks too, copy
`fallow-<platform>` to `fallow-multicall-<platform>`: the build job makes both
files from the same bytes. In v4.3.0 and older, the asset is a separate CLI
binary, so copy `fallow` from the `@fallow-cli/<platform>` npm package instead:

```bash
docker run --rm --network none --platform linux/arm64 \
  -e FALLOW_SMOKE_VERSION="$VERSION" -e FALLOW_SMOKE_SKIP_MULTICALL=1 \
  -v "$ASSET_DIR:/smoke/bin:ro" \
  -v "$PWD/tests/fixtures/basic-project:/smoke/fixture:ro" \
  -v "$PWD/scripts/musl-smoke.sh:/smoke/musl-smoke.sh:ro" \
  -v "$OUT_DIR:/smoke/out" \
  "alpine@sha256:<digest from release.yml>" \
  sh /smoke/musl-smoke.sh /smoke/bin linux-arm64-musl /smoke/fixture /smoke/out
jq -e 'type == "object"' "$OUT_DIR/dead-code.json"
```

A local Docker daemon without the containerd image store can refuse a second
platform of the same index digest with `cannot overwrite digest`. Remove the
local image before you run the other platform.

## Profile-guided optimization

`release.yml` builds the Rust release binaries with profile-guided
optimization (PGO) on these targets: `x86_64-unknown-linux-gnu`,
`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-musl`,
`aarch64-unknown-linux-gnu`, and `x86_64-pc-windows-msvc`. These binaries are
`fallow-multicall`, `fallow-lsp`, and `fallow-mcp`. The npm packages, the
release archives, and the `fallow-<platform>` release assets ship
`fallow-multicall` as `fallow`. The other build legs, the similar-code provider, and the NAPI addon do not use PGO.

The `aarch64-unknown-linux-musl` leg cannot get a profile. Its build links
with `cargo zigbuild`, and the zig linker rejects the profiler runtime of an
instrumented build. A training build on an arm64 host links, but the host
toolchain changes the crate hashes, so its profile does not match the
release build. The profile of `aarch64-unknown-linux-gnu` matches only about
41% of the functions of the musl build.

The `aarch64-pc-windows-msvc` leg has no profile yet. On the `windows-11-arm`
runner, `npm install` of the training fixtures reaches its timeout and
`pnpm install` fails, so the training job cannot run.

A profile applies only to a build with the same target, the same host
toolchain, and the same resolved features. Cargo hashes these values into the
`-C metadata` value of each crate, and so into each symbol name. LLVM finds a
profile record by the symbol name. A profile from another target or another
package set matches almost no function. It still changes the code, so a size
check or a binary comparison cannot find the problem.

The release workflow does these steps:

1. The `pgo-plan` job runs after `release-context` and selects the mode:
   `reuse`, `train`, or `off`. In `reuse` mode, each `pgo-profile` leg reads
   the profile that `pgo-plan` staged from the release pull request run, and
   steps 2 to 4 do not occur. See "Profile from the release pull request". The steps below
   describe `train` mode.
   The `pgo-profile` job runs after `pgo-plan`, with one leg for each
   PGO target. Each leg uses the runner and the container of its build leg.
   The `aarch64-unknown-linux-gnu` build leg cross-compiles on an x64 runner,
   so its training leg has `train_os`. That leg builds the instrumented
   binary, uploads it as the `pgo-instrumented-<target>` artifact for one
   day, and trains nothing. The `pgo-profile-cross` job downloads that binary
   on the `train_os` runner and does steps 3 and 4 there.
   The `x86_64-apple-darwin` leg builds on the arm64 runner of its build leg
   and runs the instrumented binary through Rosetta. Both jobs run the steps
   of the local composite action `.github/actions/pgo-train`. Its `stage`
   input selects `build-and-train`, `build`, or `train`.
2. The job builds an instrumented `fallow-multicall` and fetches the pinned
   training fixtures: preact, fastify, zod, vue-core, and svelte. An
   `actions/cache` entry keyed on the runner OS, the runner architecture, and
   `benchmarks/download-fixtures.mjs` holds the fixtures. The instrumented
   build skips LTO through `-Clto=off` and `-Clinker-plugin-lto=no` in its
   rustflags. Do not move this switch into `profile.release.lto`: Cargo hashes
   the profile LTO value into the crate symbol names, and the profile then
   matches almost no function. The macOS legs link the instrumented binary
   with `.github/actions/pgo-train/link-keep-unused.sh`, which runs `cc`
   without `-dead_strip`. The Apple linker otherwise removes each unused
   function together with its profile record. Crates with `opt-level = "z"`
   have many unused functions, because rustc shares their generic functions
   with the crates that use them. Do not use `-Clink-dead-code` for this: it
   changes the functions that rustc generates.
3. The job runs `scripts/pgo-train.sh`. The script runs `dead-code`, `duplication`,
   and `health` on each fixture, plus one short `lsp-server` session and one short
   `mcp-server` session. It merges the raw profiles with the `llvm-profdata`
   of the `llvm-tools` component.
4. The job uploads the merged profile as the `pgo-profile-<target>`
   artifact.
5. The `build` legs with `pgo_profile: true` download their profile and write
   `target/pgo-profile/pgo.toml`. That file sets `target.<triple>.rustflags`
   to `-Cprofile-use` and `-Cllvm-args=-pgo-warn-missing-function`. The other
   legs write a `pgo.toml` file without flags.
6. Two cargo builds make the three binaries, both with
   `--config target/pgo-profile/pgo.toml`. The first build has only
   `-p fallow-multicall`, the package set of the training build, so the
   shared crates get the same hashes as in the training build. It also
   compiles every lib crate of the other binaries. The second build has
   `-p fallow-cli -p fallow-lsp -p fallow-mcp -p fallow-multicall`, so Cargo
   resolves the same features. It also has `--bin fallow-lsp --bin fallow-mcp`,
   so it links only these two binaries. The step fails when the second build
   compiles any other crate. On macOS, the second build links one binary at a
   time (`-j 1`). The `aarch64-unknown-linux-musl` leg does the same two builds
   with `cargo zigbuild`, because every binary compiles C on musl (the mimalloc
   allocator, plus QuickJS in MCP and multicall). Its second build also has
   `-j 1`, because concurrent fat-LTO links exceed the runner memory limit.
   The job then copies `fallow-multicall` to `fallow`. No build links the CLI
   binary of the `fallow-cli` crate.
7. On the PGO legs, `.github/scripts/pgo-profile-match.mjs` counts the
   warnings for functions without a profile record in the log of the first
   build. The leg fails when that count is more than 1% of the profile
   functions. Do not count the log of the second build: Cargo prints the
   stored warnings of each fresh crate again. The `fallow-lsp` and
   `fallow-mcp` binaries link the crates of the first build, so the guard of
   step 6 is the profile check for them. A build that matches has almost no
   function without a record, on macOS because of the linker script of step 2.
8. The `build` job fails when a release binary contains the LLVM profiler
   runtime.

A failed `pgo-profile` job fails the release.

### Profile from the release pull request

Training takes up to an hour: the `x86_64-apple-darwin` leg took 59 minutes
in v3.57.0. `pgo-release-profile.yml` takes this time off the release. It
trains the same legs with the same steps (`.github/actions/pgo-train`) on the
head commit of the release pull request. It runs only for a pull request
from the `chore/release-v*` branch of this repository, or for a manual run on
such a branch. It has no credentials and only reads the repository. A new
push to the branch cancels the run of the previous head. The concurrency
group uses the pull request number, so a fork pull request with the same
branch name cannot cancel the run.

A profile matches only a build of the same sources: Cargo hashes the crate
version into each symbol name, so a profile from another version matches
almost no function. Thus the release reuses a profile only when the run
trained a commit with the same Git tree as the release commit. The tree of
the release pull request head equals the tree of the squash merge when the
branch contains the newest `main`. Branch protection does not require an
up-to-date branch. When `main` moves, rebase the release branch before the
merge, or the release trains its own profiles.

`pgo-plan` runs `scripts/pgo-release-plan.mjs`. The script reads the runs of
`pgo-release-profile.yml` on `chore/release-<tag>` and keeps a run only when
all of these are true:

- its event is `pull_request` or `workflow_dispatch`;
- its head repository is this repository;
- its head commit has the tree of the release commit;
- its `run_attempt` is 1.

A rerun keeps the artifacts of the earlier attempts in the artifact list of
the run, so one artifact name can then point to two artifacts. A download
by name takes the newest one. So the script refuses a rerun run. For each
PGO target, the run must have exactly one `pgo-profile-<target>` artifact.
That artifact must not be expired, and its `workflow_run.id` must be the ID
of the run.

The script then stages the profiles of the newest successful run that
passes these checks:

1. It downloads each artifact by its ID through the REST API
   (`GET /repos/{repo}/actions/artifacts/{id}/zip`).
2. It compares the archive with the `sha256` digest that GitHub stores for
   the artifact.
3. It extracts `fallow.profdata` and checks its size and CRC.
4. It writes a non-empty `<stage-dir>/<target>/fallow.profdata` for every
   target.

`pgo-plan` then uploads the stage as the `pgo-staged-profiles` artifact of
the release run. Only a complete stage and a successful upload give
`mode=reuse`. When no run passes the checks and a kept run is still running,
the script waits for it, for at most 75 minutes. In all other cases, and
after an API, download, or upload error, `pgo-plan` gives `mode=train`. That
mode is the training of the release itself. The `pgo` input `false` gives
`mode=off`. The job summary names the mode, the reason, the source run, and
the artifact ID of each target.

In `reuse` mode, each `pgo-profile` leg runs on an Ubuntu runner. It
downloads `pgo-staged-profiles` of this run by the artifact ID that
`pgo-plan` gives. It does not read another run. It uploads the profile of its
target as `pgo-profile-<target>`. The `build` job does not change: it reads
the profile of this run, and the profile match check of step 7 still fails a
profile that does not match. `pgo-profile-cross` does no work.

To train when the pull request run is missing, failed, or expired, start a
run on the release branch before the release dispatch:

```bash
gh workflow run pgo-release-profile.yml --ref "chore/release-v${VERSION}"
```

The artifacts stay for 7 days. A release after that time trains its own
profiles.

### macOS build time

The macOS build legs run on the `macos-latest` runner: an M1 virtual machine
with 3 CPUs and 7 GB of memory. The `x86_64-apple-darwin` leg cross-compiles
on that runner. In v3.50.0, this leg took 164 of its 180 minutes (issue
#5430). The cause was not the PGO training: that is a separate job of about
16 minutes. The cause was one cargo invocation that linked the four
fat-LTO binaries at the same time on 3 CPUs. The same step took from 43 to
145 minutes across the releases of November 2026, with a cold cache each
time, and the arm64 leg of the v3.50.0 run took 14 minutes.

A probe repeated the v3.50.0 build of this leg with the v3.50.0 profile, two
samples per variant, in one run:

| Variant | Rust build |
| --- | --- |
| One invocation, four parallel links | 61 and 85 min |
| `fallow-multicall` first, then the other three links with `-j 1` | 42 and 40 min |

The runner did not swap in any sample. The second build compiled only the
three binaries, so the profile match did not change.

The probe linked a separate CLI binary. In v4.2.0, the three links of the
second build took 9 minutes (`fallow-lsp`), 17 minutes (`fallow-mcp`), and 23
minutes (`fallow`) on the macOS arm64 leg. The release now ships the multicall
binary as `fallow`, so the second build makes two links and has no CLI link.

Decision: keep PGO on the macOS x64 leg (8.5% to 10.2% less CPU time) and
build in two steps on every leg (with `-j 1` on the second link step on
macOS and `aarch64-unknown-linux-musl`). The
other options were worse:

- A native Intel runner (`macos-15-intel`) needs a new training host,
  because the host toolchain changes the crate hashes. It is also the last
  Intel macOS image.
- A higher time limit alone keeps the slow builds and gives a margin that
  becomes smaller as the code grows.
- PGO off for this leg loses the CPU gain and does not fix the parallel
  links of the arm64 leg.

The 180 minute limit stays. It covers a runner that is 3 times slower than
the probe runners.

### ARM64 Linux build memory

The two ARM64 Linux build legs cross-compile on an x64 `ubuntu-26.04` runner
with about 16 GiB of memory and 3 GiB of swap. The fat-LTO link of
`fallow-multicall` needs 18 to 19 GiB of memory and swap together on these
legs, and about 8 GiB on the x64 Linux gnu leg. Without more swap, the result
depends on the runner. In a probe of the gnu leg, the kernel killed rustc in 2
of 4 builds. Both failed builds had a runner with about 300 MiB less memory
than the runners of the builds that passed.

The step `Add swap for the ARM64 Linux links` adds a 16 GiB swap file before
the first Cargo call. It fails the leg when the swap file is not active. The
swap file does not change the binaries: builds with and without it had the
same SHA-256 digests.

The step `Report the memory of the ARM64 Linux links` prints the swap peak
(`memory.swap.peak`, in bytes) and the number of killed processes (`oom_kill`
in `memory.events`). It also runs after a failed build.

A memory failure of a build leg shows one of these signs during the
`fallow-multicall` link:

- `signal: 9, SIGKILL` for rustc, and an `oom_kill` count above 0: the kernel
  killed the compiler. Increase the swap file. A rerun alone can fail again.
- Exit code 143 for the step: the runner stopped the build. Read the report
  step. When `memory.swap.peak` is near the swap size, increase the swap file.
  Otherwise rerun the failed leg once.

### Release without PGO

Set the `pgo` input to `false` only when the training job blocks a release and
the cause is not in the release commit. The `pgo-plan` job then gives
`mode=off` and reads no runs:

```bash
gh workflow run release.yml --ref main \
 -f tag="$TAG" \
 -f pgo=false
```

The `pgo-profile` legs then do no work, and every `build` leg writes a
`pgo.toml` file without flags. Fix the cause before the next release.

### Train a profile locally

Use the host triple, so that the per-target rustflags value applies. Set
`MBX_DISABLE=1` for every instrumented or PGO build. The script creates the
output directory.

```bash
export CARGO_INCREMENTAL=0 MBX_DISABLE=1
rustup component add llvm-tools
node benchmarks/download-fixtures.mjs --only preact,fastify,zod,vue-core,svelte
triple="$(rustc -vV | sed -n 's/^host: //p')"
mkdir -p target/pgo
linker=""
case "$triple" in
  *-apple-darwin) linker=", '-Clinker=$PWD/.github/actions/pgo-train/link-keep-unused.sh'" ;;
esac
printf "[target.%s]\nrustflags = ['-Cprofile-generate=%s', '-Clto=off', '-Clinker-plugin-lto=no'%s]\n" \
 "$triple" "$PWD/target/pgo-raw" "$linker" > target/pgo/generate.toml
cargo build --release --locked --target "$triple" -p fallow-multicall \
 --target-dir target/pgo-instr --config target/pgo/generate.toml
scripts/pgo-train.sh "target/pgo-instr/$triple/release/fallow-multicall" \
 benchmarks/fixtures/real-world target/pgo/fallow.profdata
printf "[target.%s]\nrustflags = ['-Cprofile-use=%s', '-Cllvm-args=-pgo-warn-missing-function']\n" \
 "$triple" "$PWD/target/pgo/fallow.profdata" > target/pgo/pgo.toml
cargo build --release --locked --target "$triple" -p fallow-multicall \
 --target-dir target/pgo-use --config target/pgo/pgo.toml 2>&1 | tee target/pgo/build.log
node .github/scripts/pgo-profile-match.mjs --log target/pgo/build.log \
 --functions "$(llvm-profdata show target/pgo/fallow.profdata | sed -n 's/^Total functions: //p')"
```

Use the `llvm-profdata` from the sysroot of the toolchain when it is not on
`PATH`.

To compare a base build with the PGO build on the held-out fixtures, fetch
query, vite, and astro, then run
`node .github/scripts/pgo-compare.mjs --base <bin> --pgo <bin> --fixtures benchmarks/fixtures/real-world`.

### Ship gate

`pgo-validate.yml` runs on pull requests that change `scripts/pgo-train.sh`,
`.github/scripts/pgo-compare.mjs`, `.github/scripts/pgo-profile-match.mjs`,
`.github/scripts/pgo-build-log.mjs`, `benchmarks/download-fixtures.mjs`,
`.github/actions/setup-rust/**`, `.github/actions/pgo-train/**`,
`.cargo/config.toml`, `release.yml`, `pgo-validate.yml`, `Cargo.toml`, or
`rust-toolchain.toml`. It skips Dependabot Cargo branches, and it runs every
Sunday on `main`. It trains a profile for the Linux x64 gnu and macOS arm64
targets through `.github/actions/pgo-train`, with the same inputs, runners,
and container as `release.yml`. So a broken training action fails this gate
before it fails a release. The
other PGO targets need runners that run only in a release. It builds
`fallow-multicall` with and without the profile on Linux x64 and macOS arm64,
and compares the held-out fixtures query, vite, and astro with interleaved
runs. The gate fails when these conditions occur:

- More than 1% of the profile functions have no profile record in the PGO
  build.
- The PGO geomean wall time on Linux x64 is not at least 5% lower than base.
- A PGO binary is larger than its base binary.
- `pgo-compare.mjs` writes no `Gate: pass` line.

### Traps

- Never set `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`, or `CARGO_BUILD_RUSTFLAGS`
  in the release workflow. The first two replace the target rustflags in
  `.cargo/config.toml`, which hold the Windows `/STACK:16777216` flag. Cargo
  ignores `CARGO_BUILD_RUSTFLAGS` when a target has rustflags. A per-target
  value (`CARGO_TARGET_<TRIPLE>_RUSTFLAGS` or a `--config` file) merges with
  `.cargo/config.toml`, also under `cargo zigbuild`.
- `mbx` caches on the flag string, not on the profile content. Build with
  `MBX_DISABLE=1`. CI does not use `mbx`.
- Cargo also tracks only the flag string. The `build` job puts the profile
  hash in the profile file name, so a restored Cargo cache cannot reuse crates
  that an older profile built.
- `-Cllvm-args=-pgo-warn-mismatch` does not exist in the LLVM of rustc 1.97.
  `-Cllvm-args=-pgo-warn-missing-function` exists, and the profile match
  check needs it.
- A failed PGO build can leave the instrumented binary in `target/`. Give each
  build its own `--target-dir`, and make sure that the PGO binary differs from
  the instrumented binary.
- The instrumented binary is about 2.5 times larger than a release binary. It
  must never become a release asset.
- Never apply a profile to a target, a host, or a package set that it was not
  trained on. It matches almost no function and gives no benefit. To add a
  PGO target, add a leg to the `pgo-profile` job of `release.yml` and of
  `pgo-release-profile.yml`, set `pgo_profile: true` on its build leg, add
  the target to the `--targets` list of `pgo-plan`, and add the target to
  `PGO_LEGS` in `scripts/workflow-policy.test.mjs`. A cross-compiled leg cannot run its
  instrumented binary on its runner: give it `train_os` and a leg in
  `pgo-profile-cross` of both workflows. Do not train on a native host instead, because the
  host toolchain changes the crate hashes. `pgo-validate.yml` runs on pull
  requests, so it covers only the Linux x64 and macOS arm64 targets.
- A profile does not transfer to another target of the same OS. The Linux
  x64 gnu profile matched only about 42% of the functions of the musl build
  and made it no faster.
- Do not train a cross-compiled leg under `qemu-user` in the bullseye
  container. Bullseye has `qemu-user` only in the frozen security suite,
  whose index points to removed packages. Use `train_os` and
  `pgo-profile-cross` instead.
- Thin LTO in the instrumented build gave the final binary less than 1% more
  speed in two measurements, so the build keeps LTO off. `-Clto=thin` in
  rustflags fails, because rustc accepts LTO only for the final crate. A
  profile LTO value of `thin` changes the crate hashes.
- Build the Rust binaries as the build job does: first `fallow-multicall`
  alone, then all four packages in one invocation with
  `--bin fallow-lsp --bin fallow-mcp`. A
  build of `fallow-cli`, `fallow-lsp`, or `fallow-mcp` alone resolves other
  features and gives other crate hashes.
- `absolute_path` in `scripts/pgo-train.sh` runs `cd` in a command
  substitution, where errexit does not apply. The script creates the output
  directory first and stops when the path does not resolve.
- Do not name a raw profile only by the process ID (`%p`). Windows can give
  a new process the ID of an earlier process. The later run then writes to
  the file of the earlier run, and a check for a new file fails on a correct
  run.
  `scripts/pgo-train.sh` gives each run its own name prefix and checks that
  each run wrote a profile with that prefix.

## Verify and close

12. Query the GitHub Release and require a non-draft release marked immutable,
    with the prerelease mark only on a release candidate, with the expected title, a non-empty body, the exact
    comparison link, the signed tag at `RELEASE_COMMIT`, and uploaded assets.
    Publication also triggers `release-published.yml`, which asserts the same
    title, body, comparison link, and naming rules. Require that run green.
    Assets, tag and target are frozen at publication, but the title and body
    are not, so a failure there is repaired with `gh release edit --title` or
    `--notes-file` rather than by recreating anything.
    The same workflow runs the Action on a glibc Linux runner with binary
    verification on, against the release that npm now serves as `latest`. A
    failure of that job means that the Action is broken for users: repair it
    with a patch release. After `action-smoke` passes on a stable release,
    `sync-skills-release` opens or updates the `sync-fallow-release` pull
    request in `fallow-rs/fallow-skills` with the new `fallowVersion`, rebuilt
    `codex-app` bundle, and bumped plugin version. Merge that pull request to
    update the Claude marketplace, Claude Plugin Directory, Codex marketplace,
    and Grok Build (formerly Cursor) plugin and to publish the `fallow-skills` GitHub Release with
    the OpenAI submission ZIP and Claude Desktop `.mcpb` extension.
    Then verify every published crate, npm package, editor package, MCP
    Registry entry, binary, schema, documentation deployment, and companion
    contract from its real public endpoint.
13. Complete the required post-publication NAPI, Docker, rolling-tag, issue,
    discussion, and companion-repository follow-ups. Require their resulting
    `main` workflows to finish green and every touched worktree to be clean.

Do not report a release complete while any publication, public release-note,
registry, companion, deployment, or post-release verification gate is pending.

## Instrument package

`@fallow-cli/instrument` in `tools/instrument` has its own version and its own
workflow, `release-instrument.yml`. A Fallow release does not include it, and
it has no GitHub Release. A release publishes nine npm packages with one
version: the root package and eight platform packages with the native addon.

The workflow accepts the version of `tools/instrument/package.json`, which
gets the dist-tag `latest`. It also accepts a release candidate of that
version, for example `0.1.0-rc.0`, which gets the dist-tag `next`. A release
candidate needs no commit.

`tools/instrument/scripts/pack.mjs` writes the version and the
`optionalDependencies` into the tarballs. The tracked `package.json` keeps
`private: true`, because the directory holds no addon and a direct
`npm publish` would ship a broken package.

### Dry run

A run with `publish=false` needs no approval and no credential. It works on
each branch. It builds the eight addons, packs the nine tarballs and runs the
package tests against the tarballs on each platform. Use it before each release:

```bash
gh workflow run release-instrument.yml --repo fallow-rs/fallow --ref main \
  -f version=0.1.0-rc.0 -f publish=false
gh run list --repo fallow-rs/fallow --workflow release-instrument.yml --limit 3
```

### First publication

npm accepts a trusted publisher only for a package that exists. So a
maintainer publishes the release candidate from a terminal, and the workflow
publishes the release. Use npm 11.15.0 or later, and an npm account that can
publish to the `@fallow-cli` scope.

| Step | Who can do it |
|---|---|
| 1. Dry run and download | A person or a script with write access to the repository. No npm credential |
| 2. Publish the release candidate | An interactive login with 2FA. A granular access token with "Bypass 2FA" and write access to the scope also works. npm plans to remove direct publication with these tokens in January 2027 |
| 3. Add the trusted publishers | Only an interactive login with 2FA. npm refuses a token that bypasses 2FA |
| 4. Disallow tokens | An interactive login with 2FA. A token that bypasses 2FA is not verified for this step |
| 5. Publish the release | A person who can approve `release-approval`. No npm credential |

1. Start the dry run, require a green run, and download its tarballs. Use
   `gh` 2.108.0 or later, because an older version can omit the URL of the run:

   ```bash
   run_url="$(gh workflow run release-instrument.yml --repo fallow-rs/fallow --ref main \
     -f version=0.1.0-rc.0 -f publish=false)"
   run_id="${run_url##*/}"
   gh run view "$run_id" --repo fallow-rs/fallow --json url,headSha,displayTitle
   gh run watch "$run_id" --repo fallow-rs/fallow --exit-status
   gh run download "$run_id" --repo fallow-rs/fallow \
     --name instrument-tarballs --dir /tmp/instrument-tarballs
   ```

2. Publish the nine tarballs from the root of an updated `main` checkout. The
   script publishes the root package last. After a failure, run it again: it
   skips each package that npm has with the same bytes.

   ```bash
   npm --version
   npm login
   node tools/instrument/scripts/publish.mjs \
     --tarballs /tmp/instrument-tarballs --version 0.1.0-rc.0 --tag next
   npm view @fallow-cli/instrument dist-tags
   ```

   Until step 5, `latest` can also name the release candidate.

3. Add the trusted publisher to each package. npm asks for 2FA at the first
   call. Select the option that skips 2FA for the next five minutes. A new
   trusted publisher expires when no publication uses it within two days, so
   do step 5 within two days.

   ```bash
   cd tools/instrument
   packages="$(node -e 'import("./scripts/packages.mjs").then((m) => console.log(m.PACKAGES.join("\n")))')"
   for name in $(echo "$packages"); do
     npm trust github "$name" --repo fallow-rs/fallow --file release-instrument.yml \
       --env release --allow-publish --yes
     sleep 2
   done
   for name in $(echo "$packages"); do npm trust list "$name"; done
   ```

4. Require 2FA and disallow tokens for each package. A trusted publisher still
   works with this setting. Use the shell of step 3:

   ```bash
   for name in $(echo "$packages"); do npm access set mfa=publish "$name"; done
   ```

5. Publish the release, then approve the `release-approval` review of the run:

   ```bash
   gh workflow run release-instrument.yml --repo fallow-rs/fallow --ref main \
     -f version=0.1.0 -f publish=true
   ```

   The run publishes the packages and creates the tag `instrument-v0.1.0`.

6. Check the public package in an empty directory:

   ```bash
   cd "$(mktemp -d)" && npm init -y >/dev/null
   npm install @fallow-cli/instrument@0.1.0
   npm audit signatures
   node -e 'console.log(require("@fallow-cli/instrument").coreVersion())'
   npm view @fallow-cli/instrument dist-tags
   ```

### Later releases

1. Merge a pull request that sets the new version in
   `tools/instrument/package.json`, `package-lock.json`, `Cargo.toml` and
   `Cargo.lock`, and builds `index.js` again:

   ```bash
   cd tools/instrument
   npm ci --ignore-scripts
   npm version --no-git-tag-version <version>
   # In Cargo.toml, set the same version in [workspace.package] and in the
   # `fallow_wall_time` dependency.
   npm run build:debug
   npm test
   ```

2. Do step 5 and step 6 of the first publication with the new version.

A new platform package needs a first publication of its own. Before step 2, do
step 1 and step 2 of the first publication with a release candidate of the new
version. That publishes the candidate of all packages. Then do the
`npm trust github` and `npm access` loops of step 3 and step 4 for the new name
only:

```bash
packages="@fallow-cli/instrument-<platform>"
```

When the run fails after a part of the packages is public, run the failed jobs
again. The `publish` job skips each package that npm has with the same bytes.
Do not start a new run for the same version: a new build can give other bytes,
and the job refuses them. When the tarball artifact is older than its seven
days of retention, release the next version.

When only the `tag` job fails and a second attempt does not help, a maintainer
creates the tag on the commit of the run:

```bash
git tag -s instrument-v0.1.0 <commit> -m "instrument-v0.1.0"
git push origin instrument-v0.1.0
```

### New coverage core version

The core is `oxc_coverage_instrument` from `fallow-rs/oxc-coverage`. One pull
request moves these pins together, and Dependabot ignores each of them:

- `oxc_coverage_instrument` and `oxc_coverage_transform` in
  `tools/instrument/Cargo.toml`;
- the `oxc-coverage-instrument` development dependency in
  `tools/instrument/package.json`;
- the `oxc_*` crates in `tools/instrument/Cargo.toml`, when the new core
  depends on another Oxc version. All must have the version of the core.

```bash
cd tools/instrument
npm ci --ignore-scripts
# Set the versions in Cargo.toml before the next command.
cargo update -p oxc_coverage_instrument -p oxc_coverage_transform
cargo tree -i oxc_ast
npm install --save-dev --save-exact --ignore-scripts oxc-coverage-instrument@<version>
npm run build:debug
npm test
```

`cargo tree` fails when the build has two versions of `oxc_ast`. Change each core
version and the source tag in `README.md`. Set a new package version in the
same pull request, run the dry run on its branch, and release after the merge.

The parity test compares the package with `oxc-coverage-instrument`, also with
`wallTime`. Version 0.24.0 is the last one with that option. In the pull
request that moves past 0.24.0, remove the `wallTime` cases from the parity
test. Keep the wall-time tests that do not need the other package.
