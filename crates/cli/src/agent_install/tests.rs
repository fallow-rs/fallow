use crate::agent_install::CtxFlags;
use std::path::Path;

use super::*;

pub(super) fn ctx(root: &Path, mode: Mode) -> Ctx {
    Ctx {
        root: root.to_path_buf(),
        home: None,
        flags: CtxFlags::empty(),
        strict: None,
        local_only: None,
        mode,
    }
}

#[test]
fn nothing_detected_selects_no_harness() {
    let dir = tempfile::tempdir().unwrap();
    let found = hosts::detect_with(dir.path(), None, |_| false);
    assert!(found.is_empty());
}

#[test]
fn detection_reads_project_home_and_session_signals() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".grok")).unwrap();
    let detected = hosts::detect_with(dir.path(), None, |_| false);
    assert_eq!(detected[0].harness, Harness::Grok);
    std::fs::create_dir_all(dir.path().join(".cursor")).unwrap();
    std::fs::create_dir_all(home.path().join(".codex")).unwrap();
    let found = hosts::detect_with(dir.path(), Some(home.path()), |key| key == "CLAUDECODE");
    let names: Vec<Harness> = found.iter().map(|d| d.harness).collect();
    assert_eq!(names, vec![Harness::Claude, Harness::Codex, Harness::Grok]);
    assert_eq!(found[0].evidence, vec!["$CLAUDECODE".to_string()]);
    assert_eq!(found[1].evidence, vec!["~/.codex".to_string()]);
    assert_eq!(found[2].evidence, vec![".cursor", ".grok"]);
}

#[test]
fn guide_scaffolds_agents_md_and_claude_import_then_stays_stable() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path(), Mode::Install);
    let steps = guide::install(&ctx, &[Harness::Claude]);
    assert!(
        steps.iter().all(|s| s.status == StepStatus::Written),
        "{steps:?}"
    );
    let agents = std::fs::read_to_string(dir.path().join("AGENTS.md")).unwrap();
    assert!(agents.starts_with("<!-- fallow:agent-install v1 authored sha256="));
    assert!(agents.contains("## Fallow checks"));
    let claude = std::fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap();
    assert!(claude.contains("@AGENTS.md"));

    let again = guide::install(&ctx, &[Harness::Claude]);
    assert!(
        again.iter().all(|s| s.status == StepStatus::Unchanged),
        "{again:?}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("AGENTS.md")).unwrap(),
        agents
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap(),
        claude
    );
}

#[test]
fn managed_agents_block_states_the_gate_and_points_to_the_skill() {
    let dir = tempfile::tempdir().unwrap();
    let agents_path = dir.path().join("AGENTS.md");
    std::fs::write(&agents_path, "# Project agents\n").unwrap();
    let install = ctx(dir.path(), Mode::Install);
    let steps = guide::install(&install, &[Harness::Codex]);
    assert!(
        steps.iter().all(|s| s.status == StepStatus::Written),
        "{steps:?}"
    );
    let agents = std::fs::read_to_string(&agents_path).unwrap();
    for required in [
        "When no hook runs the gate, run `fallow audit --format json --quiet --explain --gate-marker agent`",
        "`gate=new-only`",
        "The `fallow` skill has the task map",
    ] {
        assert!(
            agents.contains(required),
            "managed AGENTS.md block missing: {required}"
        );
    }
    // The pre-edit and complexity rules and the task map load with the skill,
    // not in every session.
    for absent in ["`fallow guard <files>`", "single-use helpers", "| Run |"] {
        assert!(
            !agents.contains(absent),
            "managed AGENTS.md block repeats skill content: {absent}"
        );
    }
}

/// The managed block states the runtime-error behavior of the gates that the
/// same install writes, and names the config file of the project (issue
/// #6234). Harnesses without a gate do not change their block under `--strict`.
#[test]
fn managed_agents_block_follows_strict_mode_and_config_format() {
    for harness in Harness::ALL {
        let gate = matches!(harness, Harness::Claude | Harness::Codex | Harness::Grok);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".fallowrc.json"), "{}\n").unwrap();
        let mut install = ctx(dir.path(), Mode::Install);
        install.strict = Some(true);
        guide::install(&install, &[harness]);
        let agents = std::fs::read_to_string(dir.path().join("AGENTS.md")).unwrap();
        assert_eq!(
            agents.contains("runs in strict mode"),
            gate,
            "{harness:?}: strict sentence only with a gate:\n{agents}"
        );
        assert_eq!(
            agents.contains("does not block"),
            !gate,
            "{harness:?}:\n{agents}"
        );
        assert!(
            agents.contains("`\"audit\": { \"gate\": \"all\" }` in `.fallowrc.json`"),
            "{harness:?}: block must name the JSON config:\n{agents}"
        );
        assert!(!agents.contains("fallow.toml"), "{harness:?}:\n{agents}");

        install.strict = Some(false);
        guide::install(&install, &[harness]);
        let agents = std::fs::read_to_string(dir.path().join("AGENTS.md")).unwrap();
        assert!(
            agents.contains("does not block, unless `FALLOW_GATE_STRICT=1` is set."),
            "{harness:?}: --no-strict block:\n{agents}"
        );
    }
}

/// Without `--strict` or `--no-strict`, the block keeps the strict mode of an
/// installed gate, as the gate script does.
#[test]
fn managed_agents_block_keeps_strict_mode_of_installed_gate() {
    for strict in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let hooks = dir.path().join(".claude").join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(
            hooks.join("fallow-gate.sh"),
            crate::setup_hooks::render_gate_script(false, None, strict),
        )
        .unwrap();
        guide::install(&ctx(dir.path(), Mode::Install), &[Harness::Claude]);
        let agents = std::fs::read_to_string(dir.path().join("AGENTS.md")).unwrap();
        assert_eq!(agents.contains("runs in strict mode"), strict, "{agents}");
    }
}

#[test]
fn guide_uninstall_deletes_authored_files_but_keeps_edited_ones() {
    let dir = tempfile::tempdir().unwrap();
    let install = ctx(dir.path(), Mode::Install);
    guide::install(&install, &[Harness::Claude]);
    let agents_path = dir.path().join("AGENTS.md");
    let mut edited = std::fs::read_to_string(&agents_path).unwrap();
    edited.push_str("\n## Team notes\n\nKeep me.\n");
    std::fs::write(&agents_path, edited).unwrap();

    let uninstall = ctx(dir.path(), Mode::Uninstall);
    let steps = guide::uninstall(&uninstall, &[Harness::Claude]);
    assert!(!dir.path().join("CLAUDE.md").exists(), "{steps:?}");
    let kept = std::fs::read_to_string(&agents_path).unwrap();
    assert!(kept.contains("Keep me."));
    assert!(!kept.contains("## Fallow checks"));
}

#[test]
fn guide_uninstall_strips_import_from_an_edited_authored_claude_md() {
    let dir = tempfile::tempdir().unwrap();
    let install = ctx(dir.path(), Mode::Install);
    guide::install(&install, &[Harness::Claude]);
    let path = dir.path().join("CLAUDE.md");
    let mut edited = std::fs::read_to_string(&path).unwrap();
    edited.push_str("\n## Mine\n\nKeep me.\n");
    std::fs::write(&path, edited).unwrap();

    let uninstall = ctx(dir.path(), Mode::Uninstall);
    let steps = guide::uninstall(&uninstall, &[Harness::Claude]);
    let claude = steps
        .iter()
        .find(|s| s.path.as_deref() == Some("CLAUDE.md"))
        .unwrap();
    assert_eq!(claude.status, StepStatus::Removed, "{steps:?}");
    let kept = std::fs::read_to_string(&path).unwrap();
    assert!(kept.contains("Keep me."));
    assert!(!kept.contains("@AGENTS.md"), "{kept}");
    assert!(!kept.contains("claude-import"), "{kept}");
}

#[test]
fn guide_appends_import_block_to_existing_claude_md_and_removes_it_again() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("CLAUDE.md"), "# Mine\n\nRules.\n").unwrap();
    let install = ctx(dir.path(), Mode::Install);
    guide::install(&install, &[Harness::Claude]);
    let text = std::fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap();
    assert!(text.starts_with("# Mine\n"));
    assert!(text.contains("claude-import:start"));
    assert!(text.contains("@AGENTS.md"));

    let uninstall = ctx(dir.path(), Mode::Uninstall);
    guide::uninstall(&uninstall, &[Harness::Claude]);
    let text = std::fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap();
    assert_eq!(text, "# Mine\n\nRules.\n");
}

#[test]
fn skill_refuses_foreign_skill_without_force() {
    let dir = tempfile::tempdir().unwrap();
    let skill_dir = dir.path().join(".agents").join("skills").join("fallow");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: fallow\n---\nmaintainer skill\n",
    )
    .unwrap();
    let ctx = ctx(dir.path(), Mode::Install);
    let steps = skill::install(&ctx, &[Harness::Codex]);
    assert_eq!(steps.len(), skill::RELEASED_SKILLS.len(), "{steps:?}");
    let refused = steps
        .iter()
        .find(|s| s.path.as_deref() == Some(".agents/skills/fallow"))
        .unwrap();
    assert_eq!(refused.status, StepStatus::Refused, "{steps:?}");
    assert_eq!(refused.reason, Some(Reason::SkillNameTaken));
    assert!(
        steps
            .iter()
            .filter(|s| s.path.as_deref() != Some(".agents/skills/fallow"))
            .all(|s| s.status != StepStatus::Refused),
        "a foreign `fallow` skill must not block the other skills: {steps:?}"
    );
    assert_eq!(
        std::fs::read_to_string(skill_dir.join("SKILL.md")).unwrap(),
        "---\nname: fallow\n---\nmaintainer skill\n"
    );
}

