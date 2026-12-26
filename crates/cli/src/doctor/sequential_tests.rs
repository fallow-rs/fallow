use std::path::Path;

use fallow_output::{DoctorCheck, DoctorCheckId, DoctorCheckStatus};

use super::check_sequential_invocations;

fn run_check(root: &Path) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();
    check_sequential_invocations(root, &mut checks);
    checks
}

#[test]
fn warns_on_chained_package_json_scripts() {
    let root = tempfile::tempdir().expect("temp root");
    std::fs::write(
        root.path().join("package.json"),
        r#"{
  "scripts": {
    "check:and": "fallow dead-code && fallow dupes",
    "check:semi": "fallow dead-code; fallow health",
    "check:npx": "npx fallow dead-code && npx fallow architecture",
    "check:pnpm": "pnpm exec fallow dead-code && pnpm exec fallow health",
    "check:bare": "fallow --format json --quiet && fallow --format sarif --quiet",
    "check:single": "fallow --format json --quiet",
    "check:flags": "fallow dead-code && fallow flags",
    "check:audit-only": "fallow audit --base main",
    "check:audit-security": "fallow audit --base main && fallow security",
    "check:setup-audit": "fallow setup agent install && fallow audit",
    "check:version-long": "fallow --version && fallow",
    "check:version-short": "fallow -v && fallow",
    "check:utility-chain": "fallow doctor && fallow init && fallow explain unused-export && fallow fix --dry-run"
  }
}"#,
    )
    .expect("write package.json");

    let warnings = run_check(root.path());
    assert_eq!(warnings.len(), 5, "got: {warnings:#?}");
    for check in &warnings {
        assert_eq!(check.id, DoctorCheckId::SequentialInvocations);
        assert_eq!(check.status, DoctorCheckStatus::Warn);
        assert!(!check.required);
        assert!(
            check
                .message
                .contains("Consider replacing them with one single-pass `fallow` run"),
            "missing advisory single-pass hint: {}",
            check.message
        );
        assert!(
            check.message.contains("`fallow audit`"),
            "missing audit hint: {}",
            check.message
        );
    }

    let messages: Vec<&str> = warnings.iter().map(|c| c.message.as_str()).collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("scripts.check:and") && m.contains("dead-code, duplication")),
        "{messages:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("scripts.check:semi") && m.contains("dead-code, health")),
        "{messages:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("scripts.check:npx") && m.contains("dead-code, architecture")),
        "{messages:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("scripts.check:pnpm") && m.contains("dead-code, health")),
        "{messages:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("scripts.check:bare") && m.contains("fallow, fallow")),
        "{messages:#?}"
    );
}

#[test]
fn groups_invocations_by_scope_and_working_directory() {
    let root = tempfile::tempdir().expect("temp root");
    std::fs::write(
        root.path().join("package.json"),
        r#"{
  "scripts": {
    "roots:distinct": "fallow dead-code --root packages/a && fallow dead-code --root packages/b",
    "workspaces:distinct": "fallow dead-code --workspace package-a && fallow dead-code --workspace package-b",
    "configs:distinct": "fallow dead-code --config a.toml && fallow dead-code --config b.toml",
    "prod:distinct": "fallow dead-code --production && fallow dead-code",
    "cd:distinct": "cd packages/a && fallow && cd ../b && fallow",
    "cd:same-dir": "cd packages/a && fallow dead-code && fallow dupes",
    "roots:same": "fallow dead-code --root packages/a && fallow health --root packages/a"
  }
}"#,
    )
    .expect("write package.json");

    let wf_dir = root.path().join(".github/workflows");
    std::fs::create_dir_all(&wf_dir).expect("create workflows dir");
    std::fs::write(
        wf_dir.join("scopes.yml"),
        r"jobs:
  distinct-working-dirs:
    runs-on: ubuntu-latest
    steps:
      - working-directory: editors/vscode
        run: npx fallow dead-code
      - working-directory: npm/fallow
        run: npx fallow dead-code
  same-working-dir:
    runs-on: ubuntu-latest
    steps:
      - working-directory: editors/vscode
        run: npx fallow dead-code
      - working-directory: editors/vscode
        run: npx fallow duplication
  distinct-roots:
    runs-on: ubuntu-latest
    steps:
      - run: npx fallow dead-code --root editors/vscode
      - run: npx fallow dead-code --root npm/fallow
  distinct-step-cds:
    runs-on: ubuntu-latest
    steps:
      - run: cd packages/a && npx fallow dead-code
      - run: cd packages/b && npx fallow dead-code
  same-step-cd-and-working-dir:
    runs-on: ubuntu-latest
    steps:
      - run: cd packages/a && npx fallow dead-code
      - working-directory: packages/a
        run: npx fallow duplication
",
    )
    .expect("write workflow");

    let warnings = run_check(root.path());
    assert_eq!(warnings.len(), 4, "got: {warnings:#?}");
    assert!(
        warnings
            .iter()
            .any(|c| c.message.contains("scripts.cd:same-dir")),
        "{warnings:#?}"
    );
    assert!(
        warnings
            .iter()
            .any(|c| c.message.contains("scripts.roots:same")),
        "{warnings:#?}"
    );
    assert!(
        warnings.iter().any(|c| c
            .message
            .contains(".github/workflows/scopes.yml (job 'same-working-dir')")),
        "{warnings:#?}"
    );
    assert!(
        warnings.iter().any(|c| c
            .message
            .contains(".github/workflows/scopes.yml (job 'same-step-cd-and-working-dir')")),
        "{warnings:#?}"
    );
}

