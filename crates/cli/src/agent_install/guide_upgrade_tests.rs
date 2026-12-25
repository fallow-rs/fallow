//! Upgrades of the agent files that an earlier version installed.

use super::super::{
    Ctx, CtxFlags, Harness, MARKER_PREFIX, MARKER_VERSION, Mode, StepStatus, skill,
};
use super::*;

const OLD_GUIDE: &str = "# AGENTS.md\n\nRun `fallow check` and `fallow dupes`.\n";

fn ctx(root: &Path, flags: CtxFlags) -> Ctx {
    Ctx {
        root: root.to_path_buf(),
        home: None,
        flags,
        strict: None,
        local_only: None,
        mode: Mode::Install,
    }
}

/// A guide with the stamp that an earlier version wrote.
fn write_old_guide(root: &Path) -> std::path::PathBuf {
    let path = root.join(AGENTS_FILE);
    std::fs::write(&path, OLD_GUIDE).unwrap();
    upsert_managed_block(&path, "Old checks: `fallow check`.\n", false).unwrap();
    stamp_authored(&path).unwrap();
    path
}

#[test]
fn an_unmodified_guide_of_an_earlier_version_is_replaced_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_old_guide(dir.path());
    let old = std::fs::read_to_string(&path).unwrap();
    assert!(is_outdated(dir.path(), &old));

    let preview = install(&ctx(dir.path(), CtxFlags::DRY_RUN), &[Harness::Codex]);
    assert_eq!(preview[0].status, StepStatus::Written, "{preview:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), old);

    let ctx = ctx(dir.path(), CtxFlags::empty());
    let steps = install(&ctx, &[Harness::Codex]);
    assert_eq!(steps[0].status, StepStatus::Written, "{steps:?}");
    let new = std::fs::read_to_string(&path).unwrap();
    assert!(!new.contains("fallow dupes"), "{new}");
    assert!(new.contains("## Fallow checks"), "{new}");
    for marker in [
        "<!-- fallow:setup-hooks:start",
        "<!-- fallow:setup-hooks:end",
    ] {
        assert_eq!(new.matches(marker).count(), 1, "{marker}: {new}");
    }
    assert!(!new.contains("Old checks"), "{new}");
    assert!(authored_unmodified(&new));
    assert!(!is_outdated(dir.path(), &new));
    assert!(removed_lines(&new).is_empty(), "{new}");

    let again = install(&ctx, &[Harness::Codex]);
    assert_eq!(again[0].status, StepStatus::Unchanged, "{again:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), new);
}

#[test]
fn an_edited_guide_stays_and_reports_its_removed_commands() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_old_guide(dir.path());
    let edited = format!("{}\nMy rule.\n", std::fs::read_to_string(&path).unwrap());
    std::fs::write(&path, &edited).unwrap();
    let ctx = ctx(dir.path(), CtxFlags::empty());
    install(&ctx, &[Harness::Codex]);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("My rule."), "{text}");
    assert!(text.contains("fallow dupes"), "{text}");
    assert_eq!(stale_lines(&ctx), [4], "{text}");
}

fn removed_lines(text: &str) -> Vec<usize> {
    crate::migrate::v4::invocations::removed_command_lines(text)
}

#[test]
fn install_removes_the_skill_files_that_no_longer_exist() {
    if skill::EMBEDDED_SKILLS.is_empty() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    for (host, harness) in [(".agents", Harness::Codex), (".claude", Harness::Claude)] {
        let skill_dir = dir.path().join(host).join("skills/fallow");
        let references = skill_dir.join("references/cli");
        std::fs::create_dir_all(&references).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            format!(
                "---\nname: fallow\n---\n<!-- {MARKER_PREFIX} {MARKER_VERSION} skill=embedded version=3.50.0 -->\nold\n"
            ),
        )
        .unwrap();
        let retired = [
            "config-schema.md",
            "dupes.md",
            "plugin-schema.md",
            "rule-pack-schema.md",
        ];
        for file in retired {
            std::fs::write(references.join(file), "fallow dupes\n").unwrap();
        }
        std::fs::write(references.join("mine.md"), "my notes\n").unwrap();

        let steps = skill::install(&ctx(dir.path(), CtxFlags::empty()), &[harness]);
        assert!(
            steps
                .iter()
                .all(|step| matches!(step.status, StepStatus::Written | StepStatus::Unchanged)),
            "{steps:?}"
        );
        for file in retired {
            assert!(!references.join(file).exists(), "{host} {file}");
        }
        assert!(references.join("mine.md").is_file(), "{host}");
        assert!(references.join("audit.md").is_file(), "{host}");
    }
}

#[test]
fn a_file_with_a_retired_name_stays_without_a_managed_skill() {
    if skill::EMBEDDED_SKILLS.is_empty() {
        return;
    }
    let foreign = "---\nname: fallow\n---\nmy skill\n";
    for (skill_md, flags) in [(None, CtxFlags::empty()), (Some(foreign), CtxFlags::FORCE)] {
        let dir = tempfile::tempdir().unwrap();
        let skill_dir = dir.path().join(".claude/skills/fallow");
        let mine = skill_dir.join("references/cli/dupes.md");
        std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
        std::fs::write(&mine, "my notes\n").unwrap();
        if let Some(text) = skill_md {
            std::fs::write(skill_dir.join("SKILL.md"), text).unwrap();
            skill::uninstall(&ctx(dir.path(), flags), &[Harness::Claude]);
            assert!(mine.is_file(), "uninstall");
            std::fs::write(skill_dir.join("SKILL.md"), text).unwrap();
        }
        let steps = skill::install(&ctx(dir.path(), flags), &[Harness::Claude]);
        assert!(skill_dir.join("SKILL.md").is_file(), "{steps:?}");
        assert_eq!(std::fs::read_to_string(&mine).unwrap(), "my notes\n");
    }
}
