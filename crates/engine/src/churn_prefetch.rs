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

use super::{LogOutput, run_churn_log};

/// Git writes this mode for a submodule entry. Its id names a commit of
/// another repository, which the promisor remote does not hold.
const SUBMODULE_MODE: &str = "160000";

/// True when `pack_dir` holds a promisor pack. Git writes a `.promisor`
/// file next to each pack that it fetches from a promisor remote, so only a
/// partial clone has one.
pub(super) fn has_promisor_pack(pack_dir: &Path) -> bool {
    std::fs::read_dir(pack_dir).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|ext| ext == "promisor")
        })
    })
}

/// Fetch the missing blobs that the churn walk over `revisions` reads, in
/// one request to the promisor remote. A failure leaves the walk as it was:
/// git then fetches the blobs of each commit when it needs them.
pub(super) fn prefetch_window_blobs(root: &Path, cutoff_secs: Option<u64>, revisions: &str) {
    let Some(raw) = run_churn_log(root, cutoff_secs, revisions, LogOutput::RawBlobIds) else {
        return;
    };
    if !raw.status.success() {
        return;
    }
    let ids = diff_blob_ids(&raw.stdout);
    if ids.is_empty() {
        return;
    }
    // Before Git 2.45, `rev-list --missing=print` stops with "bad object" at
    // a missing start object, so the lookup fails in each partial clone. The
    // fetch then asks for all ids. The remote sends again the blobs that are
    // already present, but it is still one request and not one per commit.
    let missing = missing_objects(root, &ids).unwrap_or(ids);
    if missing.is_empty() {
        return;
    }
    let Some(remote) = promisor_remote(root) else {
        return;
    };
    let mut command = crate::git_env::git_command(root);
    command
        .args([
            "-c",
            "fetch.negotiationAlgorithm=noop",
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--recurse-submodules=no",
            "--filter=blob:none",
            "--stdin",
            "--",
        ])
        .arg(remote)
        .current_dir(root);
    match run_with_stdin(&mut command, &missing) {
        Some(output) if output.status.success() => {}
        Some(output) => tracing::warn!(
            "churn blob prefetch failed, git fetches the blobs of each commit: {}",
            String::from_utf8_lossy(&output.stderr)
        ),
        None => {}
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
/// `None` when git fails, for example on Git 2.44 or older, which does not
/// accept a missing start object.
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
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match fallow_process::ScopedChild::spawn(command) {
        Ok(child) => child,
        Err(e) => {
            tracing::warn!("churn blob prefetch skipped: failed to run git: {e}");
            return None;
        }
    };
    let stdin = child.take_stdin()?;
    // Git can write output before it reads all input, so a separate thread
    // writes stdin while this thread drains the output pipes.
    let writer = std::thread::spawn({
        let mut input = lines.join("\n");
        input.push('\n');
        move || {
            let mut stdin = stdin;
            let _ = stdin.write_all(input.as_bytes());
        }
    });
    let output = child.wait_with_output().ok();
    let _ = writer.join();
    output
}

#[cfg(test)]
mod tests {
    use super::{diff_blob_ids, promisor_remote_from_config};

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
}
