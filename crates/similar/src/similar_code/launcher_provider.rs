//! Provider binary that the `fallow` npm launcher passes in.
//!
//! The npm platform packages of `fallow` do not ship the similar-code
//! companion. A project installs the exact-version `fallow-similar-code`
//! package, and the launcher passes the path of its native binary. Anything
//! that starts `fallow` can set the variable, so the path is accepted only
//! when its detached release signatures verify against the release keys. The
//! check rejects a stale, damaged or unsigned path. It is not a defense
//! against a process that controls the environment or the files of Fallow:
//! such a process can swap the file after the check, or run other code.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::protocol::SIDECAR_BINARY;
use fallow_engine::release_signature::{
    DetachedSignatures, MLDSA65_SIGNATURE_BYTES, MLDSA65_SIGNATURE_SUFFIX, RELEASE_KEYS,
    ReleaseKeys, SIGNATURE_BYTES, verify_release_signatures,
};

/// Environment variable through which the `fallow` npm launcher passes the
/// companion binary.
pub(super) const PROVIDER_ENV: &str = "FALLOW_SIMILAR_CODE_PROVIDER";

const SIGNATURE_SUFFIX: &str = ".sig";
const MAX_PROVIDER_BYTES: u64 = 256 * 1024 * 1024;

/// Public keys that verify an official adapter's provider path.
/// Production builds use `RELEASE_KEYS`. Under the debug-only
/// `test-provider-key` feature, this returns the deterministic keypair for
/// seed `[0xAA; 32]` so non-release integration tests can sign mock providers.
#[cfg(not(feature = "test-provider-key"))]
pub(super) fn adapter_provider_keys() -> ReleaseKeys {
    RELEASE_KEYS
}

#[cfg(feature = "test-provider-key")]
pub(super) fn adapter_provider_keys() -> ReleaseKeys {
    use ml_dsa::{KeyExport as _, Keypair as _};
    let mldsa65 = ml_dsa::SigningKey::<ml_dsa::MlDsa65>::from_seed(&[0xAA; 32].into())
        .verifying_key()
        .to_bytes();
    ReleaseKeys {
        ed25519: [
            0xe7, 0x34, 0xea, 0x6c, 0x2b, 0x62, 0x57, 0xde, 0x72, 0x35, 0x5e, 0x47, 0x2a, 0xa0,
            0x5a, 0x4c, 0x48, 0x7e, 0x6b, 0x46, 0x3c, 0x02, 0x9e, 0xd3, 0x06, 0xdf, 0x2f, 0x01,
            0xb5, 0x63, 0x6b, 0x58,
        ],
        mldsa65: mldsa65
            .as_slice()
            .try_into()
            .unwrap_or([0; fallow_engine::release_signature::MLDSA65_PUBLIC_KEY_BYTES]),
    }
}

/// The verified provider from [`PROVIDER_ENV`], or `None` when it is unset.
pub(super) fn provider_from_env() -> Option<Result<PathBuf, String>> {
    let value = std::env::var_os(PROVIDER_ENV)?;
    Some(
        verified_provider(Path::new(&value), &RELEASE_KEYS, env!("CARGO_PKG_VERSION"))
            .map_err(|error| {
                format!(
                    "{PROVIDER_ENV} was rejected: {error}. Reinstall `fallow-similar-code` at the same version as Fallow, or unset {PROVIDER_ENV}."
                )
            }),
    )
}

#[expect(
    clippy::filetype_is_file,
    reason = "the provider must be a regular file; symlinks and special files are rejected"
)]
/// The provider has the version of the running Fallow, so `version` is that
/// version and selects whether the ML-DSA-65 signature is required.
pub(super) fn verified_provider(
    path: &Path,
    keys: &ReleaseKeys,
    version: &str,
) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!("{} is not an absolute path", path.display()));
    }
    let name = path.file_name().and_then(|name| name.to_str());
    if !name.is_some_and(is_provider_name) {
        return Err(format!(
            "{} is not a `{SIDECAR_BINARY}` executable",
            path.display()
        ));
    }
    let metadata = path
        .symlink_metadata()
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    if !metadata.file_type().is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    if metadata.len() > MAX_PROVIDER_BYTES {
        return Err(format!("{} is larger than expected", path.display()));
    }
    let binary =
        std::fs::read(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let signature = read_signature(&signature_path(path, SIGNATURE_SUFFIX), SIGNATURE_BYTES)?;
    let mldsa65 = read_optional_signature(
        &signature_path(path, MLDSA65_SIGNATURE_SUFFIX),
        MLDSA65_SIGNATURE_BYTES,
    )?;
    let signatures = DetachedSignatures {
        ed25519: &signature,
        mldsa65: mldsa65.as_deref(),
    };
    verify_release_signatures(&binary, &signatures, keys, Some(version)).map_err(|error| {
        format!(
            "the signature of {} does not match the Fallow release key: {error}",
            path.display()
        )
    })?;
    dunce::canonicalize(path).map_err(|error| format!("cannot resolve {}: {error}", path.display()))
}

