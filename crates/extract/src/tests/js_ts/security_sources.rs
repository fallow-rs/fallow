//! Issue #859: extract-layer capture of sink argument identifiers and
//! tainted-source bindings that feed the analyze-layer source-to-sink trace.

use std::path::Path;

use fallow_types::discover::FileId;
use fallow_types::extract::ModuleInfo;

use crate::parse_source_to_module;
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
    assert_eq!(binding.source_path, "framework.request-input");
}

#[test]
fn route_callback_destructured_param_records_framework_source() {
    let info = parse_ts("app.post('/run', ({ body }) => { eval(body); });");
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "body")
        .expect("route callback destructured request param source");
    assert_eq!(binding.source_path, "framework.request-input");
}

#[test]
fn next_route_handler_param_records_next_request_source() {
    let info = parse_ts("export async function POST(request: Request) { eval(request); }");
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "request")
        .expect("Next route request param source");
    assert_eq!(binding.source_path, "next.request-input");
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
    assert_eq!(binding.source_path, "queue.job-input");
}

#[test]
fn queue_worker_constructor_param_records_job_source() {
    let info = parse_ts("new Worker('email', async ({ data }) => { eval(data); });");
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|b| b.local == "data")
        .expect("BullMQ worker destructured job param source");
    assert_eq!(binding.source_path, "queue.job-input");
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
    assert_eq!(binding.source_path, "graphql.resolver-args");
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
    assert_eq!(binding.source_path, "graphql.resolver-args");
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
    assert_eq!(binding.source_path, "graphql.resolver-args");
}

fn graphql_args_locals(source: &str) -> Vec<String> {
    parse_ts(source)
        .tainted_bindings()
        .iter()
        .filter(|b| b.source_path == "graphql.resolver-args")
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
            .all(|b| b.source_path != "graphql.resolver-args"),
        "{:?}",
        info.tainted_bindings()
    );
}

#[test]
fn orpc_handler_records_only_the_input_of_its_options() {
    let info = parse_ts(
        r"
        export const save = implement(contract)
            .links.save.handler(async ({ input: { url }, context }) => {
                eval(url);
                eval(context.user);
            });
        base.handler(({ input: { a: { b }, list: [first], ...rest } = {} }) => eval(b));
        export const load = createServerFn().handler(({ data }) => eval(data));
        ",
    );
    let locals: Vec<_> = info
        .tainted_bindings()
        .iter()
        .filter(|binding| binding.source_path == "orpc.procedure-input")
        // The key of a procedure local is `name#offset`.
        .filter_map(|binding| binding.local.split('#').next())
        .collect();
    assert_eq!(locals, ["url", "b", "first", "rest"]);
}

#[test]
fn non_trpc_query_callback_does_not_record_input_source() {
    let info = parse_ts("db.query(({ input }) => { eval(input.id); });");
    assert!(
        info.tainted_bindings()
            .iter()
            .all(|b| b.source_path != "trpc.procedure-input")
    );
}

/// The procedure sources that each `eval` argument reads, directly or through
/// a local, in source order. Two sources of one argument give `orpc+trpc`.
fn procedure_sources_of_evals(info: &ModuleInfo) -> Vec<Option<String>> {
    let mut sinks: Vec<_> = info
        .security_sinks()
        .iter()
        .filter(|sink| sink.callee_path == "eval")
        .collect();
    sinks.sort_by_key(|sink| sink.span_start);
    sinks
        .into_iter()
        .map(|sink| {
            let from_locals = info
                .tainted_bindings()
                .iter()
                .filter(|binding| sink.arg_idents.contains(&binding.local))
                .map(|binding| &binding.source_path);
            let mut sources: Vec<_> = sink
                .arg_source_paths
                .iter()
                .chain(from_locals)
                .filter_map(|path| path.strip_suffix(".procedure-input"))
                .collect();
            sources.sort_unstable();
            sources.dedup();
            (!sources.is_empty()).then(|| sources.join("+"))
        })
        .collect()
}

#[track_caller]
fn assert_procedure_sources(source: &str, expected: &[Option<&str>]) {
    let found = procedure_sources_of_evals(&parse_ts(source));
    let found: Vec<_> = found.iter().map(Option::as_deref).collect();
    assert_eq!(found, expected, "{source}");
}

const TRPC: Option<&str> = Some("trpc");
const ORPC: Option<&str> = Some("orpc");
const BOTH: Option<&str> = Some("orpc+trpc");

