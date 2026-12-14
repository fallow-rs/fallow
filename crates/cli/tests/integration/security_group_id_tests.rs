//! `stable_group_id` joins the client-server leaks that several client files
//! get from one shared module (issue #6096).
//!
//! The fixture is a React Router project. Three routes import a shared
//! component that re-exports a `.server` module, two routes import a helper
//! that reads a secret, one route imports the `.server` module directly, and
//! two routes import a shared component with a file-level suppression.

#![expect(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

use std::path::Path;

use crate::common::{parse_json, run_fallow_in_root, run_fallow_raw};

const ROUTES: [&str; 8] = ["a", "b", "c", "s1", "s2", "direct", "x1", "x2"];

fn write(root: &Path, path: &str, source: &str) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().expect("parent dir")).expect("create dir");
    std::fs::write(file, source).expect("write source");
}

fn route_importing(name: &str, from: &str) -> String {
    format!(
        "import {{ {name} }} from '{from}'\n\nexport default function R() {{\n\treturn <p>{{String({name})}}</p>\n}}\n"
    )
}

fn write_project(root: &Path) {
    write(
        root,
        "package.json",
        r#"{ "name": "group-id", "private": true, "type": "module", "dependencies": { "react": "^19.0.0", "react-router": "^8.5.3" }, "devDependencies": { "@react-router/dev": "^8.5.3" } }"#,
    );
    write(
        root,
        "app/root.tsx",
        "import { Outlet } from 'react-router'\n\nexport default function App() {\n\treturn <Outlet />\n}\n",
    );
    let routes = ROUTES
        .iter()
        .map(|name| format!("route('{name}', 'routes/{name}.tsx')"))
        .collect::<Vec<_>>()
        .join(", ");
    write(
        root,
        "app/routes.ts",
        &format!(
            "import {{ route, type RouteConfig }} from '@react-router/dev/routes'\n\nexport default [{routes}] satisfies RouteConfig\n"
        ),
    );
    write(
        root,
        "app/utils/config.server.ts",
        "export function getConfig() {\n\treturn { region: 'nz' }\n}\n",
    );
    write(
        root,
        "app/utils/keys.ts",
        "export function apiKey() {\n\treturn process.env.API_SECRET_KEY\n}\n",
    );
    write(
        root,
        "app/components/failure.tsx",
        "export function Failure() {\n\treturn <p />\n}\n\nexport { getConfig } from '../utils/config.server'\n",
    );
    write(
        root,
        "app/components/supp.tsx",
        "// fallow-ignore-file security-client-server-leak\nexport function Supp() {\n\treturn <p />\n}\n\nexport { getConfig } from '../utils/config.server'\n",
    );
    for name in ["a", "b", "c"] {
        write(
            root,
            &format!("app/routes/{name}.tsx"),
            &route_importing("Failure", "../components/failure"),
        );
    }
    for name in ["s1", "s2"] {
        write(
            root,
            &format!("app/routes/{name}.tsx"),
            &route_importing("apiKey", "../utils/keys"),
        );
    }
    for name in ["x1", "x2"] {
        write(
            root,
            &format!("app/routes/{name}.tsx"),
            &route_importing("Supp", "../components/supp"),
        );
    }
    write(
        root,
        "app/routes/direct.tsx",
        &route_importing("getConfig", "../utils/config.server"),
    );
}

fn security_json(root: &Path) -> (String, Vec<serde_json::Value>) {
    let output = run_fallow_in_root(
        "security",
        root,
        &["--candidates", "--no-cache", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let findings = crate::common::parse_analysis(&output)["security_findings"]
        .as_array()
        .expect("findings array")
        .clone();
    (output.stdout, findings)
}

fn finding_for<'a>(findings: &'a [serde_json::Value], route: &str) -> &'a serde_json::Value {
    let path = format!("app/routes/{route}.tsx");
    findings
        .iter()
        .find(|finding| finding["path"] == path.as_str())
        .unwrap_or_else(|| panic!("no finding for {path}"))
}