#[test]
fn does_not_combine_mutually_exclusive_shell_branches() {
    let root = tempfile::tempdir().expect("temp root");
    std::fs::write(
        root.path().join("package.json"),
        r#"{
  "scripts": {
    "branch:single-each": "if [ \"$PR\" ]; then fallow dead-code --changed-since main; else fallow dead-code; fi",
    "branch:same-scope": "if [ \"$PR\" ]; then fallow dead-code; else fallow health; fi",
    "branch:cd-then-post-fi-cd": "if [ \"$PR\" ]; then cd packages/a; fallow dead-code; else echo skip; fi; cd packages/b; fallow dead-code",
    "branch:two-in-one": "if [ \"$PR\" ]; then fallow dead-code && fallow dupes; else fallow health; fi"
  }
}"#,
    )
    .expect("write package.json");

    let warnings = run_check(root.path());
    assert_eq!(warnings.len(), 1, "got: {warnings:#?}");
    assert!(
        warnings[0].message.contains("scripts.branch:two-in-one"),
        "{}",
        warnings[0].message
    );
}

#[test]
fn ignores_heredocs_and_multiline_quoted_strings() {
    let root = tempfile::tempdir().expect("temp root");
    let wf_dir = root.path().join(".github/workflows");
    std::fs::create_dir_all(&wf_dir).expect("create workflows dir");
    std::fs::write(
        wf_dir.join("docs-summary.yml"),
        r#"jobs:
  summary:
    runs-on: ubuntu-latest
    steps:
      - name: Write summary via heredoc
        run: |
          cat <<'EOF' >> "$GITHUB_STEP_SUMMARY"
          fallow dead-code
          fallow health
          EOF
          cat <<-END
          	fallow dead-code
          	fallow duplication
          	END
      - name: Echo multiline double-quoted text
        run: |
          echo "Run:
          fallow dead-code
          fallow health"
      - name: Single analysis after heredoc
        run: |
          fallow --output-file report.json --format json --quiet
"#,
    )
    .expect("write workflow");

    let warnings = run_check(root.path());
    assert!(warnings.is_empty(), "got: {warnings:#?}");
}

#[test]
fn herestring_does_not_swallow_following_fallow_commands() {
    let root = tempfile::tempdir().expect("temp root");
    let wf_dir = root.path().join(".github/workflows");
    std::fs::create_dir_all(&wf_dir).expect("create workflows dir");
    std::fs::write(
        wf_dir.join("herestring.yml"),
        r"jobs:
  check:
    runs-on: ubuntu-latest
    steps:
      - run: |
          grep -q foo <<< bar
          fallow dead-code --quiet
          fallow health --quiet
",
    )
    .expect("write workflow");

    let warnings = run_check(root.path());
    assert_eq!(warnings.len(), 1, "got: {warnings:#?}");
    assert!(
        warnings[0]
            .message
            .contains(".github/workflows/herestring.yml (job 'check')"),
        "{}",
        warnings[0].message
    );
    assert!(
        warnings[0].message.contains("dead-code, health"),
        "{}",
        warnings[0].message
    );
}

#[test]
fn warns_on_github_actions_multi_step_multiline_and_always_conditions() {
    let root = tempfile::tempdir().expect("temp root");
    let wf_dir = root.path().join(".github/workflows");
    std::fs::create_dir_all(&wf_dir).expect("create workflows dir");
    std::fs::write(
        wf_dir.join("ci.yml"),
        r"name: CI
on: [push, pull_request]
jobs:
  multi-step:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - name: Dead code
        run: npx fallow dead-code --quiet
      - name: Duplication
        run: npx fallow duplication --quiet
  multiline-run:
    runs-on: ubuntu-latest
    steps:
      - name: Quality checks
        run: |
          fallow dead-code --quiet
          fallow health --quiet
  always-step:
    runs-on: ubuntu-latest
    steps:
      - run: npx fallow dead-code --quiet
      - if: ${{ always() }}
        run: npx fallow health --quiet
  separate-a:
    runs-on: ubuntu-latest
    steps:
      - run: npx fallow dead-code --quiet
  separate-b:
    runs-on: ubuntu-latest
    steps:
      - run: npx fallow duplication --quiet
  conditional-branches:
    runs-on: ubuntu-latest
    steps:
      - if: github.event_name == 'pull_request'
        run: npx fallow dead-code --changed-since main
      - if: github.event_name == 'push'
        run: npx fallow dead-code
  utility-and-single:
    runs-on: ubuntu-latest
    steps:
      - run: |
          fallow -v
          fallow --version
          fallow doctor
          fallow --ci > fallow.sarif
",
    )
    .expect("write workflow");

    let warnings = run_check(root.path());
    assert_eq!(warnings.len(), 3, "got: {warnings:#?}");
    assert!(
        warnings.iter().any(|c| c
            .message
            .contains(".github/workflows/ci.yml (job 'multi-step')")),
        "{warnings:#?}"
    );
    assert!(
        warnings.iter().any(|c| c
            .message
            .contains(".github/workflows/ci.yml (job 'multiline-run')")),
        "{warnings:#?}"
    );
    assert!(
        warnings.iter().any(|c| c
            .message
            .contains(".github/workflows/ci.yml (job 'always-step')")),
        "{warnings:#?}"
    );
}