#[test]
fn a_procedure_callback_reads_its_input_from_its_options() {
    for (source, expected) in [
        (
            "t.procedure.input(schema).query(({ input }) => eval(input.id));",
            TRPC,
        ),
        ("t.procedure.query((opts) => eval(opts.input.id));", TRPC),
        (
            "t.procedure.mutation(async function (o) { eval(`${o.input}`); });",
            TRPC,
        ),
        (
            "t.procedure.subscription((async (o: any) => eval(o.input.a.b)) as any);",
            TRPC,
        ),
        ("t.procedure.query((o) => eval(o['input'].id));", TRPC),
        (
            "t.procedure.query((o) => eval((o as Opts).input.id));",
            TRPC,
        ),
        (
            "t.procedure.query((o) => { const id = o.input.id; eval(id); });",
            TRPC,
        ),
        (
            "t.procedure.query((o) => { const { id } = o.input; eval(id); });",
            TRPC,
        ),
        (
            "t.procedure.query((o) => { const { ctx, input: { id } } = o; eval(id); });",
            TRPC,
        ),
        (
            "t.procedure.query(({ ctx, ...rest }) => eval(rest.input.id));",
            TRPC,
        ),
        (
            "t.procedure.query((o) => { const all = o; eval(all.input.id); });",
            TRPC,
        ),
        (
            "t.procedure.query(({ input }) => { const all = input; eval(`${all}`); });",
            TRPC,
        ),
        (
            "t.procedure.query((o) => { [1].map(() => eval(o.input.id)); });",
            TRPC,
        ),
        (
            "function pick(req) { return req.input.id; }
             t.procedure.query((o) => { const id = pick(o); eval(id); });",
            TRPC,
        ),
        (
            "export namespace N { export const r = t.procedure.query((o) => eval(o.input.id)); }",
            TRPC,
        ),
        (
            "allow(role).input(schema).mutation(({ input }) => eval(input.id));",
            TRPC,
        ),
        (
            "t.procedure.query((o) => { const [id] = o.input; eval(id); });",
            TRPC,
        ),
        (
            "function pick(input) { return input.id; }
             t.procedure.query(({ input }) => { const id = pick(input) as string; eval(id); });",
            TRPC,
        ),
        ("(t.procedure as P).query((o) => eval(o.input.id));", TRPC),
        ("t['procedure']!.query((o) => eval(o.input.id));", TRPC),
        (
            "(allow(role)['input'](schema) satisfies P).query((o) => eval(o.input.id));",
            TRPC,
        ),
        ("os.handler((opts) => eval(opts.input.id));", ORPC),
        ("os['handler'](({ input }) => eval(input.id));", ORPC),
    ] {
        assert_procedure_sources(source, &[expected]);
    }
}

#[test]
fn a_named_callback_or_a_middleware_reads_the_procedure_input() {
    for (source, expected) in [
        // A callback that the file declares by name, before or after the call.
        (
            "const run = (o) => eval(o.input.id); t.procedure.query(run);",
            TRPC,
        ),
        (
            "os.handler(run); async function run(o) { eval(o.input.id); }",
            ORPC,
        ),
        (
            "function run({ input: value }) { eval(value.id); } os.handler(run);",
            ORPC,
        ),
        (
            "function run(o) { eval(o.input.id); } function add() { type run = 1; os.handler(run); }",
            ORPC,
        ),
        (
            "const run = (o) => eval(o.input.id); const alias = run; t.procedure.query(alias);",
            TRPC,
        ),
        (
            "let run; run = (o) => eval(o.input.id); t.procedure.query(run);",
            TRPC,
        ),
        // The declared dependency selects one of the sources later.
        (
            "function run(o) { eval(o.input.id); } os.handler(run); t.procedure.query(run);",
            BOTH,
        ),
        // Middleware.
        (
            "t.procedure.use(({ input, next }) => { eval(input.id); return next(); });",
            TRPC,
        ),
        (
            "t.middleware((opts) => { eval(opts.input.id); return opts.next(); });",
            TRPC,
        ),
        (
            "t.procedure.use((o) => { const { next } = o; eval(o.input.id); return next(); });",
            TRPC,
        ),
        (
            "t.procedure.use((o) => { const all = o; eval(all.input.id); return all.next(); });",
            TRPC,
        ),
        (
            "os.middleware(({ next }, input) => { eval(input.id); return next(); });",
            ORPC,
        ),
        (
            "os.use((options, { id }) => { eval(id); return options.next(); });",
            ORPC,
        ),
        (
            "base.use(check, (input) => input);
             function check({ next }, value) { eval(value.id); return next(); }",
            ORPC,
        ),
    ] {
        assert_procedure_sources(source, &[expected]);
    }
}

