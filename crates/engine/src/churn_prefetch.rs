//! One batched fetch of the blobs that a churn walk reads in a partial
//! clone.
//!
//! A partial clone (`git clone --filter=blob:none`) has no file contents of
//! old commits. `git log --numstat` needs them, so git fetches the missing
//! blobs of each commit in a separate request to the promisor remote. A
//! window of a hundred commits then costs a hundred network round trips.
//! [`prefetch_window_blobs`] fetches all of them in one request, as git
//! itself does for one lazy fetch.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use rustc_hash::FxHashSet;

/// Git writes this mode for a submodule entry. Its id names a commit of
/// another repository, which the promisor remote does not hold.
const SUBMODULE_MODE: &str = "160000";

/// True when `pack_dir` holds a promisor pack. Git writes a `.promisor`
/// file next to each pack that it fetches from a promisor remote, so only a
/// partial clone has one.
pub fn has_promisor_pack(pack_dir: &Path) -> bool {
    std::fs::read_dir(pack_dir).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|ext| ext == "promisor")
        })
    })
}

/// True when the repository at `root` has a promisor pack file.
pub fn repo_has_promisor_pack(root: &Path) -> bool {
    crate::git_process::repo_common_dir(root)
        .is_some_and(|common_dir| has_promisor_pack(&common_dir.join("objects").join("pack")))
}

/// Fetch the missing blobs listed in `raw` (`git log --raw` or `git diff --raw`
/// output) in one request to the promisor remote. Returns `true` when objects
/// were fetched successfully. Lazy per-commit fetches remain disabled when
/// prefetch fails or is refused.
pub fn prefetch_raw_diff_blobs(root: &Path, raw: &[u8]) -> bool {
    let ids = diff_blob_ids(raw);
    prefetch_missing_blobs(root, &ids)
}

/// Fetch the missing blobs listed in `raw` (`git log --raw` output) in one
/// request to the promisor remote. Lazy per-commit fetches remain disabled
/// when prefetch fails or is refused.
pub(super) fn prefetch_window_blobs(root: &Path, raw: &[u8]) {
    let _ = prefetch_raw_diff_blobs(root, raw);
}

/// Fetch any object ids in `ids` that are missing from the local object store
/// in one request to the promisor remote. Returns `true` when the fetch
/// succeeded. Returns `false` when nothing is missing, when no promisor remote
/// is configured, when repository-local config sets an unsafe transport
/// command, or when `git fetch` fails.
pub fn prefetch_missing_blobs(root: &Path, ids: &[String]) -> bool {
    if ids.is_empty() {
        return false;
    }
    let Some(missing) =
        missing_objects(root, ids).or_else(|| missing_objects_by_presence(root, ids))
    else {
        return false;
    };
    if missing.is_empty() {
        return false;
    }
    let Some(remote) = promisor_remote(root) else {
        return false;
    };
    let Some(mut command) = crate::git_process::git_command_for_fetch(root) else {
        tracing::warn!(
            "partial-clone blob prefetch refused due to unsafe repository-local transport config"
        );
        return false;
    };
    command
        .args([
            "-c",
            "fetch.negotiationAlgorithm=noop",
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--recurse-submodules=no",
            "--no-auto-maintenance",
            "--filter=blob:none",
            "--stdin",
            "--",
        ])
        .arg(remote)
        .current_dir(root);
    match run_with_stdin(&mut command, &missing) {
        Some(output) if output.status.success() => true,
        Some(output) => {
            tracing::warn!(
                "partial-clone blob prefetch failed while lazy fetching is disabled: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            false
        }
        None => false,
    }
}

/// The old and new blob ids of each change in `git log --raw` output. A raw
/// line is `:<old mode> <new mode> <old id> <new id> <status>\t<path>`.
/// The zero id of an added or deleted file and submodule commits are left
/// out.
fn diff_blob_ids(raw: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(raw);
    let mut ids = FxHashSet::default();
    for line in text.lines() {
        let Some(fields) = line.strip_prefix(':') else {
            continue;
        };
        let fields = fields.split('\t').next().unwrap_or_default();
        let mut parts = fields.split(' ');
        let (Some(old_mode), Some(new_mode), Some(old_id), Some(new_id)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        for (mode, id) in [(old_mode, old_id), (new_mode, new_id)] {
            if mode != SUBMODULE_MODE && is_object_id(id) {
                ids.insert(id.to_owned());
            }
        }
    }
    let mut ids: Vec<String> = ids.into_iter().collect();
    ids.sort_unstable();
    ids
}

/// True for a full hexadecimal object id that is not the zero id.
fn is_object_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64)
        && id.bytes().all(|byte| byte.is_ascii_hexdigit())
        && id.bytes().any(|byte| byte != b'0')
}

