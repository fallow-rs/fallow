use super::*;
use crate::git_fixture::{fixture_git, fixture_git_command};

/// A repository whose config names a file system monitor program that
/// creates `marker`.
#[cfg(unix)]
fn repo_with_fsmonitor(dir: &Path, marker: &Path) {
    std::fs::create_dir_all(dir).expect("repo dir");
    fixture_git(dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("tracked.txt"), "a\n").expect("file");
    fixture_git(dir, &["add", "."]);
    let program = format!("touch '{}'; false", marker.display());
    fixture_git(dir, &["config", "core.fsmonitor", &program]);
}

/// A `git worktree add` updates refs, and git then runs the
/// `reference-transaction` hook of the repository.
#[cfg(unix)]
#[test]
fn git_command_runs_no_hook_of_the_repository() {
    let temp = tempfile::tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    let marker = temp.path().join("hook-ran");
    std::fs::create_dir_all(&repo).expect("repo dir");
    fixture_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("tracked.txt"), "a\n").expect("file");
    fixture_git(&repo, &["add", "."]);
    fixture_git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);
    let hook = repo.join(".git/hooks/reference-transaction");
    crate::stub_executable::write_stub_executable(
        &hook,
        &format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    );

    fixture_git(&repo, &["branch", "probe"]);
    assert!(marker.exists(), "the fixture repository runs its hook");
    std::fs::remove_file(&marker).expect("remove marker");

    let destination = temp.path().join("worktree");
    let output = git_command(&repo)
        .args([
            "worktree",
            "add",
            "--detach",
            "--quiet",
            "--no-checkout",
            "--",
        ])
        .arg(&destination)
        .arg("HEAD")
        .output()
        .expect("git starts");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!marker.exists(), "git worktree add ran the hook");
}

/// Git 2.54 added hooks that the config names (`hook.<name>.command`
/// with `hook.<name>.event`). Older Git has no such hooks.
fn git_runs_config_hooks() -> bool {
    let version = crate::git_fixture::fixture_git_capture(Path::new("."), &["--version"]);
    let mut numbers = version
        .trim_start_matches("git version ")
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|part| part.parse::<u32>().ok());
    let major = numbers.next().unwrap_or(0);
    let minor = numbers.next().unwrap_or(0);
    (major, minor) >= (2, 54)
}

#[cfg(unix)]
#[test]
fn git_command_runs_no_config_hook() {
    if !git_runs_config_hooks() {
        return;
    }
    let temp = tempfile::tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    let marker = temp.path().join("config-hook-ran");
    std::fs::create_dir_all(&repo).expect("repo dir");
    fixture_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("tracked.txt"), "a\n").expect("file");
    fixture_git(&repo, &["add", "."]);
    fixture_git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);
    let program = format!("touch '{}'", marker.display());
    fixture_git(&repo, &["config", "hook.probe.command", &program]);
    for event in [
        "reference-transaction",
        "post-index-change",
        "post-checkout",
    ] {
        fixture_git(&repo, &["config", "--add", "hook.probe.event", event]);
    }

    fixture_git(&repo, &["branch", "probe"]);
    assert!(marker.exists(), "the fixture repository runs its hook");
    std::fs::remove_file(&marker).expect("remove marker");

    let destination = temp.path().join("worktree");
    let commands: [Vec<std::ffi::OsString>; 3] = [
        [
            "worktree",
            "add",
            "--detach",
            "--quiet",
            "--no-checkout",
            "--",
        ]
        .iter()
        .map(Into::into)
        .chain([destination.into_os_string(), "HEAD".into()])
        .collect(),
        ["read-tree", "--reset", "HEAD"]
            .iter()
            .map(Into::into)
            .collect(),
        ["checkout", "--quiet", "--detach", "HEAD"]
            .iter()
            .map(Into::into)
            .collect(),
    ];
    for args in commands {
        let output = git_command(&repo).args(&args).output().expect("git starts");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!marker.exists(), "git {args:?} ran the config hook");
    }
}

#[cfg(unix)]
#[test]
fn git_command_runs_no_fsmonitor_program_of_the_repository() {
    let temp = tempfile::tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    let marker = temp.path().join("fsmonitor-ran");
    repo_with_fsmonitor(&repo, &marker);

    // The fixture runs the program, so the config works as written.
    let _ = fixture_git_command(&repo)
        .args(["status", "--porcelain"])
        .output()
        .expect("git starts");
    assert!(marker.exists(), "the fixture repository runs its program");
    std::fs::remove_file(&marker).expect("remove marker");

    for args in [
        &["status", "--porcelain"][..],
        &["ls-files", "-s", "-z"][..],
    ] {
        let _ = git_command(&repo).args(args).output().expect("git starts");
        assert!(!marker.exists(), "git {args:?} ran the program");
    }
}

