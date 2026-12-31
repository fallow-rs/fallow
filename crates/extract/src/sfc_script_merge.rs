//! Merge script-local extraction into host-file coordinates.
use super::*;
use crate::visitor::VisitorFlags;
use fallow_types::extract::SvelteInstanceScriptFact;

pub(super) struct SfcScriptMergeInput<'a> {
    pub(super) kind: SfcKind,
    pub(super) script: &'a SfcScript,
    /// Whether the SFC has a Vue `<script setup>` block.
    pub(super) has_setup_script: bool,
    /// Whether the SFC has more than one script block, so another block can
    /// import a name that a binding of this block hides.
    pub(super) shares_imports: bool,
    pub(super) combined: &'a mut ModuleInfo,
    pub(super) shared_scope_references: &'a mut SharedScopeReferences,
    pub(super) template_visible_imports: &'a mut FxHashSet<String>,
    pub(super) template_visible_bound_targets: &'a mut FxHashMap<String, String>,
    pub(super) template_visible_iterable_types: &'a mut FxHashMap<String, String>,
    pub(super) props_return_binding: &'a mut Option<String>,
    pub(super) emit_return_binding: &'a mut Option<String>,
    pub(super) define_model: &'a mut crate::sfc_props::DefineModelHarvest,
    /// Top-level Vue script bindings that shadow bare prop names in the template.
    pub(super) vue_script_declared_names: &'a mut FxHashSet<String>,
    /// The script bindings that the markup of the component can call.
    pub(super) script_binding_context: &'a mut crate::template_usage::ScriptBindingContext,
    /// The asset links of the `` html`...` `` templates of all merged blocks.
    pub(super) html_template_assets: &'a mut Vec<(String, crate::html::AssetRefKind)>,
    pub(super) need_complexity: bool,
    pub(super) gates: crate::module_parse::ExtractionGates,
}

/// Order Svelte scripts so `<script module>` merges before the instance script,
/// regardless of source order.
pub(super) fn order_sfc_scripts(kind: SfcKind, scripts: &[SfcScript]) -> Vec<&SfcScript> {
    if kind == SfcKind::Svelte && scripts.len() > 1 {
        scripts
            .iter()
            .filter(|script| !is_template_visible_script(kind, script))
            .chain(
                scripts
                    .iter()
                    .filter(|script| is_template_visible_script(kind, script)),
            )
            .collect()
    } else {
        scripts.iter().collect()
    }
}

/// Merge the component contracts of one script block. A Svelte module script
/// declares no props. The template and the instance script can render or hide
/// its bindings, so the components that they name are open.
fn merge_script_component_contracts(
    input: &mut SfcScriptMergeInput<'_>,
    mut contracts: fallow_types::extract::ComponentContractFacts,
) {
    if input.kind == SfcKind::Svelte && !is_template_visible_script(input.kind, input.script) {
        let mut escapes = contracts.escapes;
        escapes.extend(contracts.aliases.into_iter().map(|alias| alias.target));
        if escapes.is_empty() {
            return;
        }
        contracts = fallow_types::extract::ComponentContractFacts {
            escapes,
            ..Default::default()
        };
    }
    crate::component_contracts::merge(
        &mut input.combined.component_contracts,
        contracts,
        input.script.byte_offset as u32,
        Some(match input.kind {
            SfcKind::Vue => fallow_types::extract::ComponentFramework::Vue,
            SfcKind::Svelte => fallow_types::extract::ComponentFramework::Svelte,
        }),
    );
}

