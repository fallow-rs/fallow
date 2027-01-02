//! Paths that code builds from the directory of the current module.
//!
//! `path.join(__dirname, "scripts", "build.mjs")` names a project file. Code
//! hands that path to a consumer that static analysis cannot follow: a child
//! process, a file read, a dynamic `import()` of a file URL. The extractor
//! records the path as a speculative path reference. The reference keeps the
//! file in use and credits no export, because a process or a file read uses
//! none. Only the `import()` form credits the whole module.

use oxc_ast::ast::*;
use oxc_span::{GetSpan, Span};

use crate::js_text::JsText;
use crate::visitor::helpers::{escape_glob_literal, is_meta_url_arg};
use crate::{DynamicImportInfo, ImportedName};
use fallow_types::extract::{DynamicImportPattern, ImportLoadKind, ModuleLoadMechanism};

use super::super::super::ModuleInfoExtractor;
use super::super::super::declarations::ModuleRelativePath;
use super::visit_commands::CommandApi;

#[path = "visit_impl_postcss_mixins.rs"]
mod postcss_mixins;

/// The extensions of a file that Node or a bundler runs as a script. A path
/// with another extension, or with none, can name a directory, and a
/// directory specifier resolves to its index file.
const SCRIPT_EXTENSIONS: &[&str] = &["js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx"];

/// The functions that join path segments, in `node:path` and in the
/// libraries with the same interface.
const JOIN_FUNCTIONS: &[&str] = &["join", "resolve"];

/// Standard filesystem read and metadata functions that read a path as data
/// rather than executing it as a module.
const FILE_READ_FUNCTIONS: &[&str] = &[
    "readFileSync",
    "readFile",
    "createReadStream",
    "openSync",
    "statSync",
    "lstatSync",
    "accessSync",
    "existsSync",
    "readTextFile",
    "readTextFileSync",
];

impl ModuleRelativePath {
    /// Append a relative path. Returns false for an absolute path, which
    /// discards the base in `path.resolve`.
    pub(super) fn push(&mut self, text: &str) -> bool {
        if text.starts_with('/') {
            return false;
        }
        for part in text.split(['/', '\\']) {
            match part {
                "" | "." => {}
                ".." => {
                    if self.parts.pop().is_none() {
                        self.parents += 1;
                    }
                }
                _ => self.parts.push(part.to_string()),
            }
        }
        true
    }

    /// The glob prefix of the files directly inside the directory that the
    /// path names, such as `../schema/migrations/`.
    fn folder_glob_prefix(&self) -> String {
        let mut prefix = if self.parents == 0 {
            "./".to_string()
        } else {
            "../".repeat(self.parents)
        };
        for part in &self.parts {
            prefix.push_str(&escape_glob_literal(part));
            prefix.push('/');
        }
        prefix
    }

    /// The import specifier of the path, when the path names a script file.
    pub(super) fn script_specifier(&self) -> Option<String> {
        let (_, extension) = self.parts.last()?.rsplit_once('.')?;
        if !SCRIPT_EXTENSIONS.contains(&extension) {
            return None;
        }
        self.relative_file_specifier()
    }

    /// The relative import specifier of the path, for any non-empty,
    /// non-declaration file path.
    pub(super) fn relative_file_specifier(&self) -> Option<String> {
        let last = self.parts.last()?;
        if last.ends_with(".d.ts") || last.ends_with(".d.mts") || last.ends_with(".d.cts") {
            return None;
        }
        let prefix = if self.parents == 0 {
            "./".to_string()
        } else {
            "../".repeat(self.parents)
        };
        Some(format!("{prefix}{}", self.parts.join("/")))
    }
}

/// The constructor of Kysely that imports each migration file of a folder.
const FILE_MIGRATION_PROVIDER: &str = "FileMigrationProvider";

/// The Kysely entry points that export `FileMigrationProvider`.
const FILE_MIGRATION_PROVIDER_SOURCES: &[&str] = &["kysely", "kysely/migration"];