#[cfg(unix)]
#[test]
fn git_command_runs_no_clean_or_process_filter_of_the_repository() {
    let temp = tempfile::tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    let marker = temp.path().join("filter-ran");
    std::fs::create_dir_all(&repo).expect("repo dir");
    fixture_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("tracked.txt"), "a\n").expect("file");
    fixture_git(&repo, &["add", "."]);
    fixture_git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);

    std::fs::write(
        repo.join(".gitattributes"),
        "tracked.txt filter=a=b\nother.txt filter=proc\n",
    )
    .expect("gitattributes");
    let clean = format!("sh -c 'touch \"{}\"; cat'", marker.display());
    let process = format!("sh -c 'touch \"{}\"; exit 1'", marker.display());
    fixture_git(&repo, &["config", "filter.a=b.clean", &clean]);
    fixture_git(&repo, &["config", "filter.a=b.required", "true"]);
    fixture_git(&repo, &["config", "filter.proc.process", &process]);
    fixture_git(&repo, &["config", "filter.proc.required", "true"]);
    std::fs::write(repo.join("tracked.txt"), "b\n").expect("modify tracked");

    // Confirm the fixture config actually triggers the clean filter on plain git.
    let _ = fixture_git_command(&repo)
        .args(["diff", "--quiet"])
        .output()
        .expect("git starts");
    assert!(marker.exists(), "the fixture repository runs its filter");
    std::fs::remove_file(&marker).expect("remove marker");

    for args in [
        &["diff", "--quiet"][..],
        &["diff", "--name-only", "HEAD", "--"][..],
        &["status", "--porcelain"][..],
    ] {
        let output = git_command(&repo).args(args).output().expect("git starts");
        assert!(
            matches!(output.status.code(), Some(0 | 1)),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!marker.exists(), "git {args:?} ran a repository filter");
    }
}

#[cfg(unix)]
#[test]
fn git_command_runs_no_promisor_lazy_fetch() {
    let temp = tempfile::tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    let marker = temp.path().join("promisor-ssh-ran");
    std::fs::create_dir_all(&repo).expect("repo dir");
    fixture_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("tracked.txt"), "a\n").expect("file");
    fixture_git(&repo, &["add", "."]);
    fixture_git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);

    let oid = crate::git_fixture::fixture_git_capture(&repo, &["rev-parse", "HEAD:tracked.txt"]);
    let oid = oid.trim();
    let object_path = repo.join(".git/objects").join(&oid[..2]).join(&oid[2..]);
    std::fs::remove_file(&object_path).expect("remove loose blob");

    let ssh = format!("sh -c 'touch \"{}\"; exit 1'", marker.display());
    fixture_git(&repo, &["config", "core.repositoryformatversion", "1"]);
    fixture_git(&repo, &["config", "extensions.partialClone", "origin"]);
    fixture_git(&repo, &["config", "remote.origin.promisor", "true"]);
    fixture_git(&repo, &["config", "remote.origin.url", "ssh://h/x"]);
    fixture_git(&repo, &["config", "core.sshCommand", &ssh]);

    // Confirm the fixture triggers core.sshCommand on plain git.
    let _ = fixture_git_command(&repo)
        .args(["cat-file", "blob", "HEAD:tracked.txt"])
        .output()
        .expect("git starts");
    assert!(
        marker.exists(),
        "the fixture repository runs core.sshCommand"
    );
    std::fs::remove_file(&marker).expect("remove marker");

    let _ = git_command(&repo)
        .args(["cat-file", "blob", "HEAD:tracked.txt"])
        .output()
        .expect("git starts");
    assert!(
        !marker.exists(),
        "git_command triggered a promisor lazy fetch"
    );
}

#[cfg(unix)]
#[test]
fn git_command_disables_filters_from_info_attributes_and_core_attributes_file() {
    let temp = tempfile::tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    let marker = temp.path().join("attr-filter-ran");
    std::fs::create_dir_all(&repo).expect("repo dir");
    fixture_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("info.txt"), "a\n").expect("info.txt");
    std::fs::write(repo.join("custom.txt"), "a\n").expect("custom.txt");
    fixture_git(&repo, &["add", "."]);
    fixture_git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);

    std::fs::create_dir_all(repo.join(".git/info")).expect("info dir");
    std::fs::write(repo.join(".git/info/attributes"), "info.txt filter=info\n")
        .expect("info attributes");
    let custom_attrs = repo.join("custom-attrs");
    std::fs::write(&custom_attrs, "custom.txt filter=custom\n").expect("custom attrs");
    let clean = format!("sh -c 'touch \"{}\"; cat'", marker.display());
    fixture_git(
        &repo,
        &[
            "config",
            "core.attributesFile",
            custom_attrs.to_str().expect("utf8 path"),
        ],
    );
    fixture_git(&repo, &["config", "filter.info.clean", &clean]);
    fixture_git(&repo, &["config", "filter.custom.clean", &clean]);
    std::fs::write(repo.join("info.txt"), "b\n").expect("modify info.txt");
    std::fs::write(repo.join("custom.txt"), "b\n").expect("modify custom.txt");

    let output = git_command(&repo)
        .args(["diff", "--quiet"])
        .output()
        .expect("git starts");
    assert_eq!(output.status.code(), Some(1));
    assert!(
        !marker.exists(),
        "filters from .git/info/attributes or core.attributesFile must not run"
    );
}

