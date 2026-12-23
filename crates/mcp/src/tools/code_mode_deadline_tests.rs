//! Tests of the deadline and the client cancel of an in-process host call.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use super::super::cancellation::AbandonedApiCalls;
use super::code_mode_tools::CodeModeTool;
use super::tests::cancel_soon;
use super::{
    CANCELLED_BY_CLIENT, run_api_tool_with_deadline, run_api_tool_with_deadline_and_runner,
};

const FAR_DEADLINE: Duration = Duration::from_secs(30);

/// A flag that the worker sets when it starts, and a deadline that passes at
/// that moment. A deadline in clock time can pass before the worker starts on a
/// slow machine. When no worker starts, the deadline is `FAR_DEADLINE`.
fn deadline_after_start() -> (Arc<AtomicBool>, impl Fn() -> Option<Duration>) {
    let started = Arc::new(AtomicBool::new(false));
    let has_started = Arc::clone(&started);
    let far = Instant::now() + FAR_DEADLINE;
    let remaining = move || {
        (!has_started.load(Ordering::SeqCst))
            .then(|| far.checked_duration_since(Instant::now()))
            .flatten()
    };
    (started, remaining)
}

/// The deadline is a stop signal, not only a response deadline: the work
/// the host abandons is told to cancel, and this asserts the abandoned
/// worker actually observed that and returned because of it.
#[test]
fn the_deadline_cancels_the_work_the_host_abandons() {
    static ABANDONED: AbandonedApiCalls = AbandonedApiCalls::new();

    let observed_cancellation = Arc::new(AtomicBool::new(false));
    let worker_view = Arc::clone(&observed_cancellation);
    let (started, remaining) = deadline_after_start();
    let timed_out = run_api_tool_with_deadline_and_runner(
        CodeModeTool::ProjectInfo,
        serde_json::json!({}),
        remaining,
        None,
        move |_tool, _params, cancellation| {
            started.store(true, Ordering::SeqCst);
            let cancellation =
                cancellation.expect("the host must hand its in-process work a token");
            // Stand in for an analysis that checks its token at a stage
            // boundary. The bounded wait means a token that never flips
            // fails the assertion below instead of hanging the suite.
            let give_up_at = Instant::now() + Duration::from_secs(10);
            while !cancellation.load(Ordering::SeqCst) && Instant::now() < give_up_at {
                std::thread::sleep(Duration::from_millis(1));
            }
            worker_view.store(cancellation.load(Ordering::SeqCst), Ordering::SeqCst);
            Ok(Some(serde_json::json!({"ok": true})))
        },
        &ABANDONED,
    );
    assert_eq!(
        timed_out.expect_err("the slow host call must hit the deadline"),
        "code mode execution timed out while running fallow"
    );

    let drained = Instant::now() + Duration::from_secs(10);
    while ABANDONED.saturated() && Instant::now() < drained {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        observed_cancellation.load(Ordering::SeqCst),
        "the abandoned work must have seen the deadline cancel it"
    );
    assert!(
        !ABANDONED.saturated(),
        "the cancelled worker must release its slot"
    );
}

#[test]
fn api_host_calls_check_deadline_before_starting() {
    let result = run_api_tool_with_deadline(
        CodeModeTool::ProjectInfo,
        serde_json::json!({}),
        Instant::now()
            .checked_sub(Duration::from_millis(1))
            .expect("past instant"),
        None,
    );

    let err = result.expect_err("expired deadline must reject API host calls");
    assert_eq!(err, "code mode execution timed out");
}

/// A client cancel ends the wait on an in-process host call long before
/// its deadline, and sets the cancellation flag of the abandoned work.
#[test]
fn a_client_cancel_sets_the_flag_of_an_in_process_host_call() {
    static ABANDONED: AbandonedApiCalls = AbandonedApiCalls::new();

    let request = CancellationToken::new();
    let canceller = cancel_soon(&request);
    let observed_cancellation = Arc::new(AtomicBool::new(false));
    let worker_view = Arc::clone(&observed_cancellation);
    let started = Instant::now();
    let cancelled = run_api_tool_with_deadline_and_runner(
        CodeModeTool::ProjectInfo,
        serde_json::json!({}),
        || Some(FAR_DEADLINE),
        Some(&request),
        move |_tool, _params, cancellation| {
            let cancellation =
                cancellation.expect("the host must hand its in-process work a token");
            let give_up_at = Instant::now() + Duration::from_secs(10);
            while !cancellation.load(Ordering::SeqCst) && Instant::now() < give_up_at {
                std::thread::sleep(Duration::from_millis(1));
            }
            worker_view.store(cancellation.load(Ordering::SeqCst), Ordering::SeqCst);
            Ok(Some(serde_json::json!({"ok": true})))
        },
        &ABANDONED,
    );
    canceller.join().expect("the canceller ends");

    assert_eq!(
        cancelled.expect_err("the cancel must end the host call"),
        CANCELLED_BY_CLIENT
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the cancel, not the deadline, must end the wait"
    );
    let drained = Instant::now() + Duration::from_secs(10);
    while ABANDONED.saturated() && Instant::now() < drained {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        observed_cancellation.load(Ordering::SeqCst),
        "the abandoned work must have seen the cancel"
    );
}

/// A host call that returns inside its deadline is never cancelled.
#[test]
fn an_in_time_host_call_is_left_alone() {
    static ABANDONED: AbandonedApiCalls = AbandonedApiCalls::new();

    let result = run_api_tool_with_deadline_and_runner(
        CodeModeTool::ProjectInfo,
        serde_json::json!({}),
        || Some(FAR_DEADLINE),
        None,
        |_tool, _params, cancellation| {
            let cancellation = cancellation.expect("the host always supplies a token");
            Ok(Some(serde_json::json!({
                "cancelled": cancellation.load(Ordering::SeqCst)
            })))
        },
        &ABANDONED,
    );

    assert_eq!(
        result.expect("host call"),
        Some(serde_json::json!({"cancelled": false}))
    );
}

/// A timed-out in-process call is asked to stop but stops cooperatively, so
/// the next host call must not stack a second analysis on top of it.
#[test]
fn abandoned_work_refuses_new_analysis_until_the_worker_stops() {
    static ABANDONED: AbandonedApiCalls = AbandonedApiCalls::new();

    let (release_tx, release_rx) = mpsc::channel::<()>();
    let (started, remaining) = deadline_after_start();
    let timed_out = run_api_tool_with_deadline_and_runner(
        CodeModeTool::ProjectInfo,
        serde_json::json!({}),
        remaining,
        None,
        move |_tool, _params, _cancellation| {
            started.store(true, Ordering::SeqCst);
            let _ = release_rx.recv();
            Ok(Some(serde_json::json!({"ok": true})))
        },
        &ABANDONED,
    );
    assert_eq!(
        timed_out.expect_err("the slow host call must hit the deadline"),
        "code mode execution timed out while running fallow"
    );
    assert!(ABANDONED.saturated(), "the abandoned call must be counted");

    let declined = run_api_tool_with_deadline_and_runner(
        CodeModeTool::ProjectInfo,
        serde_json::json!({}),
        || Some(FAR_DEADLINE),
        None,
        |_tool, _params, _cancellation| panic!("a saturated host must not start in-process work"),
        &ABANDONED,
    );
    assert_eq!(
        declined.unwrap_err(),
        "The analysis queue is full. Retry this call."
    );

    drop(release_tx);
    let drained = Instant::now() + Duration::from_secs(10);
    while ABANDONED.saturated() && Instant::now() < drained {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !ABANDONED.saturated(),
        "the finished worker must release its slot"
    );
}
