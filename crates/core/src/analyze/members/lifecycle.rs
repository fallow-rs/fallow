use rustc_hash::FxHashSet;

use crate::extract::{MemberInfo, MemberKind};

use super::ExportKey;

/// Angular lifecycle hooks and framework-invoked methods.
///
/// These should never be flagged as unused class members because they are
/// called by the Angular framework, not user code.
pub(super) fn is_angular_lifecycle_method(name: &str) -> bool {
    matches!(
        name,
        "ngOnInit"
            | "ngOnDestroy"
            | "ngOnChanges"
            | "ngDoCheck"
            | "ngAfterContentInit"
            | "ngAfterContentChecked"
            | "ngAfterViewInit"
            | "ngAfterViewChecked"
            | "ngAcceptInputType"
            | "canActivate"
            | "canDeactivate"
            | "canActivateChild"
            | "canMatch"
            | "resolve"
            | "intercept"
            | "transform"
            | "validate"
            | "registerOnChange"
            | "registerOnTouched"
            | "writeValue"
            | "setDisabledState"
    )
}

/// Whether the interfaces of the package `source` declare the methods of
/// [`is_angular_lifecycle_method`] or the page hooks of the Ionic plugin. The
/// analysis then knows their members without a declaration file.
pub(super) fn has_built_in_hooks(source: &str) -> bool {
    source.starts_with("@angular/") || source.starts_with("@ionic/")
}

pub(super) fn is_react_lifecycle_method(name: &str) -> bool {
    matches!(
        name,
        "render"
            | "componentDidMount"
            | "componentDidUpdate"
            | "componentWillUnmount"
            | "shouldComponentUpdate"
            | "getSnapshotBeforeUpdate"
            | "getDerivedStateFromProps"
            | "getDerivedStateFromError"
            | "componentDidCatch"
            | "componentWillMount"
            | "componentWillReceiveProps"
            | "componentWillUpdate"
            | "UNSAFE_componentWillMount"
            | "UNSAFE_componentWillReceiveProps"
            | "UNSAFE_componentWillUpdate"
            | "getChildContext"
            | "contextType"
    )
}

/// Static properties that React reads from a class component.
///
/// The names are common instance fields in other code, so only a `static`
/// member gets this credit.
pub(super) fn is_react_class_static_property(name: &str) -> bool {
    matches!(
        name,
        "defaultProps" | "displayName" | "propTypes" | "contextTypes" | "childContextTypes"
    )
}

/// Members that the JavaScript runtime calls by protocol on any object.
///
/// `JSON.stringify` calls `toJSON`, string conversion calls `toString`,
/// primitive coercion calls `valueOf`, and locale formatting calls
/// `toLocaleString`. Both class methods and function-valued class properties
/// satisfy these protocols.
pub(super) fn is_runtime_protocol_method(name: &str) -> bool {
    matches!(name, "toJSON" | "toString" | "valueOf" | "toLocaleString")
}

/// Instance members of the ECMAScript `PromiseLike` thenable protocol.
///
/// Callers must gate this on classes that define an instance `then` member or
/// extend `Promise`, so ordinary classes with an unused `catch` or `finally`
/// member still report.
fn is_thenable_protocol_method(name: &str) -> bool {
    matches!(name, "then" | "catch" | "finally")
}

