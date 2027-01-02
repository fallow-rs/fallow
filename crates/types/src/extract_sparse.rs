//! Optional facts of a module.

use super::*;

// A script or template can add facts in several passes. Keep an existing
// allocation and test an empty group on the stack before the first allocation.
macro_rules! sparse_group {
    ($name:ident, $slot:ident, $update:ident,
        slices { $($item:ident: $ty:ty),* $(,)? }
        values { $($value:ident: $scalar:ty),* $(,)? }
        $(extras { $extra:ident })?
    ) => {
        impl $name {
            fn is_empty(&self) -> bool {
                let Self { $($item,)* $($value,)* $($extra,)? } = self;
                $($item.is_empty())&&*
                    $(&& *$value == <$scalar>::default())*
                    $(&& $extra.is_empty())?
            }

            /// Allocate storage only for a group that contains facts.
            #[must_use]
            pub fn into_option(self) -> Option<Box<Self>> {
                (!self.is_empty()).then(|| Box::new(self))
            }
        }

        impl ModuleInfo {
            /// Merge facts and release the group if the last fact disappears.
            pub fn $update(&mut self, update: impl FnOnce(&mut $name)) {
                if let Some(facts) = self.$slot.as_deref_mut() {
                    update(facts);
                    if facts.is_empty() {
                        self.$slot = None;
                    }
                } else {
                    let mut facts = $name::default();
                    update(&mut facts);
                    self.$slot = facts.into_option();
                }
            }

            $(
                #[doc = concat!("Return `", stringify!($name), "::", stringify!($item), "` or an empty slice.")]
                #[must_use]
                pub fn $item(&self) -> &[$ty] {
                    self.$slot.as_deref().map_or(&[], |facts| &facts.$item)
                }
            )*
            $(
                #[doc = concat!("Return `", stringify!($name), "::", stringify!($value), "` or its default value.")]
                #[must_use]
                pub fn $value(&self) -> $scalar {
                    self.$slot.as_deref().map_or_else(<$scalar>::default, |facts| facts.$value)
                }
            )*
        }
    };
}

/// Optional sink and taint analysis data.
#[derive(Debug, Clone, Default, bitcode::Encode, bitcode::Decode)]
pub struct SecurityFacts {
    /// The JS and TS extractors record sink sites before the rules in
    /// `security_matchers.toml` classify them.
    pub security_sinks: Vec<SinkSite>,
    /// The number of possible sinks without a static callee path. These include
    /// dynamic calls and computed members.
    pub security_sinks_skipped: u32,
    /// Source spans of the skipped callees. The security report uses these spans to
    /// show gaps in the analysis without source text.
    pub security_unresolved_callee_sites: Vec<SkippedSecurityCalleeSite>,
    /// Export names of functions that call only simple `Object` methods and write
    /// only direct properties of a new object. The security check follows one direct
    /// import to exclude name matches for these functions. A default export uses
    /// `default`.
    pub inert_function_exports: Vec<String>,
    /// Local names and the member paths that supply their values. The security check
    /// compares each path with the source catalogue in `security_matchers.toml`. A
    /// match by name alone does not prove taint.
    pub tainted_bindings: Vec<TaintedBinding>,
    /// Arguments with a direct sanitizer call, such as `el.innerHTML =
    /// DOMPurify.sanitize(input)`.
    pub sanitized_sink_args: Vec<SanitizedSinkArg>,
    /// Control patterns in the module. These sites do not prove which input the
    /// control checked, when it ran or what it protected.
    pub security_control_sites: Vec<SecurityControlSite>,
    /// The anchors of the sinks in Vue, Svelte and Astro markup expressions.
    pub markup_sink_anchors: Vec<MarkupSinkAnchor>,
}

sparse_group!(
    SecurityFacts, security_facts, update_security_facts,
    slices {
        security_sinks: SinkSite,
        security_unresolved_callee_sites: SkippedSecurityCalleeSite,
        inert_function_exports: String,
        tainted_bindings: TaintedBinding,
        sanitized_sink_args: SanitizedSinkArg,
        security_control_sites: SecurityControlSite,
        markup_sink_anchors: MarkupSinkAnchor,
    }
    values {
        security_sinks_skipped: u32,
    }
);