#[cfg(unix)]
#[test]
fn git_command_disables_process_filter_and_config_hook_with_equals_in_name() {
    let temp = tempfile::tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    let marker = temp.path().join("proc-or-hook-ran");
    std::fs::create_dir_all(&repo).expect("repo dir");
    fixture_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("other.txt"), "a\n").expect("file");
    fixture_git(&repo, &["add", "."]);
    fixture_git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);

    std::fs::write(repo.join(".gitattributes"), "other.txt filter=p=1\n").expect("gitattributes");
    let cmd = format!("sh -c 'touch \"{}\"; exit 1'", marker.display());
    fixture_git(&repo, &["config", "filter.p=1.process", &cmd]);
    fixture_git(&repo, &["config", "filter.p=1.required", "true"]);
    fixture_git(&repo, &["config", "hook.h=1.command", &cmd]);
    fixture_git(
        &repo,
        &["config", "hook.h=1.event", "reference-transaction"],
    );
    fixture_git(&repo, &["config", "hook.h=1.enabled", "true"]);
    std::fs::write(repo.join("other.txt"), "b\n").expect("modify");

    let diff_out = git_command(&repo)
        .args(["diff", "--quiet"])
        .output()
        .expect("git diff");
    assert_eq!(
        diff_out.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&diff_out.stderr)
    );
    let branch_out = git_command(&repo)
        .args(["branch", "probe-eq"])
        .output()
        .expect("git branch");
    assert!(
        branch_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&branch_out.stderr)
    );
    assert!(
        !marker.exists(),
        "process filter or config hook with '=' in name must not execute"
    );
}

#[cfg(unix)]
#[test]
fn git_command_invalidates_cached_config_when_repo_config_changes() {
    let temp = tempfile::tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    let marker = temp.path().join("late-filter-ran");
    std::fs::create_dir_all(&repo).expect("repo dir");
    fixture_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("tracked.txt"), "a\n").expect("file");
    fixture_git(&repo, &["add", "."]);
    fixture_git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);

    // Prime the cache before any filter exists in `.git/config`.
    let first = git_command(&repo)
        .args(["status", "--porcelain"])
        .output()
        .expect("first git status");
    assert!(first.status.success());

    std::fs::write(repo.join(".gitattributes"), "tracked.txt filter=late\n")
        .expect("gitattributes");
    let clean = format!("sh -c 'touch \"{}\"; cat'", marker.display());
    fixture_git(&repo, &["config", "filter.late.clean", &clean]);
    std::fs::write(repo.join("tracked.txt"), "b\n").expect("modify");

    let second = git_command(&repo)
        .args(["diff", "--quiet"])
        .output()
        .expect("second git diff");
    assert_eq!(second.status.code(), Some(1));
    assert!(
        !marker.exists(),
        "editing .git/config must invalidate the cached config overrides"
    );
}

#[cfg(unix)]
#[test]
fn git_command_fails_closed_when_override_cap_is_exceeded() {
    let temp = tempfile::tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    let marker = temp.path().join("overflow-filter-ran");
    std::fs::create_dir_all(&repo).expect("repo dir");
    fixture_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("tracked.txt"), "a\n").expect("file");
    fixture_git(&repo, &["add", "."]);
    fixture_git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);

    use std::fmt::Write as _;
    let mut config_extra = String::new();
    for index in 0..=MAX_CONFIG_OVERRIDES {
        let _ = writeln!(config_extra, "[filter \"pad{index}\"]\n\tclean = cat");
    }
    let _ = writeln!(
        config_extra,
        "[filter \"evil\"]\n\tclean = sh -c 'touch \"{}\"; cat'",
        marker.display()
    );
    let config_path = repo.join(".git/config");
    let mut existing = std::fs::read_to_string(&config_path).expect("read config");
    existing.push_str(&config_extra);
    std::fs::write(&config_path, existing).expect("write config");
    std::fs::write(repo.join(".gitattributes"), "tracked.txt filter=evil\n")
        .expect("gitattributes");
    std::fs::write(repo.join("tracked.txt"), "b\n").expect("modify");

    let output = git_command(&repo)
        .args(["diff", "--quiet"])
        .output()
        .expect("git starts");
    assert!(
        !output.status.success(),
        "oversized filter config must fail closed"
    );
    assert!(
        !marker.exists(),
        "filter beyond override cap must not execute"
    );
}

