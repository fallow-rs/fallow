//! Issue #859: extract-layer capture of sink argument identifiers and
//! tainted-source bindings that feed the analyze-layer source-to-sink trace.

use crate::tests::{parse_ts, parse_tsx};

#[test]
fn sink_captures_arg_idents_for_bare_identifier() {
    // `eval(userInput)` -> the sink argument references `userInput`.
    let info = parse_ts("const userInput = getInput();\neval(userInput);");
    let sink = info
        .security_sinks()
        .iter()
        .find(|s| s.callee_path == "eval")
        .expect("eval sink captured");
    assert!(sink.arg_idents.iter().any(|n| n == "userInput"));
}

#[test]
fn sink_captures_arg_idents_through_member_and_concat() {
    // `el.innerHTML = "<b>" + data.value` -> the concatenation references `data`
    // (the member-access root), not the static property name.
    let info = parse_ts("el.innerHTML = \"<b>\" + data.value;");
    let sink = info
        .security_sinks()
        .iter()
        .find(|s| s.callee_path == "el.innerHTML")
        .expect("innerHTML sink captured");
    assert!(sink.arg_idents.iter().any(|n| n == "data"));
    assert!(!sink.arg_idents.iter().any(|n| n == "value"));
}

#[test]
fn sink_captures_direct_arg_source_paths() {
    let info = parse_ts("logger.error(process.env.SECRET_KEY);");
    let sink = info
        .security_sinks()
        .iter()
        .find(|s| s.callee_path == "logger.error")
        .expect("logger sink captured");
    assert!(
        sink.arg_source_paths
            .iter()
            .any(|path| path == "process.env.SECRET_KEY")
    );
    assert!(
        sink.arg_source_paths
            .iter()
            .any(|path| path == "process.env")
    );
}

#[test]
fn sink_captures_typed_arg_idents_and_source_paths() {
    let info = parse_ts(
        "logger.error(secret as string);\nlogger.warn(process.env.API_TOKEN satisfies string);",
    );
    let error_sink = info
        .security_sinks()
        .iter()
        .find(|s| s.callee_path == "logger.error")
        .expect("logger error sink captured");
    assert!(error_sink.arg_idents.iter().any(|n| n == "secret"));

    let warn_sink = info
        .security_sinks()
        .iter()
        .find(|s| s.callee_path == "logger.warn")
        .expect("logger warn sink captured");
    assert!(
        warn_sink
            .arg_source_paths
            .iter()
            .any(|path| path == "process.env")
    );
}

#[test]
fn sink_captures_arg_idents_in_call_argument() {
    // `db.query(buildSql(userId))` -> references both the callee `buildSql` and
    // the nested argument `userId`.
    let info = parse_ts("db.query(buildSql(userId));");
    let sink = info
        .security_sinks()
        .iter()
        .find(|s| s.callee_path == "db.query")
        .expect("query sink captured");
    assert!(sink.arg_idents.iter().any(|n| n == "buildSql"));
    assert!(sink.arg_idents.iter().any(|n| n == "userId"));
}

#[test]
fn sink_captures_arg_idents_in_tagged_template() {
    // ``sql`SELECT ${id}` `` -> references the substitution `id`.
    let info = parse_ts("const q = sql`SELECT * FROM t WHERE id = ${id}`;");
    let sink = info
        .security_sinks()
        .iter()
        .find(|s| s.callee_path == "sql")
        .expect("tagged-template sink captured");
    assert!(sink.arg_idents.iter().any(|n| n == "id"));
}

#[test]
fn sink_captures_arg_idents_in_jsx_attr() {
    let info = parse_tsx("const C = () => <div dangerouslySetInnerHTML={markup} />;");
    let sink = info
        .security_sinks()
        .iter()
        .find(|s| s.callee_path == "dangerouslySetInnerHTML")
        .expect("jsx-attr sink captured");
    assert!(sink.arg_idents.iter().any(|n| n == "markup"));
}

#[test]
fn direct_binding_records_object_path_as_source() {
    // `const id = req.query.id` -> { local: "id", source_path: "req.query" }.
    let info = parse_ts("const id = req.query.id;");
    assert!(
        info.tainted_bindings()
            .iter()
            .any(|b| b.local == "id" && b.source_path == "req.query")
    );
}

#[test]
fn direct_binding_records_exact_dom_source_path() {
    let info = parse_ts("const ref = document.referrer;\nconst name = window.name;");
    assert!(
        info.tainted_bindings()
            .iter()
            .any(|b| b.local == "ref" && b.source_path == "document.referrer")
    );
    assert!(
        info.tainted_bindings()
            .iter()
            .any(|b| b.local == "name" && b.source_path == "window.name")
    );
}

#[test]
fn helper_call_binding_records_returned_param_source() {
    let info = parse_ts(
        r"
        function userId(req) {
            return req.query.id;
        }
        const id = userId(request);
        ",
    );
    assert!(
        info.tainted_bindings()
            .iter()
            .any(|b| b.local == "id" && b.source_path == "request.query")
    );
}