/// Directives and client or server boundary data.
#[derive(Debug, Clone, Default, bitcode::Encode, bitcode::Decode)]
pub struct BoundaryFacts {
    /// File directives in source order. The client and server checks use directives
    /// such as `"use client"` to identify module boundaries.
    pub directives: Vec<String>,
    /// Non-public environment reads in source order for the `client-server-leak`
    /// rule.
    pub env_reads: Vec<EnvRead>,
    /// Start offsets of `import()` calls inside `next/dynamic` with `ssr: false`. The
    /// client and server checks omit graph edges with these offsets.
    pub client_only_dynamic_import_spans: Vec<u32>,
    /// The bundler ignores `"use client"` and `"use server"` statements outside the
    /// prologue. The `misplaced-directive` rule reports their locations.
    pub misplaced_directives: Vec<MisplacedDirectiveSite>,
    /// Local names of exported functions with an inline `"use server"` directive
    /// outside a server module. The `unused-server-action` rule checks these exports.
    pub inline_server_action_exports: Vec<String>,
}

sparse_group!(
    BoundaryFacts, boundary_facts, update_boundary_facts,
    slices {
        directives: String,
        env_reads: EnvRead,
        client_only_dynamic_import_spans: u32,
        misplaced_directives: MisplacedDirectiveSite,
        inline_server_action_exports: String,
    }
    values {}
);

/// Angular declarations and template references.
#[derive(Debug, Clone, Default, bitcode::Encode, bitcode::Decode)]
pub struct AngularFacts {
    /// Angular inputs from `@Input()`, `input()`, `input.required()` or `model()`.
    /// The `unused-component-input` rule checks for reads in the component.
    pub angular_inputs: Vec<AngularInputMember>,
    /// Angular outputs from `@Output()`, `output()` or `outputFromObservable()`. The
    /// extractor records `model()` as an input only.
    pub angular_outputs: Vec<AngularOutputMember>,
    /// Selectors from `@Component` declarations. The `unrendered-component` rule
    /// excludes `@Directive` declarations.
    pub angular_component_selectors: Vec<AngularComponentSelector>,
    /// Custom element names from inline Angular templates and external `templateUrl`
    /// files. The check combines these names across the project.
    pub angular_used_selectors: Vec<String>,
    /// Routes and bootstrap calls can render components without a template tag. This
    /// list includes `component`, `loadComponent`, `bootstrapApplication` and
    /// `NgModule.bootstrap` targets. The extractor excludes plain `declarations` and
    /// `imports` entries.
    pub angular_entry_component_refs: Vec<String>,
    /// Local names of the value imports that the module only registers in
    /// `imports`, `declarations` or `exports` of Angular metadata, or reads in a
    /// type position. `unrendered-component` uses this list to tell a
    /// registration from a run-time use, for example `dialog.open(MyDialog)`.
    pub angular_metadata_only_refs: Vec<String>,
    /// Pairs of token export names and interface names from `new
    /// InjectionToken<I>(...)` with `InjectionToken` from `@angular/core`. A template
    /// call through `inject(TOKEN)` can then credit a class that implements the
    /// interface. See issue #920.
    pub injection_tokens: Vec<(String, String)>,
    /// A `createComponent` call or `*ngComponentOutlet` can select an unknown class.
    /// The Angular check skips the project if a reachable module has this flag.
    pub has_dynamic_component_render: bool,
}

sparse_group!(
    AngularFacts, angular_facts, update_angular_facts,
    slices {
        angular_inputs: AngularInputMember,
        angular_outputs: AngularOutputMember,
        angular_component_selectors: AngularComponentSelector,
        angular_used_selectors: String,
        angular_entry_component_refs: String,
        angular_metadata_only_refs: String,
        injection_tokens: (String, String),
    }
    values {
        has_dynamic_component_render: bool,
    }
);

/// A Svelte context site with a stable module-level key. Names are local
/// to the module so analysis can resolve imports and re-exports.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub enum SvelteContextSite {
    /// An unknown value still participates in the ambiguity check.
    Provider {
        /// The first argument to `setContext`.
        key: String,
        /// The class constructed or named by the provided value's annotation.
        class: Option<String>,
    },
    /// A function that directly returns an interface-typed context read.
    Accessor {
        /// The first argument to `getContext`.
        key: String,
        /// The function that returns the context value.
        name: String,
    },
}