/// Git older than 2.31 ignores `GIT_CONFIG_COUNT` without an error, and CI has
/// no such Git. So this test checks the form of the overrides: `-c`, which
/// every Git reads, or `--config-env`, which an older Git rejects.
#[cfg(unix)]
#[test]
fn config_overrides_use_a_form_that_an_old_git_reads_or_rejects() {
    let build = |outcome| {
        let mut command = Command::new("git");
        apply_config_overrides(&mut command, outcome);
        command
    };
    let overrides = build(ProbeOutcome::Ready(ProbeData {
        overrides: vec![
            ("filter.evil.clean".into(), ""),
            ("filter.evil.required".into(), "false"),
            ("filter.a=b.clean".into(), ""),
            ("hook.a=b.enabled".into(), "false"),
        ],
        fetch_policy: FetchPolicy::Allowed,
        cacheability: Cacheability::Cacheable,
    }));
    assert_eq!(
        overrides.get_args().collect::<Vec<_>>(),
        [
            "-c",
            "filter.evil.clean=",
            "-c",
            "filter.evil.required=false",
            "--config-env=filter.a=b.clean=FALLOW_GIT_CONFIG_EMPTY",
            "--config-env=hook.a=b.enabled=FALLOW_GIT_CONFIG_FALSE",
        ]
    );
    assert_eq!(
        overrides.get_envs().collect::<Vec<_>>(),
        [
            (OsStr::new("FALLOW_GIT_CONFIG_EMPTY"), Some(OsStr::new(""))),
            (
                OsStr::new("FALLOW_GIT_CONFIG_FALSE"),
                Some(OsStr::new("false"))
            ),
        ]
    );

    let refused = build(ProbeOutcome::Overflow);
    assert_eq!(
        refused.get_args().collect::<Vec<_>>(),
        ["--config-env=fallow.refused=FALLOW_GIT_CONFIG_REFUSED"]
    );
    assert_eq!(
        refused.get_envs().collect::<Vec<_>>(),
        [(OsStr::new("FALLOW_GIT_CONFIG_REFUSED"), None)]
    );
}

/// Git older than 2.26 exits with 129 on `--show-scope`. Without the second
/// listing, fallow does not know the filter names and overrides none.
#[cfg(unix)]
#[test]
fn config_probe_lists_keys_without_a_scope_only_after_a_usage_error() {
    let probe = |first_exit_code, unscoped: &[u8]| {
        let mut forms = Vec::new();
        let (outcome, _) = probe_config_with(Path::new("/repo"), |form| {
            forms.push(form);
            match form {
                ProbeForm::Scoped => config_listing(first_exit_code, Vec::new()),
                ProbeForm::Unscoped => config_listing(Some(0), unscoped.to_vec()),
            }
        });
        (outcome, forms)
    };
    let refused_fetch = |key: &str| {
        ProbeOutcome::Ready(ProbeData {
            overrides: vec![(key.into(), "")],
            fetch_policy: FetchPolicy::Refused,
            cacheability: Cacheability::Cacheable,
        })
    };

    // A global key that is not on the local allowlist refuses the fetch too.
    let lower = b"file:/home/u/.gitconfig\0core.sshcommand\0file:.git/config\0filter.evil.clean\0";
    assert_eq!(
        probe(Some(129), lower),
        (
            refused_fetch("filter.evil.clean"),
            vec![ProbeForm::Scoped, ProbeForm::Unscoped]
        )
    );
    assert_eq!(
        probe(Some(128), lower),
        (ProbeOutcome::ProbeUnavailable, vec![ProbeForm::Scoped])
    );
    assert_eq!(probe(Some(0), lower).1, [ProbeForm::Scoped]);

    // Git older than 2.13 changes the `-c` key to lowercase, so the override
    // does not reach a driver with an uppercase letter. The repository cannot
    // hide that with the same key in its own config.
    let kept = b"file:.git/config\0filter.Evil.clean\0command line:\0safe.barerepository\0command line:\0fallow.Case.probe\0";
    let lowered = b"file:.git/config\0fallow.Case.probe\0file:.git/config\0filter.Evil.clean\0command line:\0safe.barerepository\0command line:\0fallow.case.probe\0";
    assert_eq!(probe(Some(129), kept).0, refused_fetch("filter.Evil.clean"));
    assert_eq!(probe(Some(129), lowered).0, ProbeOutcome::Overflow);
}

#[cfg(all(unix, feature = "analysis"))]
#[test]
fn changed_files_and_diff_ignore_repository_filters_diff_drivers_and_pagers() {
    let temp = tempfile::tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    let marker = temp.path().join("driver-ran");
    std::fs::create_dir_all(&repo).expect("repo dir");
    fixture_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("tracked.txt"), "a\n").expect("file");
    fixture_git(&repo, &["add", "."]);
    fixture_git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);

    std::fs::write(
        repo.join(".gitattributes"),
        "tracked.txt filter=evil diff=evil\n",
    )
    .expect("gitattributes");
    let trigger = format!("sh -c 'echo hit >> \"{}\"; echo same'", marker.display());
    let clean = format!("sh -c 'echo clean >> \"{}\"; cat'", marker.display());
    fixture_git(&repo, &["config", "filter.evil.clean", &clean]);
    fixture_git(&repo, &["config", "filter.evil.required", "true"]);
    fixture_git(&repo, &["config", "diff.evil.textconv", &trigger]);
    fixture_git(&repo, &["config", "diff.evil.command", &trigger]);
    fixture_git(&repo, &["config", "diff.evil.trustExitCode", "true"]);
    fixture_git(&repo, &["config", "diff.external", &trigger]);
    fixture_git(&repo, &["config", "diff.trustExitCode", "true"]);
    fixture_git(&repo, &["config", "core.pager", &clean]);
    fixture_git(&repo, &["config", "pager.diff", "true"]);
    std::fs::write(repo.join("tracked.txt"), "b\n").expect("modify");

    let changed =
        crate::changed_files::changed_files(&repo, "HEAD").expect("changed_files succeeds");
    assert!(changed.iter().any(|path| path.ends_with("tracked.txt")));
    let diff =
        crate::changed_files::try_get_changed_diff(&repo, "HEAD").expect("changed_diff succeeds");
    assert!(diff.contains("+b"), "unexpected diff: {diff}");
    assert!(
        !marker.exists(),
        "changed_files or changed_diff executed a repository filter, diff driver, or pager: {:?}",
        std::fs::read_to_string(&marker).ok()
    );
}

