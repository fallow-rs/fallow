use rustc_hash::FxHashSet;

use super::super::{IgnoredCommandEntries, ScriptCatalog, analyze_commands_with_context};
use super::*;

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn analyze(root: &Path, command: &str) -> ScriptAnalysis {
    analyze_commands_with_context(
        &[command.to_string()],
        root,
        &FxHashMap::default(),
        &FxHashSet::default(),
        &ScriptCatalog::default(),
        IgnoredCommandEntries::NONE,
    )
}

fn credits(root: &Path, command: &str, package: &str) -> bool {
    analyze(root, command).used_packages.contains(package)
}

fn has_entry(result: &ScriptAnalysis, path: &str) -> bool {
    result.entry_files.iter().any(|entry| entry == path)
}

#[test]
fn shell_runs_a_helper_and_its_commands_count() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "scripts/build.sh",
        "#!/bin/sh\nreport-cli --format json\ntsx src/generate.ts\n",
    );
    let result = analyze(dir.path(), "bash scripts/build.sh");
    assert!(result.used_packages.contains("report-cli"));
    assert!(has_entry(&result, "src/generate.ts"));
}

#[test]
fn executable_helper_needs_a_shell_extension_or_shebang() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "scripts/release",
        "#!/usr/bin/env bash\nexec-cli\n",
    );
    write(dir.path(), "scripts/data", "data-cli\n");
    assert!(credits(dir.path(), "./scripts/release", "exec-cli"));
    assert!(!credits(dir.path(), "./scripts/data", "data-cli"));
}

#[test]
fn nested_helpers_are_followed_and_cycles_stop() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "a.sh", "a-cli\nbash b.sh\n");
    write(dir.path(), "b.sh", "b-cli\nsh a.sh\n");
    let result = analyze(dir.path(), "bash a.sh");
    assert!(result.used_packages.contains("a-cli"));
    assert!(result.used_packages.contains("b-cli"));
}

#[test]
fn nested_helpers_stop_at_the_depth_limit() {
    let dir = tempfile::tempdir().unwrap();
    for level in 0..=MAX_SCRIPT_INDIRECTION_DEPTH {
        write(
            dir.path(),
            &format!("h{level}.sh"),
            &format!("h{level}-cli\nbash h{}.sh\n", level + 1),
        );
    }
    let result = analyze(dir.path(), "bash h0.sh");
    let last = MAX_SCRIPT_INDIRECTION_DEPTH - 1;
    assert!(
        result.used_packages.contains(&format!("h{last}-cli")),
        "the deepest allowed helper is read"
    );
    assert!(
        !result
            .used_packages
            .contains(&format!("h{MAX_SCRIPT_INDIRECTION_DEPTH}-cli")),
        "a helper past the depth limit is not read"
    );
}

#[test]
fn wide_diamond_of_helpers_is_analyzed_once_per_helper() {
    let dir = tempfile::tempdir().unwrap();
    let last = MAX_SCRIPT_INDIRECTION_DEPTH - 1;
    let fan_out = 16;
    for level in 0..last {
        let calls = format!("./l{}.sh", level + 1);
        let body = vec![calls; fan_out].join("; ");
        write(dir.path(), &format!("l{level}.sh"), &format!("{body}\n"));
    }
    write(dir.path(), &format!("l{last}.sh"), "leaf-cli\n");
    let start = std::time::Instant::now();
    let result = analyze(dir.path(), "bash l0.sh");
    assert!(
        result.used_packages.contains("leaf-cli"),
        "the leaf of the diamond is credited"
    );
    // Without the visited set this is 16^7 helper analyses.
    assert!(
        start.elapsed() < std::time::Duration::from_secs(5),
        "a helper diamond is analyzed once per helper: {:?}",
        start.elapsed()
    );
}

#[test]
fn helper_outside_the_project_or_in_node_modules_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "outside.sh", "outside-cli\n");
    write(dir.path(), "pkg/node_modules/dep/run.sh", "dep-cli\n");
    let pkg = dir.path().join("pkg");
    assert!(!credits(&pkg, "bash ../outside.sh", "outside-cli"));
    assert!(!credits(&pkg, "bash node_modules/dep/run.sh", "dep-cli"));
}

#[cfg(unix)]
#[test]
fn symlink_out_of_the_project_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "outside.sh", "outside-cli\n");
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(pkg.join("scripts")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("outside.sh"), pkg.join("scripts/link.sh")).unwrap();
    assert!(!credits(&pkg, "bash scripts/link.sh", "outside-cli"));
}

#[test]
fn helper_larger_than_the_size_cap_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let padding = "#".repeat(usize::try_from(MAX_HELPER_BYTES).unwrap());
    write(dir.path(), "big.sh", &format!("{padding}\nbig-cli\n"));
    assert!(!credits(dir.path(), "bash big.sh", "big-cli"));
}

