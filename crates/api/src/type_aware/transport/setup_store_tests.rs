use std::path::{Path, PathBuf};

use ed25519_dalek::{Signer, SigningKey};
use ml_dsa::{KeyExport as _, Keypair as _, MlDsa65};

use super::discovery::find_setup_companion;
use fallow_engine::type_aware_manifest::{SIDECAR_PACKAGE, WIRE_PROTOCOL_VERSION};
use fallow_engine::type_aware_setup::*;

const CURRENT: &str = env!("CARGO_PKG_VERSION");

pub fn write_install(store: &Path, version: &str, protocol: u32) -> PathBuf {
    let dir = store.join(version);
    std::fs::create_dir_all(&dir).expect("create install directory");
    let manifest = BundleManifest {
        schema_version: BUNDLE_MANIFEST_SCHEMA_VERSION,
        fallow_version: version.to_owned(),
        wire_protocol_version: protocol,
        platform: "linux".to_owned(),
        arch: "x64".to_owned(),
        typescript_version: "7.0.2".to_owned(),
    };
    std::fs::write(
        dir.join(BUNDLE_MANIFEST),
        serde_json::to_vec(&manifest).expect("serialize manifest"),
    )
    .expect("write manifest");
    std::fs::write(dir.join(SIDECAR_PACKAGE), "#!/bin/sh\n").expect("write companion");
    dir
}

#[test]
fn bundle_platform_follows_the_node_platform_and_architecture() {
    let x64 = bundle_platform("darwin", "x64").expect("x64 Node on macOS has a bundle");
    assert_eq!(x64.asset_name(), "fallow-type-aware-darwin-x64.tar.gz");
    let arm = bundle_platform("darwin", "arm64").expect("arm64 Node on macOS has a bundle");
    assert_eq!(arm.asset_name(), "fallow-type-aware-darwin-arm64.tar.gz");
    assert_eq!(
        bundle_platform("linux", "arm64")
            .expect("linux arm64")
            .asset_name(),
        "fallow-type-aware-linux-arm64.tar.gz"
    );

    let windows = bundle_platform("win32", "x64").expect_err("no Windows bundle");
    assert!(windows.contains("npm install --global"), "{windows}");
    let other = bundle_platform("linux", "riscv64").expect_err("no riscv64 bundle");
    assert!(other.contains("linux-riscv64"), "{other}");
    assert!(other.contains("darwin-arm64"), "{other}");
}

#[test]
fn store_root_uses_an_absolute_user_directory_only() {
    let env = |values: &'static [(&'static str, &'static str)]| {
        fallow_process::HostPaths::from_lookup(move |key: &str| {
            values
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| std::ffi::OsString::from(value))
        })
    };
    assert_eq!(store_root_in(&env(&[])), None);
    assert_eq!(store_root_in(&env(&[("HOME", "relative/home")])), None);
    let root = store_root_in(&env(&[
        ("HOME", "/home/user"),
        ("LOCALAPPDATA", "C:\\Users\\user\\AppData\\Local"),
    ]))
    .expect("a home directory gives a store");
    assert!(root.ends_with(Path::new("fallow").join("fallow-type-aware")));
    if cfg!(target_os = "macos") {
        assert_eq!(
            root,
            PathBuf::from("/home/user/Library/Application Support/fallow/fallow-type-aware")
        );
    } else if cfg!(unix) {
        assert_eq!(
            root,
            PathBuf::from("/home/user/.local/share/fallow/fallow-type-aware")
        );
        let xdg = store_root_in(&env(&[("HOME", "/home/user"), ("XDG_DATA_HOME", "/data")]))
            .expect("XDG data directory");
        assert_eq!(xdg, PathBuf::from("/data/fallow/fallow-type-aware"));
    }
}