#[test]
fn helper_call_binding_records_hoisted_function_source() {
    let info = parse_ts(
        r"
        const id = userId(request);
        function userId(req) {
            return req.query.id;
        }
        ",
    );
    assert!(
        info.tainted_bindings()
            .iter()
            .any(|b| b.local == "id" && b.source_path == "request.query")
    );
}

#[test]
fn helper_call_binding_records_arrow_helper_source() {
    let info = parse_ts(
        r"
        const userId = (req) => req.query.id;
        const id = userId(request);
        ",
    );
    assert!(
        info.tainted_bindings()
            .iter()
            .any(|b| b.local == "id" && b.source_path == "request.query")
    );
}

#[test]
fn helper_call_binding_records_function_expression_source() {
    let info = parse_ts(
        r"
        const userId = function (req) {
            return req.query.id;
        };
        const id = userId(request);
        ",
    );
    assert!(
        info.tainted_bindings()
            .iter()
            .any(|b| b.local == "id" && b.source_path == "request.query")
    );
}

#[test]
fn helper_call_binding_does_not_follow_shadowed_helper_name() {
    let info = parse_ts(
        r"
        function userId(req) {
            return req.query.id;
        }
        function route(userId, request) {
            const id = userId(request);
            new RegExp(id);
        }
        ",
    );
    assert!(
        info.tainted_bindings().iter().all(|b| b.local != "id"),
        "a local parameter named userId must shadow the module helper"
    );
}

#[test]
fn helper_call_binding_is_one_hop_only() {
    let info = parse_ts(
        r"
        function userId(req) {
            return req.query.id;
        }
        function wrapped(req) {
            return userId(req);
        }
        const id = wrapped(request);
        ",
    );
    assert!(
        info.tainted_bindings().iter().all(|b| b.local != "id"),
        "helper calls returning another helper call are out of scope"
    );
}

#[test]
fn helper_call_binding_does_not_keep_stale_overridden_function_summary() {
    let info = parse_ts(
        r#"
        function userId(req) {
            return req.query.id;
        }
        function userId(req) {
            return "static";
        }
        const id = userId(request);
        "#,
    );
    assert!(
        info.tainted_bindings().iter().all(|b| b.local != "id"),
        "a later same-module declaration must replace the helper summary"
    );
}

#[test]
fn destructure_binding_records_full_init_path_as_source() {
    // `const { id, name } = req.body` -> both locals map to source_path "req.body".
    let info = parse_ts("const { id, name } = req.body;");
    for local in ["id", "name"] {
        let binding = info
            .tainted_bindings()
            .iter()
            .find(|b| b.local == local)
            .unwrap_or_else(|| panic!("tainted binding for {local}"));
        assert_eq!(binding.source_path, "req.body");
    }
}

#[test]
fn await_init_unwraps_to_member_object_path() {
    // `const body = await ctx.req.json()` is a call result (no member-object to
    // drop), so it records nothing: a conservative miss, never a wrong link.
    let info = parse_ts("async function h() { const body = await ctx.req.json(); }");
    assert!(info.tainted_bindings().iter().all(|b| b.local != "body"));
}

#[test]
fn literal_init_records_no_source_binding() {
    let info = parse_ts("const x = 1;\nconst y = \"hello\";");
    assert!(info.tainted_bindings().is_empty());
}

#[test]
fn route_callback_param_records_framework_source() {
    let info = parse_ts("app.post('/run', (req) => { eval(req); });");
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "req")
        .expect("route callback request param source");
    assert_eq!(binding.source_path, "framework.request");
}

#[test]
fn route_callback_destructured_param_records_framework_source() {
    let info = parse_ts("app.post('/run', ({ body }) => { eval(body); });");
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "body")
        .expect("route callback destructured request param source");
    assert_eq!(binding.source_path, "framework.request");
}

#[test]
fn next_route_handler_param_records_next_request_source() {
    let info = parse_ts("export async function POST(request: Request) { eval(request); }");
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "request")
        .expect("Next route request param source");
    assert_eq!(binding.source_path, "next.request");
}

#[test]
fn server_action_form_data_param_records_next_source() {
    let info =
        parse_ts("const action = async (formData: FormData) => { 'use server'; eval(formData); };");
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "formData")
        .expect("server action FormData param source");
    assert_eq!(binding.source_path, "next.form-data");
}

#[test]
fn queue_process_callback_param_records_job_source() {
    let info = parse_ts("queue.process(async (job) => { eval(job); });");
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "job")
        .expect("queue process job param source");
    assert_eq!(binding.source_path, "queue.job");
}

#[test]
fn queue_worker_constructor_param_records_job_source() {
    let info = parse_ts("new Worker('email', async ({ data }) => { eval(data); });");
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "data")
        .expect("BullMQ worker destructured job param source");
    assert_eq!(binding.source_path, "queue.job");
}