#[test]
fn non_utf8_helper_is_read_lossily() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("latin1.sh"), b"echo \xe9t\xe9\nlossy-cli\n").unwrap();
    assert!(credits(dir.path(), "bash latin1.sh", "lossy-cli"));
}

#[test]
fn unknown_directory_change_leaves_packages_only() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "run.sh",
        "tsx src/before.ts\ncd \"$TARGET\"\nlate-cli src/after.ts\n",
    );
    let result = analyze(dir.path(), "bash run.sh");
    assert!(has_entry(&result, "src/before.ts"));
    assert!(
        !has_entry(&result, "src/after.ts"),
        "{:?}",
        result.entry_files
    );
    assert!(result.used_packages.contains("late-cli"));
}

#[test]
fn literal_directory_change_moves_later_paths() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("app")).unwrap();
    write(dir.path(), "run.sh", "cd app && tsx src/inline.ts\n");
    let result = analyze(dir.path(), "bash run.sh");
    assert!(
        has_entry(&result, "app/src/inline.ts"),
        "{:?}",
        result.entry_files
    );
}

#[test]
fn helper_directory_change_resolves_from_the_helper() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "scripts/up.sh",
        "cd \"$(dirname \"$0\")/..\"\ntsx src/root.ts\n",
    );
    write(
        dir.path(),
        "scripts/here.sh",
        "cd \"${0%/*}\" || exit 1\ntsx gen.ts\n",
    );
    let up = analyze(dir.path(), "bash scripts/up.sh");
    assert!(has_entry(&up, "src/root.ts"), "{:?}", up.entry_files);
    let here = analyze(dir.path(), "bash scripts/here.sh");
    assert!(has_entry(&here, "scripts/gen.ts"), "{:?}", here.entry_files);
}

#[test]
fn directory_change_applies_per_command_segment() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "run.sh",
        "tsx src/a.ts && cd missing\ntsx src/b.ts\n",
    );
    let result = analyze(dir.path(), "bash run.sh");
    assert!(
        has_entry(&result, "src/a.ts"),
        "the command before the cd keeps its entry"
    );
    assert!(
        !has_entry(&result, "src/b.ts"),
        "a missing directory is unknown: {:?}",
        result.entry_files
    );
}

#[test]
fn directory_change_in_a_subshell_ends_with_the_subshell() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    write(
        dir.path(),
        "run.sh",
        "(cd sub && tsx inner.ts); tsx root.ts\n(cd sub) && tsx next.ts\n",
    );
    let result = analyze(dir.path(), "bash run.sh");
    for entry in ["sub/inner.ts", "root.ts", "next.ts"] {
        assert!(
            has_entry(&result, entry),
            "{entry}: {:?}",
            result.entry_files
        );
    }
    assert!(
        !has_entry(&result, "sub/root.ts"),
        "{:?}",
        result.entry_files
    );
}

#[test]
fn directory_change_in_a_multi_line_subshell_ends_with_the_subshell() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    write(
        dir.path(),
        "run.sh",
        "(cd sub && tsx inner.ts\ntsx later.ts)\ntsx last.ts\n(true; cd sub\nnode deep.js\n)\nnode root.js\n(cd sub\npwd)\nnode top.js\n",
    );
    let result = analyze(dir.path(), "bash run.sh");
    for entry in [
        "sub/inner.ts",
        "sub/later.ts",
        "last.ts",
        "sub/deep.js",
        "root.js",
    ] {
        assert!(
            has_entry(&result, entry),
            "{entry}: {:?}",
            result.entry_files
        );
    }
    for entry in ["sub/last.ts", "sub/root.js", "sub/top.js"] {
        assert!(
            !has_entry(&result, entry),
            "{entry}: {:?}",
            result.entry_files
        );
    }
}

#[test]
fn case_pattern_in_a_subshell_does_not_end_the_subshell() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    write(
        dir.path(),
        "run.sh",
        "(cd sub; case a in a) node inner.js;; esac); node root.js\n",
    );
    let result = analyze(dir.path(), "bash run.sh");
    for entry in ["sub/inner.js", "root.js"] {
        assert!(
            has_entry(&result, entry),
            "{entry}: {:?}",
            result.entry_files
        );
    }
}

#[test]
fn case_pattern_with_a_space_in_a_subshell_does_not_end_the_subshell() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    write(
        dir.path(),
        "run.sh",
        "(cd sub; case a in a ) node inner.js;; esac)\ncase x in\nx) (cd sub\npwd)\nnode root.js\n;;\nesac\n",
    );
    let result = analyze(dir.path(), "bash run.sh");
    for entry in ["sub/inner.js", "root.js"] {
        assert!(
            has_entry(&result, entry),
            "{entry}: {:?}",
            result.entry_files
        );
    }
    assert!(
        !has_entry(&result, "sub/root.js"),
        "{:?}",
        result.entry_files
    );
}

