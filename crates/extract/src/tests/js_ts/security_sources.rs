//! Issue #859: extract-layer capture of sink argument identifiers and
//! tainted-source bindings that feed the analyze-layer source-to-sink trace.

use std::path::Path;

use fallow_types::discover::FileId;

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
    assert_eq!(binding.source_path, "trpc.procedure-input");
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
        .map(|binding| binding.local.as_str())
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

/// The security facts of `source`, without spans.
fn source_facts(source: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let info = parse_ts(source);
    let sinks = info.security_sinks().iter().map(|sink| {
        format!(
            "{} {:?} {:?} {:?} {}",
            sink.callee_path,
            sink.arg_kind,
            sink.arg_idents,
            sink.arg_source_paths,
            sink.arg_reads_only_identifiers,
        )
    });
    let bindings = info
        .tainted_bindings()
        .iter()
        .map(|binding| format!("{} {}", binding.local, binding.source_path));
    let sanitized = info
        .sanitized_sink_args()
        .iter()
        .map(|arg| format!("{} {:?}", arg.arg_index, arg.scope));
    (sinks.collect(), bindings.collect(), sanitized.collect())
}

/// A comparison of two forms proves nothing when both give no evidence.
fn assert_reads_a_value(source: &str, facts: &(Vec<String>, Vec<String>, Vec<String>)) {
    assert!(!facts.0.is_empty(), "no sink in {source}");
    let evidence = format!("{facts:?}");
    assert!(
        ["req.", "procedure-input", "process", "Math"]
            .iter()
            .any(|read| evidence.contains(read)),
        "no source in {source}: {evidence}"
    );
}

#[test]
fn an_optional_chain_reads_the_same_source_as_a_plain_chain() {
    for optional in [
        "exec(req.query?.cmd);",
        "exec(req?.query.cmd);",
        "exec(req?.query?.cmd);",
        "exec((req?.query).cmd);",
        "exec(req.query?.cmd!);",
        "exec(req?.query!.cmd);",
        "exec(req.query?.['cmd']);",
        "exec(req?.['query'].cmd);",
        "exec(req.query?.[key]);",
        "exec(req.query?.cmd.trim());",
        "exec(req.query.cmd?.trim());",
        "exec(req.query.pick?.(key));",
        "exec(`ls ${req.query?.dir} ${process.env?.HOME}`);",
        "const cmd = req.query?.cmd; exec(cmd);",
        "const cmd = 'ls ' + req?.query?.cmd; exec(cmd);",
        "const cmd = req.query?.['cmd']; exec(cmd);",
        "const cmd = req.query?.[key]; exec(cmd);",
        "const { cmd } = req?.query; exec(cmd);",
        "const query = req?.query; exec(query?.cmd);",
        "const pick = (r) => r?.query?.cmd; const cmd = pick?.(req); exec(cmd);",
        "t.procedure.mutation(({ input }) => exec(input?.cmd));",
        "(t?.procedure)?.mutation(({ input }) => exec(input.cmd));",
        "(os?.handler)?.(({ input }) => exec(input.cmd));",
        "(routers[key].procedure?.query)(({ input }) => exec(input.cmd));",
        "(routers[key]?.handler)(({ input }) => exec(input.cmd));",
        "const { cmd } = req?.query?.[key]; exec(cmd);",
        "logger.info(req.body?.id);",
        "logger.info(req.body?.email);",
        "fetch(process.env?.NEXT_PUBLIC_URL);",
        "import DOMPurify from 'dompurify'; el.innerHTML = DOMPurify?.sanitize(req.body?.html);",
        "const esc = (s) => s?.replace(/&/g, '&amp;')?.replace(/</g, '&lt;').replace(/>/g, '&gt;'); el.innerHTML = esc(req.body?.html);",
        "import DOMPurify from 'dompurify'; el.innerHTML = (DOMPurify?.sanitize)?.(req.body?.html);",
        "const allowed = ['/a']; \
         function go(req) { const url = req?.query.url; if (!allowed?.includes(url)) return; fetch(url); }",
        "import path from 'node:path'; \
         function read(req) { \
           const file = path.join('x', req?.query.file); const rel = path?.relative('x', file); \
           if (rel?.startsWith('..') || path?.isAbsolute(rel)) return; \
           open(file); }",
        "function local(value) { \
           const url = new URL(value, location?.origin); \
           if (url?.origin !== location?.origin || url?.pathname?.startsWith('//')) return '/'; \
           return url?.pathname; } \
         res.redirect(local(req?.query.next));",
        "value.repeat(Math?.min(req.query?.count, 10));",
        "const token = Math?.random()?.toString(36);",
        "/^(a+)+$/?.test(req.query?.value);",
    ] {
        let plain = optional
            .replace("?.[", "[")
            .replace("?.(", "(")
            .replace("?.", ".");
        let facts = source_facts(&plain);
        assert_reads_a_value(&plain, &facts);
        assert_eq!(source_facts(optional), facts, "{optional}");
    }
}