#[test]
fn shared_module_leaks_share_one_group_id() {
    let project = tempfile::tempdir().expect("project dir");
    write_project(project.path());
    let (_, findings) = security_json(project.path());

    let paths: Vec<&str> = findings
        .iter()
        .map(|finding| finding["path"].as_str().expect("path"))
        .collect();
    // A file-level suppression in the shared module covers every route that
    // reaches the sink through it.
    assert!(
        !paths
            .iter()
            .any(|path| path.ends_with("/x1.tsx") || path.ends_with("/x2.tsx")),
        "paths: {paths:?}"
    );

    let group = |route: &str| finding_for(&findings, route)["stable_group_id"].clone();
    let server_group = group("a");
    assert!(
        server_group
            .as_str()
            .is_some_and(|id| id.starts_with("secg1:")),
        "group: {server_group}"
    );
    assert_eq!(group("b"), server_group);
    assert_eq!(group("c"), server_group);
    let secret_group = group("s1");
    assert!(secret_group.is_string());
    assert_eq!(group("s2"), secret_group);
    assert_ne!(secret_group, server_group);
    // A direct import has no shared module, so it has no group.
    assert!(group("direct").is_null());

    // Each route keeps its own stable_finding_id.
    let a_id = &finding_for(&findings, "a")["stable_finding_id"];
    assert_ne!(a_id, &finding_for(&findings, "b")["stable_finding_id"]);

    // A grouped candidate also offers the suppression in the shared module.
    assert_eq!(
        finding_for(&findings, "a")["actions"]
            .as_array()
            .expect("actions")
            .len(),
        2
    );
    assert_eq!(
        finding_for(&findings, "direct")["actions"]
            .as_array()
            .expect("actions")
            .len(),
        1
    );

    // A route that starts to import the shared module joins the group.
    write(
        project.path(),
        "app/routes/s2.tsx",
        &route_importing("Failure", "../components/failure"),
    );
    let (_, findings) = security_json(project.path());
    assert_eq!(
        finding_for(&findings, "s2")["stable_group_id"],
        server_group
    );
    assert_eq!(finding_for(&findings, "a")["stable_finding_id"], *a_id);
}

#[test]
fn survivors_applies_a_group_verdict_to_each_member() {
    let project = tempfile::tempdir().expect("project dir");
    write_project(project.path());
    let (stdout, findings) = security_json(project.path());
    let id = |route: &str, field: &str| finding_for(&findings, route)[field].clone();

    let dir = tempfile::tempdir().expect("temp dir");
    let candidates = dir.path().join("candidates.json");
    let verdicts = dir.path().join("verdicts.json");
    std::fs::write(&candidates, stdout).expect("write candidates");
    std::fs::write(
        &verdicts,
        serde_json::json!([
            {"schema_version": "fallow-security-verdict/v1", "finding_id": id("a", "stable_group_id"), "verdict": "dismissed"},
            {"schema_version": "fallow-security-verdict/v1", "finding_id": id("s1", "stable_group_id"), "verdict": "dismissed"},
            // A verdict for one candidate wins over the verdict for its group.
            {"schema_version": "fallow-security-verdict/v1", "finding_id": id("s2", "stable_finding_id"), "verdict": "survivor"},
            {"schema_version": "fallow-security-verdict/v1", "finding_id": id("direct", "stable_finding_id"), "verdict": "dismissed"}
        ])
        .to_string(),
    )
    .expect("write verdicts");
    let run = |format: &str| {
        run_fallow_raw(&[
            "security",
            "survivors",
            "--candidates",
            &candidates.to_string_lossy(),
            "--verdicts",
            &verdicts.to_string_lossy(),
            "--require-verdict-for-each-candidate",
            "--format",
            format,
        ])
    };
    let human = run("human");
    assert_eq!(human.code, 0, "stderr: {}", human.stderr);
    assert!(
        human.stdout.contains("Verdicts: 6/6 candidates covered"),
        "stdout: {}",
        human.stdout
    );
    let survivors = run("json");
    assert_eq!(survivors.code, 0, "stderr: {}", survivors.stderr);
    let survivors = parse_json(&survivors);
    assert_eq!(survivors["summary"]["unverdicted"], 0);
    assert_eq!(survivors["summary"]["dismissed"], 5);
    let retained = survivors["survivors"].as_object().expect("survivor map");
    assert_eq!(retained.len(), 1);
    assert!(retained.contains_key(id("s2", "finding_id").as_str().expect("finding id")));
}