/// The ids in `ids` that the object store does not hold. `--missing=print`
/// makes git report a missing object instead of a fetch of it. Returns
/// `None` when git fails. Git 2.44 and older fail with "bad object" when
/// one of `ids` is missing.
fn missing_objects(root: &Path, ids: &[String]) -> Option<Vec<String>> {
    let mut command = crate::git_env::git_command(root);
    command
        .args([
            "rev-list",
            "--objects",
            "--no-walk",
            "--missing=print",
            "--stdin",
        ])
        .current_dir(root);
    let output = run_with_stdin(&mut command, ids)?;
    if !output.status.success() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.strip_prefix('?'))
            .map(str::to_owned)
            .collect(),
    )
}

/// Number of ids in one `rev-parse` command line. The arguments of a full
/// batch stay below the 32767 characters that Windows allows.
const PRESENCE_BATCH: usize = 256;

/// The ids in `ids` that the object store does not hold, for a Git that
/// fails in [`missing_objects`]. `rev-parse --disambiguate=<id>` prints a
/// full id only when the object store holds it, and it does not fetch from
/// the promisor remote. A blob of a local commit that is not on the remote
/// is present, so the fetch does not ask the remote for it.
fn missing_objects_by_presence(root: &Path, ids: &[String]) -> Option<Vec<String>> {
    let mut present = FxHashSet::default();
    for batch in ids.chunks(PRESENCE_BATCH) {
        let mut command = crate::git_env::git_command(root);
        command
            .arg("rev-parse")
            .args(batch.iter().map(|id| format!("--disambiguate={id}")))
            .current_dir(root);
        let output = command.output().ok()?;
        if !output.status.success() {
            return None;
        }
        present.extend(
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(str::to_owned),
        );
    }
    Some(
        ids.iter()
            .filter(|id| !present.contains(*id))
            .cloned()
            .collect(),
    )
}

/// The name of the promisor remote of a partial clone. A clone names it
/// with `remote.<name>.promisor`, and an older Git also with
/// `extensions.partialClone`.
fn promisor_remote(root: &Path) -> Option<String> {
    let mut command = crate::git_env::git_command(root);
    command
        .args([
            "config",
            "--get-regexp",
            r"^(remote\..+\.promisor|extensions\.partialclone)$",
        ])
        .current_dir(root);
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    promisor_remote_from_config(&String::from_utf8_lossy(&output.stdout))
}

/// The promisor remote in `git config --get-regexp` output, where each line
/// is a lowercase key, a space and the value.
fn promisor_remote_from_config(config: &str) -> Option<String> {
    config.lines().find_map(|line| {
        let (key, value) = line.split_once(' ')?;
        let value = value.trim();
        if key == "extensions.partialclone" {
            return (!value.is_empty()).then(|| value.to_owned());
        }
        let name = key.strip_prefix("remote.")?.strip_suffix(".promisor")?;
        is_true(value).then(|| name.to_owned())
    })
}

/// True for a Git boolean value that means true.
fn is_true(value: &str) -> bool {
    ["true", "yes", "on", "1"]
        .iter()
        .any(|word| value.eq_ignore_ascii_case(word))
}

/// Run `command` with one line on stdin for each of `lines`. The child is
/// in the signal registry, so an interrupt of the run stops it.
fn run_with_stdin(command: &mut Command, lines: &[String]) -> Option<std::process::Output> {
    let mut input = lines.join("\n");
    input.push('\n');
    run_with_input(command, input.as_bytes())
}

