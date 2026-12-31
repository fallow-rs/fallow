//! A `css-broken-reference` finding for an undefined `@keyframes` and a
//! `css-dead-surface` finding for an unused scoped class report the line of
//! the code that causes them. A `fallow-ignore-next-line` comment above that
//! line suppresses the finding.

use std::path::Path;

use crate::common::{git, run_fallow_in_root};

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dir");
    }
    std::fs::write(path, contents).expect("write fixture file");
}

/// A project with `src/main.ts` as its entry point, which imports
/// `stylesheet`, and the file `path` with `contents`.
fn project(stylesheet: &str, path: &str, contents: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"shop","version":"1.0.0","private":true,"main":"src/main.ts"}"#,
    );
    write(root, "src/main.ts", &format!("import \"{stylesheet}\";\n"));
    write(root, path, contents);
    dir
}

/// The `(sub_kind, path, line)` of each styling finding with `code`.
fn styling_findings(root: &Path, code: &str) -> Vec<(String, String, u64)> {
    let output = run_fallow_in_root("health", root, &["--css", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = crate::common::parse_analysis(&output);
    json["styling_findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|finding| finding["code"].as_str() == Some(code))
        .map(|finding| {
            (
                finding["sub_kind"].as_str().unwrap_or_default().to_string(),
                finding["path"].as_str().unwrap_or_default().to_string(),
                finding["line"].as_u64().unwrap_or_default(),
            )
        })
        .collect()
}

fn keyframes_stylesheet(comment: &str) -> String {
    format!(".page {{\n  margin: 0;\n}}\n\n{comment}.toast {{\n  animation: fade-in 1s;\n}}\n")
}

#[test]
fn undefined_keyframes_reports_the_line_of_the_referencing_rule() {
    let dir = project("./app.css", "src/app.css", &keyframes_stylesheet(""));
    assert_eq!(
        styling_findings(dir.path(), "css-broken-reference"),
        vec![(
            "undefined-keyframes".to_string(),
            "src/app.css".to_string(),
            5
        )]
    );
}

#[test]
fn a_comment_above_the_referencing_rule_suppresses_undefined_keyframes() {
    let stylesheet = keyframes_stylesheet("/* fallow-ignore-next-line css-broken-reference */\n");
    let dir = project("./app.css", "src/app.css", &stylesheet);
    assert!(styling_findings(dir.path(), "css-broken-reference").is_empty());
}

fn component(comment: &str) -> String {
    format!(
        "<template>\n  <div class=\"card\"></div>\n</template>\n\n<style scoped>\n\
         .card {{\n  padding: 16px;\n}}\n{comment}.card__badge {{\n  color: green;\n}}\n</style>\n"
    )
}

#[test]
fn scoped_unused_class_reports_the_line_of_the_class() {
    let dir = project("./Card.vue", "src/Card.vue", &component(""));
    assert_eq!(
        styling_findings(dir.path(), "css-dead-surface"),
        vec![(
            "scoped-unused-class".to_string(),
            "src/Card.vue".to_string(),
            9
        )]
    );
}

#[test]
fn a_comment_above_the_class_suppresses_the_scoped_unused_class() {
    let source = component("/* fallow-ignore-next-line css-dead-surface */\n");
    let dir = project("./Card.vue", "src/Card.vue", &source);
    assert!(styling_findings(dir.path(), "css-dead-surface").is_empty());
}

fn two_class_sfc(is_vue: bool, before_alpha: &str, before_beta: &str) -> String {
    let markup = if is_vue {
        "<template>\n  <div class=\"used\"></div>\n</template>\n\n"
    } else {
        "<div class=\"used\"></div>\n\n"
    };
    format!(
        "{markup}<style scoped>\n.used {{\n  padding: 16px;\n}}\n\
         {before_alpha}.alpha {{\n  color: green;\n}}\n\
         {before_beta}.beta {{\n  color: red;\n}}\n</style>\n"
    )
}

struct DeadSurfaceSnapshot {
    findings: Vec<(String, u64, String)>,
    inventory: Vec<Vec<String>>,
}

fn dead_surface_findings_and_inventory(root: &Path) -> DeadSurfaceSnapshot {
    let output = run_fallow_in_root(
        "health",
        root,
        &["--css", "--format", "json", "--quiet", "--no-cache"],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = crate::common::parse_analysis(&output);
    let findings = json["styling_findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|finding| finding["code"].as_str() == Some("css-dead-surface"))
        .map(|finding| {
            (
                finding["path"].as_str().unwrap_or_default().to_string(),
                finding["line"].as_u64().unwrap_or_default(),
                finding["value"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let inventory = json["css_analytics"]["scoped_unused"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            entry["classes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|class| class.as_str().map(str::to_string))
                .collect()
        })
        .collect();
    DeadSurfaceSnapshot {
        findings,
        inventory,
    }
}

#[test]
fn scoped_unused_class_suppression_filters_each_class_independently() {
    let suppress = "/* fallow-ignore-next-line css-dead-surface */\n";
    let expected_inventory = vec![vec!["alpha".to_string(), "beta".to_string()]];

    for (is_vue, import_path, rel_path, alpha_line, beta_line) in [
        (true, "./Card.vue", "src/Card.vue", 9_u64, 12_u64),
        (false, "./Card.svelte", "src/Card.svelte", 7_u64, 10_u64),
    ] {
        // Suppression above `.alpha` hides `.alpha` only and anchors the remaining finding at `.beta`.
        let suppress_alpha = project(import_path, rel_path, &two_class_sfc(is_vue, suppress, ""));
        let snapshot = dead_surface_findings_and_inventory(suppress_alpha.path());
        assert_eq!(
            snapshot.findings,
            vec![(
                rel_path.to_string(),
                beta_line + 1,
                "1 scoped class unused: beta".to_string(),
            )],
            "suppressing .alpha in {rel_path} must keep .beta"
        );
        assert_eq!(snapshot.inventory, expected_inventory);

        // Suppression above `.beta` hides `.beta` only and keeps `.alpha` at its line.
        let suppress_beta = project(import_path, rel_path, &two_class_sfc(is_vue, "", suppress));
        let snapshot = dead_surface_findings_and_inventory(suppress_beta.path());
        assert_eq!(
            snapshot.findings,
            vec![(
                rel_path.to_string(),
                alpha_line,
                "1 scoped class unused: alpha".to_string(),
            )],
            "suppressing .beta in {rel_path} must keep .alpha"
        );
        assert_eq!(snapshot.inventory, expected_inventory);

        // Suppressions above both classes suppress the finding while keeping the inventory.
        let suppress_both = project(
            import_path,
            rel_path,
            &two_class_sfc(is_vue, suppress, suppress),
        );
        let snapshot = dead_surface_findings_and_inventory(suppress_both.path());
        assert!(
            snapshot.findings.is_empty(),
            "both suppressed in {rel_path}"
        );
        assert_eq!(snapshot.inventory, expected_inventory);
    }
}

#[test]
fn suppressing_first_repeated_scoped_class_keeps_later_unsuppressed_occurrence() {
    let suppress = "/* fallow-ignore-next-line css-dead-surface */\n";

    // `.beta` is unused alongside two `.alpha` definitions; suppressing the first
    // `.alpha` must still report both `.alpha` and `.beta`.
    let with_sibling = format!(
        "<template>\n  <div class=\"used\"></div>\n</template>\n\n<style scoped>\n\
         .used {{\n  padding: 16px;\n}}\n.beta {{\n  color: red;\n}}\n\
         {suppress}.alpha {{\n  color: green;\n}}\n.alpha {{\n  color: blue;\n}}\n</style>\n"
    );
    let dir = project("./Card.vue", "src/Card.vue", &with_sibling);
    let snapshot = dead_surface_findings_and_inventory(dir.path());
    assert_eq!(
        snapshot.findings,
        vec![(
            "src/Card.vue".to_string(),
            9,
            "2 scoped classes unused: alpha, beta".to_string(),
        )]
    );
    assert_eq!(
        snapshot.inventory,
        vec![vec!["alpha".to_string(), "beta".to_string()]]
    );

    // When `.alpha` is the only unused class and only its first definition is
    // suppressed, the finding must anchor at the second unsuppressed `.alpha`.
    let repeated_only = format!(
        "<template>\n  <div class=\"used\"></div>\n</template>\n\n<style scoped>\n\
         .used {{\n  padding: 16px;\n}}\n\
         {suppress}.alpha {{\n  color: green;\n}}\n.alpha {{\n  color: blue;\n}}\n</style>\n"
    );
    let dir = project("./Card.vue", "src/Card.vue", &repeated_only);
    let snapshot = dead_surface_findings_and_inventory(dir.path());
    assert_eq!(
        snapshot.findings,
        vec![(
            "src/Card.vue".to_string(),
            13,
            "1 scoped class unused: alpha".to_string(),
        )]
    );
    assert_eq!(snapshot.inventory, vec![vec!["alpha".to_string()]]);
}

fn init_git_repo(root: &Path) {
    git(root, &["init", "-q"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "commit.gpgsign", "false"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "initial"]);
}

fn run_audit_health_new_only(root: &Path, depth_flag: &str) -> crate::common::CommandOutput {
    run_fallow_in_root(
        "audit",
        root,
        &[
            "--base",
            "HEAD",
            "--gate",
            "new-only",
            depth_flag,
            "--only-analyses",
            "health",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    )
}

#[test]
fn audit_new_only_keeps_unchanged_scoped_sibling_inherited_when_first_is_suppressed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"scoped-audit","version":"1.0.0","private":true,"main":"src/main.ts"}"#,
    );
    write(
        root,
        ".fallowrc.json",
        r#"{"rules":{"css-dead-surface":"error"}}"#,
    );
    write(root, "src/main.ts", "import \"./Card.vue\";\n");
    write(
        root,
        "src/Card.vue",
        &two_class_sfc(true, "/* placeholder */\n", ""),
    );
    init_git_repo(root);

    // Replace the placeholder comment with a suppression above `.alpha`.
    write(
        root,
        "src/Card.vue",
        &two_class_sfc(true, "/* fallow-ignore-next-line css-dead-surface */\n", ""),
    );

    for depth_flag in ["--css-deep", "--no-css-deep"] {
        let out = run_audit_health_new_only(root, depth_flag);
        assert_eq!(
            out.code, 0,
            "{depth_flag} must not fail on unchanged sibling .beta: stdout={} stderr={}",
            out.stdout, out.stderr
        );
        let json = crate::common::parse_analysis(&out);
        let findings: Vec<_> = json["complexity"]["styling_findings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| f["sub_kind"] == "scoped-unused-class")
            .collect();
        assert_eq!(findings.len(), 1, "{depth_flag}: {findings:?}");
        assert_eq!(
            findings[0]["introduced"], false,
            "{depth_flag}: {findings:?}"
        );
        assert_eq!(
            findings[0]["value"], "1 scoped class unused: beta",
            "{depth_flag}: {findings:?}"
        );
    }

    // Adding a genuinely new unused class `.gamma` must fail with `introduced: true`.
    write(
        root,
        "src/Card.vue",
        "<template>\n  <div class=\"used\"></div>\n</template>\n\n<style scoped>\n\
         .used {\n  padding: 16px;\n}\n\
         /* fallow-ignore-next-line css-dead-surface */\n.alpha {\n  color: green;\n}\n\
         .beta {\n  color: red;\n}\n.gamma {\n  color: blue;\n}\n</style>\n",
    );
    let added = run_audit_health_new_only(root, "--css-deep");
    assert_eq!(
        added.code, 1,
        "newly added .gamma must fail new-only gate: stdout={} stderr={}",
        added.stdout, added.stderr
    );
    let json = crate::common::parse_analysis(&added);
    let finding = json["complexity"]["styling_findings"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|f| f["sub_kind"] == "scoped-unused-class")
        .expect("scoped-unused-class finding");
    assert_eq!(finding["introduced"], true);
}

#[test]
fn audit_new_only_css_deep_does_not_introduce_token_drift_on_comment_only_edit() {
    // Tailwind 4 @theme comment-only edit.
    let tw_dir = tempfile::tempdir().expect("temp dir");
    let tw_root = tw_dir.path();
    write(
        tw_root,
        "package.json",
        r#"{"name":"tw-audit","private":true,"main":"src/main.ts","dependencies":{"tailwindcss":"4.0.0"}}"#,
    );
    write(
        tw_root,
        ".fallowrc.json",
        r#"{"rules":{"css-token-drift":"error"}}"#,
    );
    write(tw_root, "src/main.ts", "import './theme.css';\n");
    let theme_base = "@theme {\n  --color-zbrand: #f05a28;\n  --color-abrand: rgb(240 90 41);\n}\n";
    write(tw_root, "src/theme.css", theme_base);
    init_git_repo(tw_root);

    write(
        tw_root,
        "src/theme.css",
        &format!("{theme_base}/* note */\n"),
    );
    let tw_out = run_audit_health_new_only(tw_root, "--css-deep");
    assert_eq!(
        tw_out.code, 0,
        "comment-only theme edit must pass new-only: stdout={} stderr={}",
        tw_out.stdout, tw_out.stderr
    );
    let tw_json = crate::common::parse_analysis(&tw_out);
    let tw_drift: Vec<_> = tw_json["complexity"]["styling_findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["code"] == "css-token-drift")
        .collect();
    assert!(!tw_drift.is_empty(), "expected inherited theme token drift");
    assert!(
        tw_drift.iter().all(|f| f["introduced"] == false),
        "comment-only theme edit must not mark token drift introduced: {tw_drift:?}"
    );

    // StyleX cross-file comment-only edit on the earlier-sorting file.
    let sx_dir = tempfile::tempdir().expect("temp dir");
    let sx_root = sx_dir.path();
    write(
        sx_root,
        "package.json",
        r#"{"name":"sx-audit","private":true,"main":"src/main.ts","dependencies":{"@stylexjs/stylex":"0.1.0"}}"#,
    );
    write(
        sx_root,
        ".fallowrc.json",
        r#"{"rules":{"css-token-drift":"error"}}"#,
    );
    write(
        sx_root,
        "src/main.ts",
        "import { baseVars } from './base.stylex';\nimport { featureVars } from './feature.stylex';\nexport const tokens = [baseVars, featureVars];\n",
    );
    let base_src = "import * as stylex from '@stylexjs/stylex';\nexport const baseVars = stylex.unstable_defineVarsNested({ color: { brand: '#33679a' } });\n";
    write(sx_root, "src/base.stylex.ts", base_src);
    write(
        sx_root,
        "src/feature.stylex.ts",
        "import * as stylex from '@stylexjs/stylex';\nexport const featureVars = stylex.unstable_defineVarsNested({ color: { accent: '#33679b' } });\n",
    );
    init_git_repo(sx_root);

    write(
        sx_root,
        "src/base.stylex.ts",
        &format!("{base_src}// note\n"),
    );
    let sx_out = run_audit_health_new_only(sx_root, "--css-deep");
    assert_eq!(
        sx_out.code, 0,
        "comment-only StyleX edit must pass new-only: stdout={} stderr={}",
        sx_out.stdout, sx_out.stderr
    );
    let sx_json = crate::common::parse_analysis(&sx_out);
    let sx_drift: Vec<_> = sx_json["complexity"]["styling_findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["code"] == "css-token-drift")
        .collect();
    assert!(
        !sx_drift.is_empty(),
        "expected inherited StyleX token drift"
    );
    assert!(
        sx_drift.iter().all(|f| f["introduced"] == false),
        "comment-only StyleX edit must not mark token drift introduced: {sx_drift:?}"
    );
}

#[test]
fn scoped_language_skips_leave_plain_css_findings_on_the_original_line() {
    let dir = project(
        "./Card.vue",
        "src/Card.vue",
        r#"<style scoped lang="scss">.hidden { color: red; }</style>
<style lang="scss">.global { color: green; }</style>
<style scoped>:deep(.child) { color: blue; }</style>
<style scoped lang="less">.other { color: red; }</style>
<style scoped>
.stale { color: red; }
</style>"#,
    );
    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &["--css", "--format", "json", "--quiet"],
    );
    let json = crate::common::parse_analysis(&output);
    let summary = &json["css_analytics"]["summary"];
    assert_eq!(summary["scoped_blocks_unchecked"], 2);
    assert_eq!(summary["scoped_unused_classes"], 1);
    assert_eq!(
        styling_findings(dir.path(), "css-dead-surface"),
        vec![(
            "scoped-unused-class".to_string(),
            "src/Card.vue".to_string(),
            6
        )]
    );
}

#[test]
fn skipped_scoped_block_alone_reports_coverage_without_a_grade() {
    let dir = project(
        "./Card.vue",
        "src/Card.vue",
        r#"<style scoped lang="postcss">.card { color: red; }</style>"#,
    );
    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &["--css", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let json = crate::common::parse_analysis(&output);
    assert_eq!(
        json["css_analytics"]["summary"]["scoped_blocks_unchecked"],
        1
    );
    assert!(json["styling_health"].is_null());
    for format in ["human", "markdown"] {
        let output = run_fallow_in_root("health", dir.path(), &["--css", "--format", format]);
        assert!(
            output.stdout.contains(
                "1 scoped style block skipped by the unused-class check (non-CSS language)"
            ),
            "{}",
            output.stdout
        );
    }

    let page = dir.path().join("viz.html");
    let out = page.to_str().expect("utf-8 path");
    let output = run_fallow_in_root("viz", dir.path(), &["--no-open", "--out", out]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let html = std::fs::read_to_string(&page).expect("viz output");
    assert!(
        html.contains(r#""styling":{"availability":{"state":"unavailable""#),
        "a skipped check must not read as a complete styling analysis"
    );
}

#[test]
fn scoped_coverage_alone_does_not_enable_unused_style_export_findings() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"shop","private":true,"main":"src/index.ts","dependencies":{"class-variance-authority":"^0.7.0"}}"#,
    );
    init_git_repo(root);
    write(
        root,
        "src/index.ts",
        "import { used } from './card'; import './Notice.vue'; console.log(used);",
    );
    write(
        root,
        "src/card.ts",
        "import { cva } from 'class-variance-authority'; export const used = 1; export const card = cva('card');",
    );
    write(
        root,
        "src/Notice.vue",
        r#"<style scoped lang="postcss">.unused { color: red; }</style>"#,
    );

    let audit = || run_fallow_in_root("audit", root, &["--base", "HEAD", "--css-deep"]);
    let skipped = audit().stdout;
    assert!(
        skipped.contains("1 scoped style block skipped"),
        "{skipped}"
    );
    assert!(!skipped.contains("css-dead-surface"), "{skipped}");

    // A real stylesheet enables the existing unused CVA binding check.
    write(
        root,
        "src/Notice.vue",
        "<style>.card { color: red; }</style>",
    );
    let checked = audit().stdout;
    assert!(checked.contains("css-dead-surface"), "{checked}");
    assert!(!checked.contains("scoped style block skipped"), "{checked}");
}