const MARKER: &str = "// fallow-ignore-file security-client-server-leak\n";

fn write_client_project(root: &Path, files: &[(&str, &str)]) {
    write(
        root,
        "package.json",
        r#"{ "name": "client-cone", "private": true, "type": "module", "main": "src/client.js" }"#,
    );
    for (path, source) in files {
        write(root, path, source);
    }
}

#[test]
fn suppression_in_shared_module_keeps_the_blind_spot_count() {
    let shared = "import { backend } from './backend.js'\nexport const shared = backend\n";
    let files = |shared: &str| {
        let project = tempfile::tempdir().expect("project dir");
        write_client_project(
            project.path(),
            &[
                (
                    "src/client.js",
                    "'use client'\nimport { shared } from './shared.js'\nexport const c = shared\n",
                ),
                ("src/shared.js", shared),
                (
                    "src/backend.js",
                    "import fs from 'node:fs'\nexport const backend = fs\nexport const load = (n) => import(`./x/${n}.js`)\n",
                ),
            ],
        );
        let output = run_fallow_in_root(
            "security",
            project.path(),
            &["--candidates", "--no-cache", "--format", "json", "--quiet"],
        );
        let json = crate::common::parse_analysis(&output);
        (
            json["security_findings"]
                .as_array()
                .expect("findings")
                .len(),
            json["unresolved_edge_files"].clone(),
        )
    };
    assert_eq!(files(shared), (1, serde_json::json!(1)));
    // The suppression hides the candidate, but the cone still walks the
    // backend module, so its dynamic import stays in the blind-spot count.
    assert_eq!(
        files(&format!("{MARKER}{shared}")),
        (0, serde_json::json!(1))
    );
}

#[test]
fn shared_module_suppression_without_a_runnable_secret_is_stale() {
    let project = tempfile::tempdir().expect("project dir");
    write_client_project(
        project.path(),
        &[
            (
                "src/client.js",
                "'use client'\nimport { safe } from './keys.js'\nexport const c = safe\n",
            ),
            (
                "src/keys.js",
                &format!(
                    "{MARKER}export const safe = 1\nexport function key() {{ return process.env.API_SECRET_KEY }}\n"
                ),
            ),
            (
                ".fallowrc.json",
                r#"{ "rules": { "security-client-server-leak": "warn", "stale-suppressions": "warn" } }"#,
            ),
        ],
    );
    let output = run_fallow_in_root(
        "dead-code",
        project.path(),
        &["--no-cache", "--format", "json", "--quiet"],
    );
    let stale = crate::common::parse_analysis(&output)["stale_suppressions"].clone();
    // The client file never runs `key()`, so the marker hides no candidate.
    assert!(
        stale
            .as_array()
            .is_some_and(|entries| entries.iter().any(|entry| entry["path"] == "src/keys.js")),
        "stale: {stale}"
    );
}

#[test]
fn shared_module_suppression_with_a_self_import_terminates() {
    let project = tempfile::tempdir().expect("project dir");
    write_client_project(
        project.path(),
        &[
            (
                "src/client.js",
                "'use client'\nimport { shared } from './shared.js'\nexport const c = shared\n",
            ),
            (
                "src/shared.js",
                &format!(
                    "{MARKER}import {{ backend }} from './backend.js'\nexport const shared = backend\n"
                ),
            ),
            // The server-only module imports itself, so the cone sees an
            // unsuppressed edge into it from the module itself.
            (
                "src/backend.js",
                "import fs from 'node:fs'\nimport * as self from './backend.js'\nexport const backend = [fs, self]\n",
            ),
        ],
    );
    let output = run_fallow_in_root(
        "security",
        project.path(),
        &["--candidates", "--no-cache", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let findings = crate::common::parse_analysis(&output)["security_findings"].clone();
    assert_eq!(findings, serde_json::json!([]), "findings: {findings}");
}