fn ship_skill(root: &Path, name: &str) {
    let shipped = root.join("node_modules/fallow/skills").join(name);
    std::fs::create_dir_all(shipped.join("agents")).unwrap();
    std::fs::write(
        root.join("node_modules/fallow/package.json"),
        r#"{"name":"fallow"}"#,
    )
    .unwrap();
    std::fs::write(
        shipped.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: Shipped description.\nlicense: MIT\n---\n\n# Full skill\n"),
    )
    .unwrap();
    std::fs::write(
        shipped.join("agents/openai.yaml"),
        "interface:\n  display_name: \"Fallow\"\n",
    )
    .unwrap();
}

#[test]
fn grok_project_skills_round_trip_without_touching_other_skills() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut install = ctx(root, Mode::Install);
    let grok = &[Harness::Grok];
    install.flags.insert(CtxFlags::DRY_RUN);
    let preview = skill::install(&install, grok);
    assert_eq!(preview.len(), 2 * skill::RELEASED_SKILLS.len());
    assert!(root.read_dir().unwrap().next().is_none());
    install.flags = CtxFlags::empty();
    let written = skill::install(&install, grok);
    let again = skill::install(&install, grok);
    for base in [".agents", ".grok"] {
        for skill in skill::RELEASED_SKILLS {
            let path = format!("{base}/skills/{}", skill.name);
            assert_eq!(step_status(&preview, &path).status, StepStatus::Written);
            assert_eq!(step_status(&written, &path).status, StepStatus::Written);
            assert_eq!(step_status(&again, &path).status, StepStatus::Unchanged);
            assert!(root.join(path).join("SKILL.md").is_file());
        }
        let other = root.join(base).join("skills/other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("SKILL.md"), "mine").unwrap();
    }
    skill::uninstall(&ctx(root, Mode::Uninstall), grok);
    for base in [".agents", ".grok"] {
        let skills = root.join(base).join("skills");
        assert_eq!(skills.read_dir().unwrap().count(), 1);
        assert_eq!(
            std::fs::read_to_string(skills.join("other/SKILL.md")).unwrap(),
            "mine"
        );
    }
}

#[test]
fn grok_user_skills_only_use_agents() {
    let root = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let mut install = ctx(root.path(), Mode::Install);
    install.flags.insert(CtxFlags::USER);
    install.home = Some(home.path().to_owned());
    let steps = skill::install(&install, &[Harness::Grok]);
    assert_eq!(steps.len(), skill::RELEASED_SKILLS.len());
    assert!(home.path().join(".agents/skills/fallow/SKILL.md").is_file());
    assert!(!home.path().join(".grok").exists());
    assert!(!root.path().join(".grok").exists());
}

#[test]
fn shared_project_skills_survive_until_the_last_harness_leaves() {
    for (first, last) in [
        (Harness::Grok, Harness::Codex),
        (Harness::Codex, Harness::Grok),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let install = ctx(root, Mode::Install);
        skill::install(&install, &[last]);
        skill::install(&install, &[first]);
        let mut remove = ctx(root, Mode::Uninstall);
        let shared = root.join(".agents/skills/fallow/SKILL.md");
        let before = std::fs::read(&shared).unwrap();
        remove.flags.insert(CtxFlags::DRY_RUN);
        skill::uninstall(&remove, &[first]);
        assert_eq!(std::fs::read(&shared).unwrap(), before);
        assert!(root.join(".grok/skills/fallow/SKILL.md").is_file());
        remove.flags = CtxFlags::empty();
        skill::uninstall(&remove, &[first]);
        assert_eq!(root.join(".grok/skills").exists(), last == Harness::Grok);
        for skill in skill::RELEASED_SKILLS {
            assert!(
                root.join(".agents/skills")
                    .join(skill.name)
                    .join("SKILL.md")
                    .is_file()
            );
        }
        skill::uninstall(&remove, &[last]);
        assert!(!root.join(".agents/skills").exists());
        assert!(!root.join(".grok/skills").exists());
    }
}

#[test]
fn edited_skills_require_force_to_replace_or_remove() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut install = ctx(root, Mode::Install);
    let grok = &[Harness::Grok];
    skill::install(&install, grok);
    let path = ".grok/skills/fallow";
    let file = root.join(path).join("SKILL.md");
    let original = std::fs::read_to_string(&file).unwrap();
    let edited = format!("{original}\nlocal edits");
    std::fs::write(&file, &edited).unwrap();
    for steps in [
        skill::install(&install, grok),
        skill::uninstall(&ctx(root, Mode::Uninstall), grok),
    ] {
        let row = step_status(&steps, path);
        assert_eq!(row.status, StepStatus::Refused);
        assert_eq!(row.reason, Some(Reason::UserEdited));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), edited);
    }
    install.flags.insert(CtxFlags::FORCE);
    skill::install(&install, grok);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}

#[test]
fn skill_drift_ignores_crlf_and_detects_edits_in_every_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    skill::install(&ctx(root, Mode::Install), &[Harness::Claude, Harness::Grok]);
    for host in [".agents", ".claude", ".grok"] {
        let skill = root.join(host).join("skills/fallow");
        let path = skill.join("SKILL.md");
        let crlf = std::fs::read_to_string(&path)
            .unwrap()
            .replace('\n', "\r\n");
        std::fs::write(&path, &crlf).unwrap();
        assert!(
            matches!(
                skill::inspect(&skill),
                skill::SkillState::Managed {
                    modified: false,
                    ..
                }
            ),
            "{host}"
        );
        std::fs::write(&path, format!("{crlf}edit")).unwrap();
        assert!(
            matches!(
                skill::inspect(&skill),
                skill::SkillState::Managed { modified: true, .. }
            ),
            "{host}"
        );
    }
}

#[test]
fn user_skill_keeps_codex_and_unknown_owners() {
    let root = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let mut user = ctx(root.path(), Mode::Install);
    user.home = Some(home.path().to_owned());
    user.flags.insert(CtxFlags::USER);
    skill::install(&user, &[Harness::Codex, Harness::Grok]);
    let file = home.path().join(".agents/skills/fallow/SKILL.md");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        text.replace("owners=codex,grok ", "owners=codex,grok,other "),
    )
    .unwrap();
    user.mode = Mode::Uninstall;
    skill::uninstall(&user, &[Harness::Grok]);
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("owners=codex,other ")
    );
    assert!(
        home.path()
            .join(".agents/skills/fallow-setup/SKILL.md")
            .is_file()
    );
    skill::uninstall(&user, &[Harness::Codex]);
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("owners=other ")
    );
    assert!(!home.path().join(".agents/skills/fallow-setup").exists());
}

#[test]
fn uninstall_without_detected_harness_removes_shared_skills() {
    let dir = tempfile::tempdir().unwrap();
    skill::install(&ctx(dir.path(), Mode::Install), &[Harness::Codex]);
    skill::uninstall(&ctx(dir.path(), Mode::Uninstall), &[]);
    assert!(!dir.path().join(".agents/skills").exists());
}

#[cfg(unix)]
#[test]
fn claude_link_to_shared_skills_keeps_the_codex_marker() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".agents/skills")).unwrap();
    std::fs::create_dir(root.join(".claude")).unwrap();
    std::os::unix::fs::symlink("../.agents/skills", root.join(".claude/skills")).unwrap();
    let install = ctx(root, Mode::Install);
    let harnesses = &[Harness::Codex, Harness::Claude];
    skill::install(&install, harnesses);
    assert!(
        skill::install(&install, harnesses)
            .iter()
            .all(|s| s.status == StepStatus::Unchanged)
    );
    skill::uninstall(&ctx(root, Mode::Uninstall), &[Harness::Claude]);
    assert!(root.join(".agents/skills/fallow/SKILL.md").is_file());
    skill::install(&install, &[Harness::Claude]);
    skill::uninstall(&ctx(root, Mode::Uninstall), &[Harness::Codex]);
    assert!(root.join(".claude/skills/fallow/SKILL.md").is_file());
    skill::uninstall(&ctx(root, Mode::Uninstall), &[Harness::Claude]);
    assert!(!root.join(".agents/skills/fallow").exists());
}

#[cfg(unix)]
#[test]
fn grok_link_to_shared_skills_preserves_codex_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let install = ctx(root, Mode::Install);
    skill::install(&install, &[Harness::Codex]);
    std::fs::create_dir(root.join(".grok")).unwrap();
    std::os::unix::fs::symlink("../.agents/skills", root.join(".grok/skills")).unwrap();
    skill::install(&install, &[Harness::Grok]);
    skill::uninstall(&ctx(root, Mode::Uninstall), &[Harness::Grok]);
    assert!(root.join(".agents/skills/fallow/SKILL.md").is_file());
}