#[test]
fn warns_on_gitlab_ci_sequential_job_scripts_only() {
    let root = tempfile::tempdir().expect("temp root");
    std::fs::write(
        root.path().join(".gitlab-ci.yml"),
        r"stages:
  - check

.fallow-template:
  script:
    - fallow dead-code
    - fallow dupes

quality:
  stage: check
  script:
    - npx fallow dead-code --quiet
    - npx fallow architecture --quiet

distinct-dirs:
  stage: check
  script:
    - cd packages/a
    - fallow dead-code
    - cd ../b
    - fallow dead-code

single-pass:
  stage: check
  script:
    - fallow -v
    - fallow --ci

job-a:
  stage: check
  script:
    - fallow dead-code

job-b:
  stage: check
  script:
    - fallow health
",
    )
    .expect("write .gitlab-ci.yml");

    let warnings = run_check(root.path());
    assert_eq!(warnings.len(), 1, "got: {warnings:#?}");
    assert!(
        warnings[0]
            .message
            .contains(".gitlab-ci.yml (job 'quality')"),
        "{}",
        warnings[0].message
    );
    assert!(
        warnings[0].message.contains("dead-code, architecture"),
        "{}",
        warnings[0].message
    );
}

#[test]
fn ignores_trace_queries_and_line_continuations() {
    let root = tempfile::tempdir().expect("temp root");
    std::fs::write(
        root.path().join("package.json"),
        r#"{
  "scripts": {
    "debug": "fallow dead-code --trace src/a.ts:foo && fallow dead-code --trace-dependency lodash"
  }
}"#,
    )
    .expect("write package.json");
    let wf_dir = root.path().join(".github/workflows");
    std::fs::create_dir_all(&wf_dir).expect("create workflows dir");
    std::fs::write(
        wf_dir.join("single.yaml"),
        r"jobs:
  check:
    steps:
      - run: |
          fallow \
            --format json \
            --quiet
",
    )
    .expect("write workflow");

    let warnings = run_check(root.path());
    assert!(warnings.is_empty(), "got: {warnings:#?}");
}

#[test]
fn preserves_positional_paths_background_jobs_and_github_job_defaults() {
    let root = tempfile::tempdir().expect("temp root");
    std::fs::write(
        root.path().join("package.json"),
        r#"{
  "scripts": {
    "distinct-paths": "fallow dead-code foo && fallow health bar",
    "parallel-jobs": "fallow health & fallow dead-code & wait"
  }
}"#,
    )
    .expect("write package.json");
    let wf_dir = root.path().join(".github/workflows");
    std::fs::create_dir_all(&wf_dir).expect("create workflows dir");
    std::fs::write(
        wf_dir.join("defaults.yml"),
        r"on: push
jobs:
  distinct-dirs:
    runs-on: ubuntu-latest
    defaults:
      run:
        working-directory: x
    steps:
      - run: fallow health
      - run: fallow dead-code
        working-directory: .
  same-dirs:
    runs-on: ubuntu-latest
    defaults:
      run:
        working-directory: x
    steps:
      - run: fallow health
      - run: fallow dead-code
        working-directory: x
",
    )
    .expect("write workflow");

    let warnings = run_check(root.path());
    assert_eq!(warnings.len(), 1, "got: {warnings:#?}");
    assert!(
        warnings[0].message.contains("job 'same-dirs'"),
        "expected only same-dirs warning, got: {}",
        warnings[0].message
    );
}

#[test]
fn fd_redirection_with_ampersand_is_not_treated_as_background_job() {
    let root = tempfile::tempdir().expect("temp root");
    std::fs::write(
        root.path().join("package.json"),
        r#"{
  "scripts": {
    "check": "fallow dead-code 2>&1 && fallow health 2>&1"
  }
}"#,
    )
    .expect("write package.json");

    let warnings = run_check(root.path());
    assert_eq!(warnings.len(), 1, "got: {warnings:#?}");
    assert!(
        warnings[0].message.contains("dead-code, health"),
        "{}",
        warnings[0].message
    );
}