#[test]
fn a_procedure_input_stays_in_its_scope() {
    for (source, expected) in [
        ("t.procedure.query((opts) => eval(opts.ctx.id));", None),
        ("t.procedure.query((opts) => eval(opts.inputs.id));", None),
        ("t.procedure.query((opts) => eval(opts));", None),
        (
            "t.procedure.query((o) => { const { ctx } = o; eval(ctx.id); });",
            None,
        ),
        ("t.procedure.query((input) => eval(input.ctx.id));", None),
        // An inner binding hides the options object.
        (
            "t.procedure.query((o) => list.map((o) => eval(o.input.id)));",
            None,
        ),
        (
            "t.procedure.query((o) => { { const o = load(); eval(o.input.id); } });",
            None,
        ),
        (
            "t.procedure.query((o) => { try { o.next(); } catch (o) { eval(o.input.id); } });",
            None,
        ),
        (
            "t.procedure.query((o) => { function f() { { var o = load(); } eval(o.input.id); } });",
            None,
        ),
        (
            "t.procedure.query((o) => { const g = function o() { eval(o.input.id); }; });",
            None,
        ),
        (
            "t.procedure.query((o) => { function h(...[o]) { eval(o.input.id); } });",
            None,
        ),
        // Another function uses the same names.
        (
            "t.procedure.query((o) => o.input.id); const other = (o) => eval(o.input.id);",
            None,
        ),
        (
            "t.procedure.query(({ input }) => input); const other = (input) => eval(input.id);",
            None,
        ),
        (
            "t.procedure.query((o) => { const id = o.input.id; return id; });
             const other = (o) => { const id = o.ctx.id; eval(id); };",
            None,
        ),
        // A middleware of oRPC does not change the source of a tRPC resolver.
        (
            "os.use(({ next }, input) => next());
             t.procedure.query(({ input }) => eval(input.id));",
            TRPC,
        ),
        ("db.query((opts) => eval(opts.input.id));", None),
        ("app.use((req, res) => eval(res.id));", None),
        ("emitter.use((o) => eval(o.input.id));", None),
        (
            "const lib = { use(f) { f({ input: 1, next() {} }); } };
             lib.use((o) => { eval(o.input); o.next(); });",
            None,
        ),
        // The name in the call refers to another function.
        (
            "function run(o) { eval(o.input.id); } const add = (run) => t.procedure.query(run);",
            None,
        ),
        (
            "let run = (o) => eval(o.input.id); run = safe; t.procedure.query(run);",
            None,
        ),
    ] {
        assert_procedure_sources(source, &[expected]);
    }
    // A function with the name of the helper is not the helper.
    for helper in ["{ var pick = (x) => x.ctx.id; }", "pick = (x) => x.ctx.id;"] {
        assert_procedure_sources(
            &format!(
                "function pick(x) {{ return x.input.id; }}
                 t.procedure.query((o) => {{ {helper} const id = pick(o); eval(id); }});"
            ),
            &[None],
        );
    }
    assert_procedure_sources(
        "function run(o) { eval(o.input.id); }
         function add() { { var run = (o) => eval(o.input.id); } t.procedure.query(run); }",
        &[None, TRPC],
    );
}

#[test]
fn a_value_without_input_replaces_the_procedure_input() {
    for (body, expected) in [
        (
            "eval(o.input.id); o = { input: { id: 1 } }; eval(o.input.id);",
            [TRPC, None],
        ),
        (
            "let id = o.input.id; eval(id); id = 'ok'; eval(id);",
            [TRPC, None],
        ),
        (
            "var id = o.input.id; eval(id); var id = o.ctx.id; eval(id);",
            [TRPC, None],
        ),
        (
            "eval(o.input); o.input = 'ok'; eval(o.input);",
            [TRPC, None],
        ),
        (
            "let id = o.input.id; for (id of list) { eval(id); } eval(id);",
            [None, TRPC],
        ),
        (
            "let all = o; all = o.ctx; eval(all.input.id); eval(o.input.id);",
            [None, TRPC],
        ),
        // The new value still holds input, or the write can be skipped.
        (
            "let id = o.input.id; id = id.trim(); eval(id); eval(1 + id);",
            [TRPC, TRPC],
        ),
        (
            "let id = o.input.id; if (!id) id = 'none'; eval(id); if (!id) { id = 'none'; } eval(id);",
            [TRPC, TRPC],
        ),
        (
            "let id = o.input.id; id ||= 'none'; eval(id); const reset = () => { id = ''; }; eval(id);",
            [TRPC, TRPC],
        ),
    ] {
        let source = format!("t.procedure.query((o) => {{ {body} }});");
        assert_procedure_sources(&source, &expected);
    }
}

#[test]
fn each_component_script_keeps_its_procedure_source() {
    // Both scripts declare `id` at the same offset of their own body.
    let source = "<script>\nt.procedure.query(o=>{const id=o.input.id;eval(id)})\n</script>\n\
                  <script setup>\n       os.handler(o=>{const id=o.input.id;eval(id)})\n</script>\n";
    let info = parse_source_to_module(FileId(0), Path::new("a.vue"), source, 0, false);
    let found = procedure_sources_of_evals(&info);
    let found: Vec<_> = found.iter().map(Option::as_deref).collect();
    assert_eq!(found, [TRPC, ORPC]);
}

#[test]
fn many_procedures_keep_the_input_of_the_first_one() {
    let source = format!(
        "t.procedure.query(({{ input }}) => eval(input.id));{}",
        "t.procedure.query((o) => o.input);".repeat(5000)
    );
    assert_procedure_sources(&source, &[TRPC]);
}

#[test]
fn procedure_input_keeps_the_taint_depth_limit() {
    let chain = "const a = input; const b = a; eval(b); const c = b; eval(c);";
    assert_procedure_sources(
        &format!("t.procedure.query(({{ input }}) => {{ {chain} }});"),
        &[TRPC, None],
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