#[test]
fn helper_call_after_a_directory_change_in_a_subshell_is_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "run.sh", "node wrong.js\n");
    write(dir.path(), "sub/run.sh", "node right.js\n");
    let result = analyze(dir.path(), "(cd sub && bash run.sh)");
    assert!(!has_entry(&result, "wrong.js"), "{:?}", result.entry_files);
}

#[test]
fn quoted_substitution_over_lines_does_not_end_the_subshell() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    write(
        dir.path(),
        "run.sh",
        "(\n  cd sub\n  value=\"$(\n    printf value\n  )\"\n  node inner.js\n)\nnode root.js\n",
    );
    let result = analyze(dir.path(), "bash run.sh");
    for entry in ["sub/inner.js", "root.js"] {
        assert!(
            has_entry(&result, entry),
            "{entry}: {:?}",
            result.entry_files
        );
    }
}

#[test]
fn directory_change_ignores_a_redirection_after_the_target() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    write(dir.path(), "run.sh", "cd sub &>build.log\nnode entry.js\n");
    let result = analyze(dir.path(), "bash run.sh");
    assert!(
        has_entry(&result, "sub/entry.js"),
        "{:?}",
        result.entry_files
    );
}

#[test]
fn directory_change_in_a_script_subshell_does_not_stop_helper_lookup() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    write(dir.path(), "run.sh", "node entry.js\n");
    let result = analyze(dir.path(), "if true; then (cd sub); fi; bash run.sh");
    assert!(has_entry(&result, "entry.js"), "{:?}", result.entry_files);
}

#[test]
fn top_level_directory_change_stops_helper_lookup() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "run.sh", "root-cli\n");
    assert!(!credits(dir.path(), "cd sub && bash run.sh", "root-cli"));
}

#[test]
fn script_file_commands_skip_comments_and_heredocs() {
    let commands = script_file_commands(
        "#!/bin/sh\n# note-cli\ncat <<-'EOF'\nheredoc-cli\nEOF\nfirst \\\n  --flag\n. ./env.sh\n",
    );
    assert_eq!(commands, vec!["cat <<-'EOF'", "first --flag"]);
}

#[test]
fn heredoc_delimiter_forms() {
    for (line, end) in [
        ("cat <<EOF", "EOF"),
        ("cat <<-EOF", "EOF"),
        ("cat << 'END'", "END"),
        ("cat <<\"END\"", "END"),
        ("cat <<\\END", "END"),
    ] {
        assert_eq!(heredoc_delimiter(line).as_deref(), Some(end), "{line}");
    }
    for line in [
        "x=$((1 << 3))",
        "((mask = 1 << 4))",
        "echo \"a << b\"",
        "echo 'a << b'",
        "read -r value <<< \"$input\"",
    ] {
        assert_eq!(heredoc_delimiter(line), None, "{line}");
    }
}

#[test]
fn multi_line_quoted_string_is_one_command() {
    let commands = script_file_commands(
        "awk '\n  { depth += gsub(/\\{/, \"{\") }\n  # note\n  END { print depth }\n' input.txt\nprintf '%s' \"\nnode scripts/unused.mjs\n\"\nafter-cli\n",
    );
    assert_eq!(
        commands,
        vec![
            "awk ' { depth += gsub(/\\{/, \"{\") } # note END { print depth } ' input.txt",
            "printf '%s' \" node scripts/unused.mjs \"",
            "after-cli",
        ]
    );
}

/// The file references that `bash run.sh` finds in the helper `script`.
fn helper_entries(script: &str) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "run.sh", script);
    let mut entries: Vec<String> = analyze(dir.path(), "bash run.sh")
        .entry_files
        .into_iter()
        .filter(|entry| entry != "run.sh")
        .collect();
    entries.sort();
    entries
}

#[test]
fn text_in_a_multi_line_string_is_not_a_command() {
    for script in [
        "printf '%s\\n' '\nnode a.mjs\n'\nnode b.mjs\n",
        "echo \"\nnode a.mjs\n\"\nnode b.mjs\n",
        "echo $'it\\'s\nnode a.mjs\n'\nnode b.mjs\n",
    ] {
        assert_eq!(helper_entries(script), vec!["b.mjs"], "{script:?}");
    }
}

#[test]
fn commands_around_multi_line_strings_and_substitutions_count() {
    for script in [
        "x=\"$(\nnode a.mjs\nnode b.mjs\n)\"\n",
        "x=`\nnode a.mjs\nnode b.mjs\n`\n",
        "echo \"a $(\nnode a.mjs\n)\nnot-a-command\"\nnode b.mjs\n",
        "echo $'can\\'t'\nnode a.mjs\n# it's done\nnode b.mjs\n",
        "echo \"$(printf '\"')\"\nnode a.mjs\necho \"$(printf '\"')\"\nnode b.mjs\n",
        "cat <<EOF;# don't\ntext\nEOF\n# it's done\nnode a.mjs\nnode b.mjs\n",
        "echo it's\nnode a.mjs\nnode b.mjs\n",
    ] {
        assert_eq!(helper_entries(script), vec!["a.mjs", "b.mjs"], "{script:?}");
    }
}

