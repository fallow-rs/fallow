//! Wire v1 uses a little-endian u32 length, a tag and a body.
//! The length includes the tag and any chunk header. Each direction
//! permits one active stream. All chunk header integers are little-endian.
//! Discard the connection after any protocol or I/O error.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{PROTOCOL_VERSION, digest_hex};

pub const MAX_FRAME_BYTES: usize = 1024 * 1024;
const CONTROL_JSON: u8 = 0x01;
const BINARY_CHUNK: u8 = 0x02;
const CHUNK_HEADER: usize = size_of::<u32>() + size_of::<u64>();
/// Space for data after the tag, stream ID and sequence number.
pub const MAX_CHUNK_BYTES: usize = MAX_FRAME_BYTES - 1 - CHUNK_HEADER;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlFrame {
    Hello {
        protocol_version: u32,
    },
    Ready {
        protocol_version: u32,
    },
    Request {
        protocol_version: u32,
        request_id: u64,
        payload: Value,
    },
    BinaryStart {
        protocol_version: u32,
        stream_id: u32,
        total_bytes: u64,
    },
    BinaryEnd {
        protocol_version: u32,
        stream_id: u32,
        sha256: String,
    },
    Response {
        protocol_version: u32,
        request_id: u64,
        payload: Value,
    },
    Cancel {
        protocol_version: u32,
    },
    Error {
        protocol_version: u32,
        message: String,
    },
}

