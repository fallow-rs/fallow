use std::io::{self, Read, Write};

use fallow_process::extension::wire::{ControlFrame, Frame, Wire};
use fallow_process::extension::{ClientOptions, PROTOCOL_VERSION};

use crate::{Format, render, stream};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    render: Format,
}

/// Serve one render request. The host owns the output path and browser.
pub fn serve(input: impl Read, output: impl Write) -> io::Result<()> {
    let limit = ClientOptions::default().max_stream_bytes;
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
        _ => return Err(stream::invalid("Expected a render request")),
    };
    let Some(bytes) = stream::receive(|| reader.read_frame())? else {
        return Ok(());
    };
    let document = match render_request(payload, &bytes) {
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
        payload: serde_json::Value::Null,
    }))?;
    stream::send(document.as_bytes(), |frame| writer.write_frame(&frame))?;
    match reader.read_frame()? {
        Frame::Control(ControlFrame::Cancel { .. }) => Ok(()),
        _ => Err(stream::invalid("Expected Cancel after the render response")),
    }
}

fn render_request(payload: serde_json::Value, bytes: &[u8]) -> io::Result<String> {
    let request: Request = serde_json::from_value(payload)?;
    render(request.render, serde_json::from_slice(bytes)?)
}