pub(super) fn merge_script_into_module(input: &mut SfcScriptMergeInput<'_>) {
    if input.kind == SfcKind::Vue
        && let Some(src) = &input.script.src
    {
        add_script_src_import(input.combined, src, input.script.src_span);
    }

    if !crate::nesting::fragment_within_limits(&input.script.body) {
        return;
    }
    let allocator = Allocator::default();
    let script = input.script;
    let parser_return = parse_script(&allocator, script, input);
    let mut extractor = ModuleInfoExtractor::new();
    extractor.flags = extractor
        .flags
        .with(VisitorFlags::SFC_SCRIPT)
        .with_value(VisitorFlags::SFC_SHARES_IMPORTS, input.shares_imports)
        .with_value(VisitorFlags::SKIP_SECURITY, input.gates.skips_security());
    extractor.set_top_level_is_component_body(is_template_visible_script(input.kind, input.script));
    extractor.set_template_reads_root(
        input.kind == SfcKind::Svelte || is_template_visible_script(input.kind, input.script),
    );
    seed_svelte_module_script_factories(input, &mut extractor, &parser_return.program);
    extractor.visit_program(&parser_return.program);
    crate::iconify::IconClassNames::of_script(&parser_return.program).add_to(input.combined);
    let empty_template_used = FxHashSet::default();
    let mut semantic_usage = crate::parse::compute_semantic_usage_for_extractor_with_mode(
        &parser_return.program,
        &mut extractor,
        &empty_template_used,
        input.gates,
    );
    merge_script_component_contracts(
        input,
        std::mem::take(&mut semantic_usage.component_contracts),
    );
    input
        .shared_scope_references
        .record(input.kind, input.script, &extractor, &mut semantic_usage);
    let extraction = ExtractionResult::contiguous(&input.script.body, input.script.byte_offset);
    extractor.remap_spans_with(|span| extraction.remap_span(span));
    extractor.resolve_typed_destructure_bindings();

    merge_script_binding_usage(
        input,
        &allocator,
        &extractor.imports,
        &extractor.import_equals_bindings,
        semantic_usage,
    );
    if input.need_complexity {
        input
            .combined
            .complexity
            .extend(translate_script_complexity(
                input.script,
                &parser_return.program,
                &input.combined.line_offsets,
            ));
    }

    // Vue prop/emit harvesting (`<script setup>` macros + Options API) for the
    // `unused-component-prop` / `unused-component-emit` detectors. Extracted to a
    // helper to keep this function under the unit-size lint.
    if input.kind == SfcKind::Vue {
        merge_vue_props_emits_into(input, &parser_return.program, &mut extractor);
    }

    // Svelte 5 `$props()` rune harvesting for `unused-component-prop`. `$props`
    // is an instance-only rune, so harvest ONLY the template-visible instance
    // script, never the module script (`<script context="module">` /
    // `<script module>`).
    if input.kind == SfcKind::Svelte && is_template_visible_script(input.kind, input.script) {
        merge_svelte_props_into(
            input.combined,
            &parser_return.program,
            input.script.byte_offset,
        );
    }

    if shares_template_scope(input.kind, input.script, input.has_setup_script) {
        harvest_template_visible_bindings(input, &extractor);
        extend_binding_context(input, &extractor, &parser_return.program);
    }

    // Dispatched events recorded by the visitor carry body-relative spans, like
    // props/emits above. Remap the entries this script contributes onto the SFC
    // source via the script byte offset so the finding line/col points at the
    // real `dispatch(...)` call, not a body-relative position.
    let alias_base = input
        .combined
        .proof_facts
        .as_ref()
        .map_or(0, |facts| facts.type_aliases.len());
    input
        .shared_scope_references
        .proof_wrappers
        .extend(extractor.take_proof_block_wrappers(), alias_base);
    let dispatch_base = input.combined.svelte_dispatched_events().len();
    input
        .html_template_assets
        .append(&mut extractor.take_html_template_assets());
    push_svelte_instance_script(input, &extractor);
    extractor.merge_into(input.combined);
    crate::visitor::mark_template_callers(input.combined);
    input.combined.update_sfc_facts(|facts| {
        for event in &mut facts.svelte_dispatched_events[dispatch_base..] {
            event.span_start += input.script.byte_offset as u32;
        }
    });
}

/// Record the byte range of a Svelte instance script that has an `export`, so
/// that an analysis can separate its props from the exports of the module
/// script.
fn push_svelte_instance_script(
    input: &mut SfcScriptMergeInput<'_>,
    extractor: &ModuleInfoExtractor,
) {
    if input.kind != SfcKind::Svelte
        || !is_template_visible_script(input.kind, input.script)
        || extractor.exports.is_empty()
    {
        return;
    }
    let fact = SvelteInstanceScriptFact {
        start: input.script.byte_offset as u32,
        end: (input.script.byte_offset + input.script.body.len()) as u32,
    };
    let mut semantic_facts = std::mem::take(&mut input.combined.semantic_facts).to_vec();
    semantic_facts.push(SemanticFact::SvelteInstanceScript(fact));
    input.combined.semantic_facts = semantic_facts.into();
}

/// Share factory imports and factory-initialized locals from Svelte
/// `<script module>` into the instance script, excluding names redeclared at
/// top level in the instance script.
fn seed_svelte_module_script_factories(
    input: &SfcScriptMergeInput<'_>,
    extractor: &mut ModuleInfoExtractor,
    program: &oxc_ast::ast::Program<'_>,
) {
    if input.kind != SfcKind::Svelte
        || !is_template_visible_script(input.kind, input.script)
        || !input.shares_imports
    {
        return;
    }
    if input.script_binding_context.factory_bindings.is_empty()
        && input
            .script_binding_context
            .factory_import_locals
            .is_empty()
    {
        return;
    }
    let declared = crate::template_usage::top_level_declared_names(program);
    extractor.use_script_binding_context(
        std::sync::Arc::new(input.script_binding_context.factory_scope()),
        &declared,
    );
}

