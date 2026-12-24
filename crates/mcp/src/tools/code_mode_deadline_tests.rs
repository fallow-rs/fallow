use super::*;

// Keep the deadline in the future through preflight, even if the test
// thread stalls. Only the worker can advance this clock past it.
fn worker_deadline() -> (impl Fn() -> Option<Duration>, impl FnOnce() + Send) {
    let started = Arc::new(AtomicBool::new(false));
    let worker = Arc::clone(&started);
    let time_left = move || (!started.load(Ordering::Acquire)).then_some(Duration::from_secs(1));
    (time_left, move || worker.store(true, Ordering::Release))
}

/// The deadline is a stop signal, not only a response deadline: the work
/// the host abandons is told to cancel, and this asserts the abandoned
/// worker actually observed that and returned because of it.
#[test]
fn the_deadline_cancels_the_work_the_host_abandons() {
    static ABANDONED: AbandonedApiCalls = AbandonedApiCalls::new();

    let observed_cancellation = Arc::new(AtomicBool::new(false));
    let worker_view = Arc::clone(&observed_cancellation);
    let (time_left, expire) = worker_deadline();
    let timed_out = run_api_tool_with_deadline_and_runner(
        CodeModeTool::ProjectInfo,
        serde_json::json!({}),
        time_left,
        None,
        move |_tool, _params, cancellation| {
            expire();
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

/// A timed-out in-process call is asked to stop but stops cooperatively, so
/// the next host call must not stack a second analysis on top of it.
#[test]
fn abandoned_work_refuses_new_analysis_until_the_worker_stops() {
    static ABANDONED: AbandonedApiCalls = AbandonedApiCalls::new();

    let (release_tx, release_rx) = mpsc::channel::<()>();
    let (time_left, expire) = worker_deadline();
    let timed_out = run_api_tool_with_deadline_and_runner(
        CodeModeTool::ProjectInfo,
        serde_json::json!({}),
        time_left,
        None,
        move |_tool, _params, _cancellation| {
            expire();
            let _ = release_rx.recv_timeout(Duration::from_secs(10));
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
        time_left_until(Instant::now() + Duration::from_secs(30)),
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