/// The option of `FileMigrationProvider` that names the migration folder.
const MIGRATION_FOLDER_OPTION: &str = "migrationFolder";

/// The glob suffix of the files that `FileMigrationProvider` imports. Kysely
/// reads the folder without recursion and skips other extensions.
const MIGRATION_FILE_SUFFIX: &str = ".{js,ts,mjs,mts,cjs,cts}";

/// What reads the path of a reference.
#[derive(Clone, Copy)]
pub(super) enum PathConsumer {
    /// A consumer that static analysis cannot follow. It uses no export.
    Unknown,
    /// A file-read API (`readFileSync`, `readFile`, etc.) that reads the file
    /// as text or bytes without executing it as code.
    AssetRead,
    /// A dynamic `import()` or a `require()`, which loads the module.
    Import,
    /// A framework that gets the path as a value. It can read each export, but
    /// the code that builds the path does not load the module.
    Framework,
}

/// The join call in `pathToFileURL(<join>).href`, `pathToFileURL(<join>)` or
/// `<join>`.
fn file_url_path_argument<'a, 'b>(source: &'b Expression<'a>) -> Option<&'b CallExpression<'a>> {
    let source = match source.get_inner_expression() {
        Expression::StaticMemberExpression(member) if member.property.name == "href" => {
            member.object.get_inner_expression()
        }
        other => other,
    };
    let Expression::CallExpression(call) = source else {
        return None;
    };
    let is_path_to_file_url = match &call.callee {
        Expression::Identifier(ident) => ident.name == "pathToFileURL",
        Expression::StaticMemberExpression(member) => member.property.name == "pathToFileURL",
        _ => false,
    };
    if !is_path_to_file_url {
        return Some(call);
    }
    match call
        .arguments
        .first()?
        .as_expression()?
        .get_inner_expression()
    {
        Expression::CallExpression(inner) => Some(inner),
        _ => None,
    }
}

/// The text of a string literal or of a template without expressions.
pub(super) fn static_segment(arg: &Argument<'_>) -> Option<String> {
    match arg {
        Argument::StringLiteral(lit) => Some(lit.value.text().to_string()),
        Argument::TemplateLiteral(tpl) if tpl.expressions.is_empty() => tpl
            .quasis
            .first()
            .map(|quasi| quasi.value.raw.as_str().to_string()),
        _ => None,
    }
}

/// The static text before and after the dynamic part of a path segment, such
/// as `jobs/` and `.ts` in `` `jobs/${name}.ts` `` or `"jobs/" + name + ".ts"`.
fn dynamic_segment_affixes(segment: &Argument<'_>) -> (String, String) {
    let Some(expr) = segment.as_expression() else {
        return Default::default();
    };
    match expr.get_inner_expression() {
        Expression::TemplateLiteral(tpl) => {
            let text = |quasi: Option<&TemplateElement<'_>>| {
                quasi.map_or_default(|quasi| quasi.value.raw.to_string())
            };
            (text(tpl.quasis.first()), text(tpl.quasis.last()))
        }
        Expression::BinaryExpression(bin) if bin.operator == BinaryOperator::Addition => {
            let text = |expr: &Expression<'_>| match expr.get_inner_expression() {
                Expression::StringLiteral(lit) => lit.value.text().into_owned(),
                _ => String::new(),
            };
            let mut first = &bin.left;
            while let Expression::BinaryExpression(inner) = first.get_inner_expression()
                && inner.operator == BinaryOperator::Addition
            {
                first = &inner.left;
            }
            (text(first), text(&bin.right))
        }
        _ => Default::default(),
    }
}

/// Whether the static text at the end of a path says more about the file than
/// its extension or an index file name: `.job.ts` does, `.ts` and `/index.ts`
/// do not.
fn narrows_file_name(end: &str) -> bool {
    let name = end.rsplit_once('.').map_or(end, |(name, _)| name);
    !matches!(name.trim_start_matches('/'), "" | "index")
}