/// Add the bindings of one script block that markup can use. A name that the
/// block declares again hides the same name of an earlier block.
fn extend_binding_context(
    input: &mut SfcScriptMergeInput<'_>,
    extractor: &ModuleInfoExtractor,
    program: &oxc_ast::ast::Program<'_>,
) {
    if input.kind == SfcKind::Vue {
        collect_vue_shadowing_script_names(program, input.vue_script_declared_names);
    }
    let context = &mut *input.script_binding_context;
    context.drop_redeclared_factories(program);
    extractor.extend_template_factories(context);
    extractor.extend_shared_script_factories(context, program);
    extractor.extend_script_binding_context(context);
}

/// Parse the script block, record its parse degradation on the merged
/// module, and add its top-level type bindings to the shared scope.
fn parse_script<'a>(
    allocator: &'a Allocator,
    script: &'a SfcScript,
    input: &mut SfcScriptMergeInput<'_>,
) -> oxc_parser::ParserReturn<'a> {
    let parser_return =
        Parser::new(allocator, &script.body, source_type_for_script(script)).parse();
    crate::parse_degradation::ParseDegradation::from_parser(&parser_return)
        .apply_to(input.combined);
    if input.shared_scope_references.joins_blocks {
        input
            .shared_scope_references
            .proof_type_bindings
            .add_block(&parser_return.program);
    }
    parser_return
}

/// The SFC compilers put the top level of every script block into one module
/// scope: Vue joins `<script>` and `<script setup>`, Svelte joins the module
/// script and the instance script. The scope is visible in one direction only:
/// `<script setup>` sees the plain `<script>` block, and the Svelte instance
/// script sees the module script. Each block is parsed alone, so a name that
/// the seeing block uses and the seen block imports is an unresolved reference
/// in the seeing block. This set collects those names and the imports of the
/// seen block.
#[derive(Default)]
pub(super) struct SharedScopeReferences {
    values: FxHashSet<String>,
    types: FxHashSet<String>,
    visible_imports: FxHashSet<String>,
    /// The value wrapper names that each block declares, and the proof
    /// types inside a wrapper that no binding of their block declares.
    proof_wrappers: crate::visitor::BlockWrappers,
    /// The top-level type bindings of each block, for the proof types.
    proof_type_bindings: crate::visitor::BlockTypeBindings,
    /// Whether the component has more than one script block, so that the
    /// blocks share a scope.
    joins_blocks: bool,
}

impl SharedScopeReferences {
    /// The shared scope of a component with `blocks` script blocks.
    pub(super) fn for_blocks(blocks: usize) -> Self {
        Self {
            joins_blocks: blocks > 1,
            ..Self::default()
        }
    }

    fn record(
        &mut self,
        kind: SfcKind,
        script: &SfcScript,
        extractor: &ModuleInfoExtractor,
        semantic_usage: &mut crate::parse::SemanticUsage,
    ) {
        if !is_template_visible_script(kind, script) {
            self.visible_imports.extend(
                extractor
                    .imports
                    .iter()
                    .map(|import| import.local_name())
                    .chain(extractor.import_equals_bindings.iter().map(String::as_str))
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned),
            );
            return;
        }
        self.record_references(kind, semantic_usage);
    }

    /// Record the names that a seeing block uses but does not declare. The
    /// Vue `generic="..."` probe of `<script setup>` passes its names here too.
    pub(super) fn record_references(
        &mut self,
        kind: SfcKind,
        semantic_usage: &mut crate::parse::SemanticUsage,
    ) {
        for name in &semantic_usage.auto_import_candidates {
            // A Svelte `$name` reference subscribes to the store `name`.
            if kind == SfcKind::Svelte
                && let Some(store) = name.strip_prefix('$').filter(|store| !store.is_empty())
            {
                self.values.insert(store.to_string());
            }
            self.values.insert(name.clone());
        }
        self.types
            .extend(std::mem::take(&mut semantic_usage.unresolved_type_names));
    }
}