#[test]
fn selection_prefers_the_running_version_then_the_newest_same_protocol_install() {
    let store = tempfile::tempdir().expect("store");
    write_install(store.path(), "1.2.0", WIRE_PROTOCOL_VERSION);
    write_install(store.path(), "1.10.0", WIRE_PROTOCOL_VERSION);
    write_install(store.path(), "9.0.0", WIRE_PROTOCOL_VERSION + 1);
    let bundles = installed_bundles(store.path());

    let newest = select_bundle(&bundles, "2.0.0", WIRE_PROTOCOL_VERSION).expect("compatible");
    assert_eq!(newest.manifest.fallow_version, "1.10.0");

    write_install(store.path(), "2.0.0", WIRE_PROTOCOL_VERSION);
    let bundles = installed_bundles(store.path());
    let exact = select_bundle(&bundles, "2.0.0", WIRE_PROTOCOL_VERSION).expect("exact");
    assert_eq!(exact.manifest.fallow_version, "2.0.0");

    assert!(select_bundle(&bundles, "2.0.0", WIRE_PROTOCOL_VERSION + 7).is_none());
}

#[test]
fn an_install_whose_directory_does_not_match_its_manifest_is_ignored() {
    let store = tempfile::tempdir().expect("store");
    let dir = write_install(store.path(), CURRENT, WIRE_PROTOCOL_VERSION);
    std::fs::rename(&dir, store.path().join(".partial-install")).expect("rename install");
    std::fs::write(store.path().join("README"), "not an install").expect("write file");
    assert!(installed_bundles(store.path()).is_empty());
    assert!(find_setup_companion(store.path()).is_none());
}

#[test]
fn an_install_of_another_protocol_is_not_discovered() {
    let store = tempfile::tempdir().expect("store");
    write_install(store.path(), CURRENT, WIRE_PROTOCOL_VERSION + 1);
    assert!(find_setup_companion(store.path()).is_none());

    let dir = write_install(store.path(), "0.0.1", WIRE_PROTOCOL_VERSION);
    assert_eq!(
        find_setup_companion(store.path()),
        Some(
            dunce::canonicalize(dir.join(SIDECAR_PACKAGE))
                .expect("canonical companion of the older install")
        )
    );
}

#[cfg(unix)]
#[test]
fn a_linked_companion_in_the_store_is_rejected() {
    let store = tempfile::tempdir().expect("store");
    let dir = write_install(store.path(), CURRENT, WIRE_PROTOCOL_VERSION);
    let outside = tempfile::tempdir().expect("outside");
    let target = outside.path().join(SIDECAR_PACKAGE);
    std::fs::write(&target, "#!/bin/sh\n").expect("write outside companion");
    std::fs::remove_file(dir.join(SIDECAR_PACKAGE)).expect("remove companion");
    std::os::unix::fs::symlink(&target, dir.join(SIDECAR_PACKAGE)).expect("link companion");
    assert!(find_setup_companion(store.path()).is_none());
}

#[test]
fn cleanup_keeps_the_install_that_discovery_uses() {
    let store = tempfile::tempdir().expect("store");
    let older = write_install(store.path(), "0.0.1", WIRE_PROTOCOL_VERSION);
    let other_protocol = write_install(store.path(), "0.0.2", WIRE_PROTOCOL_VERSION + 1);
    let current = write_install(store.path(), CURRENT, WIRE_PROTOCOL_VERSION);

    let plan = cleanup_plan(store.path());
    assert_eq!(plan.keep, Some(current));
    assert_eq!(plan.remove, vec![older, other_protocol]);

    let empty = tempfile::tempdir().expect("empty store");
    assert_eq!(
        cleanup_plan(empty.path()),
        CleanupPlan {
            keep: None,
            remove: Vec::new()
        }
    );
}

fn test_keys(seed: u8) -> (SigningKey, ml_dsa::SigningKey<MlDsa65>, ReleaseKeys) {
    let ed25519 = SigningKey::from_bytes(&[seed; 32]);
    let mldsa65 = ml_dsa::SigningKey::<MlDsa65>::from_seed(&[seed; 32].into());
    let keys = ReleaseKeys {
        ed25519: ed25519.verifying_key().to_bytes(),
        mldsa65: mldsa65
            .verifying_key()
            .to_bytes()
            .as_slice()
            .try_into()
            .expect("an ML-DSA-65 public key has 1952 bytes"),
    };
    (ed25519, mldsa65, keys)
}