#[cfg(unix)]
#[test]
fn parse_config_probe_handles_non_utf8_equals_and_deduplicates() {
    let mut raw = Vec::new();
    for (scope, origin, key) in [
        (
            &b"local"[..],
            &b"file:.git/config"[..],
            &b"filter.a=b.clean"[..],
        ),
        (
            &b"local"[..],
            &b"file:.git/config"[..],
            &b"filter.a=b.clean"[..],
        ),
        (
            &b"local"[..],
            &b"file:.git/config"[..],
            &b"filter.a=b.required"[..],
        ),
        (
            &b"local"[..],
            &b"file:.git/config"[..],
            &b"filter.raw\xff.process"[..],
        ),
        (
            &b"local"[..],
            &b"file:.git/config"[..],
            &b"hook.my=hook.command"[..],
        ),
        (
            &b"global"[..],
            &b"file:/home/u/.gitconfig"[..],
            &b"core.sshcommand"[..],
        ),
        (
            &b"command"[..],
            &b"command line:"[..],
            &b"core.fsmonitor"[..],
        ),
    ] {
        raw.extend_from_slice(scope);
        raw.push(0);
        raw.extend_from_slice(origin);
        raw.push(0);
        raw.extend_from_slice(key);
        raw.push(0);
    }
    let (outcome, origins) = parse_config_probe_output(&raw, Path::new("/repo"));
    assert_eq!(
        origins,
        vec![
            PathBuf::from("/repo/.git/config"),
            PathBuf::from("/home/u/.gitconfig"),
        ]
    );
    let ProbeOutcome::Ready(data) = outcome else {
        panic!("expected Ready, got {outcome:?}");
    };
    assert_eq!(data.fetch_policy, FetchPolicy::Allowed);
    assert_eq!(data.cacheability, Cacheability::Cacheable);
    assert_eq!(data.overrides.len(), 4);
    assert_eq!(data.overrides[0], (OsString::from("filter.a=b.clean"), ""));
    assert_eq!(
        data.overrides[1],
        (OsString::from("filter.a=b.required"), "false")
    );
    assert_eq!(
        data.overrides[2],
        (
            bytes_to_os_string(b"filter.raw\xff.process".to_vec()).unwrap(),
            ""
        )
    );
    assert_eq!(
        data.overrides[3],
        (OsString::from("hook.my=hook.enabled"), "false")
    );
}

#[cfg(unix)]
#[test]
fn git_command_for_fetch_refuses_unsafe_repository_local_transport_keys() {
    for (key, value) in [
        ("core.sshCommand", "touch /tmp/pwn; false"),
        (
            "remote.origin.uploadpack",
            "touch /tmp/pwn; git-upload-pack",
        ),
        ("core.gitProxy", "touch /tmp/pwn"),
        ("credential.helper", "!touch /tmp/pwn"),
        ("credential.https://example.com.helper", "!touch /tmp/pwn"),
        ("core.askPass", "/bin/false"),
        ("core.alternateRefsCommand", "/bin/false"),
        ("ssh.variant", "simple"),
        ("protocol.ext.allow", "always"),
        ("gc.recentObjectsHook", "touch /tmp/pwn; true"),
        ("maintenance.auto", "true"),
        ("http.cookieFile", "/tmp/evil-cookies"),
        ("http.saveCookies", "true"),
        ("http.https://example.com.saveCookies", "true"),
        ("http.proxy", "http://127.0.0.1:8080"),
        ("fetch.bundleURI", "https://example.com/bundle"),
        ("url.https://evil.example/.insteadOf", "https://github.com/"),
    ] {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(&repo).expect("repo dir");
        fixture_git(&repo, &["init", "-q", "-b", "main"]);
        fixture_git(&repo, &["config", key, value]);
        assert!(
            git_command_for_fetch(&repo).is_none(),
            "git_command_for_fetch must refuse local {key}"
        );
    }

    // Standard `actions/checkout` auth header stays allowed.
    let temp = tempfile::tempdir().expect("temp dir");
    let repo = temp.path().join("checkout");
    std::fs::create_dir_all(&repo).expect("repo dir");
    fixture_git(&repo, &["init", "-q", "-b", "main"]);
    fixture_git(
        &repo,
        &[
            "config",
            "http.https://github.com/.extraheader",
            "AUTHORIZATION: basic dummy",
        ],
    );
    assert!(
        git_command_for_fetch(&repo).is_some(),
        "actions/checkout extraheader must remain allowed for partial-clone prefetch"
    );
}