/// Component declarations, injection keys and Svelte events.
#[derive(Debug, Clone, Default, bitcode::Encode, bitcode::Decode)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The cache format stores each field separately"
)]
pub struct SfcComponentFacts {
    /// Props from Vue `defineProps` or Svelte `$props()`. Each entry records script
    /// and template use separately.
    pub component_props: Vec<ComponentProp>,
    /// Vue events from `defineEmits`. Each entry records whether the component emits
    /// the event.
    pub component_emits: Vec<ComponentEmit>,
    /// Vue `provide` and `inject` calls and Svelte `setContext` and `getContext`
    /// calls with identifier keys.
    pub di_key_sites: Vec<DiKeySite>,
    /// Context sites used to resolve structural receivers for member reads.
    pub svelte_context_sites: Vec<SvelteContextSite>,
    /// A provider can supply an unknown key. The `unprovided-inject` check skips the
    /// project if a reachable module has this flag.
    pub has_dynamic_provide: bool,
    /// A template spreads the props or attributes, or the script collects the
    /// remaining props in a rest element. The prop check skips the file.
    pub has_props_attrs_fallthrough: bool,
    /// A `defineExpose` call can expose a prop to another component. The prop check
    /// skips the file.
    pub has_define_expose: bool,
    /// The component calls `defineModel`. The prop check skips files with two-way
    /// props.
    pub has_define_model: bool,
    /// The extractor cannot identify all props, for example when Vue uses a type
    /// reference. The prop check skips the file.
    pub has_unharvestable_props: bool,
    /// The extractor cannot read all event names, for example when `defineEmits`
    /// uses an imported type or a computed name. The event check skips the file.
    pub has_unharvestable_emits: bool,
    /// An `emit` call uses a dynamic event name, or the component can emit in a way
    /// that the extractor does not follow. The event check skips the file.
    pub has_dynamic_emit: bool,
    /// The script passes, returns or spreads the result of `defineEmits`. The event
    /// check skips the file.
    pub has_emit_whole_object_use: bool,
    /// Literal event names and spans from calls to the dispatcher that
    /// `createEventDispatcher()` returns.
    pub svelte_dispatched_events: Vec<DispatchedEvent>,
    /// Names from Svelte `on:<name>` listeners on component tags. The
    /// `unused-svelte-event` rule excludes DOM listeners on lowercase tags.
    pub svelte_listened_events: Vec<String>,
    /// The script uses a dynamic event name or passes or returns the dispatcher. The
    /// `unused-svelte-event` check skips the component.
    pub has_dynamic_dispatch: bool,
}

sparse_group!(
    SfcComponentFacts, sfc_facts, update_sfc_facts,
    slices {
        component_props: ComponentProp,
        component_emits: ComponentEmit,
        di_key_sites: DiKeySite,
        svelte_context_sites: SvelteContextSite,
        svelte_dispatched_events: DispatchedEvent,
        svelte_listened_events: String,
    }
    values {
        has_dynamic_provide: bool,
        has_props_attrs_fallthrough: bool,
        has_define_expose: bool,
        has_define_model: bool,
        has_unharvestable_props: bool,
        has_unharvestable_emits: bool,
        has_dynamic_emit: bool,
        has_emit_whole_object_use: bool,
        has_dynamic_dispatch: bool,
    }
);

/// Custom elements and icon references.
#[derive(Debug, Clone, Default, bitcode::Encode, bitcode::Decode)]
pub struct TemplateFacts {
    /// Custom elements from `@customElement` or `customElements.define`. The
    /// `unrendered-component` rule checks their tags across the project.
    pub registered_custom_elements: Vec<RegisteredCustomElement>,
    /// Hyphenated tag names from HTML pages and tagged templates. The check combines
    /// the names across the project.
    pub used_custom_element_tags: Vec<String>,
    /// Unique Iconify collection prefixes from static icon props and from icon
    /// classes that match `i-<collection>:<icon>`.
    pub iconify_prefixes: Vec<String>,
    /// Unique icon classes that match `i-<collection>-<icon>`, without the
    /// leading `i-`. A class with a dynamic icon part ends with a hyphen.
    pub iconify_icon_names: Vec<String>,
}

