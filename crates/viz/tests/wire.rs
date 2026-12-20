#![cfg(feature = "renderer")]

use std::fmt::Write as _;
use std::fs;

use ed25519_dalek::{Signer, SigningKey};
use fallow_process::extension::wire::MAX_FRAME_BYTES;
use fallow_process::extension::{
    Ed25519Verifier, ExtensionManifest, ExtensionTrustError, PROTOCOL_VERSION, discover,
};
use fallow_viz::{Format, Renderer, render};
use serde_json::json;
use sha2::{Digest, Sha256};

const BINARY: &str = "fallow-viz.exe";
const MANIFEST: &str = "viz.fallow-extension.json";

fn install(
    dir: &std::path::Path,
    bytes: &[u8],
    signer: &SigningKey,
) -> Result<ExtensionManifest, Box<dyn std::error::Error>> {
    let binary = dir.join(BINARY);
    fs::write(&binary, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700))?;
    }
    let mut digest = String::new();
    for byte in Sha256::digest(bytes) {
        write!(digest, "{byte:02x}")?;
    }
    let mut manifest = ExtensionManifest {
        schema_version: 1,
        extension_name: "fallow-viz".into(),
        reserved_commands: vec!["viz".into()],
        binary_rel_path: BINARY.into(),
        binary_sha256: digest,
        protocol_version: PROTOCOL_VERSION,
        signature: String::new(),
    };
    manifest.signature = format!("{:x}", signer.sign(&manifest.canonical_payload()?));
    let path = dir.join(MANIFEST);
    fs::write(&path, serde_json::to_vec(&manifest)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(manifest)
}

#[test]
fn signed_binary_matches_local_renderer_across_frames() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let signer = SigningKey::from_bytes(&[42; 32]);
    let key = signer.verifying_key().to_bytes();
    let binary = dir.path().join(BINARY);
    install(
        dir.path(),
        &fs::read(env!("CARGO_BIN_EXE_fallow-viz"))?,
        &signer,
    )?;

    let data = json!({
        "root":"<demo>",
        "files":[{"path":"index.ts","status":"entryPoint"},{"path":"a\"[1].ts","status":"hasUnusedExports"}],
        "edges":[[0,1,1]],
        "health":{"score":0.123_456_789_012_345_68,"findings":[{"title":"</script>".repeat(MAX_FRAME_BYTES / 8)}]}
    });
    for format in [Format::Html, Format::Dot, Format::Mermaid] {
        let renderer = discover(&binary, None, &Ed25519Verifier::new(key))?
            .pop()
            .ok_or("missing renderer")?;
        let document = Renderer::new(renderer).render(format, &data)?;
        let local = render(format, data.clone())?;
        assert!(document.as_bytes() == local.as_bytes());
    }
    Ok(())
}

#[test]
fn reject_invalid_manifest_signatures() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let signer = SigningKey::from_bytes(&[42; 32]);
    let key = signer.verifying_key().to_bytes();
    let binary = dir.path().join(BINARY);
    let path = dir.path().join(MANIFEST);
    let mut manifest = install(dir.path(), b"fixture", &signer)?;
    assert_eq!(
        discover(&binary, None, &Ed25519Verifier::new(key))?.len(),
        1
    );
    let wrong_key = SigningKey::from_bytes(&[43; 32]).verifying_key().to_bytes();
    assert!(matches!(
        discover(&binary, None, &Ed25519Verifier::new(wrong_key)),
        Err(ExtensionTrustError::InvalidSignature)
    ));

    let valid = manifest.signature;
    // The Base64 string encodes the valid signature of this fixture.
    for invalid in [
        "DDFg9uQMAvXuYM6YF3kliWx80JnybXG6bc0iwYJPSnTWPNRnZ1Kngx7pdq+uYJ2v1dA6oG6+DhcpL2HJWhQDCg=="
            .into(),
        valid.to_ascii_uppercase(),
        valid[..127].to_owned(),
        format!("{valid}0"),
        "g".repeat(128),
        "0".repeat(128),
    ] {
        manifest.signature = invalid;
        fs::write(&path, serde_json::to_vec(&manifest)?)?;
        assert!(matches!(
            discover(&binary, None, &Ed25519Verifier::new(key)),
            Err(ExtensionTrustError::InvalidSignature)
        ));
    }
    manifest.signature = valid;
    manifest.reserved_commands.push("other".into());
    fs::write(path, serde_json::to_vec(&manifest)?)?;
    assert!(matches!(
        discover(&binary, None, &Ed25519Verifier::new(key)),
        Err(ExtensionTrustError::InvalidSignature)
    ));
    Ok(())
}

#[test]
fn cancel_discards_an_incomplete_render() -> std::io::Result<()> {
    use fallow_process::extension::wire::{ControlFrame, Frame, Wire};

    let mut input = Vec::new();
    let mut writer = Wire::new(&mut input, 64);
    let protocol_version = PROTOCOL_VERSION;
    for control in [
        ControlFrame::Hello { protocol_version },
        ControlFrame::Request {
            protocol_version,
            request_id: 7,
            payload: json!({"render":"html"}),
        },
        ControlFrame::BinaryStart {
            protocol_version,
            stream_id: 1,
            total_bytes: 64,
        },
        ControlFrame::Cancel { protocol_version },
    ] {
        writer.write_frame(&Frame::Control(control))?;
    }
    let mut output = Vec::new();
    fallow_viz::serve(input.as_slice(), &mut output)?;
    let mut reply = output.as_slice();
    assert_eq!(
        Wire::new(&mut reply, 64).read_frame()?,
        Frame::Control(ControlFrame::Ready { protocol_version })
    );
    assert!(reply.is_empty());
    Ok(())
}
