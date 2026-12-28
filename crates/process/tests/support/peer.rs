//! An independent Wire v1 peer. The test compiles this file with rustc
//! so that the test harness cannot put text on the private output pipe.

use std::io::{self, Read, Write};
use std::time::Duration;

fn expect_control(json: &str) -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut header = [0; 5];
    input.read_exact(&mut header)?;
    assert_eq!(&header[..4], &((json.len() + 1) as u32).to_le_bytes());
    assert_eq!(header[4], 1);
    let mut payload = vec![0; json.len()];
    input.read_exact(&mut payload)?;
    assert_eq!(payload, json.as_bytes());
    Ok(())
}

fn write_frame(tag: u8, payload: &[u8]) -> io::Result<()> {
    let mut output = io::stdout().lock();
    output.write_all(&((payload.len() + 1) as u32).to_le_bytes())?;
    output.write_all(&[tag])?;
    output.write_all(payload)?;
    output.flush()
}

fn respond() -> io::Result<()> {
    expect_control(r#"{"kind":"request","protocol_version":1,"request_id":7,"payload":"data"}"#)?;
    write_frame(
        1,
        br#"{"kind":"binary_start","protocol_version":1,"stream_id":5,"total_bytes":3}"#,
    )?;
    for (seq, bytes) in [(0_u64, b"a".as_slice()), (1, b"bc")] {
        let mut payload = 5_u32.to_le_bytes().to_vec();
        payload.extend(seq.to_le_bytes());
        payload.extend(bytes);
        write_frame(2, &payload)?;
    }
    write_frame(1, br#"{"kind":"binary_end","protocol_version":1,"stream_id":5,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}"#)?;
    write_frame(
        1,
        br#"{"kind":"response","protocol_version":1,"request_id":7,"payload":true}"#,
    )
}

fn main() -> io::Result<()> {
    let mode = std::env::args().nth(1).ok_or(io::ErrorKind::InvalidInput)?;
    if mode == "descendant" {
        std::thread::park_timeout(Duration::from_secs(60));
        return Ok(());
    }
    if matches!(mode.as_str(), "env" | "env-wire") {
        assert_eq!(
            std::env::var("CARGO_PKG_NAME").as_deref(),
            Ok("fallow-process")
        );
        assert!(std::env::var_os("CARGO_PKG_VERSION_MAJOR").is_some());
        assert!(std::env::var_os("CARGO_PKG_VERSION_MINOR").is_some());
        for key in ["CARGO_PKG_VERSION", "CARGO_MANIFEST_DIR", "PATH"] {
            assert!(std::env::var_os(key).is_none());
        }
        if mode == "env" {
            return Ok(());
        }
    }
    if mode == "interactive" {
        let raw = std::env::args_os()
            .nth(2)
            .ok_or(io::ErrorKind::InvalidInput)?;
        #[cfg(unix)]
        assert_eq!(raw.as_encoded_bytes(), &[0xff, b' ']);
        #[cfg(not(unix))]
        assert_eq!(raw, "a b");
        return Ok(());
    }
    assert!(std::env::var_os("PATH").is_none());
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_none());
    expect_control(r#"{"kind":"hello","protocol_version":1}"#)?;
    match mode.as_str() {
        "stall" => {
            io::stdout().write_all(&[40, 0, 0, 0, 1, b'{'])?;
            io::stdout().flush()?;
            std::thread::park_timeout(Duration::from_secs(60));
            return Ok(());
        }
        "wrong-version" => return write_frame(1, br#"{"kind":"ready","protocol_version":2}"#),
        "wrong-kind" => return write_frame(1, br#"{"kind":"hello","protocol_version":1}"#),
        "parent" => {
            // The descendant holds stderr after the leader accepts Cancel.
            let descendant = std::process::Command::new(std::env::current_exe()?)
                .arg("descendant")
                .spawn()?;
            io::stderr().write_all(&descendant.id().to_le_bytes())?;
        }
        "exchange" => {
            let noise: Vec<u8> = (0..=250).cycle().take(180_017).collect();
            io::stderr().write_all(&noise)?;
        }
        _ => {}
    }
    write_frame(1, br#"{"kind":"ready","protocol_version":1}"#)?;
    if mode == "exchange" {
        respond()?;
    }
    if mode != "blocked" {
        expect_control(r#"{"kind":"cancel","protocol_version":1}"#)?;
    }
    if mode == "stubborn" {
        io::stderr().write_all(b"ignored cancel")?;
    }
    if mode == "stubborn" || mode == "blocked" {
        std::thread::park_timeout(Duration::from_secs(60));
    }
    Ok(())
}
