#[test]
fn coverage_debug_output_masks_api_keys() {
    for (source, name) in [
        (include_str!("coverage/analyze_args.rs"), "AnalyzeArgs"),
        (include_str!("coverage/cloud_reads.rs"), "ReviewPacketArgs"),
        (
            include_str!("coverage/cloud_reads.rs"),
            "DeploymentChangesArgs",
        ),
        (
            include_str!("coverage/upload_inventory/mod.rs"),
            "UploadInventoryArgs",
        ),
    ] {
        let start = source
            .split(&format!("Debug for {name}"))
            .nth(1)
            .expect("manual Debug");
        let body = start.split("\n}").next().unwrap();
        assert!(
            body.contains(r#".field("api_key", &self.api_key.as_ref().map(|_| "***"))"#),
            "{name}"
        );
    }
}
