//! The drain of the telemetry spool: upload the spooled events and keep
//! the rest.

use std::path::{Path, PathBuf};

use super::{
    SPOOL_LOCK_NAME, SPOOL_MAX_EVENTS, SpoolLock, parse_spool_line, resolve_install_id_for_send,
    rewrite_spool,
};

#[cfg(feature = "network")]
use super::{INSTALL_HEADER, PARENT_RUN_HEADER};
#[cfg(feature = "network")]
use crate::api::{SendCompactJson, api_url, try_api_agent_with_timeout, without_redirects};

#[cfg(feature = "network")]
const CONNECT_TIMEOUT_SECS: u64 = 1;
#[cfg(feature = "network")]
const TOTAL_TIMEOUT_SECS: u64 = 1;
#[cfg(feature = "network")]
const TELEMETRY_PATH: &str = "/v1/telemetry/events";

#[cfg(not(feature = "network"))]
pub(super) fn post_telemetry_payload(
    _: &serde_json::Value,
    _: Option<&str>,
    _: Option<&str>,
) -> Result<(), String> {
    Err("Telemetry upload requires the network feature.".to_owned())
}

/// POST one already-serialized telemetry payload to the events endpoint.
#[cfg(feature = "network")]
pub(super) fn post_telemetry_payload(
    payload: &serde_json::Value,
    parent_run: Option<&str>,
    install_id: Option<&str>,
) -> Result<(), String> {
    let agent = try_api_agent_with_timeout(CONNECT_TIMEOUT_SECS, TOTAL_TIMEOUT_SECS)
        .map_err(|err| err.to_string())?;
    let url = api_url(TELEMETRY_PATH);
    let request = without_redirects(agent.post(&url));
    let request = if let Some(parent_run) = parent_run {
        request.header(PARENT_RUN_HEADER, parent_run)
    } else {
        request
    };
    let request = if let Some(install_id) = install_id {
        request.header(INSTALL_HEADER, install_id)
    } else {
        request
    };
    let response = request.send_compact_json(payload);
    let status = response.map_err(|err| err.to_string())?.status();
    status
        .is_success()
        .then_some(())
        .ok_or_else(|| format!("telemetry endpoint returned {status}"))
}

/// Spawn the background spool drain thread under [`crate::signal::BackgroundTlsGuard`].
pub(super) fn spawn_background_drain(spool: PathBuf) {
    if crate::signal::background_exiting() {
        return;
    }
    let tls_guard = crate::signal::BackgroundTlsGuard::enter();
    std::thread::spawn(move || {
        let _tls_guard = tls_guard;
        let install_id = resolve_install_id_for_send();
        drain_spool_file(&spool, install_id.as_deref(), post_telemetry_payload);
    });
}

/// POST spooled events oldest-first and drop each delivered one in place.
///
/// Generic over the uploader so tests can inject a fake without touching the
/// network, and parameterized on the resolved install grouping token so tests
/// never read the real env/config dir (the live resolution happens at the
/// [`flush_spool_in_background`](super::flush_spool_in_background) spawn site).
/// The flock is held for the whole drain so a concurrent drain or trim cannot
/// rewrite the spool underneath it. The drain stops at the first POST failure
/// (a likely-unreachable endpoint) and keeps the rest.
///
/// The spool is rewritten after each delivered event. Events carry no id, so
/// the server cannot remove a copy: an event that stays in the spool after its
/// upload is sent again by the next run. The thread is abandoned at process
/// exit, so this rewrite cannot wait for the end of the drain. A drain that
/// never completes is bounded by
/// [`trim_spool_if_oversized`](super::trim_spool_if_oversized).
pub(super) fn drain_spool_file<P>(spool: &Path, install_id: Option<&str>, mut post: P)
where
    P: FnMut(&serde_json::Value, Option<&str>, Option<&str>) -> Result<(), String>,
{
    let lock_path = spool.with_file_name(SPOOL_LOCK_NAME);
    let Some(_lock) = SpoolLock::try_acquire(&lock_path) else {
        return;
    };
    let Ok(mut known) = std::fs::read_to_string(spool) else {
        return;
    };
    let mut queue = spool_lines(&known);
    if queue.is_empty() {
        let _ = std::fs::remove_file(spool);
        return;
    }

    for _ in 0..queue.len() {
        if crate::signal::background_exiting() {
            return;
        }
        let Some(line) = queue.first() else {
            return;
        };
        // A corrupt (non-JSON) line cannot be delivered, so it is dropped.
        if let Ok((payload, parent_run)) = parse_spool_line(line)
            && post(&payload, parent_run.as_deref(), install_id).is_err()
        {
            return;
        }
        // Appends take no lock, so another process can add events during an
        // upload. The file only grows while this lock is held, so every byte
        // past the known content is a new event that the rewrite must keep.
        let appended = std::fs::read_to_string(spool)
            .ok()
            .and_then(|now| now.get(known.len()..).map(spool_lines))
            .unwrap_or_default();
        queue.remove(0);
        queue.extend(appended);
        let keep_from = queue.len().saturating_sub(SPOOL_MAX_EVENTS);
        queue.drain(..keep_from);
        let lines: Vec<&str> = queue.iter().map(String::as_str).collect();
        // A failed rewrite leaves the delivered event in the spool. More
        // uploads would only add more events that the next run sends again.
        let Some(written) = rewrite_spool(spool, &lines) else {
            return;
        };
        known = written;
    }
}

fn spool_lines(contents: &str) -> Vec<String> {
    contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_appended_during_the_uploads_is_kept() {
        let dir = tempfile::tempdir().expect("temp dir");
        let spool = dir.path().join(super::super::SPOOL_FILE_NAME);
        std::fs::write(&spool, "{\"old\":1}\n{\"old\":2}\n").expect("seed spool");
        let mut appended = false;
        drain_spool_file(&spool, None, |_value, _parent_run, _install| {
            if !appended {
                appended = true;
                let mut file = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&spool)
                    .expect("open spool");
                std::io::Write::write_all(&mut file, b"{\"new\":1}\n").expect("append");
            }
            Ok(())
        });
        let left = std::fs::read_to_string(&spool).expect("the new event stays");
        assert_eq!(left, "{\"new\":1}\n");
    }

    #[test]
    fn a_delivered_event_leaves_the_spool_before_the_next_upload() {
        let dir = tempfile::tempdir().expect("temp dir");
        let spool = dir.path().join(super::super::SPOOL_FILE_NAME);
        std::fs::write(&spool, "{\"old\":1}\n{\"old\":2}\n").expect("seed spool");
        let mut uploads = 0;
        // The panic stands for a process exit in the middle of the drain.
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drain_spool_file(&spool, None, |_value, _parent_run, _install| {
                uploads += 1;
                assert!(uploads < 2, "the drain stops at the second upload");
                Ok(())
            });
        }));
        assert!(
            stopped.is_err(),
            "the drain did not reach the second upload"
        );
        let left = std::fs::read_to_string(&spool).expect("the second event stays");
        assert_eq!(left, "{\"old\":2}\n");
    }
}
