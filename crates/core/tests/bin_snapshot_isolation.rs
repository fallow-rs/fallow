//! Snapshot guards affect the whole process. Keep this test in a separate test binary.

use fallow_config::{PackageJson, begin_snapshot_manifest_read_pass};
use fallow_core::BinScanGuard;
use fallow_core::discover::ListingScope;
use fallow_core::plugins::registry::workspace_activation_dependencies;

#[test]
fn overlapping_snapshots_read_their_own_package_binaries() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let package = root.join("node_modules/tool-owner");
    std::fs::create_dir_all(&package)?;
    let manifest = package.join("package.json");
    let workspace = root.join("workspace");
    std::fs::create_dir(&workspace)?;
    let before = PackageJson::parse(r#"{"scripts":{"build":"old-command"}}"#)?;
    let after = PackageJson::parse(r#"{"scripts":{"build":"new-command"}}"#)?;
    let dependencies = ["tool-owner".to_owned()];
    let active =
        |pkg| workspace_activation_dependencies(pkg, &workspace, root, &dependencies, false);

    std::fs::write(&manifest, r#"{"bin":{"old-command":"./index.js"}}"#)?;
    let _first_snapshot = begin_snapshot_manifest_read_pass();
    let _first_listing = ListingScope::open();
    let first_scan = BinScanGuard::default();
    assert_eq!(active(&before), dependencies);

    std::fs::write(&manifest, r#"{"bin":{"new-command":"./index.js"}}"#)?;
    assert_eq!(
        active(&before),
        dependencies,
        "the first scan still holds its map"
    );

    std::thread::scope(|scope| {
        scope.spawn(|| {
            let _second_snapshot = begin_snapshot_manifest_read_pass();
            let _second_listing = ListingScope::open();
            let _second_scan = BinScanGuard::default();
            assert_eq!(active(&after), dependencies);
            assert!(active(&before).is_empty());
        });
    });
    drop(first_scan);
    Ok(())
}