#[test]
fn mcp_tool_callback_param_records_input_source() {
    let info = parse_ts("server.tool('lookup', schema, async ({ city }) => { eval(city); });");
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "city")
        .expect("MCP tool input param source");
    assert_eq!(binding.source_path, "mcp.tool-input");
}

#[test]
fn graphql_resolver_second_args_param_records_source() {
    let info = parse_ts(
        r"
        export const resolvers = {
            Query: {
                user(_parent, args) {
                    eval(args.id);
                },
            },
        };
        ",
    );
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "args")
        .expect("GraphQL resolver args param source");
    assert_eq!(binding.source_path, "graphql.args");
}

#[test]
fn graphql_resolver_destructured_args_param_records_source() {
    let info = parse_ts(
        r"
        export const resolvers = {
            Query: {
                user(_parent, { id }) {
                    eval(id);
                },
            },
        };
        ",
    );
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "id")
        .expect("GraphQL resolver destructured args source");
    assert_eq!(binding.source_path, "graphql.args");
}

#[test]
fn graphql_type_resolver_args_param_records_source() {
    let info = parse_ts(
        r"
        export const resolvers = {
            Query: {
                user(_parent, args) {
                    return args.id;
                },
            },
            User: {
                posts(_parent, { filter }) {
                    eval(filter);
                },
            },
        };
        ",
    );
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "filter")
        .expect("GraphQL type resolver args source");
    assert_eq!(binding.source_path, "graphql.args");
}

fn graphql_args_locals(source: &str) -> Vec<String> {
    parse_ts(source)
        .tainted_bindings()
        .iter()
        .filter(|b| b.source_path == "graphql.args")
        .map(|b| b.local.clone())
        .collect()
}

#[test]
fn graphql_subscription_field_config_args_records_source() {
    let locals = graphql_args_locals(
        r"
        export const resolvers = {
            Subscription: {
                postAdded: {
                    subscribe: (_parent, args) => eval(args.channel),
                },
                commentAdded: {
                    resolve(_parent, { postId }) {
                        eval(postId);
                    },
                },
            },
        };
        ",
    );
    assert!(locals.iter().any(|l| l == "args"), "{locals:?}");
    assert!(locals.iter().any(|l| l == "postId"), "{locals:?}");
}

#[test]
fn graphql_split_resolver_map_binding_records_source() {
    let locals = graphql_args_locals(
        r"
        const Query = {
            user(_parent, args) {
                eval(args.id);
            },
        };
        export const resolvers = { Query };
        ",
    );
    assert_eq!(locals, ["args"]);
}

#[test]
fn graphql_codegen_typed_resolver_bindings_record_source() {
    let locals = graphql_args_locals(
        r"
        export const UserFields: UserResolvers = {
            posts: (_parent, { filter }) => eval(filter),
        };
        export const resolvers: Resolvers = {
            Post: {
                author(_parent, args) {
                    eval(args.id);
                },
            },
        };
        ",
    );
    assert!(locals.iter().any(|l| l == "filter"), "{locals:?}");
    assert!(locals.iter().any(|l| l == "args"), "{locals:?}");
}

#[test]
fn graphql_field_config_outside_resolver_map_is_not_a_resolver() {
    let locals = graphql_args_locals(
        r"
        const handlers = {
            onEvent: {
                resolve(_ctx, { path }) {
                    console.log(path);
                },
            },
        };
        const settings: SettingsStore = {
            save(_state, args) {
                console.log(args);
            },
        };
        ",
    );
    assert!(locals.is_empty(), "{locals:?}");
}

#[test]
fn plain_object_method_with_destructured_second_param_is_not_a_resolver() {
    let info = parse_ts(
        r"
        const dispatchers = {
            removeItem(state, { path }) {
                console.log(path);
            },
        };
        const handlers = {
            Query: 1,
            run(_ctx, args) {
                console.log(args);
            },
        };
        ",
    );
    assert!(
        info.tainted_bindings()
            .iter()
            .all(|b| b.source_path != "graphql.args"),
        "{:?}",
        info.tainted_bindings()
    );
}

#[test]
fn trpc_procedure_destructured_input_records_source() {
    let info = parse_ts(
        r"
        export const router = t.router({
            user: t.procedure
                .input(schema)
                .query(({ input }) => {
                    eval(input.id);
                }),
        });
        ",
    );
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "input")
        .expect("tRPC input source");
    assert_eq!(binding.source_path, "trpc.input");
}

#[test]
fn non_trpc_query_callback_does_not_record_input_source() {
    let info = parse_ts("db.query(({ input }) => { eval(input.id); });");
    assert!(
        info.tainted_bindings()
            .iter()
            .all(|b| b.source_path != "trpc.input")
    );
}

