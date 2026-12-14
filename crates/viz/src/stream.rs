//! Each direction carries one checked stream after its request or response.
//! Wire validates the frame order, byte count and SHA-256 before we use the bytes.

use std::fmt::Write as _;
use std::io;

use fallow_process::extension::PROTOCOL_VERSION;
use fallow_process::extension::wire::{ControlFrame, Frame, MAX_CHUNK_BYTES};
use sha2::{Digest, Sha256};

const STREAM_ID: u32 = 1;

pub fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

pub fn send(bytes: &[u8], mut write: impl FnMut(Frame) -> io::Result<()>) -> io::Result<()> {
    write(Frame::Control(ControlFrame::BinaryStart {
        protocol_version: PROTOCOL_VERSION,
        stream_id: STREAM_ID,
        total_bytes: bytes.len() as u64,
    }))?;
    for (seq, chunk) in bytes.chunks(MAX_CHUNK_BYTES).enumerate() {
        write(Frame::BinaryChunk {
            stream_id: STREAM_ID,
            seq: seq as u64,
            payload: chunk.to_vec(),
        })?;
    }
    let mut sha256 = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(sha256, "{byte:02x}");
    }
    write(Frame::Control(ControlFrame::BinaryEnd {
        protocol_version: PROTOCOL_VERSION,
        stream_id: STREAM_ID,
        sha256,
    }))
}

/// A cancel discards even a partially received document.
pub fn receive(mut read: impl FnMut() -> io::Result<Frame>) -> io::Result<Option<Vec<u8>>> {
    match read()? {
        Frame::Control(ControlFrame::BinaryStart {
            stream_id: STREAM_ID,
            ..
        }) => {}
        Frame::Control(ControlFrame::Cancel { .. }) => return Ok(None),
        _ => return Err(invalid("Expected the visualization stream")),
    }
    let mut bytes = Vec::new();
    loop {
        match read()? {
            Frame::BinaryChunk { payload, .. } => bytes.extend_from_slice(&payload),
            Frame::Control(ControlFrame::BinaryEnd { .. }) => return Ok(Some(bytes)),
            Frame::Control(ControlFrame::Cancel { .. }) => return Ok(None),
            Frame::Control(_) => return Err(invalid("Incomplete visualization stream")),
        }
    }
}