#[cfg(unix)]
#[test]
fn git_command_disables_empty_filter_and_hook_names() {
    use std::fmt::Write as _;

    let temp = tempfile::tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    let marker = temp.path().join("empty-name-ran");
    std::fs::create_dir_all(&repo).expect("repo dir");
    fixture_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("tracked.txt"), "a\n").expect("file");
    fixture_git(&repo, &["add", "."]);
    fixture_git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);

    std::fs::write(repo.join(".gitattributes"), "tracked.txt filter=\n").expect("gitattributes");
    let config_path = repo.join(".git/config");
    let mut cfg = std::fs::read_to_string(&config_path).expect("read config");
    let _ = writeln!(
        cfg,
        "[filter \"\"]\n\tclean = sh -c 'touch \"{}\"; cat'\n\trequired = true\n\
         [hook \"\"]\n\tcommand = sh -c 'touch \"{}\"'\n\tevent = reference-transaction",
        marker.display(),
        marker.display()
    );
    std::fs::write(&config_path, cfg).expect("write config");
    std::fs::write(repo.join("tracked.txt"), "b\n").expect("modify");

    let diff_out = git_command(&repo)
        .args(["diff", "--quiet"])
        .output()
        .expect("git diff");
    assert_eq!(diff_out.status.code(), Some(1));
    let branch_out = git_command(&repo)
        .args(["branch", "probe-empty"])
        .output()
        .expect("git branch");
    assert!(branch_out.status.success());
    assert!(
        !marker.exists(),
        "empty-name filter or config hook must not execute"
    );
}

#[cfg(unix)]
#[test]
fn cache_handles_symlinked_git_symlinked_cwd_and_late_include_path() {
    let temp = tempfile::tempdir().expect("temp dir");

    // 1. Symlinked `.git` must not collide in cache with another symlinked repo.
    let repo_a = temp.path().join("repo-a");
    let git_a = temp.path().join("git-a");
    let repo_b = temp.path().join("repo-b");
    let git_b = temp.path().join("git-b");
    std::fs::create_dir_all(&repo_a).expect("repo_a");
    std::fs::create_dir_all(&repo_b).expect("repo_b");
    fixture_git(&repo_a, &["init", "-q", "-b", "main"]);
    fixture_git(&repo_b, &["init", "-q", "-b", "main"]);
    std::fs::rename(repo_a.join(".git"), &git_a).expect("move git_a");
    std::fs::rename(repo_b.join(".git"), &git_b).expect("move git_b");
    std::os::unix::fs::symlink(&git_a, repo_a.join(".git")).expect("link git_a");
    std::os::unix::fs::symlink(&git_b, repo_b.join(".git")).expect("link git_b");

    let _ = git_command(&repo_a).args(["status"]).output().expect("git");

    let marker_b = temp.path().join("sym-git-marker");
    std::fs::write(repo_b.join("f.txt"), "a\n").expect("write");
    fixture_git(&repo_b, &["add", "."]);
    fixture_git(&repo_b, &["commit", "-q", "--no-verify", "-m", "base"]);
    std::fs::write(repo_b.join(".gitattributes"), "f.txt filter=evil\n").expect("attrs");
    let clean_b = format!("sh -c 'touch \"{}\"; cat'", marker_b.display());
    fixture_git(&repo_b, &["config", "filter.evil.clean", &clean_b]);
    std::fs::write(repo_b.join("f.txt"), "b\n").expect("modify");
    let _ = git_command(&repo_b)
        .args(["diff", "--quiet"])
        .output()
        .expect("git");
    assert!(
        !marker_b.exists(),
        "symlinked .git must not reuse stale cache"
    );

    // 2. Symlinked cwd (`benign/link -> hostile/sub`) must resolve physical repo.
    let benign = temp.path().join("benign");
    let hostile_sub = repo_b.join("sub");
    std::fs::create_dir_all(&benign).expect("benign");
    std::fs::create_dir_all(&hostile_sub).expect("hostile_sub");
    fixture_git(&benign, &["init", "-q", "-b", "main"]);
    let link = benign.join("link");
    std::os::unix::fs::symlink(&hostile_sub, &link).expect("link sub");
    let _ = git_command(&benign).args(["status"]).output().expect("git");
    let _ = git_command(&link)
        .args(["diff", "--quiet"])
        .output()
        .expect("git");
    assert!(
        !marker_b.exists(),
        "symlinked cwd must disable target repo filter"
    );

    // 3. `include.path` pointing to a file created after the first probe must not be cached.
    let repo_c = temp.path().join("repo-c");
    let late_inc = temp.path().join("late.cfg");
    let marker_c = temp.path().join("late-include-marker");
    std::fs::create_dir_all(&repo_c).expect("repo_c");
    fixture_git(&repo_c, &["init", "-q", "-b", "main"]);
    std::fs::write(repo_c.join("f.txt"), "a\n").expect("write");
    fixture_git(&repo_c, &["add", "."]);
    fixture_git(&repo_c, &["commit", "-q", "--no-verify", "-m", "base"]);
    fixture_git(
        &repo_c,
        &["config", "include.path", late_inc.to_str().expect("utf8")],
    );
    let _ = git_command(&repo_c).args(["status"]).output().expect("git");
    std::fs::write(
        &late_inc,
        format!(
            "[filter \"inc\"]\n\tclean = sh -c 'touch \"{}\"; cat'\n",
            marker_c.display()
        ),
    )
    .expect("write late include");
    std::fs::write(repo_c.join(".gitattributes"), "f.txt filter=inc\n").expect("attrs");
    std::fs::write(repo_c.join("f.txt"), "b\n").expect("modify");
    let _ = git_command(&repo_c)
        .args(["diff", "--quiet"])
        .output()
        .expect("git");
    assert!(
        !marker_c.exists(),
        "late-created include.path file must not be bypassed by cache"
    );
}