/// Credit each import of the seen script block that the seeing block uses.
/// Such a binding is not unused, and it gets the value or type classification
/// of the references. Then drop each proof type inside a value wrapper whose
/// name a block of the component declares: in the joined scope, that name is
/// not the global wrapper. Also drop each proof type name that two blocks
/// bind, where one block declares it as a local type: the merged facts do
/// not keep the block of the name, so the name has no certain binding.
pub(super) fn credit_shared_scope_references(
    references: &SharedScopeReferences,
    combined: &mut ModuleInfo,
) {
    references
        .proof_wrappers
        .drop_shadowed(&mut combined.proof_facts);
    references
        .proof_type_bindings
        .drop_ambiguous(&mut combined.proof_facts);
    let mut names: Vec<&String> = references
        .visible_imports
        .iter()
        .filter(|name| references.values.contains(*name) || references.types.contains(*name))
        .collect();
    if names.is_empty() {
        return;
    }
    names.sort_unstable();
    combined
        .unused_import_bindings
        .retain(|name| names.binary_search(&name).is_err());
    for name in names {
        if references.types.contains(name)
            && !combined.type_referenced_import_bindings.contains(name)
        {
            combined.type_referenced_import_bindings.push(name.clone());
        }
        if references.values.contains(name)
            && !combined.value_referenced_import_bindings.contains(name)
        {
            combined.value_referenced_import_bindings.push(name.clone());
        }
    }
}

fn is_define_props_init(expr: &oxc_ast::ast::Expression<'_>) -> bool {
    let oxc_ast::ast::Expression::CallExpression(call) = expr else {
        return false;
    };
    let oxc_ast::ast::Expression::Identifier(ident) = &call.callee else {
        return false;
    };
    if ident.name == "defineProps" {
        return true;
    }
    ident.name == "withDefaults"
        && call
            .arguments
            .first()
            .and_then(|arg| arg.as_expression())
            .is_some_and(is_define_props_init)
}

fn collect_declaration_names(
    declaration: &oxc_ast::ast::Declaration<'_>,
    out: &mut FxHashSet<String>,
) {
    use oxc_ast::ast::Declaration;
    match declaration {
        Declaration::VariableDeclaration(variables) => {
            for declarator in &variables.declarations {
                if !declarator.init.as_ref().is_some_and(is_define_props_init) {
                    out.extend(
                        declarator
                            .id
                            .get_binding_identifiers()
                            .into_iter()
                            .map(|id| id.name.to_string()),
                    );
                }
            }
        }
        Declaration::FunctionDeclaration(function) => {
            out.extend(function.id.iter().map(|id| id.name.to_string()));
        }
        Declaration::ClassDeclaration(class) => {
            out.extend(class.id.iter().map(|id| id.name.to_string()));
        }
        Declaration::TSEnumDeclaration(enumeration) => {
            out.insert(enumeration.id.name.to_string());
        }
        Declaration::TSNamespaceDeclaration(namespace) => {
            out.insert(namespace.id.name.to_string());
        }
        Declaration::TSImportEqualsDeclaration(import) if !import.import_kind.is_type() => {
            out.insert(import.id.name.to_string());
        }
        _ => {}
    }
}

/// Collect top-level value bindings declared in a Vue template-visible script,
/// excluding `defineProps` / `withDefaults(defineProps(...))` declarators.
/// In Vue templates, a script binding with the same name shadows a bare prop.
fn collect_vue_shadowing_script_names(
    program: &oxc_ast::ast::Program<'_>,
    out: &mut FxHashSet<String>,
) {
    use oxc_ast::ast::{ImportDeclarationSpecifier, Statement};

    for statement in &program.body {
        if let Statement::ImportDeclaration(import) = statement {
            if !import.import_kind.is_type() {
                out.extend(
                    import
                        .specifiers
                        .iter()
                        .flatten()
                        .filter(|specifier| {
                            !matches!(
                                specifier,
                                ImportDeclarationSpecifier::ImportSpecifier(named)
                                    if named.import_kind.is_type()
                            )
                        })
                        .map(|specifier| specifier.local().name.to_string()),
                );
            }
            continue;
        }
        let declaration = match statement {
            Statement::ExportDeclaration(export) => Some(&export.declaration),
            statement => statement.as_declaration(),
        };
        if let Some(declaration) = declaration {
            collect_declaration_names(declaration, out);
        }
    }
}

/// Whether the template can read the top-level bindings of `script`. The
/// template of a Vue SFC with `<script setup>` sees the bindings of both script
/// blocks. A Vue SFC without `<script setup>` exposes only the component
/// instance. The Svelte markup sees the bindings of both the module script and
/// the instance script.
fn shares_template_scope(kind: SfcKind, script: &SfcScript, has_setup_script: bool) -> bool {
    match kind {
        SfcKind::Vue => {
            script.flags.contains(crate::sfc::SfcScriptFlags::IS_SETUP) || has_setup_script
        }
        SfcKind::Svelte => true,
    }
}

