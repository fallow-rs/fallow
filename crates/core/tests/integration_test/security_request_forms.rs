//! The forms of request input that `fallow security` traces to a sink.

use std::fmt::Write as _;

use super::common::{create_config_with_rules, enable_security_group};

/// Write each `(path, code)` to a project, and return the paths with a
/// source-backed finding.
fn traced(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("real path");
    let mut index = String::new();
    for (path, code) in files {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
        std::fs::write(&file, code).expect("source file");
        let _ = writeln!(index, "import \"../{path}\";");
    }
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::write(root.join("src/index.js"), index).expect("index");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"forms","type":"module","main":"src/index.js","dependencies":{"next":"16.0.0","hono":"4.0.0","@modelcontextprotocol/server":"2.6.0"}}"#,
    )
    .expect("package.json");
    let config = create_config_with_rules(root.clone(), |rules| {
        enable_security_group(rules, "security-sinks");
    });
    let results = crate::run(&config).expect("analysis should succeed");
    let mut paths: Vec<String> = results
        .security_findings
        .iter()
        .filter(|finding| finding.source_backed)
        .map(|finding| {
            let path = finding.path.strip_prefix(&root).unwrap_or(&finding.path);
            path.to_string_lossy().replace('\\', "/")
        })
        .collect();
    paths.sort_unstable();
    paths.dedup();
    paths
}

#[test]
fn a_const_with_request_input_is_traced() {
    let paths = traced(&[
        (
            "app/a-body/route.js",
            "export async function POST(request) { const body = await request.json(); return fetch(body.url); }",
        ),
        (
            "app/a-catch/route.js",
            "export async function POST(request) { const body = await request.json().catch(() => ({})); return fetch(body.url); }",
        ),
        (
            "app/a-form/route.js",
            r#"export async function POST(request) { const form = await request.formData(); return fetch(form.get("url")); }"#,
        ),
        (
            "src/a-helper.js",
            "export async function run(request) { return fetch((await request.json()).url); }",
        ),
        (
            "src/a-hono.js",
            r#"import { Hono } from "hono"; const app = new Hono(); app.post("/:id", (c) => { const id = c.req.param("id"); return fetch(id); });"#,
        ),
        (
            "src/a-lambda.js",
            "export const handler = async (event) => { const body = JSON.parse(event.body); return fetch(body.url); };",
        ),
        (
            "src/a-control.js",
            "export function h(req, res) { const next = req.query.next; res.redirect(next); }",
        ),
        (
            "src/a-default.js",
            r#"export function h(req, res) { const next = req.query.next || "/"; res.redirect(next); }"#,
        ),
        (
            "src/a-param.js",
            r#"export function h(req, res) { const next = new URL(req.url).searchParams.get("next"); res.redirect(next); }"#,
        ),
        (
            "src/a-param-inline.js",
            r#"export function h(req, res) { res.redirect(new URL(req.url).searchParams.get("next") ?? "/"); }"#,
        ),
        (
            "src/a-url.js",
            "export function h(req) { return fetch(new URL(req.query.url)); }",
        ),
        (
            "src/z-response.js",
            r#"export async function h() { const res = await fetch("https://api.test/x"); const body = await res.json(); return fetch(body.next); }"#,
        ),
        (
            "src/z-parsed.js",
            "export async function h(request) { const body = schema.parse(await request.json()); return fetch(body.url); }",
        ),
        (
            "src/z-login.js",
            r#"export function h(req, res) { res.redirect(new URL("/login", req.url)); }"#,
        ),
        (
            "src/z-own.js",
            r#"export function h(req, res) { const url = new URL(req.url); url.pathname = "/x"; res.redirect(url); }"#,
        ),
        (
            "src/z-port.js",
            "const PORT = process.env.PORT || 3000; console.log(PORT);",
        ),
        (
            "src/z-check.js",
            r#"export function h(req, res) { const next = isSafe(req.query.next) ? req.query.next : "/"; res.redirect(next); }"#,
        ),
    ]);
    assert_eq!(
        paths,
        [
            "app/a-body/route.js",
            "app/a-catch/route.js",
            "app/a-form/route.js",
            "src/a-control.js",
            "src/a-default.js",
            "src/a-helper.js",
            "src/a-hono.js",
            "src/a-lambda.js",
            "src/a-param-inline.js",
            "src/a-param.js",
            "src/a-url.js",
        ]
    );
}