pub(super) fn is_join_callee(callee: &Expression<'_>) -> bool {
    match callee {
        Expression::Identifier(ident) => JOIN_FUNCTIONS.contains(&ident.name.as_str()),
        Expression::StaticMemberExpression(member) => {
            JOIN_FUNCTIONS.contains(&member.property.name.as_str())
        }
        _ => false,
    }
}

fn is_file_read_callee(callee: &Expression<'_>) -> bool {
    match callee.get_inner_expression() {
        Expression::Identifier(ident) => FILE_READ_FUNCTIONS.contains(&ident.name.as_str()),
        Expression::StaticMemberExpression(member) => {
            FILE_READ_FUNCTIONS.contains(&member.property.name.as_str())
                || (member.property.name == "file"
                    && matches!(&member.object, Expression::Identifier(obj) if obj.name == "Bun"))
        }
        _ => false,
    }
}

/// The value of the `cwd` property of an options object.
fn cwd_option<'a, 'b>(arg: &'b Argument<'a>) -> Option<&'b Expression<'a>> {
    let Argument::ObjectExpression(object) = arg else {
        return None;
    };
    object.properties.iter().find_map(|prop| match prop {
        ObjectPropertyKind::ObjectProperty(prop)
            if prop.key.static_name().is_some_and(|name| name == "cwd") =>
        {
            Some(&prop.value)
        }
        _ => None,
    })
}

impl ModuleInfoExtractor {
    /// The path below the module directory that `expr` holds: the module
    /// directory, a `const` of such a path, a join of one with literal
    /// segments, or the file path of a `new URL("./dir", import.meta.url)`.
    pub(super) fn module_relative_path(&self, expr: &Expression<'_>) -> Option<ModuleRelativePath> {
        if self.is_current_module_dir_expression(expr) {
            return Some(ModuleRelativePath::default());
        }
        match expr {
            Expression::Identifier(ident) => self.bound_module_relative_path(ident.name.as_str()),
            Expression::CallExpression(call) => self
                .kit_resolver_path(call)
                .or_else(|| self.module_relative_join(call))
                .or_else(|| self.module_relative_url(expr)),
            Expression::StaticMemberExpression(member) if member.property.name == "pathname" => {
                self.module_relative_url(expr)
            }
            Expression::ParenthesizedExpression(paren) => {
                self.module_relative_path(&paren.expression)
            }
            Expression::TSAsExpression(ts_as) => self.module_relative_path(&ts_as.expression),
            Expression::TSSatisfiesExpression(ts_sat) => {
                self.module_relative_path(&ts_sat.expression)
            }
            _ => None,
        }
    }

    /// The path of `join(<module-relative path>, "a", "b.js")` or of the same
    /// `resolve` call. The base proves that the call joins path segments, so
    /// the callee can belong to any path library.
    fn module_relative_join(&self, call: &CallExpression<'_>) -> Option<ModuleRelativePath> {
        if !is_join_callee(&call.callee) {
            return None;
        }
        let (base, segments) = call.arguments.split_first()?;
        if segments.is_empty() {
            return None;
        }
        let mut path = self.module_relative_path(base.as_expression()?)?;
        for segment in segments {
            if !path.push(&static_segment(segment)?) {
                return None;
            }
        }
        Some(path)
    }