// Only the exact executable name of this platform. On Windows, the standard
// library starts `<path>.exe` for a path without an extension, so an
// extensionless name would let Fallow check one file and run another.
fn is_provider_name(name: &str) -> bool {
    name.strip_suffix(std::env::consts::EXE_SUFFIX) == Some(SIDECAR_BINARY)
}

fn signature_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(suffix);
    PathBuf::from(name)
}

/// The signature at `path`, or `None` when no file exists there.
fn read_optional_signature(path: &Path, length: usize) -> Result<Option<Vec<u8>>, String> {
    match path.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => read_signature(path, length).map(Some),
    }
}

#[expect(
    clippy::filetype_is_file,
    reason = "the signature must be a regular file; symlinks and special files are rejected"
)]
fn read_signature(path: &Path, length: usize) -> Result<Vec<u8>, String> {
    let metadata = path
        .symlink_metadata()
        .map_err(|error| format!("missing signature {}: {error}", path.display()))?;
    if !metadata.file_type().is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    if metadata.len() != length as u64 {
        return Err(format!(
            "{} has {} bytes, expected {length}",
            path.display(),
            metadata.len()
        ));
    }
    let bytes =
        std::fs::read(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    if bytes.len() != length {
        return Err(format!(
            "{} has {} bytes, expected {length}",
            path.display(),
            bytes.len()
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test fixture construction must fail immediately"
)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};
    use ml_dsa::{KeyExport as _, Keypair as _, MlDsa65};

    use super::*;

    const TEST_SEED: u8 = 7;
    const VERSION: &str = "3.54.0";

    struct TestSigner {
        ed25519: SigningKey,
        mldsa65: ml_dsa::SigningKey<MlDsa65>,
    }

    impl TestSigner {
        fn new(seed: u8) -> Self {
            Self {
                ed25519: SigningKey::from_bytes(&[seed; 32]),
                mldsa65: ml_dsa::SigningKey::<MlDsa65>::from_seed(&[seed; 32].into()),
            }
        }

        fn keys(&self) -> ReleaseKeys {
            ReleaseKeys {
                ed25519: self.ed25519.verifying_key().to_bytes(),
                mldsa65: self
                    .mldsa65
                    .verifying_key()
                    .to_bytes()
                    .as_slice()
                    .try_into()
                    .unwrap(),
            }
        }

        fn mldsa65_sign(&self, data: &[u8]) -> Vec<u8> {
            self.mldsa65
                .expanded_key()
                .sign_deterministic(data, &[])
                .unwrap()
                .encode()
                .to_vec()
        }
    }

    fn provider_name() -> String {
        format!("{SIDECAR_BINARY}{}", std::env::consts::EXE_SUFFIX)
    }

    fn sig(path: &Path) -> PathBuf {
        signature_path(path, SIGNATURE_SUFFIX)
    }

    fn mldsa_sig(path: &Path) -> PathBuf {
        signature_path(path, MLDSA65_SIGNATURE_SUFFIX)
    }

    fn signed_provider(dir: &Path, signer: &TestSigner) -> PathBuf {
        let path = dir.join(provider_name());
        let binary = b"companion binary bytes";
        std::fs::write(&path, binary).unwrap();
        std::fs::write(sig(&path), signer.ed25519.sign(binary).to_bytes()).unwrap();
        std::fs::write(mldsa_sig(&path), signer.mldsa65_sign(binary)).unwrap();
        path
    }

    fn test_key() -> (TestSigner, ReleaseKeys) {
        let signer = TestSigner::new(TEST_SEED);
        let keys = signer.keys();
        (signer, keys)
    }

    #[test]
    fn accepts_a_signed_regular_provider() {
        let dir = tempfile::tempdir().unwrap();
        let (signer, key) = test_key();
        let path = signed_provider(dir.path(), &signer);
        assert_eq!(
            verified_provider(&path, &key, VERSION).unwrap(),
            dunce::canonicalize(&path).unwrap()
        );
    }

    #[test]
    fn rejects_a_provider_signed_by_another_key() {
        let dir = tempfile::tempdir().unwrap();
        let (_, key) = test_key();
        let path = signed_provider(dir.path(), &TestSigner::new(9));
        let error = verified_provider(&path, &key, VERSION).unwrap_err();
        assert!(
            error.contains("does not match the Fallow release key"),
            "{error}"
        );
    }

    #[test]
    fn rejects_a_changed_binary() {
        let dir = tempfile::tempdir().unwrap();
        let (signer, key) = test_key();
        let path = signed_provider(dir.path(), &signer);
        std::fs::write(&path, b"changed bytes").unwrap();
        assert!(verified_provider(&path, &key, VERSION).is_err());
    }

    #[test]
    fn rejects_a_missing_or_short_signature() {
        let dir = tempfile::tempdir().unwrap();
        let (signer, key) = test_key();
        let path = signed_provider(dir.path(), &signer);
        std::fs::write(sig(&path), [0; 10]).unwrap();
        assert!(
            verified_provider(&path, &key, VERSION)
                .unwrap_err()
                .contains("expected 64")
        );
        std::fs::remove_file(sig(&path)).unwrap();
        assert!(
            verified_provider(&path, &key, VERSION)
                .unwrap_err()
                .contains("missing signature")
        );
    }

    #[test]
    fn rejects_a_relative_path_and_another_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let (signer, key) = test_key();
        let path = signed_provider(dir.path(), &signer);
        let name = provider_name();
        let relative = Path::new(&name);
        assert!(
            verified_provider(relative, &key, VERSION)
                .unwrap_err()
                .contains("absolute")
        );
        let other = dir.path().join("node");
        std::fs::copy(&path, &other).unwrap();
        std::fs::copy(sig(&path), sig(&other)).unwrap();
        std::fs::copy(mldsa_sig(&path), mldsa_sig(&other)).unwrap();
        assert!(verified_provider(&other, &key, VERSION).is_err());
    }

    #[test]
    fn accepts_only_the_executable_name_of_this_platform() {
        let exact = format!("{SIDECAR_BINARY}{}", std::env::consts::EXE_SUFFIX);
        assert!(is_provider_name(&exact));
        let other = if std::env::consts::EXE_SUFFIX.is_empty() {
            format!("{SIDECAR_BINARY}.exe")
        } else {
            SIDECAR_BINARY.to_owned()
        };
        assert!(!is_provider_name(&other), "{other}");
    }

    #[test]
    fn rejects_an_oversized_signature_before_it_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let (signer, key) = test_key();
        let path = signed_provider(dir.path(), &signer);
        let file = std::fs::File::create(sig(&path)).unwrap();
        file.set_len(SIGNATURE_BYTES as u64 + 1).unwrap();
        assert!(
            verified_provider(&path, &key, VERSION)
                .unwrap_err()
                .contains("expected 64")
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_symlinked_signature() {
        let dir = tempfile::tempdir().unwrap();
        let (signer, key) = test_key();
        let path = signed_provider(dir.path(), &signer);
        let real = dir.path().join("real.sig");
        std::fs::rename(sig(&path), &real).unwrap();
        std::os::unix::fs::symlink(&real, sig(&path)).unwrap();
        assert!(
            verified_provider(&path, &key, VERSION)
                .unwrap_err()
                .contains("regular file")
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_symlinked_provider() {
        let dir = tempfile::tempdir().unwrap();
        let (signer, key) = test_key();
        let real = tempfile::tempdir().unwrap();
        let target = signed_provider(real.path(), &signer);
        let link = dir.path().join(provider_name());
        std::os::unix::fs::symlink(&target, &link).unwrap();
        std::fs::copy(sig(&target), sig(&link)).unwrap();
        std::fs::copy(mldsa_sig(&target), mldsa_sig(&link)).unwrap();
        assert!(
            verified_provider(&link, &key, VERSION)
                .unwrap_err()
                .contains("regular file")
        );
    }

    #[test]
    fn rejects_a_provider_with_an_mldsa65_signature_of_another_key() {
        let dir = tempfile::tempdir().unwrap();
        let (signer, key) = test_key();
        let path = signed_provider(dir.path(), &signer);
        let other = TestSigner::new(9).mldsa65_sign(b"companion binary bytes");
        std::fs::write(mldsa_sig(&path), other).unwrap();
        for version in [VERSION, "3.53.0"] {
            let error = verified_provider(&path, &key, version).unwrap_err();
            assert!(error.contains("ML-DSA-65"), "{error}");
        }
    }

    #[test]
    fn rejects_an_mldsa65_signature_with_the_wrong_length() {
        let dir = tempfile::tempdir().unwrap();
        let (signer, key) = test_key();
        let path = signed_provider(dir.path(), &signer);
        std::fs::write(mldsa_sig(&path), [0; 64]).unwrap();
        assert!(
            verified_provider(&path, &key, "3.53.0")
                .unwrap_err()
                .contains("expected 3309")
        );
    }

    #[test]
    fn a_missing_mldsa65_signature_is_refused_for_any_known_version() {
        let dir = tempfile::tempdir().unwrap();
        let (signer, key) = test_key();
        let path = signed_provider(dir.path(), &signer);
        std::fs::remove_file(mldsa_sig(&path)).unwrap();
        for version in ["3.53.0", VERSION] {
            let error = verified_provider(&path, &key, version).unwrap_err();
            assert!(error.contains("ML-DSA-65 signature is missing"), "{error}");
        }
    }
}