#[test]
fn trpc_procedure_param_object_input_records_source_and_excludes_ctx() {
    let info = parse_ts(
        r"
        import { initTRPC } from '@trpc/server';
        import { exec } from 'node:child_process';

        const t = initTRPC.create();

        function runNamed(opts) {
            exec(opts.input.cmd);
        }

        const runArrow = (opts) => exec(opts.input.cmd);

        export const router = t.router({
            directMutation: t.procedure.mutation((opts) => exec(opts.input.cmd)),
            directQuery: t.procedure.query((opts) => exec(opts.input.cmd)),
            directSub: t.procedure.subscription((opts) => exec(opts.input.cmd)),
            ctxOnly: t.procedure.mutation((opts) => exec(opts.ctx.cmd)),
            middleware: t.procedure.use((opts) => exec(opts.input.cmd)),
            middlewareCtx: t.procedure.use((opts) => exec(opts.ctx.cmd)),
            shadowedParam: t.procedure.mutation((opts) => {
                const inner = (opts) => exec(opts.input.cmd);
                return inner;
            }),
            namedFn: t.procedure.mutation(runNamed),
            namedArrow: t.procedure.query(runArrow),
        });
        ",
    );
    let trpc_sinks: Vec<_> = info
        .security_sinks()
        .iter()
        .filter(|s| s.arg_source_paths.iter().any(|p| p == "trpc.input"))
        .collect();
    assert_eq!(
        trpc_sinks.len(),
        6,
        "expected 6 trpc.input sinks (directMutation, directQuery, directSub, middleware, namedFn, namedArrow), got {}: {:#?}",
        trpc_sinks.len(),
        info.security_sinks()
    );
}

#[test]
fn shadowed_trpc_named_handler_does_not_taint_module_helper() {
    let header = "import { initTRPC } from '@trpc/server';\nimport { readFileSync } from 'node:fs';\nconst t = initTRPC.create();\n";
    let helper_fn = "function readLocal(opts) { return readFileSync(opts.input.path, 'utf8'); }\n";
    let helper_const = "const readLocal = (opts) => readFileSync(opts.input.path, 'utf8');\n";

    for (form, helper, body) in [
        (
            "shadowed arrow parameter in query",
            helper_fn,
            "export const make = (readLocal) => t.procedure.query(readLocal);",
        ),
        (
            "shadowed function parameter in middleware",
            helper_fn,
            "export function make(readLocal) { return t.procedure.use(readLocal); }",
        ),
        (
            "shadowed local function declaration before call",
            helper_fn,
            "export function make() { function readLocal(opts) { return opts; } return t.procedure.mutation(readLocal); }",
        ),
        (
            "shadowed hoisted local function declaration after call",
            helper_fn,
            "export function make() { const proc = t.procedure.query(readLocal); function readLocal(opts) { return opts; } return proc; }",
        ),
        (
            "shadowed local const in block",
            helper_const,
            "export function make() { const readLocal = (opts) => opts; return t.procedure.query(readLocal); }",
        ),
    ] {
        let info = parse_ts(&format!("{header}{helper}{body}"));
        let trpc_sinks: Vec<_> = info
            .security_sinks()
            .iter()
            .filter(|s| s.arg_source_paths.iter().any(|p| p == "trpc.input"))
            .collect();
        assert!(
            trpc_sinks.is_empty(),
            "{form}: shadowed callback must not taint module-level helper, got: {trpc_sinks:#?}"
        );
    }

    let unshadowed = parse_ts(&format!(
        "{header}{helper_fn}export function make(other) {{ return t.procedure.query(readLocal); }}"
    ));
    assert!(
        unshadowed
            .security_sinks()
            .iter()
            .any(|s| s.arg_source_paths.iter().any(|p| p == "trpc.input")),
        "unshadowed module-level helper should still be tainted"
    );
}

#[test]
fn trpc_named_handler_respects_default_param_and_switch_discriminant_scopes() {
    let header = "import { initTRPC } from '@trpc/server';\nimport { readFileSync } from 'node:fs';\nconst t = initTRPC.create();\nfunction readLocal(opts) { return readFileSync(opts.input.path, 'utf8'); }\n";

    for (form, body) in [
        (
            "default parameter initializer before body function declaration",
            "export function make(p = t.procedure.query(readLocal)) { function readLocal(opts) { return opts; } return p; }",
        ),
        (
            "arrow default parameter initializer before body function declaration",
            "export const make = (p = t.procedure.query(readLocal)) => { function readLocal(opts) { return opts; } return p; };",
        ),
        (
            "switch discriminant before case declaration",
            "export function make(x) { switch (t.procedure.query(readLocal)) { case x: const readLocal = (opts) => opts; return readLocal; } }",
        ),
    ] {
        let info = parse_ts(&format!("{header}{body}"));
        assert!(
            info.security_sinks()
                .iter()
                .any(|s| s.arg_source_paths.iter().any(|p| p == "trpc.input")),
            "{form}: outer readLocal in parameter or switch discriminant scope must remain tainted"
        );
    }
}

