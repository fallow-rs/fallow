#![cfg_attr(
    test,
    allow(clippy::expect_used, reason = "Test fixtures must be valid")
)]

//! In-process renderer and Wire v1 client for Fallow project maps.
//!
//! The `renderer` feature includes the browser assets and the standalone binary.
//! Without it, the client can locate a sibling `*.fallow-extension.json` that
//! names `fallow-viz` and reserves `viz`. The Ed25519 signature covers the
//! canonical manifest, including the binary digest. Its encoding is exactly
//! 128 lowercase hexadecimal characters.
//!
//! After Hello and Ready, one Request carries `{"render":"html"}`, `dot` or
//! `mermaid`. Stream 1 carries the UTF-8 JSON payload. A Response echoes the
//! request ID with a null payload, then stream 1 in the opposite direction
//! carries the UTF-8 document. The host sends Cancel and reaps the process.
//! Both directions use the stream limit in
//! [`fallow_process::extension::ClientOptions`].

mod client;
#[cfg(feature = "renderer")]
mod payload;
#[cfg(feature = "renderer")]
mod render;
#[cfg(feature = "renderer")]
mod server;
use fallow_process::extension::stream;

pub use client::Renderer;
#[cfg(feature = "renderer")]
pub use render::{open_browser, render};
#[cfg(feature = "renderer")]
pub use server::serve;

/// Output requested from the renderer.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Html,
    Dot,
    Mermaid,
}
