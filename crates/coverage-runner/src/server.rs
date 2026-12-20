use std::io::{self, Read, Write};

use fallow_process::extension::PROTOCOL_VERSION;
use fallow_process::extension::wire::{ControlFrame, Frame, Wire};

use fallow_output::runtime_coverage_wire::{
    CLOUD_INSPECT_CAPABILITY, MAX_STREAM_BYTES, RUNTIME_COVERAGE_CAPABILITY,
};
use fallow_process::extension::stream;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    capability: String,
}

/// Serve one request and wait for the host to cancel the session.
pub fn serve(input: impl Read, output: impl Write) -> io::Result<()> {
    let limit = MAX_STREAM_BYTES;
    let mut reader = Wire::new(input, limit);
    let mut writer = Wire::new(output, limit);
    if !matches!(
        reader.read_frame()?,
        Frame::Control(ControlFrame::Hello { .. })
    ) {
        return Err(stream::invalid("Expected Hello"));
    }
    writer.write_frame(&Frame::Control(ControlFrame::Ready {
        protocol_version: PROTOCOL_VERSION,
    }))?;
    let (id, payload) = match reader.read_frame()? {
        Frame::Control(ControlFrame::Request {
            request_id,
            payload,
            ..
        }) => (request_id, payload),
        Frame::Control(ControlFrame::Cancel { .. }) => return Ok(()),
        _ => return Err(stream::invalid("Expected a coverage request")),
    };
    let request: Request = serde_json::from_value(payload)?;
    if !matches!(
        request.capability.as_str(),
        RUNTIME_COVERAGE_CAPABILITY | CLOUD_INSPECT_CAPABILITY
    ) {
        return writer.write_frame(&Frame::Control(ControlFrame::Error {
            protocol_version: PROTOCOL_VERSION,
            message: "Unsupported capability".to_owned(),
        }));
    }
    let Some(bytes) = stream::receive(|| reader.read_frame())? else {
        return Ok(());
    };
    let document = match respond(&request.capability, &bytes) {
        Ok(rendered) => rendered,
        Err(error) => {
            writer.write_frame(&Frame::Control(ControlFrame::Error {
                protocol_version: PROTOCOL_VERSION,
                message: error.to_string(),
            }))?;
            return Err(error);
        }
    };
    writer.write_frame(&Frame::Control(ControlFrame::Response {
        protocol_version: PROTOCOL_VERSION,
        request_id: id,
        payload: serde_json::json!({"version": env!("CARGO_PKG_VERSION")}),
    }))?;
    stream::send(&document, |frame| writer.write_frame(&frame))?;
    match reader.read_frame()? {
        Frame::Control(ControlFrame::Cancel { .. }) => Ok(()),
        _ => Err(stream::invalid(
            "Expected Cancel after the coverage response",
        )),
    }
}

fn respond(capability: &str, bytes: &[u8]) -> io::Result<Vec<u8>> {
    if capability == RUNTIME_COVERAGE_CAPABILITY {
        Ok(serde_json::to_vec(&crate::analyze_runtime(
            &serde_json::from_slice(bytes)?,
        ))?)
    } else {
        Ok(serde_json::to_vec(&crate::inspect_cloud(
            &serde_json::from_slice(bytes)?,
        ))?)
    }
}
