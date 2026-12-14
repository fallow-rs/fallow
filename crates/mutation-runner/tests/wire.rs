//! Exercise the private pipes of the shipped extension.

use std::fs;
use std::process::{Command, Stdio};
use std::time::Duration;

use fallow_mutation_runner::mutation::{runner_select::Runner, runner_version::runner_range};
use fallow_process::ScopedChild;
use fallow_process::extension::PROTOCOL_VERSION as VERSION;
use fallow_process::extension::wire::{ControlFrame, Frame, Wire};
use serde_json::json;

#[test]
fn handshake_plan_and_cancel() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"name":"p","type":"module","main":"add.js","scripts":{"test":"node --test"}}"#,
    )?;
    fs::write(
        root.join("add.js"),
        "export function add(a, b) { return a + b; }\n",
    )?;
    fs::write(
        root.join("add.test.js"),
        r"
import { test } from 'node:test';
import { writeFileSync } from 'node:fs';
import { add } from './add.js';
test('add', async () => {
    writeFileSync(new URL('./started', import.meta.url), String(add(1,2)));
    await new Promise(resolve => setTimeout(resolve, 60000));
});
",
    )?;
    let mut child = ScopedChild::spawn_process_tree(
        Command::new(env!("CARGO_BIN_EXE_fallow-mutation"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped()),
    )?;
    let mut tx = Wire::new(child.take_stdin().ok_or("stdin")?, 0);
    let mut rx = Wire::new(child.take_stdout().ok_or("stdout")?, 0);
    tx.write_frame(&Frame::Control(ControlFrame::Hello {
        protocol_version: VERSION,
    }))?;
    assert_eq!(
        rx.read_frame()?,
        Frame::Control(ControlFrame::Ready {
            protocol_version: VERSION
        })
    );
    let request = |request_id, operation: &str| {
        Frame::Control(ControlFrame::Request {
            protocol_version: VERSION,
            request_id,
            payload: json!({"operation":operation, "options":{
                "analysis":{"root":root,"threads":1,"no_cache":true},
                "scope":"All","allow_dirty":true,"concurrency":1
            }}),
        })
    };
    tx.write_frame(&request(77, "plan"))?;
    let Frame::Control(ControlFrame::Response {
        request_id: 77,
        payload,
        ..
    }) = rx.read_frame()?
    else {
        return Err("Missing response to plan request 77".into());
    };
    let plan = &payload["Ok"]["document"];
    assert_eq!(plan["kind"], "mutation-plan", "{payload}");
    assert!(
        plan["mutants"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "{plan}"
    );
    let marker = root.join("started");
    assert!(!marker.exists());
    let supported = runner_range(Runner::NodeTest)?;
    if Command::new("node")
        .args(["-p", "process.versions.node"])
        .output()
        .is_ok_and(|out| {
            out.status.success() && supported.contains(String::from_utf8_lossy(&out.stdout).trim())
        })
    {
        tx.write_frame(&request(78, "run"))?;
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !marker.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(marker.exists(), "Node did not start the test");
    }
    tx.write_frame(&Frame::Control(ControlFrame::Cancel {
        protocol_version: VERSION,
    }))?;
    assert!(
        child
            .wait_timeout(Duration::from_secs(5))?
            .is_some_and(|status| status.success())
    );
    Ok(())
}
