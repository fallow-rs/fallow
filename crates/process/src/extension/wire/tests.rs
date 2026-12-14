use super::*;

const SHA256_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn start(total_bytes: u64) -> Frame {
    Frame::Control(ControlFrame::BinaryStart {
        protocol_version: 1,
        stream_id: 17,
        total_bytes,
    })
}

fn chunk(seq: u64, data: &[u8]) -> Frame {
    Frame::BinaryChunk {
        stream_id: 17,
        seq,
        payload: data.to_vec(),
    }
}

fn end(sha256: &str) -> Frame {
    Frame::Control(ControlFrame::BinaryEnd {
        protocol_version: 1,
        stream_id: 17,
        sha256: sha256.into(),
    })
}

#[test]
fn rejects_bad_lengths_before_any_body_read() -> io::Result<()> {
    for length in [0, MAX_FRAME_BYTES as u32 + 1, u32::MAX] {
        let bytes = length.to_le_bytes();
        let mut reader = Wire::new(bytes.as_slice(), 1);
        assert!(
            reader
                .read_frame()
                .is_err_and(|e| e.kind() == io::ErrorKind::InvalidData)
        );
    }
    for bytes in [&[][..], &[1, 0, 0], &[2, 0, 0, 0, 1], &[14, 0, 0, 0, 2, 3]] {
        assert!(
            Wire::new(bytes, 1)
                .read_frame()
                .is_err_and(|e| e.kind() == io::ErrorKind::UnexpectedEof)
        );
    }
    for bytes in [
        &[1, 0, 0, 0, 3][..],
        &[1, 0, 0, 0, 2],
        &[2, 0, 0, 0, 1, b'{'],
    ] {
        assert!(
            Wire::new(bytes, 1)
                .read_frame()
                .is_err_and(|e| e.kind() == io::ErrorKind::InvalidData)
        );
    }
    let mut bytes = Vec::new();
    encode(&mut bytes, &start(3))?;
    let mut reader = Wire::new(bytes.as_slice(), 3);
    reader.read_frame()?;
    assert!(
        reader
            .read_frame()
            .is_err_and(|e| e.kind() == io::ErrorKind::UnexpectedEof)
    );
    Ok(())
}

#[test]
fn stream_errors_are_terminal_in_both_directions() -> io::Result<()> {
    let wrong_id = Frame::BinaryChunk {
        stream_id: 18,
        seq: 0,
        payload: vec![1],
    };
    for frames in [
        vec![Frame::Control(ControlFrame::Ready {
            protocol_version: 2,
        })],
        vec![start(4)],
        vec![start(3), start(3)],
        vec![chunk(0, b"a")],
        vec![start(3), wrong_id],
        vec![start(3), chunk(1, b"a")],
        vec![start(3), chunk(0, b"a"), chunk(0, b"bc")],
        vec![start(2), chunk(0, b"abc")],
        vec![start(3), chunk(0, b"a"), end(SHA256_ABC)],
        vec![start(3), chunk(0, b"ab!"), end(SHA256_ABC)],
        vec![start(3), chunk(0, b"abc"), end(SHA256_ABC), chunk(1, b"d")],
    ] {
        let mut bytes = Vec::new();
        for frame in &frames {
            encode(&mut bytes, frame)?;
        }
        let mut reader = Wire::new(bytes.as_slice(), 3);
        let mut writer = Wire::new(io::sink(), 3);
        for (index, frame) in frames.iter().enumerate() {
            if index + 1 == frames.len() {
                assert!(
                    reader
                        .read_frame()
                        .is_err_and(|e| e.kind() == io::ErrorKind::InvalidData)
                );
                assert!(
                    writer
                        .write_frame(frame)
                        .is_err_and(|e| e.kind() == io::ErrorKind::InvalidData)
                );
            } else {
                assert_eq!(&reader.read_frame()?, frame);
                writer.write_frame(frame)?;
            }
        }
        assert!(
            reader
                .read_frame()
                .is_err_and(|e| e.kind() == io::ErrorKind::InvalidData)
        );
        assert!(writer.write_frame(&start(1)).is_err());
    }
    Ok(())
}

#[test]
fn complete_stream_allows_the_next_control_frame() -> io::Result<()> {
    let frames = [
        start(3),
        chunk(0, b"a"),
        chunk(1, b"bc"),
        end(SHA256_ABC),
        Frame::Control(ControlFrame::Response {
            protocol_version: 1,
            request_id: 9,
            payload: Value::Null,
        }),
    ];
    let mut writer = Wire::new(Vec::new(), 3);
    for frame in &frames {
        writer.write_frame(frame)?;
    }
    let mut reader = Wire::new(writer.pipe.as_slice(), 3);
    for frame in frames {
        assert_eq!(reader.read_frame()?, frame);
    }
    Ok(())
}

#[test]
fn rejects_expanded_json_before_the_first_pipe_write() {
    let frame = Frame::Control(ControlFrame::Error {
        protocol_version: 1,
        message: "\0".repeat(MAX_FRAME_BYTES / 6),
    });
    let mut writer = Wire::new(Vec::new(), 0);
    assert!(writer.write_frame(&frame).is_err());
    assert!(writer.pipe.is_empty());
}

#[test]
fn a_peer_cannot_resume_a_stream_after_cancellation() -> io::Result<()> {
    let mut writer = Wire::new(Vec::new(), 3);
    writer.write_frame(&start(3))?;
    writer.write_frame(&chunk(0, b"a"))?;
    writer.write_frame(&Frame::Control(ControlFrame::Cancel {
        protocol_version: 1,
    }))?;
    assert!(writer.write_frame(&start(2)).is_err());
    Ok(())
}
