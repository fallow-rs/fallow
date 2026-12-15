use super::*;
use std::path::{Path, PathBuf};

#[test]
fn byte_units_change_at_powers_of_1024() {
    use fallow_output::host::format_entry_weight_bytes;

    assert_eq!(format_entry_weight_bytes(1536), "1.5 KiB");
    assert_eq!(format_entry_weight_bytes(1_073_741_824), "1024.0 MiB");

    assert_eq!(format_bytes(0), "0 B");
    assert_eq!(format_bytes(1023), "1023 B");
    assert_eq!(format_bytes(1024), "1 KiB");
    assert_eq!(format_bytes(2048), "2 KiB");
    assert_eq!(format_bytes(1_048_576), "1.0 MiB");
    assert_eq!(format_bytes(10_485_760), "10.0 MiB");
    assert_eq!(format_bytes(1_073_741_824), "1.0 GiB");
}

fn test_context<'a>(root: &'a Path, rules: &'a RulesConfig) -> ReportContext<'a> {
    ReportContext {
        package_baselines: &[],
        baseline_staleness: None,
        finding_id_query: None,
        gate_outcomes: None,
        failed_parse_files: 0,
        root,
        rules,
        workspace_diagnostics: &[],
        elapsed: Duration::default(),
        quiet: true,
        explain: false,
        type_aware: None,
        type_aware_scope: None,
        group_by: None,
        top: None,
        summary: false,
        summary_heading: false,
        show_explain_tip: false,
        baseline_matched: None,
        config_fixable: false,
        skip_score_and_trend: false,
        css_requested: false,
        json_style: crate::json_style::JsonStyle::Compact,
        include_fragments: true,
        architecture_layout: ArchitectureLayout::Embedded,
    }
}

#[test]
fn normalize_uri_mixed_slashes() {
    assert_eq!(normalize_uri("src\\utils/index.ts"), "src/utils/index.ts");
}

#[test]
fn relative_path_strips_root_prefix() {
    let root = Path::new("/project");
    let path = Path::new("/project/src/utils.ts");
    assert_eq!(relative_path(path, root), Path::new("src/utils.ts"));
}

#[test]
fn format_display_path_collides_in_nx_layout_renders_full_relative() {
    let root = Path::new("/project");
    let server = Path::new("/project/apps/server/src/index.ts");
    let client = Path::new("/project/apps/client/src/index.ts");
    assert_eq!(
        format_display_path(server, root),
        "apps/server/src/index.ts"
    );
    assert_eq!(
        format_display_path(client, root),
        "apps/client/src/index.ts"
    );
}

#[test]
fn format_display_path_falls_back_to_full_path_when_root_does_not_prefix() {
    let root = Path::new("/other");
    let path = Path::new("/project/src/utils.ts");
    let rendered = format_display_path(path, root);
    assert!(rendered.contains("project"));
    assert!(rendered.ends_with("utils.ts"));
    assert!(!rendered.contains('\\'));
}

#[test]
fn format_display_path_normalizes_backslashes_to_forward_slashes() {
    let root = Path::new("/project");
    let path = Path::new("/project/src/sub\\file.ts");
    let rendered = format_display_path(path, root);
    assert!(
        !rendered.contains('\\'),
        "backslashes must be normalized: {rendered}"
    );
}

#[test]
fn relative_uri_no_common_prefix_returns_full() {
    let root = PathBuf::from("/other");
    let path = PathBuf::from("/project/src/utils.ts");
    let uri = relative_uri(&path, &root);
    assert!(uri.contains("project"));
    assert!(uri.contains("utils.ts"));
}

#[test]
fn normalize_uri_multiple_dynamic_segments() {
    assert_eq!(
        normalize_uri("app/[lang]/posts/[id]"),
        "app/%5Blang%5D/posts/%5Bid%5D"
    );
}

#[test]
fn relative_path_partial_name_match_not_stripped() {
    let root = Path::new("/project");
    let path = Path::new("/project-two/src/a.ts");
    assert_eq!(relative_path(path, root), path);
}

