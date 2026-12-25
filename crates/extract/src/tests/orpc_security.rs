//! Extraction tests for `@orpc/server` validation controls and procedure
//! handler taint sources (issue #6751). Each module holds one procedure form,
//! so no other form in the module can satisfy the assertion.

use fallow_types::extract::SecurityControlKind;

use super::parse_ts;

/// How many handler inputs and how many `.input(...)` controls the module has.
fn orpc_counts(source: &str) -> (usize, usize) {
    let module = parse_ts(source);
    let sources = module
        .tainted_bindings()
        .iter()
        .filter(|binding| binding.local == "input" && binding.source_path == "orpc.input")
        .count();
    let controls = module
        .security_control_sites()
        .iter()
        .filter(|control| {
            control.callee_path == "orpc.procedure.input"
                && control.kind == SecurityControlKind::Validation
        })
        .count();
    (sources, controls)
}

#[test]
fn builder_chains_from_orpc_server_are_procedures() {
    for (form, source, expected) in [
        (
            "validated chain",
            r#"import { os } from "@orpc/server";
            export const p = os.route({ path: "/users" }).input(schema).handler(async ({ input }) => input.id);"#,
            (1, 1),
        ),
        (
            "unvalidated handler",
            r#"import { os } from "@orpc/server";
            export const p = os.handler(({ input }) => input);"#,
            (1, 0),
        ),
        (
            "route callback",
            r#"import { os } from "@orpc/server";
            export const p = os.route({ path: "/x" }, ({ input }) => input);"#,
            (1, 0),
        ),
        (
            "aliased import",
            r#"import { os as o } from "@orpc/server";
            export const p = o.input(schema).handler(({ input }) => input);"#,
            (1, 1),
        ),
        (
            "namespace import",
            r#"import * as orpc from "@orpc/server";
            export const p = orpc.os.input(schema).handler(({ input }) => input);"#,
            (1, 1),
        ),
        (
            "require",
            r#"const { os: o } = require("@orpc/server");
            exports.p = o.input(schema).handler(({ input }) => input);"#,
            (1, 1),
        ),
        (
            "const chain",
            r#"import { os } from "@orpc/server";
            const base = os.$context<Context>();
            export const authed = base.use(auth);
            export const p = authed.input(schema).handler(({ input }) => input);"#,
            (1, 1),
        ),
        (
            "direct const alias with use",
            r#"import { os } from "@orpc/server";
            const authed = os.use(auth);
            export const p = authed.handler(({ input }) => input);"#,
            (1, 0),
        ),
        (
            "contract implementer",
            r#"import { implement } from "@orpc/server";
            const implementer = implement(contract);
            export const p = implementer.users.find.handler(({ input }) => input);"#,
            (1, 0),
        ),
    ] {
        assert_eq!(orpc_counts(source), expected, "{form}");
    }
}

#[test]
fn builders_resolve_across_scopes_and_packages() {
    for (form, source, expected) in [
        (
            "function before the module const",
            r#"import { os } from "@orpc/server";
            export function make() { return base.handler(({ input }) => input); }
            const base = os.use(auth);"#,
            (1, 0),
        ),
        (
            "function before the required builder",
            r#"function make() { return base.handler(({ input }) => input); }
            const { os: o } = require("@orpc/server");
            const base = o.use(auth);"#,
            (1, 0),
        ),
        (
            "require in a function",
            r#"function make() {
              const { os: o } = require("@orpc/server");
              return o.input(schema).handler(({ input }) => input);
            }"#,
            (1, 1),
        ),
        (
            "module that also imports tRPC",
            r#"import { initTRPC } from "@trpc/server";
            import { os } from "@orpc/server";
            const authedProcedure = os.use(auth);
            export const p = authedProcedure.input(schema).handler(({ input }) => input);"#,
            (1, 1),
        ),
        (
            "const in a function",
            r#"import { os } from "@orpc/server";
            export function make() {
              const base = os.use(auth);
              return base.input(schema).handler(({ input }) => input);
            }"#,
            (1, 1),
        ),
        (
            "shared builder of a project module",
            r#"import { ORPCError } from "@orpc/server";
            import { authedProcedure } from "./base";
            export const p = authedProcedure.input(schema).handler(({ input }) => input);"#,
            (1, 1),
        ),
    ] {
        assert_eq!(orpc_counts(source), expected, "{form}");
    }
}

#[test]
fn other_receivers_are_not_orpc_procedures() {
    for (form, source) in [
        (
            "node:os",
            r#"import "@orpc/server";
            import os from "node:os";
            os.input(schema).handler(({ input }) => input);"#,
        ),
        (
            "os member of an unrelated object",
            r#"import { os } from "@orpc/server";
            x.os.input(schema).handler(({ input }) => input);"#,
        ),
        (
            "unrelated router and form",
            r#"import { os } from "@orpc/server";
            form.input("username");
            router.handler(({ input }) => input);"#,
        ),
        (
            "os of another package",
            r#"import { ORPCError } from "@orpc/server";
            import { os } from "other-package";
            os.input(schema).handler(({ input }) => input);"#,
        ),
        (
            "type-only import",
            r#"import type { os } from "@orpc/server";
            os.input(schema).handler(({ input }) => input);"#,
        ),
        (
            "non-builder export of the package",
            r#"import { ORPCError } from "@orpc/server";
            ORPCError.input(schema).handler(({ input }) => input);"#,
        ),
        (
            "parameter that shadows the import",
            r#"import { os } from "@orpc/server";
            export const f = (os) => os.input(schema).handler(({ input }) => input);"#,
        ),
        (
            "block const that ended",
            r#"import { os } from "@orpc/server";
            { const base = os.use(auth); }
            { const base = other(); base.input(schema).handler(({ input }) => input); }"#,
        ),
    ] {
        assert_eq!(orpc_counts(source), (0, 0), "{form}");
    }
}

/// Whether a sink argument of `os.<call>` reads `orpc.input`.
fn sink_reads_orpc_input(call: &str) -> bool {
    let source = format!(
        r#"import {{ execSync }} from "node:child_process";
        import {{ os }} from "@orpc/server";
        export const p = os.{call};"#
    );
    parse_ts(&source).security_sinks().iter().any(|sink| {
        sink.arg_source_paths
            .iter()
            .any(|path| path == "orpc.input")
    })
}

#[test]
fn parameter_object_input_reaches_a_sink() {
    for (call, expected) in [
        ("handler((opts) => execSync(opts.input.cmd))", true),
        ("handler(((opts) => execSync(opts.input.cmd)))", true),
        (
            "handler(async function (opts) { execSync(opts.input.cmd); })",
            true,
        ),
        (
            r#"route({ path: "/x" }, (opts) => execSync(opts.input.cmd))"#,
            true,
        ),
        ("handler((opts) => execSync(opts.context.cmd))", false),
        (
            "handler((opts) => { { const opts = local(); execSync(opts.input.cmd); } })",
            false,
        ),
    ] {
        assert_eq!(sink_reads_orpc_input(call), expected, "{call}");
    }
}