    /// The path of `new URL("./x.ts", import.meta.url)`, with an optional
    /// `.href` or `.pathname`, also inside `fileURLToPath(...)`. The URL can
    /// name a directory, with or without a `/` at its end.
    pub(super) fn module_relative_url(&self, expr: &Expression<'_>) -> Option<ModuleRelativePath> {
        match expr.get_inner_expression() {
            Expression::NewExpression(url) => {
                let [Argument::StringLiteral(target), base] = url.arguments.as_slice() else {
                    return None;
                };
                let target = target.value.text();
                let is_url =
                    matches!(&url.callee, Expression::Identifier(name) if name.name == "URL");
                if !is_url || !is_meta_url_arg(base) || target.contains(':') {
                    return None;
                }
                let mut path = ModuleRelativePath::default();
                path.push(&target).then_some(path)
            }
            Expression::StaticMemberExpression(member)
                if matches!(member.property.name.as_str(), "href" | "pathname") =>
            {
                match &member.object {
                    Expression::Identifier(name) => {
                        self.bound_module_relative_path(name.name.as_str())
                    }
                    url => self.module_relative_url(url),
                }
            }
            Expression::CallExpression(call) if self.is_file_url_to_path_callee(&call.callee) => {
                match call.arguments.first()?.as_expression()? {
                    Expression::Identifier(name) => {
                        self.bound_module_relative_path(name.name.as_str())
                    }
                    url => self.module_relative_url(url),
                }
            }
            _ => None,
        }
    }

    /// The path that the binding `name` holds, when the innermost
    /// scope that declares `name` is the scope of that binding.
    fn bound_module_relative_path(&self, name: &str) -> Option<ModuleRelativePath> {
        self.bound_module_relative_path_with_span(name)
            .map(|(_, path)| path)
    }

    fn bound_module_relative_path_with_span(
        &self,
        name: &str,
    ) -> Option<(Span, ModuleRelativePath)> {
        let (depth, span, path) = self.const_specifiers.module_paths.get(name)?;
        let declaring_depth = self
            .nested_declaration_stack
            .iter()
            .rposition(|scope| scope.contains(name))
            .map_or(0, |index| index + 1);
        (declaring_depth == *depth).then(|| (*span, path.clone()))
    }

    pub(in crate::visitor) fn record_module_relative_path_binding(
        &mut self,
        name: &str,
        init: &Expression<'_>,
    ) {
        if let Expression::Identifier(alias) = init.get_inner_expression()
            && let Some((origin_span, path)) =
                self.bound_module_relative_path_with_span(alias.name.as_str())
        {
            let depth = self.nested_declaration_stack.len();
            self.const_specifiers
                .module_paths
                .insert(name.to_string(), (depth, origin_span, path));
            return;
        }
        if let Some(path) = self
            .module_relative_path(init)
            .or_else(|| self.module_relative_url(init))
        {
            let depth = self.nested_declaration_stack.len();
            self.const_specifiers
                .module_paths
                .insert(name.to_string(), (depth, init.span(), path));
        }
    }

    /// Record the folder of `new FileMigrationProvider({ migrationFolder })`
    /// as a glob over its files (issue #5294). Kysely imports each file with
    /// a dynamic `import()` and reads its `up` and `down` exports, so the
    /// pattern credits the whole module.
    pub(in crate::visitor) fn record_migration_folder_pattern(&mut self, expr: &NewExpression<'_>) {
        if !self.is_file_migration_provider(&expr.callee) {
            return;
        }
        let Some(Argument::ObjectExpression(options)) = expr.arguments.first() else {
            return;
        };
        let Some(folder) = options.properties.iter().find_map(|prop| match prop {
            ObjectPropertyKind::ObjectProperty(prop)
                if prop
                    .key
                    .static_name()
                    .is_some_and(|name| name == MIGRATION_FOLDER_OPTION) =>
            {
                Some(&prop.value)
            }
            _ => None,
        }) else {
            return;
        };
        let Some(path) = self.module_relative_path(folder) else {
            return;
        };
        let prefix = path.folder_glob_prefix();
        // The `*` of an include glob can cross a `/`, so an exclude keeps the
        // files of the sub-folders out. Kysely skips declaration files.
        let excludes = vec![
            format!("{prefix}*/**"),
            format!("{prefix}*.d.{{ts,mts,cts}}"),
        ];
        self.dynamic_import_patterns.push(DynamicImportPattern {
            prefix,
            suffix: Some(MIGRATION_FILE_SUFFIX.to_string()),
            excludes,
            span: expr.span,
            mechanism: ModuleLoadMechanism::EsModule,
            imported_name: ImportedName::Namespace,
            any_name: false,
        });
    }