#[test]
fn a_check_clears_only_the_address_that_it_reads() {
    let paths = traced(&[
        (
            "src/a-base.js",
            r#"const OK = ["/a"]; export function h(req, res) { const path = req.query.path; if (!OK.includes(path)) return; res.redirect(new URL(path, req.query.origin)); }"#,
        ),
        (
            "src/a-fields.js",
            r#"const OK = ["a.test"]; export async function h(request) { const body = await request.json(); if (!OK.includes(body.host)) return; return fetch(body.href); }"#,
        ),
        (
            "src/z-guard.js",
            r#"const OK = ["a.test"]; export function h(req) { const u = new URL(req.query.url); if (!OK.includes(u.hostname)) return; return fetch(u); }"#,
        ),
        (
            "src/z-guard-text.js",
            r#"const OK = ["a.test"]; export function h(req) { const u = new URL(req.query.url); if (!OK.includes(u.hostname)) return; return fetch(u.toString()); }"#,
        ),
    ]);
    assert_eq!(paths, ["src/a-base.js", "src/a-fields.js"]);
}

#[test]
fn a_destructure_of_request_input_is_traced() {
    let paths = traced(&[
        (
            "app/b-body/route.js",
            "export async function POST(request) { const { url } = await request.json(); return fetch(url); }",
        ),
        (
            "app/b-nested/route.js",
            "export async function POST(request) { const { data: { url } } = await request.json(); return fetch(url); }",
        ),
        (
            "src/b-express.js",
            "export function h(req, res) { const { next: target } = req.body; res.redirect(target); }",
        ),
        (
            "src/b-hono.js",
            r#"import { Hono } from "hono"; const app = new Hono(); app.post("/", async (c) => { const { url } = await c.req.json(); return fetch(url); });"#,
        ),
        (
            "src/z-response.js",
            r#"export async function h() { const res = await fetch("https://api.test/x"); const { next } = await res.json(); return fetch(next); }"#,
        ),
    ]);
    assert_eq!(
        paths,
        [
            "app/b-body/route.js",
            "app/b-nested/route.js",
            "src/b-express.js",
            "src/b-hono.js",
        ]
    );
}

#[test]
fn current_handler_forms_are_traced() {
    let paths = traced(&[
        (
            "app/a/route.js",
            "export const POST = async (request) => { return fetch(request); };",
        ),
        (
            "app/b/route.js",
            "export const POST = async function (request) { return fetch(request); };",
        ),
        (
            "app/c/route.js",
            "export async function GET(request, { params }) { const { url } = await params; return fetch(url); }",
        ),
        (
            "app/d/route.js",
            "export const GET = async (request, { params }) => fetch((await params).url);",
        ),
        (
            "app/actions.js",
            r#""use server"; export async function save(prevState, formData) { await fetch(formData.get("url")); }"#,
        ),
        (
            "app/arrow-actions.js",
            r#""use server"; export const save = async (formData) => { await fetch(formData.get("url")); };"#,
        ),
        (
            "src/tool.js",
            r#"export const add = (server) => server.registerTool("get", {}, async ({ url }) => fetch(url));"#,
        ),
        (
            "app/helper.js",
            r#"export async function save(formData) { await fetch(formData.get("url")); }"#,
        ),
        (
            "src/post.js",
            "export const post = async (request) => { return fetch(request); };",
        ),
        (
            "src/params.js",
            "export async function get(request, { params }) { const { url } = await params; return fetch(url); }",
        ),
    ]);
    assert_eq!(
        paths,
        [
            "app/a/route.js",
            "app/actions.js",
            "app/arrow-actions.js",
            "app/b/route.js",
            "app/c/route.js",
            "app/d/route.js",
            "src/tool.js",
        ]
    );
}

#[test]
fn a_second_hop_is_traced() {
    let paths = traced(&[
        (
            "app/hop-body/route.js",
            "export async function POST(request) { const body = await request.json(); const url = body.url; return fetch(url); }",
        ),
        (
            "app/hop-key/route.js",
            "export async function POST(request) { const body = await request.json(); const url = (body || {}).url; return fetch(url); }",
        ),
        (
            "src/hop-default.js",
            r#"export function h(req, res) { const raw = req.query.next; const next = raw || "/"; res.redirect(next); }"#,
        ),
        (
            "src/hop-form.js",
            r#"export async function save(formData) { "use server"; const url = formData.get("url"); await fetch(url); }"#,
        ),
        (
            "src/hop-params.js",
            r#"export function h(req, res) { const { searchParams } = new URL(req.url); const next = searchParams.get("next"); res.redirect(next); }"#,
        ),
        (
            "src/z-env.js",
            "export function h() { const env = process.env; const url = env.API_URL; return fetch(url); }",
        ),
        (
            "src/z-context.js",
            r#"import { Hono } from "hono"; const app = new Hono(); app.get("/", (c) => { const user = c.get("user"); return fetch(user); });"#,
        ),
        (
            "src/z-guard.js",
            r#"const OK = ["/a", "/b"]; export function h(req, res) { const raw = req.query.next; if (!OK.includes(raw)) return; const next = raw || "/a"; res.redirect(next); }"#,
        ),
    ]);
    assert_eq!(
        paths,
        [
            "app/hop-body/route.js",
            "app/hop-key/route.js",
            "src/hop-default.js",
            "src/hop-form.js",
            "src/hop-params.js",
        ]
    );
}