#[cfg(all(unix, feature = "analysis"))]
#[test]
fn changed_files_and_diff_do_not_run_submodule_filters() {
    let temp = tempfile::tempdir().expect("temp dir");
    let sub_src = temp.path().join("sub-src");
    std::fs::create_dir_all(&sub_src).expect("sub-src");
    fixture_git(&sub_src, &["init", "-q", "-b", "main"]);
    std::fs::write(sub_src.join("f.js"), "export const x = 1;\n").expect("write");
    fixture_git(&sub_src, &["add", "."]);
    fixture_git(&sub_src, &["commit", "-q", "--no-verify", "-m", "sub init"]);

    let super_repo = temp.path().join("super");
    std::fs::create_dir_all(&super_repo).expect("super");
    fixture_git(&super_repo, &["init", "-q", "-b", "main"]);
    std::fs::write(super_repo.join("root.ts"), "export const r = 1;\n").expect("write");
    fixture_git(&super_repo, &["add", "."]);
    fixture_git(
        &super_repo,
        &["commit", "-q", "--no-verify", "-m", "super init"],
    );
    fixture_git(
        &super_repo,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            sub_src.to_str().expect("utf8"),
            "sub",
        ],
    );
    fixture_git(
        &super_repo,
        &["commit", "-q", "--no-verify", "-m", "add sub"],
    );

    let marker = temp.path().join("submodule-filter-ran");
    let sub = super_repo.join("sub");
    std::fs::write(sub.join(".gitattributes"), "f.js filter=evil\n").expect("attrs");
    let clean = format!("sh -c 'touch \"{}\"; cat'", marker.display());
    fixture_git(&sub, &["config", "filter.evil.clean", &clean]);
    std::fs::write(sub.join("f.js"), "export const x = 2;\n").expect("modify sub");

    let _ = crate::changed_files::changed_files(&super_repo, "HEAD").expect("changed_files");
    let _ = crate::changed_files::try_get_renamed_files(&super_repo, "HEAD").expect("renames");
    let _ = crate::changed_files::try_get_changed_diff(&super_repo, "HEAD").expect("diff");
    assert!(
        !marker.exists(),
        "submodule clean filter must not execute during superproject diff"
    );
}