sparse_group!(
    TemplateFacts, template_facts, update_template_facts,
    slices {
        registered_custom_elements: RegisteredCustomElement,
        used_custom_element_tags: String,
        iconify_prefixes: String,
        iconify_icon_names: String,
    }
    values {}
);

/// Route loader keys and access patterns.
#[derive(Debug, Clone, Default, bitcode::Encode, bitcode::Decode)]
pub struct RouteLoaderFacts {
    /// Keys from the object that a route loader returns. The file name determines
    /// which loader the extractor accepts.
    pub load_return_keys: Vec<LoadReturnKey>,
    /// The extractor cannot identify all keys, for example when a loader uses a
    /// spread or a computed key. The check skips the file.
    pub has_unharvestable_load: bool,
    /// The script or template passes the complete `data` object to another consumer.
    /// The `unused-load-data-key` rule cannot exclude reads of individual keys.
    pub has_load_data_whole_use: bool,
}

sparse_group!(
    RouteLoaderFacts, loader_facts, update_loader_facts,
    slices {
        load_return_keys: LoadReturnKey,
    }
    values {
        has_unharvestable_load: bool,
        has_load_data_whole_use: bool,
    }
);

/// React components, hooks and render edges.
#[derive(Debug, Clone, Default, bitcode::Encode, bitcode::Decode)]
pub struct ReactFacts {
    /// Functions and arrows that return JSX in React or Preact source files.
    pub component_functions: Vec<ComponentFunction>,
    /// Props of React components. The extractor records reads in the function body in
    /// `used_in_script` and leaves `used_in_template` false.
    pub react_props: Vec<ComponentProp>,
    /// Members of a same-file props type that no component of the type reads. Kept
    /// apart from `react_props`, because prop drilling, duplicate prop shapes and the
    /// component context read only the props that a component binds.
    pub react_unread_declared_props: Vec<ReactDeclaredProp>,
    /// Calls to built-in and custom React hooks for the complexity analysis.
    pub hook_uses: Vec<HookUse>,
    /// Components that render another component. The graph builder resolves each
    /// child name to a file.
    pub render_edges: Vec<RenderEdge>,
    /// Local import bindings whose every resolved reference in this module is a
    /// JSX tag name (`<Comp />` or `<NS.Comp />`). Used by
    /// `unused-component-prop` to abstain when an importer uses a component as
    /// a value outside JSX tags.
    pub jsx_tag_only_import_bindings: Vec<String>,
    /// Same-file `(wrapper_name, inner_component)` pairs for `const M = memo(C)`
    /// / `forwardRef(C)` and `export default memo(C)` (with `"default"` as the
    /// wrapper name).
    pub component_wrappers: Vec<(String, String)>,
}

sparse_group!(
    ReactFacts, react_facts, update_react_facts,
    slices {
        component_functions: ComponentFunction,
        react_props: ComponentProp,
        react_unread_declared_props: ReactDeclaredProp,
        hook_uses: HookUse,
        render_edges: RenderEdge,
        jsx_tag_only_import_bindings: String,
        component_wrappers: (String, String),
    }
    values {}
);

/// Stylesheet URLs and auto-import candidates.
#[derive(Debug, Clone, Default, bitcode::Encode, bitcode::Decode)]
pub struct ResolverExtras {
    /// Sorted root-relative stylesheet URLs from HTML documents and tagged templates.
    /// The extractor excludes URLs that scripts, preload links or other imports also
    /// use. The resolver omits unresolved stylesheet links because the server can
    /// supply the files at runtime.
    pub runtime_stylesheet_urls: Vec<String>,
    /// Bare identifiers that a framework can import automatically.
    pub auto_import_candidates: Vec<String>,
}

sparse_group!(
    ResolverExtras, resolver_facts, update_resolver_facts,
    slices {
        runtime_stylesheet_urls: String,
        auto_import_candidates: String,
    }
    values {}
);

/// Suppression diagnostics and threshold overrides.
#[derive(Debug, Clone, Default)]
pub struct SuppressionExtras {
    /// Suppression tokens that parse to no `Rule`, reported as stale (issue #449).
    pub unknown_suppression_kinds: Vec<crate::suppress::UnknownSuppressionKind>,
    /// Range suppression markers with a problem. They have no effect.
    pub range_marker_problems: Vec<crate::suppress::RangeMarkerProblem>,
    /// `fallow-override-threshold-next-line` comments and their problems.
    pub inline_threshold_overrides: InlineThresholdOverrides,
}