#[test]
fn trpc_procedure_param_object_shadow_ends_with_its_scope() {
    // Each inner `opts` is a safe binding. Only a read of the parameter counts.
    let cases = [
        ("if (c) { const opts = safe; exec(opts.input.cmd); }", 0),
        ("if (c) { const opts = safe; } exec(opts.input.cmd);", 1),
        ("if (c) { exec(opts.input.cmd); }", 1),
        ("{ let opts; opts = safe; exec(opts.input.cmd); }", 0),
        ("{ let opts; opts = safe; } exec(opts.input.cmd);", 1),
        ("if (c) { var opts = safe; } exec(opts.input.cmd);", 0),
        ("var opts; exec(opts.input.cmd);", 1),
        ("const f = () => { var opts; exec(opts.input.cmd); };", 0),
        ("for (const opts of list) exec(opts.input.cmd);", 0),
        ("for (const opts of list) {} exec(opts.input.cmd);", 1),
        ("for (const opts in list) {} exec(opts.input.cmd);", 1),
        ("for (let opts = safe; c;) {} exec(opts.input.cmd);", 1),
        (
            "switch (c) { case 1: let opts = safe; exec(opts.input.cmd); }",
            0,
        ),
        (
            "switch (c) { case 1: let opts = safe; } exec(opts.input.cmd);",
            1,
        ),
        ("try {} catch (opts) { exec(opts.input.cmd); }", 0),
        ("try {} catch (opts) {} exec(opts.input.cmd);", 1),
        (
            "class A { static { var opts = safe; } } exec(opts.input.cmd);",
            1,
        ),
    ];
    for (body, expected) in cases {
        let info = parse_ts(&format!(
            r"
            import {{ initTRPC }} from '@trpc/server';
            import {{ exec }} from 'node:child_process';
            const t = initTRPC.create();
            export const run = t.procedure.mutation((opts) => {{ {body} }});
            "
        ));
        let sinks = info
            .security_sinks()
            .iter()
            .filter(|sink| {
                sink.arg_source_paths
                    .iter()
                    .any(|path| path == "trpc.input")
            })
            .count();
        assert_eq!(sinks, expected, "{body}");
    }
}

#[test]
fn trpc_procedure_param_object_bindings_and_destructuring() {
    let info = parse_ts(
        r"
        import { initTRPC } from '@trpc/server';
        import { exec } from 'node:child_process';

        const t = initTRPC.create();

        export const router = t.router({
            viaLocal: t.procedure.mutation((opts) => {
                const cmd = opts.input.cmd;
                const safeCtx = opts.ctx.cmd;
                exec(cmd);
                exec(safeCtx);
            }),
            viaDestructureObj: t.procedure.mutation((opts) => {
                const { input, ctx } = opts;
                exec(input.cmd);
                exec(ctx.cmd);
            }),
            viaDestructureInput: t.procedure.mutation((opts) => {
                const { target } = opts.input;
                exec(target);
            }),
        });
        ",
    );
    let trpc_locals: Vec<&str> = info
        .tainted_bindings()
        .iter()
        .filter(|b| b.source_path == "trpc.input")
        .map(|b| b.local.as_str())
        .collect();
    assert!(
        trpc_locals.contains(&"cmd"),
        "expected cmd in trpc_locals: {trpc_locals:?}"
    );
    assert!(
        trpc_locals.contains(&"input"),
        "expected input in trpc_locals: {trpc_locals:?}"
    );
    assert!(
        trpc_locals.contains(&"target"),
        "expected target in trpc_locals: {trpc_locals:?}"
    );
    assert!(
        !trpc_locals.contains(&"safeCtx"),
        "opts.ctx must not be tainted: {trpc_locals:?}"
    );
    assert!(
        !trpc_locals.contains(&"ctx"),
        "destructured ctx must not be tainted: {trpc_locals:?}"
    );
}

#[test]
fn trpc_standalone_middleware_tracks_param_object_destructured_and_named_callbacks() {
    let info = parse_ts(
        r"
        import { initTRPC } from '@trpc/server';
        import { exec } from 'node:child_process';

        const t = initTRPC.create();

        function runMw(opts) {
            exec(opts.input.cmd);
            return opts.next();
        }

        export const mwParamObj = t.middleware((opts) => {
            exec(opts.input.cmd);
            return opts.next();
        });
        export const mwDestructured = t.middleware(({ input, next }) => {
            exec(input.cmd);
            return next();
        });
        export const mwNamed = t.middleware(runMw);
        export const mwCtxOnly = t.middleware((opts) => {
            exec(opts.ctx.cmd);
            return opts.next();
        });
        ",
    );
    let trpc_sinks: Vec<_> = info
        .security_sinks()
        .iter()
        .filter(|s| s.arg_source_paths.iter().any(|p| p == "trpc.input"))
        .collect();
    assert_eq!(
        trpc_sinks.len(),
        2,
        "expected 2 trpc.input sinks (mwParamObj and mwNamed), got {}: {:#?}",
        trpc_sinks.len(),
        info.security_sinks()
    );
    assert!(
        info.tainted_bindings()
            .iter()
            .any(|b| b.local == "input" && b.source_path == "trpc.input"),
        "expected destructured input binding from t.middleware"
    );
}