/// Score the functions of an SFC `<script>` or an Astro frontmatter
/// (cyclomatic and cognitive complexity). The line and column of each function
/// and of each of its contributions move from the script-body coordinates to
/// the coordinates of the full source file.
pub fn translate_script_complexity(
    script: &SfcScript,
    program: &oxc_ast::ast::Program<'_>,
    sfc_line_offsets: &[u32],
) -> Vec<FunctionComplexity> {
    let script_line_offsets = compute_line_offsets(&script.body);
    let mut complexity =
        crate::complexity::compute_complexity(program, &script.body, &script_line_offsets);
    let (body_start_line, body_start_col) = byte_offset_to_line_col(
        sfc_line_offsets,
        u32::try_from(script.byte_offset).unwrap_or(u32::MAX),
    );
    let shift = |line: &mut u32, col: &mut u32| {
        if *line <= 1 {
            *col += body_start_col;
        }
        *line = body_start_line + line.saturating_sub(1);
    };

    for function in &mut complexity {
        shift(&mut function.line, &mut function.col);
        for contribution in &mut function.contributions {
            shift(&mut contribution.line, &mut contribution.col);
        }
    }

    complexity
}

/// Harvest Vue prop/emit declarations into `combined`, remapping body-relative
/// spans onto the SFC source via the script byte offset. The `<script setup>`
/// path harvests `defineProps` / `defineEmits` (and the `defineExpose` /
/// `defineModel` abstain flags + return bindings); the non-setup path harvests
/// the Options API `props:` / `emits:` (same IR, same abstain flags, same remap,
/// only the harvest source differs).
fn merge_vue_props_emits_into(
    input: &mut SfcScriptMergeInput<'_>,
    program: &oxc_ast::ast::Program<'_>,
    extractor: &mut ModuleInfoExtractor,
) {
    let byte_offset = input.script.byte_offset as u32;
    if input.script.flags.contains(SfcScriptFlags::IS_SETUP) {
        apply_props_harvest(
            input,
            crate::sfc_props::harvest_define_props(program),
            byte_offset,
            extractor,
        );
        apply_emits_harvest(
            input,
            crate::sfc_props::harvest_define_emits(program),
            byte_offset,
        );
    } else {
        apply_props_harvest(
            input,
            crate::sfc_props::harvest_options_api_props(program),
            byte_offset,
            extractor,
        );
        apply_emits_harvest(
            input,
            crate::sfc_props::harvest_options_api_emits(program),
            byte_offset,
        );
    }
}

/// Fold a prop harvest (setup `defineProps` or Options-API `props:`) into
/// `combined`: copy the abstain flags and `defineProps` return binding, then push
/// each prop with its span remapped onto the SFC source. The setup-only fields
/// (`has_define_expose` / `has_define_model` / `props_return_binding`) default to
/// `false`/`None` in the Options-API harvest, so the shared copy is inert there.
fn apply_props_harvest(
    input: &mut SfcScriptMergeInput<'_>,
    harvest: crate::sfc_props::DefinePropsHarvest,
    byte_offset: u32,
    extractor: &mut ModuleInfoExtractor,
) {
    input.combined.update_sfc_facts(|facts| {
        facts.has_unharvestable_props |= harvest.flags.contains(PropFlags::HAS_UNHARVESTABLE_PROPS);
        facts.has_props_attrs_fallthrough |= harvest
            .flags
            .contains(PropFlags::HAS_PROPS_ATTRS_FALLTHROUGH);
        facts.has_define_expose |= harvest.flags.contains(PropFlags::HAS_DEFINE_EXPOSE);
        facts.has_define_model |= harvest.flags.contains(PropFlags::HAS_DEFINE_MODEL);
        for mut prop in harvest.props {
            prop.span_start += byte_offset;
            facts.component_props.push(prop);
        }
    });
    input.define_model.merge(harvest.define_model);
    if let Some(binding) = harvest.props_return_binding {
        *input.props_return_binding = Some(binding);
    }
    // Record each props array field's element class keyed `props.<field>` into the
    // visitor's array-binding element-types map (issue #1711). This runs before
    // `harvest_template_visible_bindings` reads that map into
    // `template_visible_iterable_types`, so a `v-for="(util) of props.items"`
    // matches the `"props.items"` key and types `util` to the element class.
    // Over-credit only: the harvest records a field only when its type resolved
    // to a non-builtin array element class, so this can never add a finding.
    for (field_name, element_type) in harvest.props_array_element_types {
        extractor
            .array_binding_element_types_mut()
            .insert(format!("props.{field_name}"), element_type);
    }
}