/// Feed revision or object ids to Git without exceeding the argument limit.
pub(super) fn run_with_input(command: &mut Command, input: &[u8]) -> Option<std::process::Output> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match fallow_process::ScopedChild::spawn(command) {
        Ok(child) => child,
        Err(e) => {
            tracing::warn!("churn: failed to run git: {e}");
            return None;
        }
    };
    let stdin = child.take_stdin()?;
    // Git can write output before it reads all input, so a separate thread
    // writes stdin while this thread drains the output pipes.
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || {
            let mut stdin = stdin;
            stdin.write_all(input)
        });
        let output = child.wait_with_output().ok()?;
        let written = writer.join().ok()?;
        // When Git exits with an error before reading all stdin, keep its
        // status and stderr instead of discarding them on a broken pipe.
        if let Err(e) = written
            && output.status.success()
        {
            tracing::warn!("churn: failed to write git stdin: {e}");
            return None;
        }
        Some(output)
    })
}

#[cfg(test)]
mod tests {
    use super::{diff_blob_ids, promisor_remote_from_config};

    #[cfg(unix)]
    fn git(cwd: &std::path::Path, args: &[&str]) -> String {
        let output = crate::git_fixture::fixture_git_command(cwd)
            .args(args)
            .current_dir(cwd)
            .output()
            .expect("run git");
        assert!(output.status.success(), "git {args:?} failed");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    // The `file://` URL of a Windows path is not a plain prefix, and a clone
    // from a plain path ignores `--filter`.
    #[test]
    #[cfg(unix)]
    fn presence_lookup_keeps_local_blobs_out_of_the_missing_ids() {
        let dir = tempfile::tempdir().expect("create folder");
        let source = dir.path().join("source");
        std::fs::create_dir(&source).expect("create source");
        git(&source, &["init", "--quiet"]);
        std::fs::write(source.join("a.ts"), "export const a = 1;\n").expect("write a.ts");
        git(&source, &["add", "."]);
        git(
            &source,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "--quiet",
                "-m",
                "one",
            ],
        );
        let remote_blob = git(&source, &["rev-parse", "HEAD:a.ts"]);
        git(&source, &["config", "uploadpack.allowFilter", "true"]);
        let url = format!("file://{}", source.display());
        git(
            dir.path(),
            &[
                "clone",
                "--quiet",
                "--no-checkout",
                "--filter=blob:none",
                &url,
                "clone",
            ],
        );
        let clone = dir.path().join("clone");
        std::fs::write(clone.join("local.ts"), "export const local = 1;\n").expect("write");
        let local_blob = git(&clone, &["hash-object", "-w", "local.ts"]);
        let ids = vec![local_blob, remote_blob.clone()];

        assert_eq!(
            super::missing_objects_by_presence(&clone, &ids),
            Some(vec![remote_blob])
        );
    }

    #[test]
    fn config_lines_name_the_promisor_remote() {
        assert_eq!(
            promisor_remote_from_config("remote.origin.promisor true\n").as_deref(),
            Some("origin")
        );
        assert_eq!(
            promisor_remote_from_config(
                "remote.mirror.promisor false\nremote.up.stream.promisor true\n"
            )
            .as_deref(),
            Some("up.stream")
        );
        assert_eq!(
            promisor_remote_from_config("extensions.partialclone origin\n").as_deref(),
            Some("origin")
        );
        assert_eq!(
            promisor_remote_from_config("remote.origin.promisor false\n"),
            None
        );
    }

    #[test]
    fn raw_lines_give_the_changed_blob_ids_without_zero_and_submodule_ids() {
        let old = "1".repeat(40);
        let new = "2".repeat(40);
        let zero = "0".repeat(40);
        let module = "3".repeat(40);
        let raw = format!(
            ":100644 100644 {old} {new} M\tsrc/a.ts\n\
             :000000 100644 {zero} {new} A\tsrc/b.ts\n\
             :160000 160000 {module} {module} M\tvendor/lib\n\
             :100644 100644 short {new} M\tsrc/c.ts\n"
        );
        assert_eq!(diff_blob_ids(raw.as_bytes()), vec![old, new]);
    }

    #[test]
    fn run_with_input_keeps_failed_git_output_on_broken_pipe() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut command = crate::git_env::git_command(dir.path());
        command.arg("--no-such-option");
        let input = vec![b'a'; 256 * 1024];

        let output = super::run_with_input(&mut command, &input)
            .expect("failed git output must be preserved after broken pipe");
        assert!(!output.status.success());
        assert!(!output.stderr.is_empty());
    }
}