impl ControlFrame {
    fn version(&self) -> u32 {
        match self {
            Self::Hello { protocol_version }
            | Self::Ready { protocol_version }
            | Self::Request {
                protocol_version, ..
            }
            | Self::BinaryStart {
                protocol_version, ..
            }
            | Self::BinaryEnd {
                protocol_version, ..
            }
            | Self::Response {
                protocol_version, ..
            }
            | Self::Cancel { protocol_version }
            | Self::Error {
                protocol_version, ..
            } => *protocol_version,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Control(ControlFrame),
    BinaryChunk {
        stream_id: u32,
        seq: u64,
        payload: Vec<u8>,
    },
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn read_exact<const N: usize>(source: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    source.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn decode(source: &mut impl Read) -> io::Result<Frame> {
    let length = u32::from_le_bytes(read_exact(source)?) as usize;
    if !(1..=MAX_FRAME_BYTES).contains(&length) {
        return Err(invalid("Invalid frame length"));
    }
    let [tag] = read_exact(source)?;
    let len = length - 1;
    match tag {
        CONTROL_JSON => {
            let mut payload = vec![0; len];
            source.read_exact(&mut payload)?;
            serde_json::from_slice(&payload)
                .map(Frame::Control)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        }
        BINARY_CHUNK if len > CHUNK_HEADER => {
            let stream_id = u32::from_le_bytes(read_exact(source)?);
            let seq = u64::from_le_bytes(read_exact(source)?);
            let mut payload = vec![0; len - CHUNK_HEADER];
            source.read_exact(&mut payload)?;
            Ok(Frame::BinaryChunk {
                stream_id,
                seq,
                payload,
            })
        }
        BINARY_CHUNK => Err(invalid("Empty or incomplete binary chunk")),
        _ => Err(invalid("Invalid frame tag")),
    }
}

// JSON escapes can expand the payload. Apply the limit during serialization.
struct ControlBytes(Vec<u8>);

impl Write for ControlBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() >= MAX_FRAME_BYTES - self.0.len() {
            return Err(invalid("Control frame too large"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode(target: &mut impl Write, frame: &Frame) -> io::Result<()> {
    match frame {
        Frame::Control(control) => {
            let mut buffer = ControlBytes(Vec::new());
            serde_json::to_writer(&mut buffer, control)?;
            let ControlBytes(json) = buffer;
            target.write_all(&((1 + json.len()) as u32).to_le_bytes())?;
            target.write_all(&[CONTROL_JSON])?;
            target.write_all(&json)?;
        }
        Frame::BinaryChunk {
            stream_id,
            seq,
            payload,
        } => {
            let length = 1 + CHUNK_HEADER + payload.len();
            target.write_all(&(length as u32).to_le_bytes())?;
            target.write_all(&[BINARY_CHUNK])?;
            target.write_all(&stream_id.to_le_bytes())?;
            target.write_all(&seq.to_le_bytes())?;
            target.write_all(payload)?;
        }
    }
    target.flush()
}

/// Validate frames on one pipe. Set a finite byte limit per binary stream.
/// Use a separate instance for the opposite direction.
pub struct Wire<T> {
    pipe: T,
    max_stream_bytes: u64,
    state: State,
}

impl<T> Wire<T> {
    pub fn new(pipe: T, max_stream_bytes: u64) -> Self {
        Self {
            pipe,
            max_stream_bytes,
            state: State::Idle,
        }
    }
}

impl<T: Read> Wire<T> {
    /// Stage chunk bytes until the matching `BinaryEnd` confirms their digest.
    /// EOF before a complete frame or stream is an error.
    pub fn read_frame(&mut self) -> io::Result<Frame> {
        let state = self.state.take()?;
        let frame = decode(&mut self.pipe)?;
        self.state = state.accept(&frame, self.max_stream_bytes)?;
        Ok(frame)
    }
}

impl<T: Write> Wire<T> {
    /// Check the version, order, size and digest before each write.
    pub fn write_frame(&mut self, frame: &Frame) -> io::Result<()> {
        let next = self.state.take()?.accept(frame, self.max_stream_bytes)?;
        encode(&mut self.pipe, frame)?;
        self.state = next;
        Ok(())
    }
}

enum State {
    Idle,
    Binary {
        id: u32,
        next: u64,
        remaining: u64,
        digest: Sha256,
    },
    Failed,
}

impl State {
    fn take(&mut self) -> io::Result<Self> {
        if matches!(self, Self::Failed) {
            return Err(invalid("Wire stream already failed"));
        }
        Ok(std::mem::replace(self, Self::Failed))
    }

    fn accept(self, frame: &Frame, limit: u64) -> io::Result<Self> {
        match frame {
            Frame::BinaryChunk {
                stream_id,
                seq,
                payload,
            } => self.chunk(*stream_id, *seq, payload),
            Frame::Control(control) if control.version() != PROTOCOL_VERSION => {
                Err(invalid("Unsupported protocol version"))
            }
            Frame::Control(ControlFrame::BinaryStart {
                stream_id,
                total_bytes,
                ..
            }) => {
                if !matches!(self, Self::Idle) || *total_bytes > limit {
                    return Err(invalid("Nested or oversized binary stream"));
                }
                Ok(Self::Binary {
                    id: *stream_id,
                    next: 0,
                    remaining: *total_bytes,
                    digest: Sha256::new(),
                })
            }
            Frame::Control(ControlFrame::BinaryEnd {
                stream_id, sha256, ..
            }) => {
                let Self::Binary {
                    id,
                    remaining: 0,
                    digest,
                    ..
                } = self
                else {
                    return Err(invalid("Unexpected or premature binary end"));
                };
                if *stream_id != id || digest_hex(digest) != *sha256 {
                    return Err(invalid("Binary stream ID or digest mismatch"));
                }
                Ok(Self::Idle)
            }
            Frame::Control(_) if matches!(self, Self::Idle) => Ok(Self::Idle),
            // Report the abort once. A later response cannot complete a partial stream.
            Frame::Control(ControlFrame::Cancel { .. } | ControlFrame::Error { .. }) => {
                Ok(Self::Failed)
            }
            Frame::Control(_) => Err(invalid("Expected a binary chunk or end")),
        }
    }

    fn chunk(self, stream_id: u32, seq: u64, payload: &[u8]) -> io::Result<Self> {
        let Self::Binary {
            id,
            next,
            remaining,
            mut digest,
        } = self
        else {
            return Err(invalid("Unexpected binary chunk"));
        };
        if id != stream_id || seq != next || payload.is_empty() || payload.len() > MAX_CHUNK_BYTES {
            return Err(invalid("Invalid binary chunk"));
        }
        let remaining = remaining
            .checked_sub(payload.len() as u64)
            .ok_or_else(|| invalid("Extra binary data"))?;
        digest.update(payload);
        // Every chunk consumes at least one of the declared u64 bytes.
        Ok(Self::Binary {
            id,
            next: next + 1,
            remaining,
            digest,
        })
    }
}

#[cfg(test)]
mod tests;
