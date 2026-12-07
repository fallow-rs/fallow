use std::path::Path;
use std::process::ExitCode;

use super::{AGENTS_GUIDE_TEMPLATE, InitOptions, run_init};

fn agents_opts(root: &Path) -> InitOptions<'_> {
    InitOptions {
        root,
        use_toml: false,
        agents: true,
        hooks: false,
        branch: None,
        decline: false,
        quiet: false,
    }
}

#[test]
fn agents_guide_empty_project_keeps_placeholders() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let exit = run_init(&agents_opts(root));
    assert_eq!(exit, ExitCode::SUCCESS);
    let content = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert_eq!(
        content, AGENTS_GUIDE_TEMPLATE,
        "Empty-project output must be byte-identical to the static AGENTS_GUIDE_TEMPLATE"
    );
    assert!(
        !content.contains("fallow init prefilled"),
        "No provenance comment for empty project"
    );
}

#[test]
fn agents_guide_includes_pre_edit_orientation_and_complexity_rules() {
    let dir = tempfile::tempdir().unwrap();
    let exit = run_init(&agents_opts(dir.path()));
    assert_eq!(exit, ExitCode::SUCCESS);
    let content = std::fs::read_to_string(dir.path().join("AGENTS.md")).unwrap();

    for required in [
        "`fallow guard <files>`",
        "`fallow trace <file>:<symbol>`",
        "`fallow trace --path <from> <to>`",
        "`fallow dead-code --type-aware --symbol-impact <file>:<export>`",
        "end-of-change check",
        "single-use helpers",
        "`cleared_complexity.functions[].expanded_cognitive`",
    ] {
        assert!(
            content.contains(required),
            "generated AGENTS.md missing: {required}"
        );
    }
}