    /// Whether `callee` is the `FileMigrationProvider` of a Kysely import:
    /// a named import, or a member of a namespace import.
    fn is_file_migration_provider(&self, callee: &Expression<'_>) -> bool {
        if !self
            .has_import_flag(super::super::super::ImportPresenceFlags::HAS_FILE_MIGRATION_PROVIDER)
        {
            return false;
        }
        let (local_name, via_namespace) = match callee.get_inner_expression() {
            Expression::Identifier(ident) => (ident.name.as_str(), false),
            Expression::StaticMemberExpression(member)
                if member.property.name == FILE_MIGRATION_PROVIDER =>
            {
                let Expression::Identifier(object) = &member.object else {
                    return false;
                };
                (object.name.as_str(), true)
            }
            _ => return false,
        };
        self.imports_for_local(local_name).any(|import| {
            FILE_MIGRATION_PROVIDER_SOURCES.contains(&import.source.as_str())
                && if via_namespace {
                    matches!(import.imported_name(), ImportedName::Namespace)
                } else {
                    matches!(
                        import.imported_name(),
                        ImportedName::Named(name) if name == FILE_MIGRATION_PROVIDER
                    )
                }
        })
    }

    /// Record a known file-read call (`readFileSync(join(root, 'src/index.ts'))`)
    /// as an `AssetReference` so it does not grant runtime or test execution
    /// coverage to the target or its transitive imports.
    pub(super) fn try_record_file_read_of_module_path(&mut self, call: &CallExpression<'_>) {
        if !is_file_read_callee(&call.callee) {
            return;
        }
        let Some(first_arg) = call.arguments.first().and_then(Argument::as_expression) else {
            return;
        };
        self.record_package_path_value(first_arg);
        let Some(source) = self
            .module_relative_path(first_arg)
            .or_else(|| self.module_relative_url(first_arg))
            .and_then(|path| path.script_specifier())
        else {
            return;
        };
        if let Expression::Identifier(ident) = first_arg.get_inner_expression()
            && let Some((binding_span, _)) =
                self.bound_module_relative_path_with_span(ident.name.as_str())
        {
            self.drop_path_reference_in_span(&source, binding_span);
        }
        self.push_path_reference(source, call.span, PathConsumer::AssetRead);
    }

