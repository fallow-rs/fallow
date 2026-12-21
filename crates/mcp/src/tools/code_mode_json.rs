use rquickjs::{Ctx, Error as JsError, Exception, Function, Object, Value};

const MAX_PARAM_INSPECT_DEPTH: usize = 64;

/// Single-pass `JSON.stringify` wrapper captured before user code runs so
/// snippets cannot override intrinsics (`JSON.stringify`, `Number.isFinite`,
/// `Function.prototype.call`, `Symbol.hasInstance`), boxed `Number` wrappers
/// are coerced once via `ToNumber`, and property getters are evaluated at most
/// once.
const RESULT_STRINGIFIER_JS: &str = r#"
(() => {
    const apply = Reflect.apply;
    const stringify = JSON.stringify;
    const isFiniteNumber = Number.isFinite;
    const numberValueOf = Number.prototype.valueOf;
    const toNumber = Number;
    const promiseThen = Promise.prototype.then;
    const ErrorCtor = Error;
    const RangeErrorCtor = RangeError;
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
    return (value) => {
        if (isGenuinePromise(value)) {
            throw new ErrorCtor(asyncError);
        }
        return stringify(value, function (key, val) {
            if (this === value && key === "then" && typeof val === "function") {
                throw new ErrorCtor(asyncError);
            }
            if (typeof val === "number") {
                if (!isFiniteNumber(val)) {
                    throw new RangeErrorCtor(`non-finite number \`${val}\` is not allowed in code mode result`);
                }
                return val;
            }
            if (val !== null && typeof val === "object" && isBoxedNumber(val)) {
                const primitive = toNumber(val);
                if (!isFiniteNumber(primitive)) {
                    throw new RangeErrorCtor(`non-finite number \`${primitive}\` is not allowed in code mode result`);
                }
                return primitive;
            }
            return val;
        });
    };
})()
"#;

pub(super) fn eval_and_stringify_result(ctx: &Ctx<'_>, source: &str) -> rquickjs::Result<String> {
    let stringify: Function<'_> = ctx.eval(RESULT_STRINGIFIER_JS)?;
    let value: Value<'_> = ctx.eval(source)?;
    let serialized: Value<'_> = stringify.call((value,))?;
    if serialized.is_undefined() {
        return Err(JsError::new_from_js_message(
            "undefined",
            "json",
            "value is not JSON",
        ));
    }
    serialized
        .into_string()
        .ok_or_else(|| JsError::new_from_js_message("value", "json", "value is not JSON"))
        .and_then(|value| value.to_string())
}

pub(super) fn stringify_params<'js>(
    ctx: &Ctx<'js>,
    params: Value<'js>,
) -> rquickjs::Result<String> {
    if params.is_undefined() || params.is_null() {
        return Ok("{}".to_string());
    }
    if let Err(err) = reject_non_finite_js_numbers(&params, &mut Vec::new(), &mut Vec::new()) {
        return Err(Exception::throw_message(ctx, &err));
    }
    stringify_json(ctx, params)
}

pub(super) fn stringify_json<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<String> {
    ctx.json_stringify(value)?
        .ok_or_else(|| JsError::new_from_js_message("undefined", "json", "value is not JSON"))
        .and_then(|value| value.to_string())
}

/// Reject non-finite JS numbers (`NaN`, `Infinity`, `-Infinity`) before
/// `JSON.stringify` silently coerces them to `null`.
pub(super) fn reject_non_finite_js_numbers<'js>(
    value: &Value<'js>,
    path: &mut Vec<String>,
    seen: &mut Vec<Object<'js>>,
) -> Result<(), String> {
    if path.len() >= MAX_PARAM_INSPECT_DEPTH {
        return Ok(());
    }
    if let Some(number) = value.as_float() {
        if !number.is_finite() {
            let location = if path.is_empty() {
                "params".to_owned()
            } else {
                path.join(".")
            };
            return Err(format!(
                "non-finite number `{number}` at `{location}` is not allowed"
            ));
        }
        return Ok(());
    }
    if let Some(array) = value.as_array() {
        let obj = array.as_object().clone();
        if seen.iter().any(|prev| prev == &obj) {
            return Ok(());
        }
        seen.push(obj);
        for (index, item) in array.iter::<Value<'js>>().enumerate() {
            let Ok(item) = item else { continue };
            path.push(format!("[{index}]"));
            let res = reject_non_finite_js_numbers(&item, path, seen);
            path.pop();
            res?;
        }
        seen.pop();
        return Ok(());
    }
    if let Some(obj) = value.as_object() {
        if seen.iter().any(|prev| prev == obj) {
            return Ok(());
        }
        seen.push(obj.clone());
        for entry in obj.props::<String, Value<'js>>() {
            let Ok((key, item)) = entry else { continue };
            path.push(key);
            let res = reject_non_finite_js_numbers(&item, path, seen);
            path.pop();
            res?;
        }
        seen.pop();
    }
    Ok(())
}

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
