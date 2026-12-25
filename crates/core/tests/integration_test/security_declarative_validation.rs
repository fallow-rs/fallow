//! Integration tests for declarative validation controls (#1094).

use fallow_core::results::{AnalysisResults, SecurityFindingKind};

use super::common::{create_config_with_rules, fixture_path};

fn analyze_fixture(name: &str) -> AnalysisResults {
    let root = fixture_path(name);
    let config = create_config_with_rules(root, |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    crate::run(&config).expect("analysis should succeed")
}

#[test]
fn trpc_input_validation_surfaces_as_defensive_boundary_control() {
    let results = analyze_fixture("security-declarative-validation-1094-trpc");
    let finding = results
        .security_findings
        .iter()
        .find(|finding| matches!(finding.kind, SecurityFindingKind::TaintedSink))
        .expect("tainted sink finding");
    let surface = finding
        .attack_surface
        .as_ref()
        .expect("attack surface entry");

    assert!(surface.defensive_boundary.controls.iter().any(|control| {
        control.callee == "trpc.procedure.input"
            && control.kind == fallow_types::extract::SecurityControlKind::Validation
    }));
    assert!(
        surface
            .defensive_boundary
            .verification_prompt
            .contains("Their presence alone does not establish protection")
    );
}

#[test]
fn orpc_validated_and_unvalidated_handlers_surface_tainted_sinks_and_controls() {
    let project = tempfile::tempdir().expect("temporary project");
    std::fs::create_dir(project.path().join("src")).expect("source directory");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"orpc-test","dependencies":{"@orpc/server":"^1.0.0","zod":"^3.0.0"}}"#,
    )
    .expect("package.json");
    std::fs::write(
        project.path().join("src/validated.ts"),
        r#"
import { execSync } from "node:child_process";
import { os } from "@orpc/server";
import { z } from "zod";

export const runChecked = os
  .route({ method: "POST", path: "/run" })
  .input(z.object({ cmd: z.string() }))
  .handler(async ({ input }) => {
    return execSync(input.cmd);
  });
"#,
    )
    .expect("validated.ts");
    std::fs::write(
        project.path().join("src/unvalidated.ts"),
        r#"
import { execSync } from "node:child_process";
import { os } from "@orpc/server";

export const runRaw = os.handler(async ({ input }) => {
  return execSync(input.cmd);
});
"#,
    )
    .expect("unvalidated.ts");

    let config = create_config_with_rules(project.path().to_path_buf(), |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    let results = crate::run(&config).expect("analysis should succeed");

    let validated = results
        .security_findings
        .iter()
        .find(|finding| {
            matches!(finding.kind, SecurityFindingKind::TaintedSink)
                && finding.path.ends_with("src/validated.ts")
        })
        .expect("validated oRPC handler should surface a tainted sink");
    let validated_surface = validated
        .attack_surface
        .as_ref()
        .expect("validated attack surface");
    assert!(
        validated_surface
            .defensive_boundary
            .controls
            .iter()
            .any(|control| {
                control.callee == "orpc.procedure.input"
                    && control.kind == fallow_types::extract::SecurityControlKind::Validation
            }),
        "validated oRPC handler must carry orpc.procedure.input control"
    );

    let unvalidated = results
        .security_findings
        .iter()
        .find(|finding| {
            matches!(finding.kind, SecurityFindingKind::TaintedSink)
                && finding.path.ends_with("src/unvalidated.ts")
        })
        .expect("unvalidated oRPC handler should surface a tainted sink");
    let unvalidated_surface = unvalidated
        .attack_surface
        .as_ref()
        .expect("unvalidated attack surface");
    assert!(
        !unvalidated_surface
            .defensive_boundary
            .controls
            .iter()
            .any(|control| control.callee == "orpc.procedure.input"),
        "unvalidated oRPC handler must not carry orpc.procedure.input control"
    );
}

