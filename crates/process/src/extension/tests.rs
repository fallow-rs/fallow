use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use ed25519_dalek::{Signer as _, SigningKey};

use super::{
    Ed25519Verifier, ExtensionManifest, ExtensionTrustError as TrustError,
    ManifestSignatureVerifier, discover,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SHA256_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const MANIFEST: &str = "install.fallow-extension.json";

struct Signed(Vec<Vec<u8>>);

impl Signed {
    fn install(&mut self, root: &Path, manifest: &ExtensionManifest) -> TestResult {
        self.0.push(manifest.canonical_payload()?);
        fs::write(root.join(MANIFEST), serde_json::to_vec_pretty(manifest)?)?;
        #[cfg(unix)]
        fs::set_permissions(root.join(MANIFEST), fs::Permissions::from_mode(0o600))?;
        Ok(())
    }
}

impl ManifestSignatureVerifier for Signed {
    fn verify(&self, bytes: &[u8], signature: &str) -> Result<(), TrustError> {
        if signature == "fixture" && self.0.iter().any(|payload| payload == bytes) {
            Ok(())
        } else {
            Err(TrustError::InvalidSignature)
        }
    }
}

fn executable(path: &Path) -> std::io::Result<()> {
    fs::write(path, b"abc")?;
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn install(root: &Path) -> std::io::Result<ExtensionManifest> {
    executable(&root.join("host.exe"))?;
    fs::create_dir(root.join("bin"))?;
    #[cfg(unix)]
    {
        fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
        fs::set_permissions(root.join("bin"), fs::Permissions::from_mode(0o700))?;
    }
    executable(&root.join("bin/tool.exe"))?;
    Ok(ExtensionManifest {
        schema_version: 1,
        extension_name: "tool-2".into(),
        reserved_commands: vec!["check".into()],
        binary_rel_path: "bin/tool.exe".into(),
        binary_sha256: SHA256_ABC.into(),
        protocol_version: 1,
        signature: "fixture".into(),
    })
}

#[test]
fn ed25519_binds_the_manifest_to_the_trusted_key() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut manifest = install(dir.path())?;
    let key = SigningKey::from_bytes(&[7; 32]);
    let verifier = Ed25519Verifier::new(key.verifying_key().to_bytes());
    manifest.signature = format!("{:x}", key.sign(&manifest.canonical_payload()?));
    manifest.verify(&verifier)?;

    let other = SigningKey::from_bytes(&[9; 32]);
    let wrong_key = Ed25519Verifier::new(other.verifying_key().to_bytes());
    assert!(matches!(
        manifest.verify(&wrong_key),
        Err(TrustError::InvalidSignature)
    ));
    manifest.reserved_commands.push("publish".into());
    assert!(matches!(
        manifest.verify(&verifier),
        Err(TrustError::InvalidSignature)
    ));
    Ok(())
}

#[test]
fn ed25519_requires_128_lowercase_hex_digits() -> TestResult {
    let key = SigningKey::from_bytes(&[7; 32]);
    let verifier = Ed25519Verifier::new(key.verifying_key().to_bytes());
    let payload = b"manifest";
    let signature = format!("{:x}", key.sign(payload));
    verifier.verify(payload, &signature)?;
    for invalid in [
        signature.to_ascii_uppercase(),
        signature[..126].to_owned(),
        format!("{signature}00"),
        format!("g{}", &signature[1..]),
    ] {
        assert!(matches!(
            verifier.verify(payload, &invalid),
            Err(TrustError::InvalidSignature)
        ));
    }
    Ok(())
}

#[test]
fn signed_bytes_bind_every_execution_field() -> TestResult {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let host = root.join("host.exe");
    let mut manifest = install(root)?;
    let mut signed = Signed(Vec::new());
    signed.install(root, &manifest)?;
    let expected = format!(
        r#"{{"schema_version":1,"extension_name":"tool-2","reserved_commands":["check"],"binary_rel_path":"bin/tool.exe","binary_sha256":"{SHA256_ABC}","protocol_version":1}}"#
    );
    assert_eq!(manifest.canonical_payload()?, expected.as_bytes());
    fs::write(root.join("unrelated.json"), b"invalid")?;
    fs::create_dir(root.join("node_modules"))?;
    fs::write(root.join("node_modules").join(MANIFEST), b"invalid")?;
    let verified = discover(&host, None, &signed)?;
    assert_eq!(verified.len(), 1);
    manifest.signature = "wrong".into();
    fs::write(root.join(MANIFEST), serde_json::to_vec(&manifest)?)?;
    assert!(matches!(
        discover(&host, None, &signed),
        Err(TrustError::InvalidSignature)
    ));
    manifest.signature = "fixture".into();
    manifest.reserved_commands.push("publish".into());
    fs::write(root.join(MANIFEST), serde_json::to_vec(&manifest)?)?;
    assert!(matches!(
        discover(&host, None, &signed),
        Err(TrustError::InvalidSignature)
    ));

    signed.install(root, &manifest)?;
    fs::write(root.join("bin/tool.exe"), b"tampered")?;
    assert!(matches!(
        discover(&host, None, &signed),
        Err(TrustError::DigestMismatch)
    ));
    assert!(matches!(
        verified[0].interactive_command(&[]),
        Err(TrustError::DigestMismatch)
    ));
    Ok(())
}

#[test]
fn invalid_fields_fail_even_with_a_signature() -> TestResult {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let host = root.join("host.exe");
    let mut manifest = install(root)?;
    let mut signed = Signed(Vec::new());
    for path in [
        "",
        "..",
        "../tool",
        "bin/./tool",
        "bin//tool",
        "./tool",
        "/tool",
        r"C:\tool",
        r"..\tool",
        "file:stream",
        "node_modules/tool",
    ] {
        manifest.binary_rel_path = path.into();
        signed.install(root, &manifest)?;
        assert!(
            matches!(discover(&host, None, &signed), Err(TrustError::InvalidPath)),
            "{path:?}"
        );
    }
    manifest.binary_rel_path = "bin/tool.exe".into();
    for token in ["", ".", "..", "Bad", "x/y", "a b", "a_b"] {
        manifest.extension_name = token.into();
        signed.install(root, &manifest)?;
        assert!(matches!(
            discover(&host, None, &signed),
            Err(TrustError::InvalidManifest(_))
        ));
    }
    manifest.extension_name = "tool".into();
    manifest.reserved_commands = vec!["--help".into()];
    signed.install(root, &manifest)?;
    assert!(matches!(
        discover(&host, None, &signed),
        Err(TrustError::InvalidManifest(_))
    ));
    manifest.reserved_commands.clear();
    manifest.binary_sha256.make_ascii_uppercase();
    signed.install(root, &manifest)?;
    assert!(matches!(
        discover(&host, None, &signed),
        Err(TrustError::InvalidManifest(_))
    ));
    manifest.binary_sha256 = SHA256_ABC.into();
    for (schema, protocol) in [(2, 1), (1, 0)] {
        manifest.schema_version = schema;
        manifest.protocol_version = protocol;
        signed.install(root, &manifest)?;
        assert!(matches!(
            discover(&host, None, &signed),
            Err(TrustError::InvalidManifest(_))
        ));
    }
    assert!(matches!(
        discover(Path::new("host.exe"), None, &signed),
        Err(TrustError::InvalidPath)
    ));
    Ok(())
}

#[test]
fn discovery_orders_roots_and_rejects_duplicate_names_or_commands() -> TestResult {
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let host = first.path().join("host.exe");
    let user = Some(second.path());
    let mut signed = Signed(Vec::new());
    signed.install(first.path(), &install(first.path())?)?;
    let mut other = install(second.path())?;
    other.extension_name = "second".into();
    signed.install(second.path(), &other)?;
    assert!(
        matches!(discover(&host, user, &signed), Err(TrustError::ShadowedCommand(name)) if name == "check")
    );

    other.reserved_commands = vec!["run".into()];
    signed.install(second.path(), &other)?;
    let both = discover(&host, user, &signed)?;
    assert_eq!(both[0].manifest().extension_name, "tool-2");
    assert_eq!(both[1].manifest().extension_name, "second");

    other.extension_name = "tool-2".into();
    signed.install(second.path(), &other)?;
    assert!(
        matches!(discover(&host, user, &signed), Err(TrustError::ShadowedCommand(name)) if name == "tool-2")
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn unsafe_links_and_permissions_fail_before_execution() -> TestResult {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let host = root.join("host.exe");
    let manifest = install(root)?;
    let mut signed = Signed(Vec::new());
    signed.install(root, &manifest)?;
    for (path, mode) in [
        ("bin/tool.exe", 0o777),
        ("bin", 0o775),
        (MANIFEST, 0o666),
        ("", 0o757),
    ] {
        let target = root.join(path);
        let original = fs::metadata(&target)?.permissions();
        fs::set_permissions(&target, fs::Permissions::from_mode(mode))?;
        assert!(
            matches!(
                discover(&host, None, &signed),
                Err(TrustError::InsecurePermissions)
            ),
            "{path}"
        );
        fs::set_permissions(target, original)?;
    }

    let outside = tempfile::tempdir()?;
    let target = outside.path().join("tool.exe");
    executable(&target)?;
    let binary = root.join("bin/tool.exe");
    fs::remove_file(&binary)?;
    symlink(target, &binary)?;
    assert!(matches!(
        discover(&host, None, &signed),
        Err(TrustError::InvalidPath)
    ));
    fs::rename(root.join("bin"), root.join("old"))?;
    symlink(outside.path(), root.join("bin"))?;
    assert!(matches!(
        discover(&host, None, &signed),
        Err(TrustError::InvalidPath)
    ));
    fs::remove_file(root.join("bin"))?;
    fs::rename(root.join("old"), root.join("bin"))?;
    fs::remove_file(&binary)?;
    executable(&binary)?;
    signed.install(outside.path(), &manifest)?;
    fs::remove_file(root.join(MANIFEST))?;
    symlink(outside.path().join(MANIFEST), root.join(MANIFEST))?;
    assert!(matches!(
        discover(&host, None, &signed),
        Err(TrustError::InvalidPath)
    ));
    Ok(())
}
