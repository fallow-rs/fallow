use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use fallow_process::extension::wire::{ControlFrame, Frame};
use fallow_process::extension::{
    ClientOptions, Ed25519Verifier, ExtensionClient, ExtensionTrustError, PROTOCOL_VERSION,
    VerifiedExtension, discover,
};

use crate::{Format, stream};

/// A verified sibling extension that reserves the viz command.
pub struct Renderer(VerifiedExtension);

impl Renderer {
    /// Search only the directory of the host executable.
    pub fn discover(host: &Path, key: &[u8; 32]) -> Result<Option<Self>, ExtensionTrustError> {
        let extensions = discover(host, None, &Ed25519Verifier::new(*key))?;
        Ok(extensions
            .into_iter()
            .find(|extension| {
                let manifest = extension.manifest();
                manifest.extension_name == "fallow-viz"
                    && manifest.reserved_commands.iter().any(|name| name == "viz")
            })
            .map(Self))
    }

    /// Run one request. A failed transfer must also stop the child.
    pub fn render(self, format: Format, data: &serde_json::Value) -> io::Result<String> {
        let bytes = serde_json::to_vec(data)?;
        let mut client = ExtensionClient::spawn(&self.0, &[], ClientOptions::default())
            .map_err(io::Error::other)?;
        let result = exchange(&mut client, format, &bytes);
        let exit = client.cancel()?;
        let document = result?;
        if exit.forced || !exit.status.success() {
            return Err(io::Error::other("fallow-viz did not shut down cleanly"));
        }
        Ok(document)
    }
}

fn exchange(client: &mut ExtensionClient, format: Format, bytes: &[u8]) -> io::Result<String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let remaining = || deadline.saturating_duration_since(Instant::now());
    client.send(
        Frame::Control(ControlFrame::Request {
            protocol_version: PROTOCOL_VERSION,
            request_id: 1,
            payload: serde_json::json!({"render": format}),
        }),
        remaining(),
    )?;
    stream::send(bytes, |frame| client.send(frame, remaining()))?;
    match client.receive(remaining())? {
        Frame::Control(ControlFrame::Response {
            request_id: 1,
            payload,
            ..
        }) if payload.is_null() => {}
        Frame::Control(ControlFrame::Error { message, .. }) => {
            return Err(io::Error::other(message));
        }
        _ => return Err(stream::invalid("Expected the fallow-viz render response")),
    }
    let response = stream::receive(|| client.receive(remaining()))?
        .ok_or_else(|| stream::invalid("fallow-viz cancelled the render"))?;
    String::from_utf8(response).map_err(|_| stream::invalid("Invalid UTF-8 from fallow-viz"))
}
