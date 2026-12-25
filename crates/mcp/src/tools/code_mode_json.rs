//! The JSON boundary of a snippet. It covers the result, the parameters of the
//! host calls, and the text of the errors that the snippet throws.

use rquickjs::{Ctx, Error as JsError, Exception, FromJs, Function, IntoJs, Object, Value};

/// Most values that the parameters of one host call can hold. An object can
/// repeat its children, for example `{ a: q, b: q }` at each level. It then has
/// exponentially many values, so the read stops at this count.
const MAX_PARAM_VALUES: u32 = 100_000;

/// How many thrown values the error text follows when the getters of a thrown
/// value throw again.
const MAX_THROWN_READS: usize = 4;

/// The functions of the boundary. The script runs before user code and keeps
/// each intrinsic that it needs, so a snippet cannot override
/// `JSON.stringify`, `Number.isFinite`, `Function.prototype.call` or
/// `Symbol.hasInstance`.
///
/// One `JSON.stringify` pass serializes and checks a value. It reads each
/// getter one time, and it coerces a boxed `Number` one time with `ToNumber`.
const BOUNDARY_JS: &str = r#"
(maxParamValues) => {
    const apply = Reflect.apply;
    const stringify = JSON.stringify;
    const isArray = Array.isArray;
    const isFiniteNumber = Number.isFinite;
    const numberValueOf = Number.prototype.valueOf;
    const slice = String.prototype.slice;
    const toNumber = Number;
    const promiseThen = Promise.prototype.then;
    const ErrorCtor = Error;
    const RangeErrorCtor = RangeError;
    const TypeErrorCtor = TypeError;
    const noop = () => {};
    const asyncError = "async Code Mode snippets are not supported; use synchronous fallow host calls";
    const isGenuinePromise = (val) => {
        if (val === null || (typeof val !== "object" && typeof val !== "function")) {
            return false;
        }
        try {
            apply(promiseThen, val, [noop, noop]);
            return true;
        } catch (_err) {
            return false;
        }
    };
    const isBoxedNumber = (val) => {
        try {
            apply(numberValueOf, val, []);
            return true;
        } catch (_err) {
            return false;
        }
    };
    // `frame` is the entry of `holder`, linked to the entries above it. The
    // entry of the root value has no parent.
    const pathOf = (frame, holder, key) => {
        let path = "";
        while (frame !== null) {
            path = (isArray(holder) ? `[${key}]` : `.${key}`) + path;
            ({ parent: frame, holder, key } = frame);
        }
        return path[0] === "." ? apply(slice, path, [1]) : path;
    };
    const serialize = (value, place, maxValues, visit) => {
        let count = 0;
        let frame = null;
        return stringify(value, function (key, val) {
            count += 1;
            if (count > maxValues) {
                throw new RangeErrorCtor(`${place} must not hold more than ${maxValues} values`);
            }
            visit(this, key, val);
            while (frame !== null && frame.value !== this) {
                frame = frame.parent;
            }
            const plain =
                val !== null && typeof val === "object" && isBoxedNumber(val) ? toNumber(val) : val;
            if (typeof plain === "number" && !isFiniteNumber(plain)) {
                const path = pathOf(frame, this, key);
                const at = path === "" ? "" : ` at \`${path}\``;
                throw new RangeErrorCtor(`non-finite number \`${plain}\`${at} is not allowed in ${place}`);
            }
            if (plain !== null && typeof plain === "object") {
                frame = { parent: frame, holder: this, key, value: plain };
            }
            return plain;
        });
    };
    let readingParams = false;
    const readParams = (value) => {
        if (readingParams) {
            throw new ErrorCtor(
                "a host call cannot run while fallow reads the parameters of another host call; " +
                    "make the inner call first and pass its result"
            );
        }
        if (value === undefined || value === null) {
            return "{}";
        }
        readingParams = true;
        try {
            const json = serialize(value, "fallow host call parameters", maxParamValues, noop);
            if (json === undefined) {
                throw new TypeErrorCtor("fallow host call parameters must be JSON values");
            }
            return json;
        } finally {
            readingParams = false;
        }
    };
    return {
        execute: (makeUser) => {
            const user = makeUser();
            if (typeof user !== "function") {
                throw new ErrorCtor("code must evaluate to a function or function body");
            }
            const value = user({ fallow: globalThis.fallow, root: globalThis.root });
            if (isGenuinePromise(value)) {
                throw new ErrorCtor(asyncError);
            }
            return serialize(value, "code mode result", Infinity, (holder, key, val) => {
                if (holder === value && key === "then" && typeof val === "function") {
                    throw new ErrorCtor(asyncError);
                }
            });
        },
        run: (native) => (tool, params) => native(tool, readParams(params)),
        alias: (native) => (params) => native(readParams(params)),
        all: (native) => (requests) =>
            native(isArray(requests) ? readParams(requests) : undefined),
    };
}
"#;