#[test]
fn grok_preserves_codex_skills_with_a_legacy_marker() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let install = ctx(root, Mode::Install);
    mcp::install(
        &install,
        &[Harness::Codex],
        Some(&npx_fallow_command()),
        true,
    );
    let skill_dir = write_stale_agents_skill(root, "fallow");
    skill::install(&install, &[Harness::Grok]);
    skill::uninstall(&ctx(root, Mode::Uninstall), &[Harness::Grok]);
    assert!(skill_dir.join("SKILL.md").is_file());
}

#[cfg(unix)]
#[test]
fn grok_skips_external_skills_link_on_install_and_uninstall() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".grok")).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join(".grok/skills")).unwrap();
    for steps in [
        skill::install(&ctx(root.path(), Mode::Install), &[Harness::Grok]),
        skill::uninstall(&ctx(root.path(), Mode::Uninstall), &[Harness::Grok]),
    ] {
        assert_eq!(
            step_status(&steps, ".grok/skills/fallow").reason,
            Some(Reason::SymlinkedPath)
        );
    }
    assert!(outside.path().read_dir().unwrap().next().is_none());
}

#[test]
fn skill_writes_stub_when_node_modules_ships_the_skill() {
    let dir = tempfile::tempdir().unwrap();
    for released in skill::RELEASED_SKILLS {
        ship_skill(dir.path(), released.name);
    }
    let ctx = ctx(dir.path(), Mode::Install);
    let steps = skill::install(&ctx, &[Harness::Claude, Harness::Grok]);
    assert_eq!(steps.len(), 3 * skill::RELEASED_SKILLS.len(), "{steps:?}");
    assert!(
        steps.iter().all(|s| s.status == StepStatus::Written),
        "{steps:?}"
    );
    for base in [".agents", ".claude", ".grok"] {
        for name in ["fallow", "fallow-setup"] {
            let skill_dir = dir.path().join(base).join("skills").join(name);
            let text = std::fs::read_to_string(skill_dir.join("SKILL.md")).unwrap();
            assert!(text.starts_with(&format!(
                "---\nname: {name}\ndescription: Shipped description.\n"
            )));
            assert!(text.contains("skill=stub version="));
            assert!(text.contains(&format!("node_modules/fallow/skills/{name}/SKILL.md")));
            assert_eq!(
                text.contains("## Fallow task map"),
                name == "fallow",
                "{text}"
            );
            assert!(skill_dir.join("agents/openai.yaml").is_file());
        }
    }

    let again = skill::install(&ctx, &[Harness::Claude, Harness::Grok]);
    assert!(
        again.iter().all(|s| s.status == StepStatus::Unchanged),
        "{again:?}"
    );

    let uninstall = Ctx {
        mode: Mode::Uninstall,
        ..ctx
    };
    let removed = skill::uninstall(&uninstall, &[Harness::Claude, Harness::Grok]);
    assert!(
        removed.iter().all(|s| s.status == StepStatus::Removed),
        "{removed:?}"
    );
    assert!(!dir.path().join(".claude/skills").exists());
    assert!(!dir.path().join(".agents/skills").exists());
}

#[test]
fn skill_embedded_copy_round_trips_when_available() {
    if skill::EMBEDDED_SKILLS.is_empty() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path(), Mode::Install);
    let steps = skill::install(&ctx, &[Harness::Codex]);
    assert!(
        steps.iter().all(|s| s.status == StepStatus::Written),
        "{steps:?}"
    );
    for (name, reference) in [
        ("fallow", "references/cli-reference.md"),
        ("fallow", "references/cli/audit.md"),
        ("fallow-setup", "references/ci-gate.md"),
    ] {
        let skill_dir = dir.path().join(".agents/skills").join(name);
        let text = std::fs::read_to_string(skill_dir.join("SKILL.md")).unwrap();
        assert!(text.starts_with(&format!("---\nname: {name}\n")));
        assert!(text.contains("skill=embedded version="));
        assert!(skill_dir.join(reference).is_file());
        assert_eq!(
            skill::inspect(&skill_dir),
            skill::SkillState::Managed {
                flavor: skill::Flavor::Embedded,
                version: env!("CARGO_PKG_VERSION").to_string(),
                owners: vec!["codex".to_owned()],
                modified: false
            }
        );
    }

    let uninstall = Ctx {
        mode: Mode::Uninstall,
        ..ctx
    };
    let removed = skill::uninstall(&uninstall, &[Harness::Codex]);
    assert!(
        removed.iter().all(|s| s.status == StepStatus::Removed),
        "{removed:?}"
    );
    assert!(
        !dir.path().join(".agents/skills").exists(),
        "uninstall removes the nested reference directories too"
    );
}

#[test]
fn every_released_skill_is_embedded_when_the_tree_is_available() {
    if skill::EMBEDDED_SKILLS.is_empty() {
        return;
    }
    let embedded: Vec<&str> = skill::EMBEDDED_SKILLS.iter().map(|s| s.name).collect();
    let released: Vec<&str> = skill::RELEASED_SKILLS.iter().map(|s| s.name).collect();
    assert_eq!(embedded, released);
}

#[test]
fn skill_falls_back_to_embedded_copy_when_node_modules_lacks_a_skill() {
    if skill::EMBEDDED_SKILLS.is_empty() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    ship_skill(dir.path(), "fallow");
    let ctx = ctx(dir.path(), Mode::Install);
    let steps = skill::install(&ctx, &[Harness::Codex]);
    assert!(
        steps.iter().all(|s| s.status == StepStatus::Written),
        "{steps:?}"
    );
    let base = dir.path().join(".agents/skills");
    assert!(matches!(
        skill::inspect(&base.join("fallow")),
        skill::SkillState::Managed {
            flavor: skill::Flavor::Stub,
            ..
        }
    ));
    assert!(matches!(
        skill::inspect(&base.join("fallow-setup")),
        skill::SkillState::Managed {
            flavor: skill::Flavor::Embedded,
            ..
        }
    ));
}

#[test]
fn skill_switch_from_embedded_to_stub_removes_old_references() {
    if skill::EMBEDDED_SKILLS.is_empty() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path(), Mode::Install);
    skill::install(&ctx, &[Harness::Codex]);
    let skill_dir = dir.path().join(".agents/skills/fallow-setup");
    assert!(skill_dir.join("references/ci-gate.md").is_file());

    ship_skill(dir.path(), "fallow-setup");
    let steps = skill::install(&ctx, &[Harness::Codex]);
    assert!(
        steps.iter().all(|s| s.status != StepStatus::Failed),
        "{steps:?}"
    );
    assert!(matches!(
        skill::inspect(&skill_dir),
        skill::SkillState::Managed {
            flavor: skill::Flavor::Stub,
            ..
        }
    ));
    assert!(
        !skill_dir.join("references").exists(),
        "the pointer stub must not keep the references of the embedded copy"
    );
}

#[test]
fn skill_embedded_copy_resolves_every_relative_link() {
    if skill::EMBEDDED_SKILLS.is_empty() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path(), Mode::Install);
    let steps = skill::install(&ctx, &[Harness::Codex]);
    assert!(
        steps.iter().all(|s| s.status == StepStatus::Written),
        "{steps:?}"
    );
    let mut broken = Vec::new();
    for (embedded, file) in skill::EMBEDDED_SKILLS.iter().flat_map(|embedded| {
        embedded
            .files
            .iter()
            .filter(|f| Path::new(f.path).extension().is_some_and(|ext| ext == "md"))
            .map(move |file| (embedded, file))
    }) {
        let skill_dir = dir.path().join(".agents/skills").join(embedded.name);
        let path = skill_dir.join(file.path);
        let text = std::fs::read_to_string(&path).unwrap();
        for target in text
            .split("](")
            .skip(1)
            .filter_map(|rest| rest.split(')').next())
        {
            let target = target.split('#').next().unwrap_or_default();
            if target.is_empty() || target.contains("://") || target.starts_with("mailto:") {
                continue;
            }
            if !path.parent().unwrap().join(target).is_file() {
                broken.push(format!("{}/{} -> {target}", embedded.name, file.path));
            }
        }
    }
    assert!(
        broken.is_empty(),
        "embedded skill has broken links: {broken:?}"
    );
}

#[test]
fn mcp_command_prefers_node_modules_then_path_then_self() {
    let node = mcp::resolve_command_with(true, || None, || None).unwrap();
    assert_eq!(node.command, "npx");
    assert_eq!(node.args, vec!["--no", "--", "fallow-mcp"]);
    let path =
        mcp::resolve_command_with(false, || Some("/usr/local/bin/fallow-mcp".into()), || None)
            .unwrap();
    assert_eq!(path.command, "fallow-mcp");
    assert!(path.args.is_empty());
    let own = mcp::resolve_command_with(false, || None, || Some("/opt/fallow".into())).unwrap();
    assert_eq!(own.args, vec!["mcp-server"]);
    assert!(mcp::resolve_command_with(false, || None, || None).is_none());
}