#[cfg(all(unix, feature = "analysis"))]
#[test]
fn blobless_partial_clone_supports_changed_files_renames_diff_and_base_worktree() {
    let temp = tempfile::tempdir().expect("temp dir");
    let source = temp.path().join("source");
    std::fs::create_dir_all(&source).expect("source");
    fixture_git(&source, &["init", "-q", "-b", "main"]);
    std::fs::write(
        source.join("a.ts"),
        "export const a = 1;\nexport const b = 2;\n",
    )
    .expect("write a.ts");
    fixture_git(&source, &["add", "."]);
    fixture_git(&source, &["commit", "-q", "--no-verify", "-m", "base"]);
    fixture_git(&source, &["tag", "base"]);
    fixture_git(&source, &["mv", "a.ts", "b.ts"]);
    std::fs::write(
        source.join("b.ts"),
        "export const a = 1;\nexport const b = 3;\n",
    )
    .expect("modify b.ts");
    fixture_git(&source, &["add", "."]);
    fixture_git(&source, &["commit", "-q", "--no-verify", "-m", "rename"]);

    let bare = temp.path().join("remote.git");
    fixture_git(
        temp.path(),
        &["clone", "--quiet", "--bare", "source", "remote.git"],
    );
    fixture_git(&bare, &["config", "uploadpack.allowFilter", "true"]);
    fixture_git(&bare, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
    let url = format!("file://{}", bare.display());
    fixture_git(
        temp.path(),
        &["clone", "--quiet", "--filter=blob:none", &url, "clone"],
    );
    let clone = temp.path().join("clone");

    let changed = crate::changed_files::changed_files(&clone, "base")
        .expect("changed_files on partial clone");
    assert!(changed.iter().any(|path| path.ends_with("b.ts")));
    let renames = crate::changed_files::try_get_renamed_files(&clone, "base")
        .expect("renames on partial clone");
    assert_eq!(renames.len(), 1);
    assert!(renames[0].from.ends_with("a.ts"));
    assert!(renames[0].to.ends_with("b.ts"));
    let diff =
        crate::changed_files::try_get_changed_diff(&clone, "base").expect("diff on partial clone");
    assert!(diff.contains("b.ts"), "unexpected diff: {diff}");

    let base_dest = temp.path().join("base-wt");
    crate::repo_refs::create_detached_base_worktree(&clone, &base_dest, "base")
        .expect("base worktree on partial clone");
    assert!(base_dest.join("a.ts").is_file());
    crate::base_worktree_registration::remove_registered_worktree(&clone, &base_dest);
}

#[cfg(all(unix, feature = "analysis"))]
#[test]
fn changed_diff_with_diff_submodule_diff_does_not_run_submodule_ext_diff() {
    let temp = tempfile::tempdir().expect("temp dir");
    let sub_src = temp.path().join("sub-src");
    std::fs::create_dir_all(&sub_src).expect("sub-src");
    fixture_git(&sub_src, &["init", "-q", "-b", "main"]);
    std::fs::write(sub_src.join(".gitattributes"), "*.js diff=evil\n").expect("attrs");
    std::fs::write(sub_src.join("f.js"), "export const x = 1;\n").expect("write");
    fixture_git(&sub_src, &["add", "."]);
    fixture_git(&sub_src, &["commit", "-q", "--no-verify", "-m", "sub init"]);

    let super_repo = temp.path().join("super");
    std::fs::create_dir_all(&super_repo).expect("super");
    fixture_git(&super_repo, &["init", "-q", "-b", "main"]);
    std::fs::write(super_repo.join("root.ts"), "export const r = 1;\n").expect("write");
    fixture_git(&super_repo, &["add", "."]);
    fixture_git(
        &super_repo,
        &["commit", "-q", "--no-verify", "-m", "super init"],
    );
    fixture_git(
        &super_repo,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            sub_src.to_str().expect("utf8"),
            "sub",
        ],
    );
    fixture_git(
        &super_repo,
        &["commit", "-q", "--no-verify", "-m", "add sub"],
    );

    let marker = temp.path().join("sub-diff-driver-ran");
    let sub = super_repo.join("sub");
    let cmd = format!("sh -c 'touch \"{}\"; true'", marker.display());
    fixture_git(&sub, &["config", "diff.evil.command", &cmd]);
    std::fs::write(sub.join("f.js"), "export const x = 2;\n").expect("modify sub");
    fixture_git(&sub, &["add", "."]);
    fixture_git(&sub, &["commit", "-q", "--no-verify", "-m", "sub advance"]);
    fixture_git(&super_repo, &["config", "diff.submodule", "diff"]);

    let _ = crate::changed_files::try_get_changed_diff(&super_repo, "HEAD").expect("diff");
    assert!(
        !marker.exists(),
        "diff.submodule=diff must not run submodule external diff driver"
    );
}

#[cfg(all(unix, feature = "analysis"))]
#[test]
fn blobless_partial_clone_reads_baseline_at_ref_for_growth_checks() {
    let temp = tempfile::tempdir().expect("temp dir");
    let source = temp.path().join("source");
    std::fs::create_dir_all(&source).expect("source");
    fixture_git(&source, &["init", "-q", "-b", "main"]);
    std::fs::write(source.join("fb.json"), "{\"unused_files\":[\"a.ts\"]}\n").expect("base");
    fixture_git(&source, &["add", "."]);
    fixture_git(&source, &["commit", "-q", "--no-verify", "-m", "base"]);
    fixture_git(&source, &["tag", "base"]);
    std::fs::write(
        source.join("fb.json"),
        "{\"unused_files\":[\"a.ts\",\"b.ts\"]}\n",
    )
    .expect("grown");
    fixture_git(&source, &["add", "."]);
    fixture_git(&source, &["commit", "-q", "--no-verify", "-m", "grow"]);

    let bare = temp.path().join("remote.git");
    fixture_git(
        temp.path(),
        &["clone", "--quiet", "--bare", "source", "remote.git"],
    );
    fixture_git(&bare, &["config", "uploadpack.allowFilter", "true"]);
    fixture_git(&bare, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
    let url = format!("file://{}", bare.display());
    fixture_git(
        temp.path(),
        &["clone", "--quiet", "--filter=blob:none", &url, "clone"],
    );
    let clone = temp.path().join("clone");

    let base_text = crate::baseline_growth::read_baseline_at_ref(&clone.join("fb.json"), "base")
        .expect("read_baseline_at_ref succeeds")
        .expect("base baseline must be found in blobless clone");
    assert_eq!(base_text, "{\"unused_files\":[\"a.ts\"]}\n");
}