/// The boundary functions of one engine context.
pub(super) struct Boundary<'js>(Object<'js>);

impl<'js> Boundary<'js> {
    pub(super) fn new(ctx: &Ctx<'js>) -> rquickjs::Result<Self> {
        let create: Function<'js> = ctx.eval(BOUNDARY_JS)?;
        create.call((MAX_PARAM_VALUES,)).map(Self)
    }

    /// `fallow.run` over `native`, which takes the tool name and the
    /// parameters as JSON text.
    pub(super) fn run(&self, native: impl IntoJs<'js>) -> rquickjs::Result<Function<'js>> {
        self.wrap("run", native)
    }

    /// One alias such as `fallow.analyze` over `native`, which takes the
    /// parameters as JSON text.
    pub(super) fn alias(&self, native: impl IntoJs<'js>) -> rquickjs::Result<Function<'js>> {
        self.wrap("alias", native)
    }

    /// `fallow.all` over `native`, which takes the requests as JSON text, or
    /// `undefined` when the argument is not an array.
    pub(super) fn all(&self, native: impl IntoJs<'js>) -> rquickjs::Result<Function<'js>> {
        self.wrap("all", native)
    }

    fn wrap(&self, kind: &str, native: impl IntoJs<'js>) -> rquickjs::Result<Function<'js>> {
        self.0.get::<_, Function<'js>>(kind)?.call((native,))
    }

    /// Run the snippet `code` and give its result as JSON text.
    pub(super) fn execute(&self, ctx: &Ctx<'js>, code: &str) -> rquickjs::Result<String> {
        let snippet = compile_snippet(ctx, code)?;
        self.0
            .get::<_, Function<'js>>("execute")?
            .call::<_, Option<String>>((snippet,))?
            .ok_or_else(|| JsError::new_from_js_message("undefined", "json", "value is not JSON"))
    }
}

/// Compile `code` to a function that gives the user function.
///
/// The snippet is a function expression or a function body. A body can start
/// with the same tokens as an expression, so the expression form is only a
/// first attempt. The compile runs no user code, so a snippet runs one time.
fn compile_snippet<'js>(ctx: &Ctx<'js>, code: &str) -> rquickjs::Result<Function<'js>> {
    let code = code.trim();
    if ["(", "function", "async "]
        .iter()
        .any(|start| code.starts_with(start))
    {
        let expression = code.trim_end_matches(|c: char| c == ';' || c.is_whitespace());
        match ctx.eval(format!("(() => ({expression}\n))")) {
            Ok(snippet) => return Ok(snippet),
            Err(_) => drop(ctx.catch()),
        }
    }
    ctx.eval(format!("(() => (({{ fallow, root }}) => {{\n{code}\n}}))"))
}

/// Parse the JSON text of a snippet result.
///
/// The response holds the result one level deep, so the parse includes that
/// level. A client with the same nesting limit can then read the response.
pub(super) fn parse_result(json: &str) -> Result<serde_json::Value, String> {
    let nested = format!("[{}]", replace_lone_surrogates(json.to_owned()));
    serde_json::from_str::<[serde_json::Value; 1]>(&nested)
        .map(|[value]| value)
        .map_err(|err| {
            format!(
                "the code mode result cannot be read as JSON ({err}); return a smaller \
                 projection that is not nested as deep"
            )
        })
}

/// Replace each `\uXXXX` escape of a lone surrogate with `\ufffd`.
///
/// A JS string can hold half of a surrogate pair, for example after `slice`
/// inside an emoji. `JSON.stringify` writes such a half as an escape, which
/// is not valid Unicode, so `serde_json` refuses the full text. The engine
/// writes a complete pair as the character, never as two escapes.
pub(super) fn replace_lone_surrogates(mut json: String) -> String {
    let mut from = 0;
    while let Some(offset) = json[from..].find('\\') {
        let start = from + offset;
        let escape = json.as_bytes().get(start + 1..start + 6);
        let is_surrogate = escape.is_some_and(|escape| {
            escape[0] == b'u'
                && escape[1].eq_ignore_ascii_case(&b'd')
                && matches!(escape[2], b'8' | b'9' | b'a'..=b'f' | b'A'..=b'F')
        });
        if is_surrogate {
            json.replace_range(start..start + 6, "\\ufffd");
            from = start + 6;
        } else {
            from = start + 2;
        }
    }
    json
}

/// The text of the error that the engine raised for `err`.
///
/// A thrown value can have getters, and a read of one can throw too. The text
/// is then the text of that second error, so a getter that never ends gives
/// the `interrupted` error of the deadline.
pub(super) fn js_error_message(ctx: &Ctx<'_>, err: &JsError) -> String {
    if err.is_exception() {
        for _ in 0..MAX_THROWN_READS {
            match thrown_text(ctx, ctx.catch()) {
                Ok(Some(text)) => return text,
                Ok(None) => break,
                Err(_) => {}
            }
        }
    }
    err.to_string()
}

/// The message of a thrown `Error`, or another thrown value as JSON text.
fn thrown_text<'js>(ctx: &Ctx<'js>, thrown: Value<'js>) -> rquickjs::Result<Option<String>> {
    if let Ok(exception) = Exception::from_js(ctx, thrown.clone()) {
        let message: Value<'js> = exception.get("message")?;
        if message.is_string()
            && let Some(json) = json_text(ctx, message)?
        {
            return Ok(serde_json::from_str(&json).ok());
        }
    }
    json_text(ctx, thrown)
}

fn json_text<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<Option<String>> {
    ctx.json_stringify(value)?
        .map(|json| json.to_string().map(replace_lone_surrogates))
        .transpose()
}

#[cfg(test)]
#[path = "code_mode_snippet_tests.rs"]
mod snippet_tests;

#[cfg(test)]
mod tests {
    use super::super::tests::run_snippet;