#[test]
fn a_key_and_a_type_assertion_keep_the_facts_of_a_plain_read() {
    for (written, plain) in [
        ("exec(req?.['query' as const].cmd);", "exec(req.query.cmd);"),
        ("cp!.exec(req!.query!.cmd);", "cp.exec(req.query.cmd);"),
        ("exec(req?.[<string>'query']?.cmd);", "exec(req.query.cmd);"),
        (
            "routers[key]!['handler'](({ input }) => exec(input.cmd));",
            "routers[key].handler(({ input }) => exec(input.cmd));",
        ),
        (
            "const allowed = ['/a']; \
             function go(req) { const url = req.query.url; if ((!allowed.includes(url)) as boolean) return; fetch(url); }",
            "const allowed = ['/a']; \
             function go(req) { const url = req.query.url; if (!allowed.includes(url)) return; fetch(url); }",
        ),
        (
            "function local(value) { \
               const url = new URL(value, location.origin); \
               if (url['origin'] !== location.origin || url.pathname.startsWith('//')) return '/'; \
               return url?.['pathname']; } \
             res.redirect(local(req.query.next));",
            "function local(value) { \
               const url = new URL(value, location.origin); \
               if (url.origin !== location.origin || url.pathname.startsWith('//')) return '/'; \
               return url.pathname; } \
             res.redirect(local(req.query.next));",
        ),
        (
            "logger.info(req['body']['id']);",
            "logger.info(req.body.id);",
        ),
        (
            "fetch(process.env?.['NEXT_PUBLIC_URL' as const]);",
            "fetch(process.env.NEXT_PUBLIC_URL);",
        ),
        (
            "const pick = (r) => r.query.cmd; const cmd = (pick as Pick)!?.(req); exec(cmd);",
            "const pick = (r) => r.query.cmd; const cmd = pick(req); exec(cmd);",
        ),
        (
            "import DOMPurify from 'dompurify'; el.innerHTML = DOMPurify!['sanitize'](req.body.html);",
            "import DOMPurify from 'dompurify'; el.innerHTML = DOMPurify.sanitize(req.body.html);",
        ),
    ] {
        let facts = source_facts(plain);
        assert_reads_a_value(plain, &facts);
        assert_eq!(source_facts(written), facts, "{written}");
    }
}

/// A check that leaves an unsafe value must not hide the candidate.
#[test]
fn only_a_complete_check_sanitizes_a_value() {
    let path_guard = |test: &str| {
        format!(
            "import path from 'node:path'; \
             function read(req) {{ \
               const file = path.join('x', req.query.file); const rel = path.relative('x', file); \
               if ({test}) return; \
               open(file); }}"
        )
    };
    let escape = |amp: &str| {
        format!(
            "const esc = (s) => s{amp}.replace(/</g, '&lt;').replaceAll('>', '&gt;'); \
             el.innerHTML = esc(req.body.html);"
        )
    };
    let same_origin = |after: &str| {
        format!(
            "function next(v) {{ \
               const url = new URL(v, location.origin); \
               if (url.origin !== location.origin || url.pathname.startsWith('//', 0)) return '/'; \
               {after} return url.pathname; }} \
             res.redirect(next(req.query.next));"
        )
    };
    for complete in [
        path_guard("rel.startsWith('..') || path.isAbsolute(rel)"),
        path_guard("path.isAbsolute(rel) || rel.startsWith('..', (0 as number))"),
        escape(".replace('a', 'b').replace(/&/g, '&amp;')"),
        escape(".replace((/&/g as RegExp), '&amp;')"),
        same_origin(""),
        escape(".replace(/&/g, '&amp;')"),
        escape(".replaceAll('&', '&amp;')"),
        escape(".replaceAll(/&/g, '&amp;')"),
    ] {
        assert!(!source_facts(&complete).2.is_empty(), "{complete}");
    }
    for partial in [
        path_guard("rel.startsWith('..', 1) || path.isAbsolute(rel)"),
        path_guard("path.isAbsolute(rel) || path.isAbsolute(rel)"),
        path_guard("rel.startsWith('..') || rel.startsWith('..')"),
        escape(".replace('&', '&amp;')"),
        escape(".replace(/&/, '&amp;')"),
        escape(".replaceAll(/&/gy, '&amp;')"),
        escape(""),
        escape(".replaceAll('&', '&amp;')").replace("; el", ".replaceAll('&lt;', '<'); el"),
        escape(".replaceAll('&', '&amp;')").replace("; el", ".replace(/x/, f); el"),
        same_origin("(url['pathname'] as string) = v;"),
    ] {
        assert_eq!(source_facts(&partial).2, Vec::<String>::new(), "{partial}");
    }
}

#[test]
fn component_markup_reads_a_local_through_an_optional_chain() {
    let source = "<script setup>const row = load();</script>\n\
                  <template><p v-html=\"row?.cells?.[0].html\" /></template>\n";
    let info = parse_source_to_module(FileId(0), Path::new("a.vue"), source, 0, false);
    let sink = info.security_sinks().first().expect("v-html is a sink");
    assert_eq!(sink.arg_idents, ["row"]);
}

#[test]
fn a_local_reads_its_source_through_a_key_or_a_type_assertion() {
    for (init, expected) in [
        ("req.query['cmd']", &["req.query.cmd", "req.query"][..]),
        ("req.headers[`x-id`]", &["req.headers.x-id", "req.headers"]),
        ("req['query'].cmd", &["req.query.cmd", "req.query"]),
        ("req.query[key]", &["req.query"]),
        ("(req.query as Query).cmd", &["req.query.cmd", "req.query"]),
        ("req.query!.cmd", &["req.query.cmd", "req.query"]),
        ("(<Query>req.query).cmd", &["req.query.cmd", "req.query"]),
        // A key with a dot is one property, not a path.
        ("table['req.query.cmd']", &["table"]),
        // The bundler puts a public variable in the build.
        (
            "process.env['NEXT_PUBLIC_URL']",
            &["process.env.NEXT_PUBLIC_URL"],
        ),
        ("read(req.query)[0]", &[]),
    ] {
        let info = parse_ts(&format!("const local = {init};"));
        let paths: Vec<_> = info
            .tainted_bindings()
            .iter()
            .map(|binding| binding.source_path.as_str())
            .collect();
        assert_eq!(paths, expected, "{init}");
    }
}