#[test]
fn quote_in_comment_or_escape_does_not_join_lines() {
    let commands = script_file_commands(
        "echo ready # don't wait\nfirst-cli\necho it\\'s\nsecond-cli\necho \"a\\\"b\"\nthird-cli\n",
    );
    assert_eq!(
        commands,
        vec![
            "echo ready # don't wait",
            "first-cli",
            "echo it\\'s",
            "second-cli",
            "echo \"a\\\"b\"",
            "third-cli",
        ]
    );
}

#[test]
fn unclosed_quote_keeps_the_later_lines_as_commands() {
    let commands = script_file_commands("echo 'open\nfirst-cli\nsecond-cli\n");
    assert_eq!(commands, vec!["echo 'open", "first-cli", "second-cli"]);
}

#[test]
fn arithmetic_shift_does_not_hide_later_commands() {
    let commands = script_file_commands("x=$((1 << 3))\nafter-cli\n");
    assert_eq!(commands, vec!["x=$((1 << 3))", "after-cli"]);
}

/// Windows applies `..` by text before it opens a path, so the case
/// exists on Unix only.
#[test]
#[cfg(unix)]
fn helper_path_that_leaves_and_reenters_the_project_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("pkg");
    write(&pkg, "scripts/run.sh", "reentry-cli\n");
    let command = "bash ../other/../pkg/scripts/run.sh";
    let missing = credits(&pkg, command, "reentry-cli");
    std::fs::create_dir_all(dir.path().join("other")).unwrap();
    let present = credits(&pkg, command, "reentry-cli");
    assert!(!missing);
    assert_eq!(present, missing, "the answer must not depend on ../other");
}

/// Windows applies `..` by text before it opens a path, so the case
/// exists on Unix only.
#[test]
#[cfg(unix)]
fn directory_change_that_leaves_and_reenters_the_project_is_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(pkg.join("app")).unwrap();
    write(
        &pkg,
        "run.sh",
        "cd ../other/../pkg/app && tsx src/inline.ts\n",
    );
    let missing = analyze(&pkg, "bash run.sh");
    std::fs::create_dir_all(dir.path().join("other")).unwrap();
    let present = analyze(&pkg, "bash run.sh");
    assert!(!has_entry(&missing, "app/src/inline.ts"));
    assert_eq!(
        has_entry(&present, "app/src/inline.ts"),
        has_entry(&missing, "app/src/inline.ts"),
        "the answer must not depend on ../other: {:?}",
        present.entry_files
    );
}

#[test]
fn parameter_expansion_messages_in_helper_do_not_become_entries() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "src/orphan.ts", "export const o = 1;\n");
    write(
        dir.path(),
        "scripts/x.sh",
        concat!(
            "#!/bin/sh\n",
            "repo=${REPO:?must be a/b}\n",
            "repo=${REPO:?must be src/orphan.ts }\n",
            "fallback=${A:-see src/orphan.ts}\n",
            "assigned=${B:=use src/orphan.ts}\n",
            "alt=${C:+with src/orphan.ts}\n",
            "guarded=\"${D:?can't find src/orphan.ts}\"\n",
            "chained=${E:?must be a && src/orphan.ts}\n",
        ),
    );
    let result = analyze(dir.path(), "bash scripts/x.sh");
    assert_eq!(
        result.entry_files,
        vec!["scripts/x.sh"],
        "parameter expansion message leaked entries: {:?}",
        result.entry_files
    );
    assert!(
        result.used_packages.is_empty(),
        "parameter expansion message leaked packages: {:?}",
        result.used_packages
    );
}

#[test]
fn a_recursive_exec_reads_the_helper_of_each_package() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "a/run.sh", "node x.js\n");
    write(dir.path(), "b/run.sh", "node y.js\n");
    let mut packages = super::super::WorkspacePackages::default();
    packages.add("a", "a", None);
    packages.add("b", "b", None);
    let packages = packages.with_project_root(dir.path());
    let mut result = analyze_commands_with_context(
        &["pnpm -r exec bash run.sh".to_string()],
        dir.path(),
        &FxHashMap::default(),
        &FxHashSet::default(),
        &ScriptCatalog::default().with_workspaces(Arc::new(packages), ""),
        IgnoredCommandEntries::NONE,
    );
    result.entry_files.sort();
    assert_eq!(
        result.entry_files,
        ["a/run.sh", "a/x.js", "b/run.sh", "b/y.js"]
    );
}