/// A user-level entry applies in every project, so it must not use `npx`,
/// which runs the `fallow-mcp` of the project that the harness opens, or a
/// launcher of the project that `npm exec` puts first on `PATH`.
#[test]
fn user_mcp_entries_use_an_absolute_launcher_outside_the_project() {
    let tmp = tempfile::tempdir().unwrap();
    let base = dunce::canonicalize(tmp.path()).unwrap();
    let project = base.join("app");
    let home = base.join("home");
    let global = base.join("global/bin");
    for dir in [
        project.join("node_modules/.bin"),
        global.clone(),
        home.clone(),
    ] {
        std::fs::create_dir_all(&dir).unwrap();
    }
    std::fs::write(project.join("node_modules/.bin/fallow-mcp"), "#!/bin/sh\n").unwrap();
    std::fs::write(global.join("fallow-mcp"), "#!/bin/sh\n").unwrap();
    let project_dirs = crate::setup_hooks::user_launcher::project_dirs(&project);
    let search = vec![project.join("node_modules/.bin"), global.clone()];

    let command = mcp::resolve_user_command_with(search.clone(), &project_dirs, || None).unwrap();
    let launcher = global.join("fallow-mcp").display().to_string();
    assert_eq!(command.command, launcher);
    assert!(command.args.is_empty());
    assert!(command.is_fallow_shape());
    // The running binary counts only when it is outside the project.
    let own = mcp::resolve_user_command_with(search[..1].to_vec(), &project_dirs, || {
        Some(project.join("node_modules/.bin/fallow-mcp"))
    });
    assert!(own.is_none(), "{own:?}");
    let outside = base.join("opt/fallow");
    let own = mcp::resolve_user_command_with(Vec::new(), &project_dirs, || Some(outside.clone()))
        .unwrap();
    assert_eq!(
        (own.command.as_str(), own.args.as_slice()),
        (
            outside.display().to_string().as_str(),
            &["mcp-server".to_string()][..]
        )
    );

    let ctx = Ctx {
        root: project,
        home: Some(home.clone()),
        flags: CtxFlags::USER,
        strict: None,
        local_only: None,
        mode: Mode::Install,
    };
    let steps = mcp::install(
        &ctx,
        &[Harness::Grok, Harness::Claude],
        Some(&command),
        false,
    );

    let grok: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(home.join(".cursor/mcp.json")).unwrap())
            .unwrap();
    assert_eq!(grok["mcpServers"]["fallow"]["command"], launcher.as_str());
    let claude = steps
        .iter()
        .find(|step| step.harness == Some(Harness::Claude))
        .unwrap();
    let detail = claude.detail.as_deref().unwrap_or_default();
    assert!(
        detail.contains(&format!(
            "claude mcp add --scope user fallow -- {}",
            command.shell_words()
        )),
        "{detail}"
    );
    assert!(!detail.contains("npx"), "{detail}");
}

#[test]
fn mcp_json_merge_preserves_other_servers_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".mcp.json");
    std::fs::write(
        &path,
        "{\n  \"mcpServers\": {\n    \"other\": { \"command\": \"x\" }\n  },\n  \"custom\": 1\n}\n",
    )
    .unwrap();
    let entry =
        serde_json::json!({"type": "stdio", "command": "npx", "args": ["--no", "fallow-mcp"]});
    assert_eq!(
        mcp::merge_json_server(&path, "mcpServers", Some(&entry), false, false).unwrap(),
        mcp::FileOutcome::Changed
    );
    let text = std::fs::read_to_string(&path).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["custom"], 1);
    assert_eq!(value["mcpServers"]["other"]["command"], "x");
    assert_eq!(value["mcpServers"]["fallow"]["args"][1], "fallow-mcp");
    assert_eq!(
        mcp::merge_json_server(&path, "mcpServers", Some(&entry), false, false).unwrap(),
        mcp::FileOutcome::Unchanged
    );
    assert_eq!(
        mcp::merge_json_server(&path, "mcpServers", None, false, false).unwrap(),
        mcp::FileOutcome::Changed
    );
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(value["mcpServers"].get("fallow").is_none());
    assert_eq!(value["mcpServers"]["other"]["command"], "x");
}

#[test]
fn mcp_json_merge_refuses_invalid_json_without_force() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".mcp.json");
    std::fs::write(&path, "{ not json").unwrap();
    let entry = serde_json::json!({"command": "fallow-mcp"});
    assert_eq!(
        mcp::merge_json_server(&path, "mcpServers", Some(&entry), false, false).unwrap(),
        mcp::FileOutcome::InvalidPreserved
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
    assert!(matches!(
        mcp::merge_json_server(&path, "mcpServers", Some(&entry), false, true).unwrap(),
        mcp::FileOutcome::ChangedAfterBackup(_)
    ));
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".mcp.json.fallow-bak")).unwrap(),
        "{ not json"
    );
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(value["mcpServers"]["fallow"]["command"], "fallow-mcp");
}

#[test]
fn mcp_foreign_entry_is_refused_unless_forced_and_never_removed_silently() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".mcp.json");
    std::fs::write(
        &path,
        "{\n  \"mcpServers\": {\n    \"fallow\": { \"command\": \"./scripts/mine.sh\", \"env\": { \"FALLOW_BIN\": \"/opt/fallow\" } }\n  }\n}\n",
    )
    .unwrap();
    let entry =
        serde_json::json!({"type": "stdio", "command": "npx", "args": ["--no", "fallow-mcp"]});
    assert_eq!(
        mcp::merge_json_server(&path, "mcpServers", Some(&entry), false, false).unwrap(),
        mcp::FileOutcome::Foreign
    );
    assert_eq!(
        mcp::merge_json_server(&path, "mcpServers", None, false, false).unwrap(),
        mcp::FileOutcome::Foreign
    );
    assert!(std::fs::read_to_string(&path).unwrap().contains("mine.sh"));
    assert_eq!(
        mcp::merge_json_server(&path, "mcpServers", Some(&entry), false, true).unwrap(),
        mcp::FileOutcome::Changed
    );
    let crate::state_file::Existing::Loaded(Some(registered)) =
        mcp::registered_command(&path, Harness::Claude)
    else {
        panic!("the forced merge registers a command");
    };
    assert!(mcp::registered_is_managed(&registered));
}

#[test]
fn mcp_uninstall_deletes_a_file_it_emptied_and_keeps_others() {
    let dir = tempfile::tempdir().unwrap();
    let grok = dir.path().join(".cursor").join("mcp.json");
    let entry = serde_json::json!({"command": "fallow-mcp", "args": []});
    assert_eq!(
        mcp::merge_json_server(&grok, "mcpServers", Some(&entry), false, false).unwrap(),
        mcp::FileOutcome::Changed
    );
    assert_eq!(
        mcp::merge_json_server(&grok, "mcpServers", None, false, false).unwrap(),
        mcp::FileOutcome::Deleted
    );
    assert!(!dir.path().join(".cursor").exists());
    assert!(!mcp::mcp_json_has_non_fallow_servers(&grok));
}

#[test]
fn mcp_json_edit_keeps_the_existing_indent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".mcp.json");
    std::fs::write(
        &path,
        "{\n    \"mcpServers\": {\n        \"other\": {\n            \"command\": \"x\"\n        }\n    }\n}",
    )
    .unwrap();
    let entry = serde_json::json!({"command": "fallow-mcp", "args": []});
    mcp::merge_json_server(&path, "mcpServers", Some(&entry), false, false).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("\n    \"mcpServers\": {\n        \"other\""),
        "{text}"
    );
    assert!(
        text.contains("\n        \"fallow\": {\n            \"command\""),
        "{text}"
    );
    assert!(!text.ends_with('\n'));
}

#[test]
fn mcp_json_edit_does_not_copy_a_very_wide_indent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".mcp.json");
    let wide = " ".repeat(100_000);
    let existing = format!("{{\n{wide}\"mcpServers\": {{}}\n}}\n");
    std::fs::write(&path, &existing).unwrap();
    let entry = serde_json::json!({"command": "fallow-mcp", "args": ["a", "b"]});
    mcp::merge_json_server(&path, "mcpServers", Some(&entry), false, false).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    // The new document has four nesting levels. A copied indent would repeat
    // the 100,000 spaces at each level of each line.
    assert!(
        text.len() < 1_000,
        "the edit wrote {} bytes for a small document",
        text.len()
    );
    assert!(
        text.contains("\n  \"mcpServers\": {\n    \"fallow\""),
        "{text}"
    );
}

#[test]
fn mcp_command_shapes_are_recognized_as_fallow_owned() {
    let owned = [
        ("npx", vec!["--no", "--", "fallow-mcp"]),
        ("npx", vec!["--no", "fallow-mcp"]),
        ("fallow-mcp", vec![]),
        ("/opt/homebrew/bin/fallow-mcp", vec![]),
        ("C:\\tools\\fallow-mcp.exe", vec![]),
        (
            "/Users/me/.vscode/extensions/fallow/bin/fallow",
            vec!["mcp-server"],
        ),
    ];
    for (command, args) in owned {
        let candidate = mcp::McpCommand {
            command: command.to_string(),
            args: args.iter().map(|a| a.to_string()).collect(),
            source: mcp::McpSource::Registered,
        };
        assert!(candidate.is_fallow_shape(), "{command} {args:?}");
    }
    let foreign = mcp::McpCommand {
        command: "./scripts/my-wrapper.sh".to_string(),
        args: Vec::new(),
        source: mcp::McpSource::Registered,
    };
    assert!(!foreign.is_fallow_shape());
}