/// Each file holds one builder form, so a form without support gives a missing
/// path. `node-os.ts` is a control: its `os` is not from `@orpc/server`.
#[test]
fn orpc_builders_are_followed_through_local_bindings() {
    let project = tempfile::tempdir().expect("temporary project");
    let src = project.path().join("src");
    std::fs::create_dir(&src).expect("source directory");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"orpc-test","dependencies":{"@orpc/server":"^1.0.0"}}"#,
    )
    .expect("package.json");
    for (file, builder) in [
        (
            "alias.ts",
            r#"import { os as builder } from "@orpc/server";"#,
        ),
        (
            "authed.ts",
            r#"import { os } from "@orpc/server";
const base = os.route({ method: "POST" });
const builder = base.use(({ next }) => next());"#,
        ),
        (
            "implementer.ts",
            r#"import { implement } from "@orpc/server";
import { contract } from "./contract";
const implementer = implement(contract);
const builder = implementer.run;"#,
        ),
        (
            "node-os.ts",
            r#"import "@orpc/server";
import builder from "node:os";"#,
        ),
    ] {
        std::fs::write(
            src.join(file),
            format!(
                r#"import {{ execSync }} from "node:child_process";
{builder}
export const run = builder.handler(({{ input }}) => execSync(input.cmd));
"#
            ),
        )
        .expect("source file");
    }
    std::fs::write(src.join("contract.ts"), "export const contract = {};\n").expect("contract.ts");

    let config = create_config_with_rules(project.path().to_path_buf(), |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    let results = crate::run(&config).expect("analysis should succeed");
    let mut source_backed: Vec<_> = results
        .security_findings
        .iter()
        .filter(|finding| {
            matches!(finding.kind, SecurityFindingKind::TaintedSink) && finding.source_backed
        })
        .filter_map(|finding| finding.path.file_name()?.to_str())
        .collect();
    source_backed.sort_unstable();
    assert_eq!(source_backed, ["alias.ts", "authed.ts", "implementer.ts"]);
}

#[test]
fn origin_observations_preserve_candidates_taint_and_severity() {
    let fixture = fixture_path("security-origin-observations");
    let project = tempfile::tempdir().expect("temporary project");
    std::fs::create_dir(project.path().join("src")).expect("source directory");
    std::fs::copy(
        fixture.join("package.json"),
        project.path().join("package.json"),
    )
    .expect("fixture manifest");
    let source = std::fs::read_to_string(fixture.join("src/index.ts")).expect("fixture source");
    let without_guards = source
        .lines()
        .map(|line| {
            if line.ends_with("// observed guard") {
                ""
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let target = project.path().join("src/index.ts");
    std::fs::write(&target, without_guards).expect("baseline source");
    let config = create_config_with_rules(project.path().to_path_buf(), |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    let before = crate::run(&config).expect("baseline analysis");
    std::fs::write(&target, &source).expect("guarded source");
    let after = crate::run(&config).expect("guarded analysis");
    assert!(!before.security_findings.is_empty());
    assert_eq!(
        before.security_findings.len(),
        after.security_findings.len()
    );
    for (before, after) in before
        .security_findings
        .iter()
        .zip(&after.security_findings)
    {
        let mut original = serde_json::to_value(before).expect("baseline finding");
        let mut observed = serde_json::to_value(after).expect("observed finding");
        original
            .as_object_mut()
            .expect("object")
            .remove("attack_surface");
        observed
            .as_object_mut()
            .expect("object")
            .remove("attack_surface");
        assert_eq!(original, observed, "only verification context may change");
        let surface = after
            .attack_surface
            .as_ref()
            .expect("surface for untrusted source");
        let controls = &surface.defensive_boundary.controls;
        assert!(
            !controls.is_empty(),
            "file-level hints also reach unrelated sinks"
        );
        for control in controls {
            assert_eq!(control.callee, "origin-equality-guard");
            assert_eq!(
                control.kind,
                fallow_types::extract::SecurityControlKind::Validation
            );
            assert!(
                source
                    .lines()
                    .nth(control.line as usize - 1)
                    .expect("control source line")
                    .ends_with("// observed guard")
            );
        }
        assert!(
            surface
                .defensive_boundary
                .verification_prompt
                .contains("files on this import trace")
        );
        assert!(
            surface
                .defensive_boundary
                .verification_prompt
                .contains("does not establish protection")
        );
    }
}
