//! One private Wire v1 session. The input thread stays available while a
//! project test runs, including when a companion stops answering.

mod request;

use std::io::{self, Write};
use std::process::ExitCode;
use std::sync::mpsc;

use fallow_process::extension::PROTOCOL_VERSION as VERSION;
use fallow_process::extension::wire::{
    ControlFrame, Frame, MAX_CHUNK_BYTES, MAX_FRAME_BYTES, Wire,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

const LIMIT: u64 = 256 * 1024 * 1024;

fn main() -> ExitCode {
    let result = serve();
    fallow_process::drain_and_kill();
    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

fn serve() -> io::Result<()> {
    let mut input = Wire::new(io::stdin(), 0);
    let mut output = Wire::new(io::stdout(), LIMIT);
    if !matches!(
        input.read_frame()?,
        Frame::Control(ControlFrame::Hello { .. })
    ) {
        return fail(&mut output, "Expected Hello");
    }
    output.write_frame(&Frame::Control(ControlFrame::Ready {
        protocol_version: VERSION,
    }))?;

    let (tx, rx) = mpsc::sync_channel(1);
    let reader = tx.clone();
    std::thread::Builder::new().spawn(move || {
        loop {
            let frame = input.read_frame();
            let stop =
                frame.is_err() || matches!(frame, Ok(Frame::Control(ControlFrame::Cancel { .. })));
            if reader.send(Event::Incoming(frame)).is_err() || stop {
                break;
            }
        }
    })?;
    let mut running = false;
    loop {
        match rx.recv().map_err(io::Error::other)? {
            Event::Incoming(Ok(Frame::Control(ControlFrame::Cancel { .. }))) => return Ok(()),
            Event::Incoming(Ok(Frame::Control(ControlFrame::Request {
                request_id,
                payload,
                ..
            }))) if !running => {
                running = true;
                let sender = tx.clone();
                std::thread::Builder::new()
                    .stack_size(fallow_engine::thread_pool::WORKER_STACK_SIZE)
                    .spawn(move || {
                        let result = std::panic::catch_unwind(|| request::execute(payload))
                            .map_err(|_| io::Error::other("Mutation worker failed"))
                            .and_then(|result| {
                                serde_json::to_value(result).map_err(io::Error::other)
                            });
                        let _ = sender.send(Event::Done(request_id, result));
                    })?;
            }
            Event::Incoming(Err(error)) => return Err(error),
            Event::Incoming(Ok(_)) => {
                return fail(&mut output, "Expected one request at a time or Cancel");
            }
            Event::Done(id, result) => {
                respond(&mut output, id, result?)?;
                running = false;
            }
        }
    }
}

enum Event {
    Incoming(io::Result<Frame>),
    Done(u64, io::Result<Value>),
}

fn fail(output: &mut Wire<impl Write>, message: &str) -> io::Result<()> {
    output.write_frame(&Frame::Control(ControlFrame::Error {
        protocol_version: VERSION,
        message: message.to_owned(),
    }))?;
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        message.to_owned(),
    ))
}

fn respond(output: &mut Wire<impl Write>, request_id: u64, mut payload: Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(&payload)?;
    if bytes.len() as u64 > LIMIT {
        return fail(output, "Mutation response exceeds 256 MiB");
    }
    // Leave space for the request id and the control frame fields.
    if bytes.len() > MAX_FRAME_BYTES - 128 {
        output.write_frame(&Frame::Control(ControlFrame::BinaryStart {
            protocol_version: VERSION,
            stream_id: 1,
            total_bytes: bytes.len() as u64,
        }))?;
        for (seq, chunk) in bytes.chunks(MAX_CHUNK_BYTES).enumerate() {
            output.write_frame(&Frame::BinaryChunk {
                stream_id: 1,
                seq: seq as u64,
                payload: chunk.to_vec(),
            })?;
        }
        output.write_frame(&Frame::Control(ControlFrame::BinaryEnd {
            protocol_version: VERSION,
            stream_id: 1,
            sha256: fallow_process::extension::digest_hex(Sha256::new().chain_update(&bytes)),
        }))?;
        payload = serde_json::json!({"stream_id": 1});
    }
    output.write_frame(&Frame::Control(ControlFrame::Response {
        protocol_version: VERSION,
        request_id,
        payload,
    }))
}