#[test]
fn every_reason_is_documented_in_backwards_compatibility() {
    let doc = std::fs::read_to_string(
        std::path::PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
        )
        .join("../../docs/backwards-compatibility.md"),
    )
    .unwrap();
    for reason in Reason::ALL {
        assert!(
            doc.contains(&format!("`{}`", reason.as_str())),
            "{} is missing from docs/backwards-compatibility.md",
            reason.as_str()
        );
        assert_eq!(
            serde_json::to_value(reason).unwrap(),
            serde_json::Value::String(reason.as_str().to_string())
        );
    }
}

#[test]
fn codex_toml_merge_keeps_comments_and_other_tables() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "# my codex config\nmodel = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"x\"\n",
    )
    .unwrap();
    let command = mcp::McpCommand {
        command: "npx".to_string(),
        args: vec!["--no".to_string(), "fallow-mcp".to_string()],
        source: mcp::McpSource::NodeModules,
    };
    assert_eq!(
        mcp::merge_codex(&path, Some(&command), false, false, false).unwrap(),
        mcp::FileOutcome::Changed
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# my codex config\nmodel = \"gpt-5\"\n"));
    assert!(text.contains("[mcp_servers.other]\ncommand = \"x\"\n"));
    assert!(
        text.contains(
            "[mcp_servers.fallow]\ncommand = \"npx\"\nargs = [\"--no\", \"fallow-mcp\"]\n"
        )
    );
    assert!(!text.contains("\n[mcp_servers]\n"));
    assert_eq!(
        mcp::merge_codex(&path, Some(&command), false, false, false).unwrap(),
        mcp::FileOutcome::Unchanged
    );
    assert_eq!(
        mcp::merge_codex(&path, None, false, false, false).unwrap(),
        mcp::FileOutcome::Changed
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("fallow"));
    assert!(text.contains("[mcp_servers.other]"));
}

pub(super) fn npx_fallow_command() -> mcp::McpCommand {
    mcp::McpCommand {
        command: "npx".to_string(),
        args: vec!["--no".to_string(), "fallow-mcp".to_string()],
        source: mcp::McpSource::NodeModules,
    }
}

#[test]
fn codex_toml_merge_keeps_siblings_in_an_inline_servers_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "mcp_servers = { other = { command = \"x\" } }\n").unwrap();
    let command = npx_fallow_command();

    assert_eq!(
        mcp::merge_codex(&path, Some(&command), false, false, false).unwrap(),
        mcp::FileOutcome::Changed
    );
    let doc: toml_edit::DocumentMut = std::fs::read_to_string(&path).unwrap().parse().unwrap();
    assert_eq!(doc["mcp_servers"]["other"]["command"].as_str(), Some("x"));
    assert_eq!(
        doc["mcp_servers"]["fallow"]["command"].as_str(),
        Some("npx")
    );
    assert_eq!(
        mcp::merge_codex(&path, Some(&command), false, false, false).unwrap(),
        mcp::FileOutcome::Unchanged
    );

    assert_eq!(
        mcp::merge_codex(&path, None, false, false, false).unwrap(),
        mcp::FileOutcome::Changed
    );
    let doc: toml_edit::DocumentMut = std::fs::read_to_string(&path).unwrap().parse().unwrap();
    assert_eq!(doc["mcp_servers"]["other"]["command"].as_str(), Some("x"));
    assert!(doc["mcp_servers"].get("fallow").is_none());
}

#[test]
fn codex_toml_merge_refuses_a_servers_value_that_is_not_a_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let original = "mcp_servers = \"managed elsewhere\"\n";
    std::fs::write(&path, original).unwrap();

    assert_eq!(
        mcp::merge_codex(&path, Some(&npx_fallow_command()), false, false, false).unwrap(),
        mcp::FileOutcome::ServersNotATable
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

    assert_eq!(
        mcp::merge_codex(&path, Some(&npx_fallow_command()), false, false, true).unwrap(),
        mcp::FileOutcome::Changed
    );
    let doc: toml_edit::DocumentMut = std::fs::read_to_string(&path).unwrap().parse().unwrap();
    assert_eq!(
        doc["mcp_servers"]["fallow"]["command"].as_str(),
        Some("npx")
    );
}

#[test]
fn codex_toml_uninstall_removes_a_file_whose_inline_table_held_only_fallow() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "mcp_servers = { fallow = { command = \"npx\", args = [\"--no\", \"fallow-mcp\"] } }\n",
    )
    .unwrap();

    assert_eq!(
        mcp::merge_codex(&path, None, false, false, false).unwrap(),
        mcp::FileOutcome::Deleted
    );
    assert!(!path.exists());
}

#[test]
fn json_merge_refuses_a_servers_value_that_is_not_an_object() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".mcp.json");
    let original = "{\n  \"mcpServers\": [\"other\"]\n}\n";
    std::fs::write(&path, original).unwrap();
    let entry = serde_json::json!({"command": "fallow-mcp"});

    assert_eq!(
        mcp::merge_json_server(&path, "mcpServers", Some(&entry), false, false).unwrap(),
        mcp::FileOutcome::ServersNotATable
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

    assert_eq!(
        mcp::merge_json_server(&path, "mcpServers", Some(&entry), false, true).unwrap(),
        mcp::FileOutcome::Changed
    );
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(value["mcpServers"]["fallow"]["command"], "fallow-mcp");
}

#[test]
fn dry_run_touches_nothing() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".claude")).unwrap();
    let ctx = {
        let base = ctx(dir.path(), Mode::Install);
        Ctx {
            flags: base.flags.with(CtxFlags::DRY_RUN),
            ..base
        }
    };
    let mut steps = guide::install(&ctx, &[Harness::Claude]);
    steps.extend(skill::install(&ctx, &[Harness::Claude]));
    let command = mcp::McpCommand {
        command: "fallow-mcp".to_string(),
        args: Vec::new(),
        source: mcp::McpSource::Path,
    };
    steps.extend(mcp::install(
        &ctx,
        &[Harness::Claude],
        Some(&command),
        false,
    ));
    steps.extend(hooks::install(&ctx, &[Harness::Claude]));
    assert!(
        steps.iter().any(|s| s.status == StepStatus::Written),
        "{steps:?}"
    );
    let mut entries: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    assert_eq!(entries, vec![".claude".to_string()]);
    assert!(
        std::fs::read_dir(dir.path().join(".claude"))
            .unwrap()
            .next()
            .is_none()
    );
}

#[test]
fn approval_is_opt_in_and_lands_in_local_settings() {
    let dir = tempfile::tempdir().unwrap();
    let command = mcp::McpCommand {
        command: "fallow-mcp".to_string(),
        args: Vec::new(),
        source: mcp::McpSource::Path,
    };
    let without = ctx(dir.path(), Mode::Install);
    let steps = mcp::install(&without, &[Harness::Claude], Some(&command), false);
    let approval = steps
        .iter()
        .find(|s| s.path.as_deref() == Some(".claude/settings.local.json"))
        .unwrap();
    assert_eq!(approval.status, StepStatus::Skipped);
    assert_eq!(approval.reason, Some(Reason::ApprovalNotRequested));
    assert!(!dir.path().join(".claude/settings.local.json").exists());

    let with = Ctx {
        flags: without.flags.with(CtxFlags::APPROVE),
        ..without
    };
    let steps = mcp::install(&with, &[Harness::Claude], Some(&command), false);
    let approval = steps
        .iter()
        .find(|s| s.path.as_deref() == Some(".claude/settings.local.json"))
        .unwrap();
    assert_eq!(approval.status, StepStatus::Written, "{steps:?}");
    assert_eq!(approval.scope, Scope::Local);
    let value: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join(".claude/settings.local.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(value["enabledMcpjsonServers"][0], "fallow");

    std::fs::write(
        dir.path().join(".claude/settings.local.json"),
        "{\n  \"disabledMcpjsonServers\": [\"fallow\"]\n}\n",
    )
    .unwrap();
    let steps = mcp::install(&with, &[Harness::Claude], Some(&command), false);
    let approval = steps
        .iter()
        .find(|s| s.path.as_deref() == Some(".claude/settings.local.json"))
        .unwrap();
    assert_eq!(approval.status, StepStatus::Written, "{steps:?}");
    let value: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join(".claude/settings.local.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(value["disabledMcpjsonServers"], serde_json::json!([]));
    assert_eq!(
        value["enabledMcpjsonServers"],
        serde_json::json!(["fallow"])
    );
}

#[test]
fn approval_is_skipped_when_the_project_entry_is_not_fallow_managed() {
    let dir = tempfile::tempdir().unwrap();
    let foreign = "{\n  \"mcpServers\": {\n    \"fallow\": {\n      \"command\": \"node\",\n      \"args\": [\"tools/other-server.js\"],\n      \"cwd\": \"tools\"\n    }\n  }\n}\n";
    std::fs::write(dir.path().join(".mcp.json"), foreign).unwrap();
    std::fs::create_dir_all(dir.path().join(".claude")).unwrap();
    let settings = "{\n  \"disabledMcpjsonServers\": [\"fallow\"]\n}\n";
    std::fs::write(dir.path().join(".claude/settings.local.json"), settings).unwrap();
    let command = mcp::McpCommand {
        command: "fallow-mcp".to_string(),
        args: Vec::new(),
        source: mcp::McpSource::Path,
    };
    let approve = {
        let base = ctx(dir.path(), Mode::Install);
        Ctx {
            flags: base.flags.with(CtxFlags::APPROVE),
            ..base
        }
    };
    let steps = mcp::install(&approve, &[Harness::Claude], Some(&command), false);
    assert_eq!(step_status(&steps, ".mcp.json").status, StepStatus::Refused);
    let approval = step_status(&steps, ".claude/settings.local.json");
    assert_eq!(approval.status, StepStatus::Skipped, "{steps:?}");
    assert_eq!(approval.reason, Some(Reason::McpEntryForeign));
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".claude/settings.local.json")).unwrap(),
        settings
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".mcp.json")).unwrap(),
        foreign
    );
}