#[test]
fn non_trpc_middleware_receivers_stay_silent() {
    let info = parse_ts(
        r"
        import { exec } from 'node:child_process';

        export const a = pipeline.middleware((ctx) => exec(ctx.input.cmd));
        export const b = builder.middleware(({ input }) => exec(input));
        ",
    );
    assert!(
        info.security_sinks()
            .iter()
            .all(|s| s.arg_source_paths.iter().all(|p| p != "trpc.input")),
        "unrelated .middleware receiver must not emit trpc.input sink"
    );
    assert!(
        info.tainted_bindings()
            .iter()
            .all(|b| b.source_path != "trpc.input"),
        "unrelated .middleware receiver must not emit trpc.input binding"
    );
}

/// Issue #1843: dense minified bundles reuse short identifiers across thousands
/// of scopes, so the module-wide, name-keyed `tainted_bindings` set grew
/// super-linearly (the O(n) dedup + per-ident chain scans compounding into a
/// runaway-memory / no-output OOM on `fallow dead-code`). A per-module breadth
/// cap bounds the working set. Without the cap this input records tens of
/// thousands of bindings (two per direct member-access declaration plus the
/// chained fan-out); with it the count stays bounded and the parse completes
/// fast. The security tainted-sink layer is false-negative-preferring, so
/// degrading over-cap flows to module-level reachability is the safe direction,
/// mirroring the `MAX_TAINT_BINDING_HOPS` depth cap.
#[test]
fn tainted_binding_recording_is_bounded_on_dense_source() {
    use std::fmt::Write as _;

    let mut source = String::new();
    for k in 0..6000 {
        // Each declaration records TWO distinct tainted bindings
        // (`e.fN.g` and its object path `e.fN`), so 6000 declarations would
        // otherwise seed 12000 direct bindings before any chain fan-out.
        let _ = writeln!(source, "const u{k} = e.f{k}.g;");
    }
    // A chain step (`const c = `${u0}``) referencing an already-tainted local,
    // exercising the chain-scan guard once the breadth cap is reached.
    source.push_str("const chainA = `${u0}`;\n");
    source.push_str("const chainB = `${chainA}`;\n");

    let info = parse_ts(&source);

    assert!(
        !info.tainted_bindings().is_empty(),
        "the cap must not zero out taint recording on smaller inputs"
    );
    // `MAX_TAINTED_BINDINGS_PER_MODULE` is a hard ceiling in `push_tainted_binding`,
    // so the count can never exceed it (this dense input deterministically
    // saturates to exactly the cap). Without the cap this input records ~36000.
    assert!(
        info.tainted_bindings().len() <= 4096,
        "tainted binding recording must stay bounded at the per-module cap on \
         dense minified-style source (got {})",
        info.tainted_bindings().len()
    );
}

/// Issue #1843 follow-up: the object-binding fixed-point could blow up on a real
/// minified bundle full of nested object maps (a 2.1 MB oxfmt bundle hung the
/// parse for over 90s). The prefix index plus the per-module size and pass caps
/// bound it. Without them, this input's fixed-point runs candidate-count passes
/// over an unbounded, growing `binding_target_names` (tens of seconds); with
/// them it completes near-instantly.
#[test]
fn object_binding_resolution_is_bounded_on_dense_source() {
    use std::fmt::Write as _;
    use std::time::Instant;
    let mut src = String::from("class K {}\n");
    // large binding_target_names seed
    for i in 0..4000 {
        let _ = writeln!(src, "declare const t{i}: K;");
    }
    // wide object literal + a deep rebinding chain (the fixed-point driver)
    src.push_str("const a0 = { ");
    for i in 0..200 {
        let _ = write!(src, "p{i}: t{i}, ");
    }
    src.push_str("};\n");
    for k in 1..4000 {
        let _ = writeln!(src, "const a{k} = {{ p: a{} }};", k - 1);
    }
    let start = Instant::now();
    let _ = parse_ts(&src);
    let elapsed = start.elapsed();
    assert!(
        elapsed.as_secs() < 20,
        "object-binding resolution must stay bounded on dense source (took {elapsed:?}); \
         without the caps this input runs for well over a minute"
    );
}

#[test]
fn sink_flags_identifier_only_arguments() {
    let info = parse_ts(
        "log.info({ input: { id, folderId: input.payload.folderId } });\n\
         log.warn(`deleting ${input.id}`, 'done');\n\
         log.error({ id, email: input?.email });\n\
         log.debug({ id: input.id, user });\n\
         console.info(ids[0]);\n\
         console.warn({ id: req.session.id });\n\
         console.error(String(id));\n\
         console.debug({ ...input });\n\
         db.query({ id });",
    );
    let flag = |callee: &str| {
        info.security_sinks()
            .iter()
            .find(|s| s.callee_path == callee && s.arg_index == 0)
            .unwrap_or_else(|| panic!("{callee} sink captured"))
            .arg_reads_only_identifiers
    };
    assert!(flag("log.info"));
    assert!(flag("log.warn"));
    for callee in [
        "log.error",
        "log.debug",
        "console.info",
        "console.warn",
        "console.error",
        "console.debug",
        "db.query",
    ] {
        assert!(!flag(callee), "{callee} reads a non-identifier value");
    }
}