    /// A file path can be a string or the static part of a template.
    /// A dynamic suffix must follow a complete package name.
    pub(in crate::visitor) fn record_package_path_value(&mut self, value: &Expression<'_>) {
        let package = match value.get_inner_expression() {
            Expression::StringLiteral(lit) => crate::node_modules_path::package(&lit.value.text()),
            Expression::TemplateLiteral(tpl) => {
                let index = usize::from(
                    tpl.quasis
                        .first()
                        .is_some_and(|part| part.value.raw.is_empty())
                        && tpl
                            .quasis
                            .get(1)
                            .is_some_and(|part| part.value.raw.starts_with('/'))
                        && tpl.expressions.first().is_some_and(|expr| {
                            self.is_current_module_dir_expression(expr)
                                || self.is_working_directory(expr)
                        }),
                );
                let Some(part) = tpl.quasis.get(index) else {
                    return;
                };
                let text = part.value.raw.as_str();
                let path = if part.tail {
                    text
                } else if let Some(end) = text.rfind('/') {
                    &text[..=end]
                } else {
                    return;
                };
                crate::node_modules_path::package(path)
            }
            Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
                super::visit_vite_config::static_string_expr(&binary.right)
                    .and_then(|text| crate::node_modules_path::package(&text))
                    .filter(|_| {
                        self.is_current_module_dir_expression(&binary.left)
                            || self.is_working_directory(&binary.left)
                    })
            }
            _ => None,
        };
        if let Some(name) = package {
            self.push_package_path_references(vec![name]);
        }
    }

    /// A join can name an installed package directory or a project script.
    pub(super) fn try_record_module_path_reference(&mut self, call: &CallExpression<'_>) {
        if let Some(path) = self.module_relative_join(call) {
            if path.parts.iter().any(|part| part == "node_modules")
                && let Some(name) = crate::node_modules_path::package(&path.parts.join("/"))
            {
                self.push_package_path_references(vec![name]);
            } else if let Some(source) = path.script_specifier() {
                self.push_path_reference(source, call.span, PathConsumer::Unknown);
            }
        } else if is_join_callee(&call.callee)
            && self.is_node_path_call(&call.callee, JOIN_FUNCTIONS)
            && let Some(name) = Self::joined_package_name(call)
        {
            self.push_package_path_references(vec![name]);
        }
    }

    /// The package can precede a dynamic file name in a Node path call.
    fn joined_package_name(call: &CallExpression<'_>) -> Option<String> {
        let mut args = call.arguments.as_slice();
        // A variable base cannot change a complete package segment that follows it.
        if let Some((base, rest)) = args.split_first()
            && !matches!(
                base,
                Argument::StringLiteral(_) | Argument::TemplateLiteral(_)
            )
        {
            args = rest;
        }
        let parts: Vec<_> = args.iter().map_while(static_segment).collect();
        if parts.iter().any(|part| part.contains("node_modules")) {
            crate::node_modules_path::package(&parts.join("/"))
        } else {
            None
        }
    }

    /// Record the module that `import(pathToFileURL(<join>).href)`,
    /// `import(<join>)` or `require(<join>)` loads, where `<join>` is a join
    /// on the module directory. The reference credits every export.
    pub(in crate::visitor) fn record_import_of_module_path(&mut self, source: &Expression<'_>) {
        let Some(call) = file_url_path_argument(source) else {
            return;
        };
        if let Some(specifier) = self
            .module_relative_join(call)
            .and_then(|path| path.script_specifier())
        {
            self.push_path_reference(specifier, call.span, PathConsumer::Import);
        }
    }

    /// Record `import(path.join(<module directory>, file))` as a glob over the
    /// files of that directory, the same as an `import()` of `./${file}`. The
    /// static text around the dynamic part of `file` narrows the glob.
    pub(in crate::visitor) fn record_joined_import_pattern(
        &mut self,
        source: &Expression<'_>,
        span: Span,
    ) {
        let Some(call) = file_url_path_argument(source).filter(|call| is_join_callee(&call.callee))
        else {
            return;
        };
        let Some((file, [base, segments @ ..])) = call.arguments.split_last() else {
            return;
        };
        if static_segment(file).is_some() || file.is_spread() {
            return;
        }
        let Some(mut path) = base
            .as_expression()
            .and_then(|base| self.module_relative_path(base))
        else {
            return;
        };
        if !segments
            .iter()
            .all(|segment| static_segment(segment).is_some_and(|text| path.push(&text)))
        {
            return;
        }
        let (before, after) = dynamic_segment_affixes(file);
        let (folder, name_start) = before
            .rsplit_once('/')
            .map_or(("", before.as_str()), |(_, name)| {
                (&before[..before.len() - name.len()], name)
            });
        if !path.push(folder) {
            return;
        }
        let any_name = name_start.is_empty() && !narrows_file_name(&after);
        let mut prefix = path.folder_glob_prefix();
        prefix.push_str(&escape_glob_literal(name_start));
        self.dynamic_import_patterns.push(DynamicImportPattern {
            prefix,
            suffix: (!after.is_empty()).then(|| escape_glob_literal(&after)),
            excludes: Vec::new(),
            span,
            mechanism: ModuleLoadMechanism::EsModule,
            imported_name: ImportedName::Namespace,
            any_name,
        });
    }

    /// Record `require(path.join(__dirname, "tasks.js"))`.
    pub(super) fn try_record_require_of_module_path(&mut self, call: &CallExpression<'_>) {
        let is_require =
            matches!(&call.callee, Expression::Identifier(callee) if callee.name == "require");
        if is_require
            && call.arguments.len() == 1
            && let Some(source) = call.arguments.first().and_then(Argument::as_expression)
        {
            self.record_import_of_module_path(source);
        }
    }

    /// Record the script files in the argument array of a process call that
    /// sets `cwd` to a path below the module directory:
    /// `spawn(process.execPath, ["scripts/run.ts"], { cwd: REPO_ROOT })`.
    pub(super) fn try_record_process_script_arguments(&mut self, call: &CallExpression<'_>) {
        let Some(Argument::ArrayExpression(arguments)) = call.arguments.get(1) else {
            return;
        };
        if !matches!(self.command_api_of(&call.callee), Some(CommandApi::Program)) {
            return;
        }
        let Some(cwd) = call
            .arguments
            .iter()
            .skip(2)
            .find_map(cwd_option)
            .and_then(|cwd| self.module_relative_path(cwd))
        else {
            return;
        };
        for element in &arguments.elements {
            let ArrayExpressionElement::StringLiteral(lit) = element else {
                continue;
            };
            let mut path = cwd.clone();
            if !path.push(&lit.value.text()) {
                continue;
            }
            if let Some(source) = path.script_specifier() {
                self.push_path_reference(source, lit.span, PathConsumer::Unknown);
            }
        }
    }

    /// Add a speculative path reference, unless an enclosing expression
    /// already recorded the same target, as
    /// `fork(path.join(__dirname, "w.js"))` does.
    pub(super) fn push_path_reference(
        &mut self,
        source: String,
        span: Span,
        consumer: PathConsumer,
    ) {
        let recorded = self.dynamic_imports.iter().any(|import| {
            import.source == source
                && import.span.start <= span.start
                && span.end <= import.span.end
        });
        if recorded {
            return;
        }
        let (credits_exports, load_kind) = match consumer {
            PathConsumer::Unknown => (false, Some(ImportLoadKind::PathReference)),
            PathConsumer::AssetRead => (false, Some(ImportLoadKind::AssetReference)),
            PathConsumer::Import => (true, None),
            PathConsumer::Framework => (true, Some(ImportLoadKind::PathReference)),
        };
        self.dynamic_imports.push(DynamicImportInfo {
            source,
            span,
            destructured_names: Vec::new(),
            destructured_locals: Vec::new(),
            local_name: credits_exports.then(String::new),
            is_speculative: true,
            value_escapes: false,
        });
        if let Some(kind) = load_kind {
            self.mark_import_load_kind(span, kind);
        }
    }

    /// Remove only the plain path reference to `source` recorded within
    /// `enclosing`, leaving unrelated references (such as a `spawn` argument)
    /// intact.
    fn drop_path_reference_in_span(&mut self, source: &str, enclosing: Span) {
        let marks = &mut self.import_load_kind_marks;
        self.dynamic_imports.retain(|import| {
            let is_binding_path_reference = import.is_speculative
                && import.local_name.is_none()
                && !import.value_escapes
                && import.source == source
                && enclosing.start <= import.span.start
                && import.span.end <= enclosing.end
                && marks.iter().any(|(span, kind)| {
                    *span == import.span && *kind == ImportLoadKind::PathReference
                });
            if is_binding_path_reference {
                marks.retain(|(span, _)| *span != import.span);
            }
            !is_binding_path_reference
        });
    }

    /// Remove the plain path reference to `source`. A `fork` of a `const` path
    /// replaces the reference that the declaration of the `const` recorded,
    /// without removing a whole-module bundler entry edge (`value_escapes`).
    pub(super) fn drop_path_reference(&mut self, source: &str) {
        let marks = &mut self.import_load_kind_marks;
        self.dynamic_imports.retain(|import| {
            let is_plain_path_reference = import.is_speculative
                && import.local_name.is_none()
                && !import.value_escapes
                && import.source == source
                && marks.iter().any(|(span, kind)| {
                    *span == import.span && *kind == ImportLoadKind::PathReference
                });
            if is_plain_path_reference {
                marks.retain(|(span, _)| *span != import.span);
            }
            !is_plain_path_reference
        });
    }

    /// Remove plain path references for every source in `sources` in one pass.
    pub(super) fn drop_path_references(&mut self, sources: &rustc_hash::FxHashSet<String>) {
        if sources.is_empty() {
            return;
        }
        let marks = &mut self.import_load_kind_marks;
        let mut dropped_spans = rustc_hash::FxHashSet::default();
        self.dynamic_imports.retain(|import| {
            let is_plain_path_reference = import.is_speculative
                && import.local_name.is_none()
                && !import.value_escapes
                && sources.contains(&import.source)
                && marks.iter().any(|(span, kind)| {
                    *span == import.span && *kind == ImportLoadKind::PathReference
                });
            if is_plain_path_reference {
                dropped_spans.insert(import.span);
            }
            !is_plain_path_reference
        });
        if !dropped_spans.is_empty() {
            marks.retain(|(span, _)| !dropped_spans.contains(span));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use fallow_types::extract::{ImportLoadKind, SemanticFact};

    use crate::parse_source_to_module;

    #[test]
    fn file_read_on_bound_path_keeps_unrelated_spawn_path_reference() {
        let source = r#"
            import { spawn } from "node:child_process";
            import { readFileSync } from "node:fs";
            import { join } from "node:path";
            spawn(process.execPath, ["run.js"], { cwd: __dirname });
            const p = join(__dirname, "run.js");
            readFileSync(p, "utf8");
        "#;
        let info = parse_source_to_module(
            fallow_types::discover::FileId(0),
            Path::new("test.ts"),
            source,
            0,
            false,
        );
        let run_imports: Vec<_> = info
            .dynamic_imports
            .iter()
            .filter(|imp| imp.source == "./run.js")
            .collect();
        assert_eq!(run_imports.len(), 2, "got: {run_imports:?}");
        let kinds: Vec<_> = run_imports
            .iter()
            .filter_map(|imp| {
                info.semantic_facts.iter().find_map(|fact| match fact {
                    SemanticFact::ImportLoadKindOverride(ov) if ov.span_start == imp.span.start => {
                        Some(ov.kind)
                    }
                    _ => None,
                })
            })
            .collect();
        assert!(
            kinds.contains(&ImportLoadKind::PathReference),
            "spawn path reference must remain PathReference: {kinds:?}"
        );
        assert!(
            kinds.contains(&ImportLoadKind::AssetReference),
            "readFileSync reference must be AssetReference: {kinds:?}"
        );
    }

    #[test]
    fn file_read_on_aliased_path_binding_replaces_origin_reference() {
        let source = r#"
            import { readFileSync } from "node:fs";
            import { join } from "node:path";
            const p = join(__dirname, "run.js");
            const q = p;
            readFileSync(q, "utf8");
        "#;
        let info = parse_source_to_module(
            fallow_types::discover::FileId(0),
            Path::new("test.ts"),
            source,
            0,
            false,
        );
        let run_imports: Vec<_> = info
            .dynamic_imports
            .iter()
            .filter(|imp| imp.source == "./run.js")
            .collect();
        assert_eq!(run_imports.len(), 1, "got: {run_imports:?}");
        let kind = info.semantic_facts.iter().find_map(|fact| match fact {
            SemanticFact::ImportLoadKindOverride(ov)
                if ov.span_start == run_imports[0].span.start =>
            {
                Some(ov.kind)
            }
            _ => None,
        });
        assert_eq!(kind, Some(ImportLoadKind::AssetReference));
    }
}