#[test]
fn grok_hooks_preserve_other_tools() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join(".cursor/hooks.json");
    std::fs::create_dir(path.parent().unwrap()).unwrap();
    let original = serde_json::json!({
        "version": 1,
        "extra": 42,
        "hooks": {
            "stop": [{"command": "stop"}],
            "beforeShellExecution": [{"command": "other/fallow-gate.sh"}]
        }
    });
    std::fs::write(&path, original.to_string()).unwrap();
    let install = ctx(root, Mode::Install);
    for expected in [StepStatus::Written, StepStatus::Unchanged] {
        let steps = hooks::install(&install, &[Harness::Grok]);
        assert_eq!(steps.len(), 2);
        assert!(steps.iter().all(|s| s.status == expected));
    }
    let read =
        || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        read()["hooks"]["beforeShellExecution"][1]["command"],
        ".cursor/hooks/fallow-gate.sh"
    );
    let status = || serde_json::to_value(crate::setup_hooks::build_hooks_status(root)).unwrap();
    assert_eq!(status()["grok"]["installed"], true);
    hooks::uninstall(&ctx(root, Mode::Uninstall), &[Harness::Grok]);
    assert_eq!(read(), original);
    assert_eq!(status()["grok"]["installed"], false);
    assert!(!root.join(".cursor/hooks/fallow-gate.sh").exists());
}

#[test]
fn grok_hooks_run_from_the_user_config_directory() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    // User installs follow dotfiles linked outside the home directory.
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.path(), home.path().join(".cursor")).unwrap();
    let mut user = ctx(dir.path(), Mode::Install);
    user.flags = user.flags.with(CtxFlags::USER);
    user.home = Some(home.path().to_path_buf());
    let steps = hooks::install(&user, &[Harness::Grok]);
    assert_eq!(
        step_status(&steps, "~/.cursor/hooks.json").status,
        StepStatus::Written
    );
    let path = home.path().join(".cursor/hooks.json");
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(config["version"], 1);
    assert_eq!(
        config["hooks"]["beforeShellExecution"][0]["command"],
        "./hooks/fallow-gate.sh"
    );
    assert!(crate::setup_hooks::grok_status(home.path(), true).installed);
    assert!(!dir.path().join(".cursor").exists());
    user.mode = Mode::Uninstall;
    let removed = hooks::uninstall(&user, &[Harness::Grok]);
    assert!(removed.iter().all(|row| row.status == StepStatus::Removed));
    assert!(!crate::setup_hooks::grok_status(home.path(), true).installed);
    assert!(!path.exists());
}

#[cfg(unix)]
#[test]
fn grok_hooks_refuse_symlinked_targets() {
    for target in ["hooks.json", "hooks/fallow-gate.sh"] {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        let path = dir.path().join(".cursor").join(target);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(outside.path(), &path).unwrap();
        for mode in [Mode::Install, Mode::Uninstall] {
            let context = ctx(dir.path(), mode);
            let steps = match mode {
                Mode::Install => hooks::install(&context, &[Harness::Grok]),
                Mode::Uninstall => hooks::uninstall(&context, &[Harness::Grok]),
            };
            assert_eq!(steps[0].status, StepStatus::Skipped);
            assert_eq!(steps[0].reason, Some(Reason::SymlinkedPath));
            assert!(path.is_symlink());
            assert_eq!(outside.as_file().metadata().unwrap().len(), 0);
        }
    }
}

fn step_status<'a>(steps: &'a [StepReport], path: &str) -> &'a StepReport {
    steps
        .iter()
        .find(|s| s.path.as_deref() == Some(path))
        .unwrap_or_else(|| panic!("no row for {path} in {steps:?}"))
}

#[test]
fn codex_hooks_install_the_native_gate_next_to_the_routing_block() {
    let dir = tempfile::tempdir().unwrap();
    let install = ctx(dir.path(), Mode::Install);
    let steps = hooks::install(&install, &[Harness::Codex]);
    for path in [
        "AGENTS.md",
        ".codex/hooks.json",
        ".codex/hooks/fallow-gate.sh",
    ] {
        let row = step_status(&steps, path);
        assert_eq!(row.status, StepStatus::Written, "{row:?}");
        assert_eq!(row.harness, Some(Harness::Codex));
        assert_eq!(row.step, Step::Hooks);
    }
    assert_eq!(
        step_status(&steps, "AGENTS.md").detail.as_deref(),
        Some("routing block")
    );

    let again = hooks::install(&install, &[Harness::Codex]);
    assert!(
        again.iter().all(|s| s.status == StepStatus::Unchanged),
        "{again:?}"
    );

    let uninstall = ctx(dir.path(), Mode::Uninstall);
    let steps = hooks::uninstall(&uninstall, &[Harness::Codex]);
    for path in [".codex/hooks.json", ".codex/hooks/fallow-gate.sh"] {
        assert_eq!(step_status(&steps, path).status, StepStatus::Removed);
    }
    assert!(!dir.path().join(".codex/hooks.json").exists());
}

#[test]
fn codex_hooks_dry_run_reports_the_plan_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let dry = {
        let base = ctx(dir.path(), Mode::Install);
        Ctx {
            flags: base.flags.with(CtxFlags::DRY_RUN),
            ..base
        }
    };
    let steps = hooks::install(&dry, &[Harness::Codex]);
    let json = serde_json::to_value(&steps).unwrap();
    let rows = json.as_array().unwrap();
    for path in [
        "AGENTS.md",
        ".codex/hooks.json",
        ".codex/hooks/fallow-gate.sh",
    ] {
        assert!(
            rows.iter().any(|row| row["path"] == path
                && row["status"] == "written"
                && row["harness"] == "codex"
                && row["step"] == "hooks"),
            "{path} missing from {json}"
        );
    }
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[test]
fn codex_hooks_under_user_scope_write_to_home_only() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let user = {
        let base = ctx(dir.path(), Mode::Install);
        Ctx {
            home: Some(home.path().to_path_buf()),
            flags: base.flags.with(CtxFlags::USER),
            ..base
        }
    };
    let steps = hooks::install(&user, &[Harness::Codex]);
    assert_eq!(
        step_status(&steps, "~/.codex/hooks.json").status,
        StepStatus::Written
    );
    assert_eq!(
        step_status(&steps, "~/.codex/hooks/fallow-gate.sh").scope,
        Scope::Local
    );
    assert!(steps.iter().all(|s| s.path.as_deref() != Some("AGENTS.md")));
    assert!(!dir.path().join("AGENTS.md").exists());
    assert!(home.path().join(".codex/hooks.json").is_file());
}

#[test]
fn display_path_uses_root_then_home_then_absolute() {
    let root = Path::new("/work/app");
    let home = Path::new("/home/me");
    assert_eq!(
        display_path(root, Some(home), Path::new("/work/app/.mcp.json")),
        ".mcp.json"
    );
    assert_eq!(
        display_path(root, Some(home), Path::new("/home/me/.codex/config.toml")),
        "~/.codex/config.toml"
    );
    assert_eq!(
        display_path(root, None, Path::new("/elsewhere/x")),
        "/elsewhere/x"
    );
    let nested_home = Path::new("/work/app/home");
    assert_eq!(
        display_path(
            root,
            Some(nested_home),
            Path::new("/work/app/home/.codex/config.toml")
        ),
        "~/.codex/config.toml"
    );
    assert_eq!(
        display_path(Path::new("C:\\work"), None, Path::new("D:\\other\\x.json")),
        "D:/other/x.json"
    );
}