/// Regression for #7334: `?.` hid each request source, so `fallow security`
/// gave no source-backed candidate for `exec(req.query?.cmd)`.
#[test]
fn a_request_read_behind_optional_chaining_gives_the_facts_of_the_plain_read() {
    let facts = |body: &str| {
        let info = parse_ts(&format!(
            "async function handle(req, res, context, key) {{ {body} }}"
        ));
        let sourced = !info.tainted_bindings().is_empty()
            || info
                .security_sinks()
                .iter()
                .any(|sink| !sink.arg_source_paths.is_empty());
        let facts = format!("{:?} {:?}", info.security_sinks(), info.tainted_bindings());
        (sourced, facts)
    };
    for body in [
        "eval(req.query?.cmd);",
        "eval(req?.query.cmd);",
        "eval(req?.query?.cmd);",
        "eval((req?.query)?.cmd);",
        "eval((req?.query)?.cmd.trim());",
        "eval((req?.query as Query)?.cmd.trim());",
        "eval((req?.query!)?.cmd.trim());",
        "eval((req?.query)?.[key]);",
        "eval((req?.query as Query)?.[key]);",
        "eval(`run ${req.body?.name}`);",
        "eval(req.params?.[key]);",
        "eval(req.query?.cmd.trim());",
        "eval(req.headers?.get('x-cmd'));",
        "eval((req.body as Body)?.cmd);",
        "eval((await context.params)?.id);",
        "eval(req.body?.cmd!);",
        "log.info(req.body?.id);",
        "log.info(req.body?.id!);",
        "log.info({ id: req.body?.id, email: req.body?.email });",
        "const cmd = req.query?.cmd; eval(cmd);",
        "const cmd = (req?.query)?.cmd; eval(cmd);",
        "const cmd = (req?.query as Query)?.cmd; eval(cmd);",
        "const cmd = req.query?.cmd!; eval(cmd);",
        "const cmd = req?.originalUrl; eval(cmd);",
        "const cmd = (await context.params)?.id; eval(cmd);",
        "const { cmd } = req?.query; eval(cmd);",
        "const { cmd } = req.body?.input; eval(cmd);",
    ] {
        // The plain form keeps the length, so the spans are equal too.
        let plain = facts(&body.replace("?.[", "  [").replace("?.", " ."));
        assert!(plain.0, "{body}");
        assert_eq!(facts(body), plain, "{body}");
    }
}

#[test]
fn optional_chaining_gives_a_source_only_for_a_request_read() {
    for body in [
        "eval(event?.data);",
        "eval(event?.data.name);",
        "eval(event?.data[0].req.body);",
        "eval(cache?.get(key).req.query);",
        "const name = event?.data; eval(name);",
        "eval(db.query?.cmd);",
        "eval(context?.url);",
        "eval(req[key]?.cmd);",
    ] {
        let info = parse_ts(&format!(
            "function handle(event, req, cache, key) {{ {body} }}"
        ));
        for sink in info.security_sinks() {
            assert_eq!(sink.arg_source_paths, Vec::<String>::new(), "{body}");
        }
        assert!(info.tainted_bindings().is_empty(), "{body}");
    }
}