/// A thenable protocol member is runtime-used when its declaring class defines
/// an instance `then` member or inherits from a thenable or `Promise`.
pub(super) fn is_thenable_class_protocol_member(
    member: &MemberInfo,
    export_key: &ExportKey,
    thenable_class_keys: &FxHashSet<ExportKey>,
) -> bool {
    matches!(
        member.kind,
        MemberKind::ClassMethod | MemberKind::ClassProperty
    ) && !member.is_static
        && is_thenable_protocol_method(&member.name)
        && thenable_class_keys.contains(export_key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_protocol_methods() {
        assert!(is_runtime_protocol_method("toJSON"));
        assert!(is_runtime_protocol_method("toString"));
        assert!(is_runtime_protocol_method("valueOf"));
        assert!(is_runtime_protocol_method("toLocaleString"));
        assert!(!is_runtime_protocol_method("toJson"));
        assert!(!is_runtime_protocol_method("dispose"));
        assert!(!is_runtime_protocol_method("then"));
        assert!(!is_runtime_protocol_method("catch"));
    }

    #[test]
    fn thenable_protocol_methods() {
        assert!(is_thenable_protocol_method("then"));
        assert!(is_thenable_protocol_method("catch"));
        assert!(is_thenable_protocol_method("finally"));
        assert!(!is_thenable_protocol_method("resolve"));
        assert!(!is_thenable_protocol_method("reject"));
        assert!(!is_thenable_protocol_method("toString"));
    }

    #[test]
    fn react_class_static_properties() {
        assert!(is_react_class_static_property("defaultProps"));
        assert!(is_react_class_static_property("displayName"));
        assert!(is_react_class_static_property("propTypes"));
        assert!(is_react_class_static_property("contextTypes"));
        assert!(is_react_class_static_property("childContextTypes"));
        assert!(!is_react_class_static_property("contextType"));
        assert!(!is_react_class_static_property("defaultProp"));
        assert!(!is_react_class_static_property("name"));
    }

    /// Verify every Angular lifecycle hook is recognized.
    #[test]
    fn angular_lifecycle_all_hooks_exhaustive() {
        let all_hooks = [
            "ngOnInit",
            "ngOnDestroy",
            "ngOnChanges",
            "ngDoCheck",
            "ngAfterContentInit",
            "ngAfterContentChecked",
            "ngAfterViewInit",
            "ngAfterViewChecked",
            "ngAcceptInputType",
        ];
        for hook in &all_hooks {
            assert!(
                is_angular_lifecycle_method(hook),
                "{hook} should be recognized as Angular lifecycle"
            );
        }
    }

    /// Verify every Angular guard/resolver/interceptor method is recognized.
    #[test]
    fn angular_lifecycle_all_guards_exhaustive() {
        let all_guards = [
            "canActivate",
            "canDeactivate",
            "canActivateChild",
            "canMatch",
            "resolve",
            "intercept",
            "transform",
        ];
        for guard in &all_guards {
            assert!(
                is_angular_lifecycle_method(guard),
                "{guard} should be recognized as Angular lifecycle"
            );
        }
    }

    /// Verify every Angular form method is recognized.
    #[test]
    fn angular_lifecycle_all_form_methods_exhaustive() {
        let all_form = [
            "validate",
            "registerOnChange",
            "registerOnTouched",
            "writeValue",
            "setDisabledState",
        ];
        for method in &all_form {
            assert!(
                is_angular_lifecycle_method(method),
                "{method} should be recognized as Angular lifecycle"
            );
        }
    }

    /// Methods that look similar to Angular lifecycle hooks but are NOT.
    #[test]
    fn not_angular_lifecycle_similar_names() {
        assert!(!is_angular_lifecycle_method("ngOnInit2"));
        assert!(!is_angular_lifecycle_method("onInit"));
        assert!(!is_angular_lifecycle_method("ngInit"));
        assert!(!is_angular_lifecycle_method("onDestroy"));
        assert!(!is_angular_lifecycle_method("afterViewInit"));
        assert!(!is_angular_lifecycle_method("doCheck"));
        assert!(!is_angular_lifecycle_method("ngOnInitialize"));
        assert!(!is_angular_lifecycle_method("ngonInit")); // wrong case
    }

    /// Verify every React lifecycle method is recognized (complete list).
    #[test]
    fn react_lifecycle_all_methods_exhaustive() {
        let all_methods = [
            "render",
            "componentDidMount",
            "componentDidUpdate",
            "componentWillUnmount",
            "shouldComponentUpdate",
            "getSnapshotBeforeUpdate",
            "getDerivedStateFromProps",
            "getDerivedStateFromError",
            "componentDidCatch",
            "componentWillMount",
            "componentWillReceiveProps",
            "componentWillUpdate",
            "UNSAFE_componentWillMount",
            "UNSAFE_componentWillReceiveProps",
            "UNSAFE_componentWillUpdate",
            "getChildContext",
            "contextType",
        ];
        for method in &all_methods {
            assert!(
                is_react_lifecycle_method(method),
                "{method} should be recognized as React lifecycle"
            );
        }
    }

    /// Methods that look similar to React lifecycle methods but are NOT.
    #[test]
    fn not_react_lifecycle_similar_names() {
        assert!(!is_react_lifecycle_method("componentDidMounted"));
        assert!(!is_react_lifecycle_method("onComponentDidMount"));
        assert!(!is_react_lifecycle_method("didMount"));
        assert!(!is_react_lifecycle_method("willUnmount"));
        assert!(!is_react_lifecycle_method("shouldUpdate"));
        assert!(!is_react_lifecycle_method("getDerivedState"));
        assert!(!is_react_lifecycle_method("UNSAFE_render"));
        assert!(!is_react_lifecycle_method("unsafe_componentWillMount"));
    }

    /// Common class methods that should never match lifecycle detection.
    #[test]
    fn not_lifecycle_common_class_methods() {
        let common_methods = [
            "constructor",
            "setState",
            "forceUpdate",
            "handleClick",
            "handleSubmit",
            "fetchData",
            "toString",
            "valueOf",
            "toJSON",
            "init",
            "destroy",
            "update",
            "mount",
            "unmount",
        ];
        for method in &common_methods {
            assert!(
                !is_react_lifecycle_method(method),
                "{method} should NOT be a React lifecycle method"
            );
            assert!(
                !is_angular_lifecycle_method(method),
                "{method} should NOT be an Angular lifecycle method"
            );
        }
    }
}