fn mldsa65_sign(signer: &ml_dsa::SigningKey<MlDsa65>, data: &[u8]) -> Vec<u8> {
    signer
        .expanded_key()
        .sign_deterministic(data, &[])
        .expect("deterministic ML-DSA-65 signature")
        .encode()
        .to_vec()
}

#[test]
fn bundle_signature_must_match_the_key_and_the_bytes() {
    let (ed25519, mldsa65, keys) = test_keys(7);
    let archive = b"bundle bytes".to_vec();
    let ed_signature = ed25519.sign(&archive).to_bytes();
    let ml_signature = mldsa65_sign(&mldsa65, &archive);
    let both = DetachedSignatures {
        ed25519: &ed_signature,
        mldsa65: Some(&ml_signature),
    };

    assert!(verify_bundle_signature_with_keys(&archive, &both, &keys, CURRENT).is_ok());

    let mut changed = archive.clone();
    changed.push(0);
    assert!(verify_bundle_signature_with_keys(&changed, &both, &keys, CURRENT).is_err());

    let (_, _, other) = test_keys(8);
    assert!(verify_bundle_signature_with_keys(&archive, &both, &other, CURRENT).is_err());

    let short = DetachedSignatures {
        ed25519: &ed_signature[..63],
        mldsa65: Some(&ml_signature),
    };
    let short = verify_bundle_signature_with_keys(&archive, &short, &keys, CURRENT)
        .expect_err("a short signature is rejected");
    assert!(short.contains("63 bytes"), "{short}");

    let release = verify_bundle_signature(&archive, &both)
        .expect_err("a test signature does not match the release key");
    assert!(release.contains("release key"), "{release}");
}

#[test]
fn bundle_without_an_mldsa65_signature_is_refused_for_any_known_version() {
    let (ed25519, _, keys) = test_keys(7);
    let archive = b"bundle bytes".to_vec();
    let ed_signature = ed25519.sign(&archive).to_bytes();
    let ed_only = DetachedSignatures {
        ed25519: &ed_signature,
        mldsa65: None,
    };
    for version in ["3.53.0", "3.54.0"] {
        let error = verify_bundle_signature_with_keys(&archive, &ed_only, &keys, version)
            .expect_err("a bundle with a known version needs an ML-DSA-65 signature");
        assert!(error.contains("ML-DSA-65 signature is missing"), "{error}");
    }
}

#[test]
fn installs_with_the_same_version_core_select_by_version_order_not_by_directory_order() {
    let store = tempfile::tempdir().expect("store");
    write_install(store.path(), "1.2.0-alpha.1", WIRE_PROTOCOL_VERSION);
    write_install(store.path(), "1.2.0-beta.2", WIRE_PROTOCOL_VERSION);
    write_install(store.path(), "1.2.0-beta.10", WIRE_PROTOCOL_VERSION);
    let mut bundles = installed_bundles(store.path());
    let newest = |bundles: &[InstalledBundle]| {
        select_bundle(bundles, "2.0.0", WIRE_PROTOCOL_VERSION)
            .expect("a compatible install")
            .manifest
            .fallow_version
            .clone()
    };
    assert_eq!(newest(&bundles), "1.2.0-beta.10");
    bundles.reverse();
    assert_eq!(newest(&bundles), "1.2.0-beta.10");

    write_install(store.path(), "1.2.0", WIRE_PROTOCOL_VERSION);
    let mut bundles = installed_bundles(store.path());
    assert_eq!(
        newest(&bundles),
        "1.2.0",
        "a release wins over its prereleases"
    );
    bundles.reverse();
    assert_eq!(newest(&bundles), "1.2.0");

    assert_eq!(
        select_bundle(&bundles, "1.2.0-beta.2", WIRE_PROTOCOL_VERSION)
            .expect("the exact version")
            .manifest
            .fallow_version,
        "1.2.0-beta.2",
        "the exact version of the binary wins"
    );
}