#[test]
fn local_and_destructured_locals_behind_optional_chaining_capture_idents_and_sources() {
    let local_info = parse_ts("function handle(req) { const q = req.query; eval(q?.cmd); }");
    let local_sink = local_info
        .security_sinks()
        .iter()
        .find(|s| s.callee_path == "eval")
        .expect("eval sink");
    assert!(
        local_sink.arg_idents.iter().any(|n| n == "q"),
        "expected `q` in arg_idents: {:?}",
        local_sink.arg_idents
    );
    assert!(
        local_info
            .tainted_bindings()
            .iter()
            .any(|b| b.local == "q" && b.source_path == "req.query"),
        "expected `q -> req.query` tainted binding: {:?}",
        local_info.tainted_bindings()
    );

    let destructured_info =
        parse_ts("function handle(req) { const { query } = req; eval(query?.cmd); }");
    let destructured_sink = destructured_info
        .security_sinks()
        .iter()
        .find(|s| s.callee_path == "eval")
        .expect("eval sink");
    assert!(
        destructured_sink.arg_idents.iter().any(|n| n == "query"),
        "expected `query` in arg_idents: {:?}",
        destructured_sink.arg_idents
    );
    assert!(
        destructured_info
            .tainted_bindings()
            .iter()
            .any(|b| b.local == "query" && b.source_path == "req.query"),
        "expected `query -> req.query` tainted binding: {:?}",
        destructured_info.tainted_bindings()
    );

    let renamed_info = parse_ts("function handle(req) { const { query: q } = req; eval(q?.cmd); }");
    assert!(
        renamed_info
            .tainted_bindings()
            .iter()
            .any(|b| b.local == "q" && b.source_path == "req.query"),
        "expected `q -> req.query` tainted binding: {:?}",
        renamed_info.tainted_bindings()
    );

    let koa_info =
        parse_ts("function handle(ctx) { const { body } = ctx.request; eval(body?.cmd); }");
    assert!(
        koa_info
            .tainted_bindings()
            .iter()
            .any(|b| b.local == "body" && b.source_path == "ctx.request.body"),
        "expected `body -> ctx.request.body` tainted binding: {:?}",
        koa_info.tainted_bindings()
    );

    let nested_req_info =
        parse_ts("function handle(o) { const { body } = o.req; eval(body.cmd); }");
    assert!(
        nested_req_info
            .tainted_bindings()
            .iter()
            .any(|b| b.local == "body" && b.source_path == "o.req.body"),
        "expected `body -> o.req.body` tainted binding: {:?}",
        nested_req_info.tainted_bindings()
    );

    let defaulted_info =
        parse_ts("function handle(req) { const { query = {} } = req; eval(query?.cmd); }");
    assert!(
        defaulted_info
            .tainted_bindings()
            .iter()
            .any(|b| b.local == "query" && b.source_path == "req.query"),
        "expected `query -> req.query` tainted binding with default value: {:?}",
        defaulted_info.tainted_bindings()
    );
}

#[test]
fn param_object_optional_chaining_matches_plain_facts_for_trpc_and_orpc() {
    type Harness = (&'static str, &'static str, fn(&str) -> String);
    let harnesses: [Harness; 2] = [
        ("trpc", "trpc.input", |body: &str| {
            format!(
                r"
                    import {{ initTRPC }} from '@trpc/server';
                    const t = initTRPC.create();
                    export const router = t.router({{
                        run: t.procedure.mutation((opts) => {{ {body} }}),
                    }});
                    "
            )
        }),
        ("orpc", "orpc.input", |body: &str| {
            format!(
                r"
                    import {{ os }} from '@orpc/server';
                    export const proc = os.handler((opts) => {{ {body} }});
                    "
            )
        }),
    ];

    for (label, expected_source, wrap) in harnesses {
        let facts = |body: &str| {
            let info = parse_ts(&wrap(body));
            let sourced = info
                .tainted_bindings()
                .iter()
                .any(|b| b.source_path == expected_source)
                || info
                    .security_sinks()
                    .iter()
                    .any(|s| s.arg_source_paths.iter().any(|p| p == expected_source));
            let snapshot = format!("{:?} {:?}", info.security_sinks(), info.tainted_bindings());
            (sourced, snapshot)
        };

        for body in [
            "eval(opts.input?.cmd);",
            "eval(opts?.input?.cmd);",
            "eval((opts?.input)?.cmd.trim());",
            "eval((opts?.input as Input)?.cmd);",
            "eval(opts.input?.[key]);",
            "eval(`run ${opts.input?.cmd}`);",
            "sql`SELECT ${opts.input?.id}`;",
            "console.log(opts.input?.userId);",
            "console.log({ userId: opts.input?.userId });",
            "Object.assign(x, opts.input?.pick('a'));",
            "const c = opts.input?.cmd; eval(c);",
            "const w = opts?.input; eval(w.cmd);",
            "const { d } = opts?.input; eval(d);",
            "const s = `run ${opts.input?.cmd}`; eval(s);",
        ] {
            // The plain form keeps the length, so the spans are equal too.
            let plain = facts(&body.replace("?.[", "  [").replace("?.", " ."));
            assert!(plain.0, "{label}: plain form should carry source: {body}");
            assert_eq!(facts(body), plain, "{label}: {body}");
        }

        for safe_body in [
            "exec(opts.ctx?.user);",
            "exec(opts?.ctx?.user);",
            "exec(opts[key]?.input);",
            "exec(other.input?.cmd);",
            "if (cond) { const opts = safe; exec(opts.input?.cmd); }",
            "const c = opts.ctx?.user; exec(c);",
            "const { d } = opts?.ctx; exec(d);",
        ] {
            let info = parse_ts(&wrap(safe_body));
            let has_source = info
                .tainted_bindings()
                .iter()
                .any(|b| b.source_path == expected_source)
                || info
                    .security_sinks()
                    .iter()
                    .any(|s| s.arg_source_paths.iter().any(|p| p == expected_source));
            assert!(
                !has_source,
                "{label}: unexpected {expected_source} for safe `{safe_body}`, sinks: {:?}, bindings: {:?}",
                info.security_sinks(),
                info.tainted_bindings()
            );
        }
    }
}