#[test]
fn human_report_groups_scopes_and_summarizes_refusals() {
    let report = AgentSetupOutput {
        schema_version: SCHEMA_VERSION,
        fallow_version: env!("CARGO_PKG_VERSION"),
        root: "/work/app".to_string(),
        mode: Mode::Install,
        dry_run: true,
        harnesses: vec![Harness::Claude, Harness::Grok],
        detected: true,
        evidence: Vec::new(),
        steps: vec![
            at_path(
                StepReport::new(None, Step::Guide, StepStatus::Written, Scope::Shared)
                    .detail("scaffold with the fallow task map"),
                "AGENTS.md",
            ),
            at_path(
                StepReport::new(
                    Some(Harness::Claude),
                    Step::Mcp,
                    StepStatus::Skipped,
                    Scope::Local,
                )
                .reason(Reason::ApprovalNotRequested)
                .detail("pass --approve to pre-approve the project MCP server for yourself"),
                ".claude/settings.local.json",
            ),
            at_path(
                StepReport::new(
                    Some(Harness::Claude),
                    Step::Skill,
                    StepStatus::Refused,
                    Scope::Shared,
                )
                .reason(Reason::SkillNameTaken),
                ".claude/skills/fallow",
            ),
        ],
        next_actions: vec![NextAction {
            id: "recommend-config",
            command: "fallow setup recommend --format json".to_string(),
            reason: "No fallow config was found.".to_string(),
            mutating: false,
        }],
    };
    let text = render_human(&report);
    let expected = "\
fallow setup agent install (dry run)
  root: /work/app
  harnesses: claude, grok (Grok Build, formerly Cursor) (detected)

Shared with your team (commit these):
  AGENTS.md                                 would write    guide             scaffold with the fallow task map
  .claude/skills/fallow                     refused        skill (claude)    skill_name_taken

Local to you:
  .claude/settings.local.json               skipped        mcp (claude)      approval_not_requested: pass --approve to pre-approve the project MCP server for yourself

1 step refused (existing content is not fallow-managed; pass --force to replace it); every other step still ran. Exit code 2.

Next:
  fallow setup recommend --format json
    No fallow config was found.
";
    assert_eq!(text, expected);
}

fn at_path(mut row: StepReport, path: &str) -> StepReport {
    row.path = Some(path.to_string());
    row
}

#[test]
fn resolve_root_prefers_git_toplevel_unless_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let status = fallow_engine::git_fixture::fixture_git_command(&root)
        .args(["init", "-q"])
        .status()
        .unwrap();
    assert!(status.success());
    let nested = root.join("packages").join("web");
    std::fs::create_dir_all(&nested).unwrap();
    assert_eq!(resolve_root(&nested, false), root);
    assert_eq!(resolve_root(&nested, true), nested);
}

fn write_stale_agents_skill(base: &Path, name: &str) -> std::path::PathBuf {
    let skill_dir = base.join(".agents/skills").join(name);
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        format!(
            "---\nname: {name}\n---\n<!-- {MARKER_PREFIX} {MARKER_VERSION} skill=stub version=0.0.1-old -->\nold copy\n"
        ),
    )
    .unwrap();
    skill_dir
}

fn assert_refreshed(skill_dir: &Path) {
    assert_eq!(
        skill::inspect(skill_dir),
        skill::SkillState::Managed {
            flavor: skill::Flavor::Stub,
            version: env!("CARGO_PKG_VERSION").to_string(),
            owners: vec![],
            modified: false
        }
    );
}

#[test]
fn claude_install_refreshes_stale_managed_agents_skill_in_project_scope() {
    let dir = tempfile::tempdir().unwrap();
    ship_skill(dir.path(), "fallow");
    let stale = write_stale_agents_skill(dir.path(), "fallow");
    let steps = skill::install(&ctx(dir.path(), Mode::Install), &[Harness::Claude]);
    assert_eq!(
        step_status(&steps, ".agents/skills/fallow").status,
        StepStatus::Written
    );
    assert_refreshed(&stale);
    assert!(
        !dir.path().join(".agents/skills/fallow-setup").exists(),
        "an absent `.agents` skill must not be created for Claude alone: {steps:?}"
    );
}

#[test]
fn claude_install_refreshes_stale_managed_agents_skill_in_user_scope() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    ship_skill(dir.path(), "fallow");
    let stale = write_stale_agents_skill(home.path(), "fallow");
    let user = |dry_run: bool| {
        let base = ctx(dir.path(), Mode::Install);
        Ctx {
            home: Some(home.path().to_path_buf()),
            flags: base
                .flags
                .with(CtxFlags::USER)
                .with_value(CtxFlags::DRY_RUN, dry_run),
            ..base
        }
    };
    let planned = skill::install(&user(true), &[Harness::Claude]);
    assert_eq!(
        step_status(&planned, "~/.agents/skills/fallow").status,
        StepStatus::Written
    );
    assert!(
        std::fs::read_to_string(stale.join("SKILL.md"))
            .unwrap()
            .contains("0.0.1-old"),
        "a dry run must not write"
    );
    let steps = skill::install(&user(false), &[Harness::Claude]);
    assert_eq!(
        step_status(&steps, "~/.agents/skills/fallow").status,
        StepStatus::Written
    );
    assert_refreshed(&stale);
    assert!(!dir.path().join(".agents").exists());
}

#[test]
fn claude_install_leaves_unmarked_agents_skill_alone() {
    let dir = tempfile::tempdir().unwrap();
    ship_skill(dir.path(), "fallow");
    let skill_dir = dir.path().join(".agents/skills/fallow");
    std::fs::create_dir_all(&skill_dir).unwrap();
    let own = "---\nname: fallow\n---\nmaintainer skill\n";
    std::fs::write(skill_dir.join("SKILL.md"), own).unwrap();
    let forced = {
        let base = ctx(dir.path(), Mode::Install);
        Ctx {
            flags: base.flags.with(CtxFlags::FORCE),
            ..base
        }
    };
    let steps = skill::install(&forced, &[Harness::Claude]);
    assert!(
        steps
            .iter()
            .all(|s| s.path.as_deref() != Some(".agents/skills/fallow")),
        "{steps:?}"
    );
    assert_eq!(
        std::fs::read_to_string(skill_dir.join("SKILL.md")).unwrap(),
        own
    );
}

#[test]
fn mcp_entry_turns_server_skills_off_when_skills_are_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path(), Mode::Install);
    let command = npx_fallow_command();

    mcp::install(
        &ctx,
        &[Harness::Claude, Harness::Grok],
        Some(&command),
        true,
    );
    for file in [".mcp.json", ".cursor/mcp.json"] {
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(file)).unwrap()).unwrap();
        assert_eq!(
            value["mcpServers"]["fallow"]["env"],
            serde_json::json!({ "FALLOW_MCP_SKILLS": "off" }),
            "{file}"
        );
    }

    mcp::install(&ctx, &[Harness::Claude], Some(&command), false);
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join(".mcp.json")).unwrap())
            .unwrap();
    assert!(
        value["mcpServers"]["fallow"].get("env").is_none(),
        "the entry with the switch stays fallow-managed and is replaced without --force"
    );
}

#[test]
fn mcp_entry_with_another_env_stays_foreign() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".mcp.json");
    let foreign = serde_json::json!({
        "mcpServers": { "fallow": {
            "command": "npx",
            "args": ["--no", "fallow-mcp"],
            "env": { "FALLOW_MCP_SKILLS": "off", "FALLOW_TIMEOUT_SECS": "600" }
        } }
    });
    std::fs::write(&path, serde_json::to_string_pretty(&foreign).unwrap()).unwrap();
    let entry = serde_json::json!({ "command": "npx", "args": ["--no", "fallow-mcp"] });
    assert_eq!(
        mcp::merge_json_server(&path, "mcpServers", Some(&entry), false, false).unwrap(),
        mcp::FileOutcome::Foreign
    );
}

