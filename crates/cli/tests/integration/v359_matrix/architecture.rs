//! Bare dead-code selections include architecture in 3.59. Keep the same
//! report sections and the same result for a list that skips every analysis.
use super::Fixture;
use super::fixture::write;

#[test]
fn explicit_architecture_preserves_bare_selection() {
    let fixture = Fixture::new();
    let root = fixture.project.path();
    write(root, "packages/core/src/ring1.ts", "import './ring2';\n");
    write(root, "packages/core/src/ring2.ts", "import './ring1';\n");
    let entry = "packages/core/src/index.ts";
    let contents = std::fs::read_to_string(root.join(entry)).unwrap();
    write(root, entry, format!("{contents}\nimport './ring1';\n"));

    for (selector, list, expected) in [
        ("--only", "check", "dead-code"),
        ("--only-analyses", "dead-code,health", "dead-code,health"),
        ("--only", "dead-code,dupes", "dead-code,duplication"),
        (
            "--only-analyses",
            "dead-code,health,duplication",
            "dead-code,health,duplication",
        ),
        ("--skip", "dead-code", "dead-code"),
        ("--skip-analyses", "check,health", "dead-code,health"),
        (
            "--skip-analyses",
            "dead-code,duplication",
            "dead-code,duplication",
        ),
        (
            "--skip",
            "dead-code,health,duplication",
            "dead-code,health,duplication",
        ),
    ] {
        let before = format!("fallow {selector} {list} --format json");
        let kind = if selector.starts_with("--only") {
            "--only-analyses"
        } else {
            "--skip-analyses"
        };
        let after = format!("fallow {kind} {expected},architecture --format json");
        let scripts = tempfile::tempdir().unwrap();
        let package = super::migrate(scripts.path(), [before.as_str()]);
        assert_eq!(package["scripts"]["0"], after, "{before}");
        if kind == "--skip-analyses" && expected == "dead-code,health,duplication" {
            for line in [&before, &after] {
                let output = fixture.invoke(line, None);
                assert_eq!(output.code, 2, "{line}: {}", output.stdout);
                assert!(
                    output.stdout.contains("leaves no analysis to run"),
                    "{}",
                    output.stdout
                );
            }
        } else {
            let stderr = fixture.assert_equivalent("fallow", &before, &after);
            let value = list.split(',').next().unwrap();
            let message = format!(
                "warning: In version 4, {value} in {selector} no longer includes the architecture report. Add architecture to the list to keep today's result."
            );
            assert_eq!(
                stderr.lines().filter(|&line| line == message).count(),
                1,
                "{before}: {stderr}"
            );
        }
    }
}

#[test]
fn selector_notices_name_the_original_argument_once() {
    let fixture = Fixture::new();
    let line = "fallow --skip health --skip-analyses=check --no-type-aware --format json";
    let output = fixture.accepted("fallow", line, None);
    assert_eq!(
        output
            .stderr
            .matches("no longer includes the architecture report")
            .count(),
        1,
        "{}",
        output.stderr
    );
    assert!(
        output.stderr.contains("check in --skip-analyses"),
        "{}",
        output.stderr
    );
    assert_eq!(
        output
            .stderr
            .matches("--no-type-aware has no effect, because")
            .count(),
        1,
        "{}",
        output.stderr
    );
    for mode in [
        "--only-analyses dead-code,architecture",
        "--only health",
        "--skip check --skip architecture",
        "audit --only-analyses dead-code --base main",
        "audit --skip-analyses dead-code --base main",
        "--only dead-code --quiet",
    ] {
        let line = format!("fallow {mode} --format json");
        let output = fixture.accepted(mode, &line, None);
        assert!(
            !output
                .stderr
                .contains("no longer includes the architecture report"),
            "{line}: {}",
            output.stderr
        );
    }
}