#[test]
fn relative_uri_combines_stripping_and_encoding() {
    let root = PathBuf::from("/project");
    let path = root.join("src/app/[slug]/page.tsx");
    let uri = relative_uri(&path, &root);
    assert_eq!(uri, "src/app/%5Bslug%5D/page.tsx");
    assert!(!uri.starts_with('/'));
}

#[test]
fn severity_to_level_is_const_evaluable() {
    const LEVEL_FROM_ERROR: Level = severity_to_level(Severity::Error);
    const LEVEL_FROM_WARN: Level = severity_to_level(Severity::Warn);
    const LEVEL_FROM_OFF: Level = severity_to_level(Severity::Off);
    assert!(matches!(LEVEL_FROM_ERROR, Level::Error));
    assert!(matches!(LEVEL_FROM_WARN, Level::Warn));
    assert!(matches!(LEVEL_FROM_OFF, Level::Info));
}

#[test]
fn print_results_rejects_badge_for_dead_code_reports() {
    let root = Path::new("/project");
    let rules = RulesConfig::default();
    let ctx = test_context(root, &rules);

    let code = print_results(&AnalysisResults::default(), &ctx, OutputFormat::Badge, None);

    assert_eq!(code, exit_invalid_input());
}

#[test]
fn print_duplication_report_rejects_badge_format() {
    let root = Path::new("/project");
    let rules = RulesConfig::default();
    let ctx = test_context(root, &rules);

    let code = print_duplication_report(&DuplicationReport::default(), &ctx, OutputFormat::Badge);

    assert_eq!(code, exit_invalid_input());
}

#[test]
fn elide_common_prefix_partial_shared() {
    assert_eq!(
        elide_common_prefix("src/components/A.tsx", "src/utils/B.tsx"),
        "utils/B.tsx"
    );
}

#[test]
fn elide_common_prefix_no_shared() {
    assert_eq!(
        elide_common_prefix("pkg-a/src/A.tsx", "pkg-b/src/B.tsx"),
        "pkg-b/src/B.tsx"
    );
}

#[test]
fn split_dir_filename_with_dir() {
    let (dir, file) = split_dir_filename("src/utils/index.ts");
    assert_eq!(dir, "src/utils/");
    assert_eq!(file, "index.ts");
}

#[test]
fn split_dir_filename_no_dir() {
    let (dir, file) = split_dir_filename("file.ts");
    assert_eq!(dir, "");
    assert_eq!(file, "file.ts");
}

#[test]
fn plural_zero_is_plural() {
    assert_eq!(plural(0), "s");
}

#[test]
fn plural_one_is_singular() {
    assert_eq!(plural(1), "");
}

#[test]
fn elide_common_prefix_empty_base() {
    assert_eq!(elide_common_prefix("", "src/foo.ts"), "src/foo.ts");
}

#[test]
fn elide_common_prefix_empty_target() {
    assert_eq!(elide_common_prefix("src/foo.ts", ""), "");
}

#[test]
fn elide_common_prefix_partial_filename_match_not_stripped() {
    assert_eq!(
        elide_common_prefix("src/App.tsx", "src/AppUtils.tsx"),
        "AppUtils.tsx"
    );
}

#[test]
fn emit_json_returns_success_for_valid_value() {
    let _guard = crate::report::sink_test_guard();
    let value = serde_json::json!({"key": "value"});
    let code = emit_json(&value, "test");
    assert_eq!(code, ExitCode::SUCCESS);
}

mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// split_dir_filename always reconstructs the original path.
        #[test]
        fn split_dir_filename_reconstructs_path(path in "[a-zA-Z0-9_./\\-]{0,100}") {
            let (dir, file) = split_dir_filename(&path);
            let reconstructed = format!("{dir}{file}");
            prop_assert_eq!(
                reconstructed, path,
                "dir+file should reconstruct the original path"
            );
        }

        /// elide_common_prefix always returns a suffix of or equal to target.
        #[test]
        fn elide_common_prefix_returns_suffix_of_target(
            base in "[a-zA-Z0-9_./]{0,50}",
            target in "[a-zA-Z0-9_./]{0,50}",
        ) {
            let result = elide_common_prefix(&base, &target);
            prop_assert!(
                target.ends_with(result),
                "Result {:?} should be a suffix of target {:?}",
                result, target
            );
        }

    }
}