sparse_group!(
    SuppressionExtras, suppression_extras, update_suppression_extras,
    slices {
        unknown_suppression_kinds: crate::suppress::UnknownSuppressionKind,
        range_marker_problems: crate::suppress::RangeMarkerProblem,
    }
    values {}
    extras { inline_threshold_overrides }
);

/// Package references and command invocations.
#[derive(Debug, Clone, Default, bitcode::Encode, bitcode::Decode)]
pub struct PackageFacts {
    /// Package names from static package paths.
    pub package_path_references: Box<[String]>,
    /// Package names from module augmentations such as `declare module 'pkg'`. Each
    /// name counts as a type use.
    pub type_package_references: Box<[String]>,
    /// Binary names from `node_modules/.bin/<name>` in strings and templates. The
    /// analysis finds the package that declares each binary.
    pub bin_path_references: Box<[String]>,
    /// Packages that compile the `<style lang>` blocks of a component, such as
    /// `less`. The analysis credits them only for a reachable component.
    pub style_preprocessor_packages: Box<[String]>,
    /// Package names and byte offsets of direct `require.resolve('pkg')` calls. An
    /// indirect reference can credit a package without a call site.
    pub package_resolve_sites: Box<[(String, u32)]>,
    /// Non-relative specifiers and byte offsets from `require.resolve` and
    /// `import.meta.resolve`. Policy checks need subpaths and calls with a second
    /// argument.
    pub package_resolve_specifiers: Box<[(String, u32)]>,
    /// Literal commands from calls such as `spawn("git")` and `execSync("make
    /// build")` for the `unlisted-binary` rule.
    pub command_invocations: Vec<CommandInvocation>,
}

sparse_group!(
    PackageFacts, package_facts, update_package_facts,
    slices {
        package_path_references: String,
        type_package_references: String,
        bin_path_references: String,
        style_preprocessor_packages: String,
        package_resolve_sites: (String, u32),
        package_resolve_specifiers: (String, u32),
        command_invocations: CommandInvocation,
    }
    values {}
);

impl ModuleInfo {
    /// Return the threshold overrides or an empty set.
    #[must_use]
    pub fn inline_threshold_overrides(&self) -> &InlineThresholdOverrides {
        static EMPTY: InlineThresholdOverrides = InlineThresholdOverrides {
            entries: Vec::new(),
            problems: Vec::new(),
        };
        self.suppression_extras
            .as_deref()
            .map_or(&EMPTY, |facts| &facts.inline_threshold_overrides)
    }
}

impl super::ModuleFlags {
    /// Record properties from the script before resolution.
    #[must_use]
    pub const fn from_script(jsx_config: bool) -> Self {
        Self::empty().with_value(Self::JSX_CONFIG, jsx_config)
    }

    pub(super) fn set_loader_uses(&mut self, page_store: bool, route_loader: bool) {
        *self = self
            .with_value(Self::PAGE_STORE, page_store)
            .with_value(Self::ROUTE_LOADER, route_loader);
    }
}

impl ModuleInfo {
    /// The file uses JSX without an `@jsxImportSource` or `@jsxRuntime classic`
    /// pragma. A plugin rule can select the automatic runtime.
    #[must_use]
    pub const fn jsx_runtime_from_config(&self) -> bool {
        self.module_flags.contains(super::ModuleFlags::JSX_CONFIG)
    }

    /// The script uses the complete `page.data` or `$page.data` object. The
    /// `unused-load-data-key` check then skips the project. Each run derives the flag
    /// from `whole_object_uses` before it releases the vector.
    #[must_use]
    pub const fn has_page_data_store_whole_use(&self) -> bool {
        self.module_flags.contains(super::ModuleFlags::PAGE_STORE)
    }

    /// A React Router or Remix route uses the complete `useLoaderData()` result. Each
    /// run derives the flag from the route marker in `whole_object_uses`.
    #[must_use]
    pub const fn has_route_loader_data_whole_use(&self) -> bool {
        self.module_flags.contains(super::ModuleFlags::ROUTE_LOADER)
    }
}
