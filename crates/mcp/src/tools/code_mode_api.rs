//! The JavaScript object that exposes the read-only Code Mode calls.

use std::cell::RefCell;
use std::rc::Rc;

use rquickjs::prelude::{Func, MutFn};
use rquickjs::{Ctx, Object, Value};

use super::{
    Boundary, CODE_MODE_ALIASES, CodeModeState, MAX_TOOL_NAME_BYTES, code_mode_tools,
    run_host_batch, run_host_call,
};

pub(super) fn host_api<'js>(
    ctx: &Ctx<'js>,
    state: &Rc<RefCell<CodeModeState>>,
    boundary: &Boundary<'js>,
) -> rquickjs::Result<Object<'js>> {
    let fallow = Object::new(ctx.clone())?;
    let run_state = Rc::clone(state);
    fallow.set(
        "run",
        boundary.run(Func::from(MutFn::from(
            move |ctx: Ctx<'js>, tool: String, params: String| {
                run_host_call(&ctx, &run_state, &tool, params)
            },
        )))?,
    )?;

    let batch_state = Rc::clone(state);
    fallow.set(
        "all",
        boundary.all(Func::from(MutFn::from(
            move |ctx: Ctx<'js>, requests: Option<String>| {
                run_host_batch(&ctx, &batch_state, requests)
            },
        )))?,
    )?;

    for &(alias, tool) in CODE_MODE_ALIASES.as_slice() {
        let alias_state = Rc::clone(state);
        fallow.set(
            alias,
            boundary.alias(Func::from(MutFn::from(
                move |ctx: Ctx<'js>, params: String| {
                    run_host_call(&ctx, &alias_state, tool, params)
                },
            )))?,
        )?;
    }

    let root = state.borrow().default_root.clone();
    if let Some(root) = root {
        ctx.globals().set("root", root)?;
    } else {
        ctx.globals()
            .set("root", Value::new_undefined(ctx.clone()))?;
    }

    // A missing method can give a migration hint without adding a callable
    // property to the host API. Symbols and unrelated names keep normal lookup.
    let wrap: rquickjs::Function = ctx.eval(
        r#"
        (api, hint, limit) => new Proxy(Object.freeze(api), {
            get(target, key) {
                if (typeof key === "string" && key.length <= limit && !(key in target)) {
                    const message = hint(key);
                    if (message) throw new TypeError(message);
                }
                return target[key];
            }
        })
    "#,
    )?;
    let hint = Func::from(|name: String| code_mode_tools::retired_call(&name));
    wrap.call((fallow, hint, MAX_TOOL_NAME_BYTES))
}
