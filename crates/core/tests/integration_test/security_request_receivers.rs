//! Integration coverage for project-configured security request receivers
//! (issue #1125).

use fallow_core::results::{AnalysisResults, SecurityFinding, TaintConfidence};

use super::common::{create_config_with_rules, fixture_path};

const FIXTURE: &str = "security-request-receivers-1125";
const HANDLERS: &str = "src/handlers.ts";

fn analyze_with_request_receivers(receivers: Vec<&str>) -> AnalysisResults {
    let root = fixture_path(FIXTURE);
    let mut config = create_config_with_rules(root, |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    config.security.request_receivers = receivers.into_iter().map(str::to_string).collect();
    crate::run(&config).expect("analysis should succeed")
}

fn line_of(needle: &str) -> u32 {
    let path = fixture_path(FIXTURE).join(HANDLERS);
    let source = std::fs::read_to_string(&path).expect("fixture file readable");
    let idx = source
        .lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("`{needle}` not found in {HANDLERS}"));
    u32::try_from(idx + 1).expect("line fits u32")
}

fn sink_on_line<'a>(results: &'a AnalysisResults, needle: &str) -> &'a SecurityFinding {
    let line = line_of(needle);
    results
        .security_findings
        .iter()
        .find(|finding| finding.line == line)
        .unwrap_or_else(|| panic!("expected security finding on line {line} for `{needle}`"))
}

#[test]
fn configured_receiver_makes_binding_source_backed() {
    let results = analyze_with_request_receivers(vec!["h"]);
    let finding = sink_on_line(&results, "alias-binding");

    assert!(
        finding.source_backed,
        "h.query should become a source-backed HTTP request input when configured"
    );
    assert_eq!(
        finding.candidate.source_kind.as_deref(),
        Some("http-request-input")
    );
    let reachability = finding
        .reachability
        .as_ref()
        .expect("source-backed finding should have reachability metadata");
    assert!(
        reachability.reachable_from_untrusted_source,
        "configured receiver should seed untrusted-source reachability"
    );
    assert_eq!(
        reachability.taint_confidence,
        Some(TaintConfidence::ArgLevel)
    );
}

#[test]
fn configured_receiver_applies_to_direct_sink_argument_paths() {
    let results = analyze_with_request_receivers(vec!["httpreq"]);
    let finding = sink_on_line(&results, "alias-direct");

    assert!(
        finding.source_backed,
        "httpReq.body inside the sink argument should use configured receivers too"
    );
    assert_eq!(
        finding.candidate.source_kind.as_deref(),
        Some("http-request-input")
    );
    let reachability = finding
        .reachability
        .as_ref()
        .expect("source-backed finding should have reachability metadata");
    assert!(
        reachability.reachable_from_untrusted_source,
        "direct configured source should seed untrusted-source reachability"
    );
    assert_eq!(
        reachability.taint_confidence,
        Some(TaintConfidence::ArgLevel)
    );
}

#[test]
fn absent_config_keeps_custom_receivers_non_source_backed() {
    let results = analyze_with_request_receivers(Vec::new());
    let finding = sink_on_line(&results, "alias-binding");

    assert!(
        !finding.source_backed,
        "h.query should not be source-backed without requestReceivers config"
    );
}

#[test]
fn built_in_receivers_still_work_without_config() {
    let results = analyze_with_request_receivers(Vec::new());
    let finding = sink_on_line(&results, "built-in");

    assert!(
        finding.source_backed,
        "req.params should remain source-backed without requestReceivers config"
    );
}

#[test]
fn optional_chaining_on_request_and_rpc_param_object_produces_source_backed_candidates() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"optional-chain-security","main":"src/index.ts","dependencies":{"express":"^4.19.0","@trpc/server":"^11.0.0","@orpc/server":"^1.0.0"}}"#,
    )
    .expect("package.json");
    let source = r#"import express from "express";
import { exec } from "node:child_process";
import { initTRPC } from "@trpc/server";
import { os } from "@orpc/server";

const app = express();
app.get("/req-opt", (req, _res) => { exec(req.query?.cmd); });
app.get("/req-nested", (req, _res) => { exec(req?.body?.user?.name); });

const t = initTRPC.create();
export const router = t.router({
  directOpt: t.procedure.mutation((opts) => { exec(opts.input?.cmd); }),
  nestedOpt: t.procedure.mutation((opts) => { exec(opts?.input?.cmd); }),
  localOpt: t.procedure.mutation((opts) => { const c = opts.input?.cmd; exec(c); }),
  destructureOpt: t.procedure.mutation((opts) => { const { d } = opts?.input; exec(d); }),
  safeIdLog: t.procedure.mutation((opts) => { console.log(opts.input?.userId); }),
  safePickAssign: t.procedure.mutation((opts) => { Object.assign({}, opts.input?.pick("a")); }),
  safeCtx: t.procedure.mutation((opts) => { exec(opts.ctx?.user); }),
});

export const orpcProc = os.handler((opts) => {
  exec(opts.input?.cmd);
  const w = opts?.input;
  exec(w.cmd);
  console.log({ userId: opts.input?.userId });
  Object.assign({}, opts.input?.pick("a"));
  exec(opts.ctx?.user);
});
"#;
    std::fs::write(root.join("src/index.ts"), source).expect("index.ts");

    let config = create_config_with_rules(root.to_path_buf(), |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    let results = crate::run(&config).expect("analysis should succeed");

    let source_backed_lines: Vec<u32> = results
        .security_findings
        .iter()
        .filter(|finding| finding.source_backed)
        .map(|finding| finding.line)
        .collect();

    let line_for = |needle: &str| -> u32 {
        let idx = source
            .lines()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("`{needle}` not found"));
        u32::try_from(idx + 1).expect("line fits u32")
    };

    for expected in [
        "req.query?.cmd",
        "req?.body?.user?.name",
        "directOpt:",
        "nestedOpt:",
        "localOpt:",
        "destructureOpt:",
        "  exec(opts.input?.cmd);",
        "  exec(w.cmd);",
    ] {
        assert!(
            source_backed_lines.contains(&line_for(expected)),
            "expected `{expected}` to be source-backed, got lines {source_backed_lines:?}"
        );
    }

    for excluded in [
        "safeIdLog:",
        "safePickAssign:",
        "safeCtx:",
        "console.log({ userId: opts.input?.userId });",
        "Object.assign({}, opts.input?.pick(\"a\"));",
        "  exec(opts.ctx?.user);",
    ] {
        assert!(
            !source_backed_lines.contains(&line_for(excluded)),
            "`{excluded}` must not produce a source-backed finding, got lines {source_backed_lines:?}"
        );
    }
}
