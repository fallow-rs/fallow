/// `ureq`'s `send_json` sends indented JSON. On a large repository the
/// indentation pushed the inventory upload above the request size cap of the
/// API (#5453). `fallow_connect::http::SendCompactJson` sends compact JSON.
#[test]
fn http_json_bodies_use_compact_serialisation() {
    // Both `ureq` entry points that serialise with `to_vec_pretty`. A bare
    // token also matches a spaced, split or fully qualified call.
    let forbidden = [concat!("send_", "json"), concat!("SendBody::", "from_json")];
    let offenders: Vec<String> = crate::architecture_boundaries::rust_sources_under(["crates"])
        .into_iter()
        .filter(|source_path| {
            let source =
                crate::architecture_boundaries::read_source_without_line_comments(source_path)
                    .unwrap_or_else(|error| panic!("read {source_path}: {error}"));
            forbidden.iter().any(|needle| {
                source.match_indices(needle).any(|(index, _)| {
                    !source[index + needle.len()..]
                        .starts_with(|next: char| next.is_alphanumeric() || next == '_')
                        && !source[..index].ends_with(|previous: char| {
                            previous.is_alphanumeric() || previous == '_'
                        })
                })
            })
        })
        .collect();
    assert!(
        offenders.is_empty(),
        "send JSON request bodies with fallow_connect::http::SendCompactJson, not {forbidden:?}: {offenders:?}"
    );
}

#[test]
fn coverage_debug_output_masks_api_keys() {
    for (source, name) in [
        (include_str!("coverage/analyze.rs"), "AnalyzeArgs"),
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
