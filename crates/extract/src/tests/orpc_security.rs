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

fn module_has_orpc_input_source(source: &str) -> bool {
    let module = parse_ts(source);
    let sink_has_source = module.security_sinks().iter().any(|sink| {
        sink.arg_source_paths
            .iter()
            .any(|path| path == "orpc.input")
    });
    let binding_has_source = module
        .tainted_bindings()
        .iter()
        .any(|binding| binding.source_path == "orpc.input");
    sink_has_source || binding_has_source
}

#[test]
fn named_handlers_record_orpc_input_sources() {
    for (form, source, expected) in [
        (
            "named function handler with parameter object",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            function run(opts) { execSync(opts.input.cmd); }
            export const p = os.handler(run);"#,
            true,
        ),
        (
            "named arrow handler after input chain",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            const run = (opts) => execSync(opts.input.cmd);
            export const p = os.input(schema).handler(run);"#,
            true,
        ),
        (
            "named function handler with destructured input",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            function run({ input }) { execSync(input.cmd); }
            export const p = os.handler(run);"#,
            true,
        ),
        (
            "named handler on derived const builder",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            const authed = os.use(auth);
            function run(opts) { execSync(opts.input.cmd); }
            export const p = authed.input(schema).handler(run);"#,
            true,
        ),
        (
            "named handler on contract implementer",
            r#"import { execSync } from "node:child_process";
            import { implement } from "@orpc/server";
            const implementer = implement(contract);
            function run(opts) { execSync(opts.input.cmd); }
            export const p = implementer.users.find.handler(run);"#,
            true,
        ),
        (
            "named handler on route",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            function run(opts) { execSync(opts.input.cmd); }
            export const p = os.route({ path: "/x" }, run);"#,
            true,
        ),
        (
            "named handler on required builder",
            r#"const { execSync } = require("node:child_process");
            const { os: o } = require("@orpc/server");
            function run(opts) { execSync(opts.input.cmd); }
            exports.p = o.handler(run);"#,
            true,
        ),
        (
            "named handler reading context stays silent",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            function run(opts) { execSync(opts.context.cmd); }
            export const p = os.handler(run);"#,
            false,
        ),
        (
            "shadowed parameter os does not register named handler",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            function run(opts) { execSync(opts.input.cmd); }
            export const f = (os) => os.handler(run);"#,
            false,
        ),
        (
            "block-shadowed os does not register named handler",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            function run(opts) { execSync(opts.input.cmd); }
            { const os = other(); os.handler(run); }"#,
            false,
        ),
    ] {
        assert_eq!(module_has_orpc_input_source(source), expected, "{form}");
    }
}

#[test]
fn middleware_records_second_param_orpc_input_and_excludes_context() {
    for (form, source, expected) in [
        (
            "inline use middleware reads second input parameter",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            export const p = os.use(({ context, next }, input) => {
                execSync(input.cmd);
                return next();
            });"#,
            true,
        ),
        (
            "inline middleware helper destructures second input parameter",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            export const mw = os.middleware((opts, { cmd }) => {
                execSync(cmd);
                return opts.next();
            });"#,
            true,
        ),
        (
            "named use middleware reads second input parameter",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            function mw({ context, next }, input) {
                execSync(input.cmd);
                return next();
            }
            export const p = os.use(mw);"#,
            true,
        ),
        (
            "single-parameter use middleware reading context stays silent",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            export const p = os.use(({ context, next }) => {
                execSync(context.cmd);
                return next();
            });"#,
            false,
        ),
        (
            "mapInput second argument of use is not treated as middleware",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            function mapFn(opts, extra) { execSync(extra.cmd); }
            export const p = os.use(auth, mapFn);"#,
            false,
        ),
        (
            "shadowed callback parameter in use does not taint module function",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            function handler(req, res) { execSync(res.cmd); }
            export const make = (handler) => os.use(handler);"#,
            false,
        ),
        (
            "shadowed callback parameter in handler does not taint module function",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            function handler(opts) { execSync(opts.input.cmd); }
            export const make = (handler) => os.handler(handler);"#,
            false,
        ),
    ] {
        assert_eq!(module_has_orpc_input_source(source), expected, "{form}");
    }
}

#[test]
fn orpc_procedure_named_builder_takes_precedence_over_trpc_use() {
    for (form, source) in [
        (
            "inline middleware on *Procedure oRPC builder",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            const authedProcedure = os.use(auth);
            export const p = authedProcedure.use(({ next }, input) => {
                execSync(input.cmd);
                return next();
            });"#,
        ),
        (
            "named middleware on *Procedure oRPC builder",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            const authedProcedure = os.use(auth);
            function mw({ next }, input) {
                execSync(input.cmd);
                return next();
            }
            export const p = authedProcedure.use(mw);"#,
        ),
    ] {
        let module = parse_ts(source);
        assert!(
            module
                .tainted_bindings()
                .iter()
                .any(|binding| binding.source_path == "orpc.input"),
            "{form}: expected orpc.input binding"
        );
        assert!(
            module
                .tainted_bindings()
                .iter()
                .all(|binding| binding.source_path != "trpc.input"),
            "{form}: must not classify oRPC builder as trpc.input"
        );
    }
}

#[test]
fn ignored_orpc_calls_do_not_fall_through_to_trpc_named_handlers() {
    for (form, source) in [
        (
            "shadowed callback in os.middleware",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            function handler(opts) { execSync(opts.input.cmd); }
            export const make = (handler) => os.middleware(handler);"#,
        ),
        (
            "shadowed callback in authedProcedure.use",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            const authedProcedure = os.use(auth);
            function handler(opts) { execSync(opts.input.cmd); }
            export const make = (handler) => authedProcedure.use(handler);"#,
        ),
        (
            "mapInput second arg in authedProcedure.use",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            const authedProcedure = os.use(auth);
            function mapFn(opts) { execSync(opts.input.cmd); }
            export const p = authedProcedure.use(({ next }) => next(), mapFn);"#,
        ),
        (
            "shadowed local function declaration in nested oRPC handler",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            function readLocal(opts) { execSync(opts.input.cmd); }
            export function make() {
                function readLocal(opts) { return opts; }
                return os.handler(readLocal);
            }"#,
        ),
        (
            "shadowed hoisted local function declaration in nested oRPC handler",
            r#"import { execSync } from "node:child_process";
            import { os } from "@orpc/server";
            function readLocal(opts) { execSync(opts.input.cmd); }
            export function make() {
                const p = os.handler(readLocal);
                function readLocal(opts) { return opts; }
                return p;
            }"#,
        ),
    ] {
        let module = parse_ts(source);
        let has_rpc_sink = module.security_sinks().iter().any(|sink| {
            sink.arg_source_paths
                .iter()
                .any(|path| path == "orpc.input" || path == "trpc.input")
        });
        let has_rpc_binding = module.tainted_bindings().iter().any(|binding| {
            binding.source_path == "orpc.input" || binding.source_path == "trpc.input"
        });
        assert!(
            !has_rpc_sink && !has_rpc_binding,
            "{form}: must record neither orpc.input nor trpc.input"
        );
    }
}