    #[test]
    fn non_finite_numbers_are_rejected_in_analyze_and_batch_before_json_coercion() {
        for bad in ["NaN", "Infinity", "-Infinity"] {
            let analyze_code =
                format!(r#"return fallow.analyze({{ kind: "duplication", threshold: {bad} }});"#);
            let (ok, json, _) = run_snippet(&analyze_code, 200_000);
            assert!(!ok, "fallow.analyze with threshold {bad} must fail: {json}");
            assert!(
                json["error"]
                    .as_str()
                    .is_some_and(|e| e.contains("non-finite number")),
                "expected non-finite number error for {bad}, got: {json}"
            );

            let batch_code = format!(
                r#"return fallow.all([{{ tool: "analyze", params: {{ kind: "duplication", threshold: {bad} }} }}]);"#
            );
            let (batch_ok, batch_json, _) = run_snippet(&batch_code, 200_000);
            assert!(
                !batch_ok,
                "fallow.all with threshold {bad} must fail: {batch_json}"
            );
            assert!(
                batch_json["error"]
                    .as_str()
                    .is_some_and(|e| e.contains("non-finite number")),
                "expected non-finite number error in fallow.all for {bad}, got: {batch_json}"
            );
        }
    }

    #[test]
    fn non_finite_return_values_are_rejected_at_top_level_and_nested() {
        let snippets = [
            "return NaN;",
            "return Infinity;",
            "return -Infinity;",
            "return { value: NaN };",
            "return [1, Infinity, 3];",
            "return { nested: [{ value: -Infinity }] };",
            "return new Number(NaN);",
            "return { toJSON() { return Infinity; } };",
        ];
        for snippet in snippets {
            let (ok, json, _) = run_snippet(snippet, 200_000);
            assert!(!ok, "snippet `{snippet}` must fail: {json}");
            assert!(
                json["error"]
                    .as_str()
                    .is_some_and(|e| e.contains("non-finite number")),
                "expected non-finite number error for `{snippet}`, got: {json}"
            );
        }
    }

    #[test]
    fn genuine_null_and_finite_numbers_in_return_values_are_preserved() {
        let (ok, json, _) = run_snippet("return null;", 200_000);
        assert!(ok, "top-level null must succeed: {json}");
        assert_eq!(json["result"], serde_json::Value::Null);

        let (ok, json, _) = run_snippet("return { a: null, b: [null, 0, -0, 42.5] };", 200_000);
        assert!(ok, "nested null and finite numbers must succeed: {json}");
        assert_eq!(
            json["result"],
            serde_json::json!({ "a": null, "b": [null, 0, 0, 42.5] })
        );
    }

    #[test]
    fn return_value_validation_evaluates_getters_once() {
        let (ok, json, _) = run_snippet(
            r"
            let reads = 0;
            const payload = {
                get value() {
                    reads += 1;
                    return 7;
                },
                get reads() {
                    return reads;
                }
            };
            return payload;
            ",
            200_000,
        );
        assert!(ok, "getter returning finite number must succeed: {json}");
        assert_eq!(json["result"]["value"], 7);
        assert_eq!(json["result"]["reads"], 1);

        let (ok, json, _) = run_snippet(
            r"
            let reads = 0;
            const payload = {
                get value() {
                    reads += 1;
                    if (reads > 1) {
                        return 42;
                    }
                    return NaN;
                }
            };
            return payload;
            ",
            200_000,
        );
        assert!(
            !ok,
            "getter returning NaN on first read must fail without re-reading: {json}"
        );
        assert!(
            json["error"]
                .as_str()
                .is_some_and(|e| e.contains("non-finite number")),
            "expected non-finite number error, got: {json}"
        );
    }

    #[test]
    fn return_value_error_formatting_preserves_bigint_and_undefined() {
        let (ok, json, _) = run_snippet("return 1n;", 200_000);
        assert!(!ok, "BigInt return must fail: {json}");
        assert!(
            json["error"]
                .as_str()
                .is_some_and(|e| e.to_ascii_lowercase().contains("bigint")),
            "expected BigInt error, got: {json}"
        );

        let (ok, json, _) = run_snippet("return undefined;", 200_000);
        assert!(!ok, "undefined return must fail: {json}");
        assert!(
            json["error"].as_str().is_some_and(|e| !e.is_empty()),
            "expected non-empty error for undefined, got: {json}"
        );
    }

    #[test]
    fn boxed_number_bypasses_and_prototype_tampering_are_rejected() {
        let bypasses = [
            "Number.prototype.valueOf.call = () => 0; return new Number(NaN);",
            "const n = new Number(42); n[Symbol.toPrimitive] = () => NaN; return { n };",
            "Object.getPrototypeOf(() => {}).call = () => 0; Object.defineProperty(Number, Symbol.hasInstance, { value: () => false }); return new Number(Infinity);",
        ];
        for snippet in bypasses {
            let (ok, json, _) = run_snippet(snippet, 200_000);
            assert!(!ok, "bypass `{snippet}` must fail: {json}");
            assert!(
                json["error"]
                    .as_str()
                    .is_some_and(|e| e.contains("non-finite number")),
                "expected non-finite number error for `{snippet}`, got: {json}"
            );
        }

        let (ok, json, _) = run_snippet(
            r"
            let reads = 0;
            const n = new Number(42);
            n[Symbol.toPrimitive] = () => {
                reads += 1;
                return 99;
            };
            return { n, get reads() { return reads; } };
            ",
            200_000,
        );
        assert!(ok, "finite boxed Number coercion must succeed: {json}");
        assert_eq!(json["result"]["n"], 99);
        assert_eq!(json["result"]["reads"], 1);
    }

    #[test]
    fn then_getter_is_not_double_evaluated_and_real_promises_are_rejected() {
        let (ok, json, _) = run_snippet(
            "let n = 0; return { get then() { return ++n === 1 ? NaN : 42; } };",
            200_000,
        );
        assert!(
            !ok,
            "then getter returning NaN on first read must fail: {json}"
        );
        assert!(
            json["error"]
                .as_str()
                .is_some_and(|e| e.contains("non-finite number")),
            "expected non-finite number error, got: {json}"
        );

        let (ok, json, _) =
            run_snippet("let n = 0; return { get then() { return ++n; } };", 200_000);
        assert!(ok, "finite then getter must succeed: {json}");
        assert_eq!(json["result"]["then"], 1);

        for async_snippet in [
            "async ({ fallow }) => 1",
            "return Promise.resolve(1);",
            "return { then() {} };",
        ] {
            let (ok, json, _) = run_snippet(async_snippet, 200_000);
            assert!(!ok, "async snippet `{async_snippet}` must fail: {json}");
            assert!(
                json["error"]
                    .as_str()
                    .is_some_and(|e| e.contains("async Code Mode snippets are not supported")),
                "expected async rejection for `{async_snippet}`, got: {json}"
            );
        }
    }
}