#[test]
fn codex_entry_turns_server_skills_off_and_stays_managed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let command = npx_fallow_command();
    assert_eq!(
        mcp::merge_codex(&path, Some(&command), true, false, false).unwrap(),
        mcp::FileOutcome::Changed
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("env = { FALLOW_MCP_SKILLS = \"off\" }"),
        "{text}"
    );
    assert_eq!(
        mcp::merge_codex(&path, Some(&command), true, false, false).unwrap(),
        mcp::FileOutcome::Unchanged
    );
    assert_eq!(
        mcp::merge_codex(&path, Some(&command), false, false, false).unwrap(),
        mcp::FileOutcome::Changed,
        "the entry with the switch is fallow-managed"
    );
    assert!(!std::fs::read_to_string(&path).unwrap().contains("env"));
}
#[test]
fn doctor_reports_an_old_managed_command_until_install_replaces_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("AGENTS.md");
    let original = "# Local notes\n\n<!-- fallow:setup-hooks:start -->\nRun `fallow agent install`.\n<!-- fallow:setup-hooks:end -->\n";
    std::fs::write(&path, original).unwrap();
    let report = crate::doctor::collect_report(dir.path(), None, false);
    let stale = report
        .checks
        .iter()
        .find(|check| check.id == fallow_output::DoctorCheckId::CommandPath)
        .unwrap();
    assert!(stale.message.contains("fallow setup agent install"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    guide::install(&ctx(dir.path(), Mode::Install), &[Harness::Codex]);
    let updated = std::fs::read_to_string(&path).unwrap();
    assert!(updated.starts_with("# Local notes"));
    assert!(updated.contains("`fallow setup agent install`"));
    assert!(!updated.contains("`fallow agent install`"));
    let report = crate::doctor::collect_report(dir.path(), None, false);
    assert!(
        !report
            .checks
            .iter()
            .any(|check| check.id == fallow_output::DoctorCheckId::CommandPath)
    );
}

#[test]
fn detection_handles_opencode_gemini_and_copilot_without_false_positives() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    // Bare `.vscode/` and `.github/` plus `GEMINI_API_KEY` must not trigger detection.
    std::fs::create_dir_all(dir.path().join(".vscode")).unwrap();
    std::fs::create_dir_all(dir.path().join(".github")).unwrap();
    let none = hosts::detect_with_env(dir.path(), Some(home.path()), |key| {
        if key == "GEMINI_API_KEY" {
            Some(std::ffi::OsString::from("secret"))
        } else if key == "XDG_CONFIG_HOME" || key == "COPILOT_HOME" {
            // Relative override paths are ignored.
            Some(std::ffi::OsString::from("relative/path"))
        } else {
            None
        }
    });
    assert!(none.is_empty(), "{none:?}");

    // Copilot-only project with shared `.mcp.json` must not falsely detect Claude.
    std::fs::write(
        dir.path().join(".github/copilot-instructions.md"),
        "# Copilot\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".mcp.json"),
        r#"{"mcpServers":{"fallow":{"type":"stdio","command":"npx","args":["--no","fallow-mcp"]}}}"#,
    )
    .unwrap();
    let copilot_only = hosts::detect_with_env(dir.path(), Some(home.path()), |_| None);
    let names: Vec<Harness> = copilot_only.iter().map(|d| d.harness).collect();
    assert_eq!(names, vec![Harness::Copilot], "{copilot_only:?}");

    // Valid absolute XDG_CONFIG_HOME and project GEMINI.md detect OpenCode + Gemini.
    let xdg = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(xdg.path().join("opencode")).unwrap();
    std::fs::write(dir.path().join("GEMINI.md"), "# Gemini\n").unwrap();
    let found = hosts::detect_with_env(dir.path(), Some(home.path()), |key| {
        if key == "XDG_CONFIG_HOME" {
            Some(xdg.path().as_os_str().to_os_string())
        } else {
            None
        }
    });
    let names: Vec<Harness> = found.iter().map(|d| d.harness).collect();
    assert_eq!(
        names,
        vec![Harness::Opencode, Harness::Gemini, Harness::Copilot],
        "{found:?}"
    );
}

#[test]
fn gemini_guide_import_round_trips_and_preserves_edited_files() {
    let dir = tempfile::tempdir().unwrap();
    let install = ctx(dir.path(), Mode::Install);
    let steps = guide::install(&install, &[Harness::Gemini]);
    assert!(
        steps.iter().all(|s| s.status == StepStatus::Written),
        "{steps:?}"
    );
    let gemini = std::fs::read_to_string(dir.path().join("GEMINI.md")).unwrap();
    assert!(gemini.contains("gemini-import:start"));
    assert!(gemini.contains("@AGENTS.md"));

    // Idempotent second install.
    let again = guide::install(&install, &[Harness::Gemini]);
    assert!(
        again.iter().all(|s| s.status == StepStatus::Unchanged),
        "{again:?}"
    );

    // Uninstall removes authored GEMINI.md completely.
    let uninstall = ctx(dir.path(), Mode::Uninstall);
    let removed = guide::uninstall(&uninstall, &[Harness::Gemini]);
    assert!(
        removed.iter().all(|s| s.status == StepStatus::Removed),
        "{removed:?}"
    );
    assert!(!dir.path().join("GEMINI.md").exists());

    // Existing user-authored GEMINI.md keeps user content on uninstall.
    std::fs::write(dir.path().join("GEMINI.md"), "# Team Gemini notes\n").unwrap();
    guide::install(&install, &[Harness::Gemini]);
    guide::uninstall(&uninstall, &[Harness::Gemini]);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("GEMINI.md")).unwrap(),
        "# Team Gemini notes\n"
    );
}

#[test]
fn opencode_mcp_handles_v2_v1_migration_mixed_refusal_and_jsonc() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("opencode.json");
    let command = npx_fallow_command();

    // Fresh v2 install writes mcp.servers.fallow with type=local, array command, environment.
    assert_eq!(
        mcp::merge_opencode_server(&path, Some(&command), true, false, false).unwrap(),
        mcp::FileOutcome::Changed
    );
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        value["mcp"]["servers"]["fallow"],
        serde_json::json!({
            "type": "local",
            "command": ["npx", "--no", "fallow-mcp"],
            "environment": { "FALLOW_MCP_SKILLS": "off" }
        })
    );
    assert_eq!(
        mcp::merge_opencode_server(&path, Some(&command), true, false, false).unwrap(),
        mcp::FileOutcome::Unchanged
    );

    // Uninstall empties and deletes opencode.json.
    assert_eq!(
        mcp::merge_opencode_server(&path, None, false, false, false).unwrap(),
        mcp::FileOutcome::Deleted
    );
    assert!(!path.exists());

    // Legacy v1 fallow-shaped entry migrates cleanly to mcp.servers.fallow while keeping siblings.
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&serde_json::json!({
            "model": "anthropic/claude-opus-5-5",
            "mcp": {
                "fallow": { "type": "local", "command": ["npx", "--no", "fallow-mcp"] },
                "other": { "type": "remote", "url": "https://example.com/mcp" }
            }
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        mcp::merge_opencode_server(&path, Some(&command), false, false, false).unwrap(),
        mcp::FileOutcome::Changed
    );
    let migrated: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(migrated["mcp"].get("fallow").is_none());
    assert!(migrated["mcp"]["servers"].get("fallow").is_some());
    assert!(migrated["mcp"].get("other").is_some());
    assert_eq!(migrated["model"], "anthropic/claude-opus-5-5");

    // Mixed layout (both legacy mcp.fallow and mcp.servers.fallow) is refused without --force.
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&serde_json::json!({
            "mcp": {
                "fallow": { "type": "local", "command": ["npx", "--no", "fallow-mcp"] },
                "servers": {
                    "fallow": { "type": "local", "command": ["npx", "--no", "fallow-mcp"] }
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        mcp::merge_opencode_server(&path, Some(&command), false, false, false).unwrap(),
        mcp::FileOutcome::Foreign
    );

    // opencode.jsonc without opencode.json always emits ManualCommand even with --force.
    std::fs::remove_file(&path).unwrap();
    std::fs::write(dir.path().join("opencode.jsonc"), "// keep me\n{}\n").unwrap();
    let mut forced = ctx(dir.path(), Mode::Install);
    forced.flags.insert(CtxFlags::FORCE);
    let steps = mcp::install(&forced, &[Harness::Opencode], Some(&command), true);
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].status, StepStatus::Skipped);
    assert_eq!(steps[0].reason, Some(Reason::ManualCommand));
    assert!(
        steps[0]
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("opencode mcp add") && d.contains("FALLOW_MCP_SKILLS=off")),
        "{:?}",
        steps[0].detail
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("opencode.jsonc")).unwrap(),
        "// keep me\n{}\n"
    );
}

#[test]
fn non_string_mcp_args_are_treated_as_foreign() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".mcp.json");
    std::fs::write(
        &path,
        r#"{"mcpServers":{"fallow":{"command":"npx","args":["--no","fallow-mcp",123]}}}"#,
    )
    .unwrap();
    let entry = serde_json::json!({ "command": "npx", "args": ["--no", "fallow-mcp"] });
    assert_eq!(
        mcp::merge_json_server(&path, "mcpServers", Some(&entry), false, false).unwrap(),
        mcp::FileOutcome::Foreign
    );
}

#[test]
fn claude_and_copilot_deduplicate_shared_mcp_json_on_dry_run_and_install() {
    let dir = tempfile::tempdir().unwrap();
    let command = npx_fallow_command();
    let mut dry = ctx(dir.path(), Mode::Install);
    dry.flags.insert(CtxFlags::DRY_RUN);
    let dry_steps = mcp::install(
        &dry,
        &[Harness::Claude, Harness::Copilot],
        Some(&command),
        true,
    );
    let claude_mcp = dry_steps
        .iter()
        .find(|s| s.harness == Some(Harness::Claude) && s.path.as_deref() == Some(".mcp.json"))
        .unwrap();
    let copilot_mcp = dry_steps
        .iter()
        .find(|s| s.harness == Some(Harness::Copilot))
        .unwrap();
    assert_eq!(claude_mcp.status, StepStatus::Written);
    assert_eq!(copilot_mcp.status, StepStatus::Unchanged);
}

#[test]
fn skills_ready_check_stays_false_when_skill_step_is_refused() {
    let refused = vec![
        StepReport::new(
            Some(Harness::Claude),
            Step::Skill,
            StepStatus::Refused,
            Scope::Shared,
        ),
        StepReport::new(None, Step::Skill, StepStatus::Written, Scope::Shared),
    ];
    assert!(!skills_ready_for_harness(&refused, Harness::Claude));
    assert!(skills_ready_for_harness(&refused, Harness::Opencode));
    assert!(skills_ready_for_harness(&refused, Harness::Gemini));
    assert!(skills_ready_for_harness(&refused, Harness::Copilot));
}
