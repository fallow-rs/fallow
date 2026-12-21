use rquickjs::{Ctx, Error as JsError, Exception, Object, Value};

const MAX_PARAM_INSPECT_DEPTH: usize = 64;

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
}
