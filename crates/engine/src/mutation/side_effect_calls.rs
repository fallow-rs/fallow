//! The side-effect rule: the calls that can change files, start or stop
//! processes, or reach a network or a database.
//!
//! The security catalogue finds injection candidates. It prefers a missed
//! call to a false report, and it skips calls with literal arguments. A
//! mutation run needs the opposite: a missed call lets a mutant delete real
//! files, and a false match only prunes a mutant. This module therefore reads
//! the file system, process and shell calls itself. It follows a callee to
//! the module that it comes from, whatever its local name is, and it ignores
//! whether an argument is a literal. The catalogue still finds the network
//! and database calls.
//!
//! The rule reads one module. It does not follow a call into a project
//! function.

use fallow_extract::JsText;
use fallow_types::extract::ModuleInfo;
use fallow_types::flag_set;
use oxc_ast::AstKind;
use oxc_ast::ast::{
    Argument, AssignmentTarget, AssignmentTargetMaybeDefault, AssignmentTargetProperty,
    BindingPattern, CallExpression, ChainElement, Expression, FormalParameters,
    IdentifierReference, ImportDeclarationSpecifier, MemberExpression, PropertyKey,
    TSModuleReference,
};
use oxc_semantic::{Semantic, SemanticBuilder, SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use super::database_write;
use super::layout::Layout;
use super::plan::is_side_effect_sink;

/// Packages whose calls all count as a sink: they run a command, stop a
/// process or delete files. A subpath such as `zx/core` counts too.
const SINK_PACKAGES: [&str; 11] = [
    "child_process",
    "cross-spawn",
    "del",
    "execa",
    "rimraf",
    "shelljs",
    "tinyexec",
    "trash",
    "tree-kill",
    "write-file-atomic",
    "zx",
];

/// The members of `fs`, `fs/promises` and `fs-extra` that change no file.
/// Each other member counts as a sink, so a new write method of Node.js needs
/// no change here. `open` and `openSync` depend on the flags of the call.
const FS_READ_MEMBERS: [&str; 46] = [
    "Dir",
    "Dirent",
    "ReadStream",
    "Stats",
    "access",
    "accessSync",
    "close",
    "closeSync",
    "constants",
    "createReadStream",
    "exists",
    "existsSync",
    "fstat",
    "fstatSync",
    "glob",
    "globSync",
    "lstat",
    "lstatSync",
    "openAsBlob",
    "opendir",
    "opendirSync",
    "pathExists",
    "pathExistsSync",
    "read",
    "readFile",
    "readFileSync",
    "readJSON",
    "readJSONSync",
    "readJson",
    "readJsonSync",
    "readSync",
    "readdir",
    "readdirSync",
    "readlink",
    "readlinkSync",
    "readv",
    "readvSync",
    "realpath",
    "realpathSync",
    "stat",
    "statSync",
    "statfs",
    "statfsSync",
    "unwatchFile",
    "watch",
    "watchFile",
];

/// The members of `process` that stop a process or change its folder.
const PROCESS_SINK_MEMBERS: [&str; 4] = ["abort", "chdir", "exit", "kill"];

/// The members of `Bun` that run a command or write a file.
const BUN_SINK_MEMBERS: [&str; 5] = ["$", "openInEditor", "spawn", "spawnSync", "write"];

/// The members of a `Bun.file(path)` handle that change the file.
const BUN_FILE_SINK_MEMBERS: [&str; 4] = ["delete", "unlink", "write", "writer"];

/// Names of an injected file system, such as `this.fs` or the parameter
/// `fsp`. The module does not show where such a value comes from, so it can
/// also be plain data, such as the `server.fs.allow` list of a Vite config.
const FS_NAMES: [&str; 6] = ["fs", "fsExtra", "fsPromises", "fse", "fsp", "nodeFs"];

/// The write members of an injected file system that
/// [`DISTINCT_SINK_MEMBERS`] does not list. Each member with a `Sync` suffix
/// that does not read counts too.
const INJECTED_FS_SINK_MEMBERS: [&str; 27] = [
    "chmod",
    "chown",
    "copy",
    "cp",
    "emptyDir",
    "ensureDir",
    "ensureFile",
    "ftruncate",
    "lchown",
    "link",
    "lutimes",
    "mkdir",
    "move",
    "mv",
    "outputFile",
    "outputJson",
    "remove",
    "rename",
    "rm",
    "rmdir",
    "symlink",
    "truncate",
    "unlink",
    "utimes",
    "write",
    "writeJson",
    "writev",
];

/// Names of an injected `child_process` module.
const CHILD_PROCESS_NAMES: [&str; 2] = ["childProcess", "child_process"];

/// Member names that only file system and process modules use. They count on
/// every receiver, such as `host.rmSync(path)`. A name that is also common
/// elsewhere, such as `rm`, `exec` or `unlink`, is not here.
const DISTINCT_SINK_MEMBERS: [&str; 29] = [
    "appendFile",
    "appendFileSync",
    "chmodSync",
    "chownSync",
    "copyFile",
    "copyFileSync",
    "copySync",
    "cpSync",
    "createWriteStream",
    "emptyDirSync",
    "execFile",
    "execFileSync",
    "execSync",
    "linkSync",
    "mkdirSync",
    "mkdtemp",
    "mkdtempSync",
    "moveSync",
    "outputFileSync",
    "removeSync",
    "renameSync",
    "rmSync",
    "rmdirSync",
    "spawnSync",
    "symlinkSync",
    "truncateSync",
    "unlinkSync",
    "writeFile",
    "writeFileSync",
];

/// `open` flags that only read.
const READ_FLAGS: [&str; 3] = ["r", "rs", "sr"];

/// The template tag of the shell packages, for example `` $`rm ${path}` ``.
const SHELL_TAG: &str = "$";

/// The start offsets of the side-effect sinks of a module.
///
/// `database` is `None` when the module reaches no database client.
/// Otherwise it is the `direct` argument of [`database_write::starts`].
pub(super) fn sink_starts(
    module: &ModuleInfo,
    source: &str,
    layout: Layout,
    database: Option<bool>,
) -> Vec<u32> {
    let calls = Calls::find(source, layout);
    // The catalogue also lists file reads, because a read can leak a file.
    let mut starts: Vec<u32> = module
        .security_sinks()
        .iter()
        .filter(|site| !calls.reads.contains(&(site.span_start, site.span_end)))
        .filter(|site| is_side_effect_sink(module, site))
        .map(|site| site.span_start)
        .collect();
    starts.extend(calls.sinks);
    if let Some(direct) = database {
        starts.extend(database_write::starts(source, layout, direct));
    }
    starts
}

/// The calls of one module, by their effect.
#[derive(Default)]
struct Calls {
    /// The start offsets of the calls that count as a sink.
    sinks: Vec<u32>,
    /// The spans of the file system calls that only read.
    reads: FxHashSet<(u32, u32)>,
}

impl Calls {
    fn find(source: &str, layout: Layout) -> Self {
        let (text, kind) = layout.parse_view(source);
        fallow_extract::parse_bounded_or_default(&text, kind.source_type(), |parsed| {
            let semantic = SemanticBuilder::new()
                .with_build_nodes(true)
                .build(&parsed.program)
                .semantic;
            let bindings = Bindings::collect(&semantic);
            let mut calls = Self::default();
            for node in semantic.nodes().iter() {
                calls.check(&bindings, node.kind());
            }
            calls
        })
    }

    fn check(&mut self, bindings: &Bindings<'_, '_>, kind: AstKind<'_>) {
        match kind {
            AstKind::CallExpression(call) => {
                let callee = bindings.origins(&call.callee);
                let span = (call.span.start, call.span.end);
                if callee.contains(Origins::SINK)
                    || (callee.contains(Origins::FS_OPEN) && opens_for_write(&call.arguments))
                    || bindings.passes_sink(call)
                {
                    self.sinks.push(span.0);
                } else if callee.contains(Origins::FS_READ) || callee.contains(Origins::FS_OPEN) {
                    self.reads.insert(span);
                }
            }
            AstKind::NewExpression(new)
                if bindings.origins(&new.callee).contains(Origins::SINK) =>
            {
                self.sinks.push(new.span.start);
            }
            AstKind::TaggedTemplateExpression(tagged)
                if bindings.origins(&tagged.tag).contains(Origins::SINK)
                    || bindings.is_shell_tag(&tagged.tag) =>
            {
                self.sinks.push(tagged.span.start);
            }
            _ => {}
        }
    }
}

flag_set! {
    /// What a value can be. A binding with two assignments has the origins of
    /// both.
    struct Origins {
        /// The `fs` module, `fs.promises` or a package with the same members.
        FS,
        /// A value that has the name of a file system.
        INJECTED_FS,
        /// An `fs` function that only reads.
        FS_READ,
        /// `fs.open` or `fs.openSync`.
        FS_OPEN,
        /// The `process` object.
        PROCESS,
        /// The `Bun` object.
        BUN,
        /// `Bun.file`.
        BUN_FILE,
        /// The result of `Bun.file(path)`.
        BUN_FILE_HANDLE,
        /// `globalThis`.
        GLOBAL,
        /// A function whose call is a sink, or a module of such functions.
        SINK,
    }
}

/// Gives the origins of a member of one module from the member name.
type MemberOrigins = fn(&str) -> Origins;

impl Origins {
    fn is_empty(self) -> bool {
        self == Self::empty()
    }

    /// The module that an import source names.
    fn of_module(source: &str) -> Self {
        let source = source.strip_prefix("node:").unwrap_or(source);
        match source {
            "fs" | "fs/promises" | "fs-extra" | "fs-extra/esm" | "graceful-fs" => Self::FS,
            "process" => Self::PROCESS,
            "bun" => Self::BUN,
            _ => {
                let package = source.split_once('/').map_or(source, |(name, _)| name);
                if SINK_PACKAGES.contains(&package) {
                    Self::SINK
                } else {
                    Self::empty()
                }
            }
        }
    }

    /// A name that no declaration in the module binds.
    fn of_global(name: &str) -> Self {
        match name {
            "process" => Self::PROCESS,
            "Bun" => Self::BUN,
            "globalThis" | "global" => Self::GLOBAL,
            _ => Self::of_injected(name),
        }
    }

    /// A value whose name shows that it is a file system or process module.
    fn of_injected(name: &str) -> Self {
        let name = name.trim_start_matches(['#', '_']);
        if FS_NAMES.contains(&name) {
            Self::INJECTED_FS
        } else if CHILD_PROCESS_NAMES.contains(&name) {
            Self::SINK
        } else {
            Self::empty()
        }
    }

    /// The member `name` of the value. `None` is a computed name, which can
    /// be each member. A member of a function, such as `rm.call`, keeps the
    /// origin of the function.
    fn member(self, name: Option<&str>) -> Self {
        let mut member = Self::empty();
        for kept in [Self::SINK, Self::FS_READ, Self::FS_OPEN] {
            if self.contains(kept) {
                member.insert(kept);
            }
        }
        let Some(name) = name else {
            if self.contains(Self::FS) || self.contains(Self::INJECTED_FS) {
                member.insert(Self::SINK);
            }
            return member;
        };
        let modules: [(Self, MemberOrigins); 6] = [
            (Self::FS, Self::fs_member),
            (Self::INJECTED_FS, Self::injected_fs_member),
            (Self::PROCESS, Self::process_member),
            (Self::BUN, Self::bun_member),
            (Self::BUN_FILE_HANDLE, Self::bun_file_member),
            (Self::GLOBAL, Self::of_global),
        ];
        for (module, member_of) in modules {
            if self.contains(module) {
                member.insert(member_of(name));
            }
        }
        member
    }

    fn fs_member(name: &str) -> Self {
        match name {
            "default" | "promises" => Self::FS,
            "open" | "openSync" => Self::FS_OPEN,
            name if FS_READ_MEMBERS.contains(&name) => Self::FS_READ,
            _ => Self::SINK,
        }
    }

    /// A member that no list has is empty, because the value can be data.
    fn injected_fs_member(name: &str) -> Self {
        match name {
            "promises" => Self::INJECTED_FS,
            "open" | "openSync" => Self::FS_OPEN,
            name if FS_READ_MEMBERS.contains(&name) => Self::FS_READ,
            name if INJECTED_FS_SINK_MEMBERS.contains(&name) || name.ends_with("Sync") => {
                Self::SINK
            }
            _ => Self::empty(),
        }
    }

    fn process_member(name: &str) -> Self {
        match name {
            "default" => Self::PROCESS,
            name if PROCESS_SINK_MEMBERS.contains(&name) => Self::SINK,
            _ => Self::empty(),
        }
    }

    fn bun_member(name: &str) -> Self {
        match name {
            "default" => Self::BUN,
            "file" => Self::BUN_FILE,
            name if BUN_SINK_MEMBERS.contains(&name) => Self::SINK,
            _ => Self::empty(),
        }
    }

    fn bun_file_member(name: &str) -> Self {
        if BUN_FILE_SINK_MEMBERS.contains(&name) {
            Self::SINK
        } else {
            Self::empty()
        }
    }
}

/// The origins of the names and the properties of one module.
///
/// A property matches by its name only, whatever object holds it. A property
/// with the same name on another object can then count too. That error prunes
/// a mutant and never runs one.
struct Bindings<'s, 'a> {
    semantic: &'s Semantic<'a>,
    symbols: FxHashMap<SymbolId, Origins>,
    properties: FxHashMap<String, Origins>,
    /// Whether the current pass found a new origin.
    changed: bool,
}

impl<'s, 'a> Bindings<'s, 'a> {
    /// Reads the declarations and the assignments until no pass adds an
    /// origin, because a value can come before its source in the text. Each
    /// pass adds to a finite set, so the loop ends.
    fn collect(semantic: &'s Semantic<'a>) -> Self {
        let mut bindings = Self {
            semantic,
            symbols: FxHashMap::default(),
            properties: FxHashMap::default(),
            changed: true,
        };
        let sources: Vec<AstKind<'a>> = semantic
            .nodes()
            .iter()
            .map(oxc_semantic::AstNode::kind)
            .filter(|kind| {
                matches!(
                    kind,
                    AstKind::ImportDeclaration(_)
                        | AstKind::TSImportEqualsDeclaration(_)
                        | AstKind::VariableDeclarator(_)
                        | AstKind::FormalParameter(_)
                        | AstKind::AssignmentExpression(_)
                        | AstKind::PropertyDefinition(_)
                        | AstKind::ObjectProperty(_)
                ) || matches!(kind, AstKind::CallExpression(call) if then_object(call).is_some())
            })
            .collect();
        while std::mem::take(&mut bindings.changed) {
            for &source in &sources {
                bindings.read(source);
            }
        }
        bindings
    }

    fn read(&mut self, source: AstKind<'a>) {
        match source {
            AstKind::ImportDeclaration(import) => {
                let module = Origins::of_module(&import.source.value.text());
                for specifier in import.specifiers.iter().flatten() {
                    let origins = match specifier {
                        ImportDeclarationSpecifier::ImportSpecifier(named) => {
                            module.member(Some(&named.imported.name()))
                        }
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(_)
                        | ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => module,
                    };
                    self.add_symbol(specifier.local().symbol_id(), origins);
                }
            }
            AstKind::TSImportEqualsDeclaration(import) => {
                if let TSModuleReference::ExternalModuleReference(module) = &import.module_reference
                {
                    let origins = Origins::of_module(&module.expression.value.text());
                    self.add_symbol(import.id.symbol_id(), origins);
                }
            }
            AstKind::VariableDeclarator(declarator) => {
                let value = self.optional_origins(declarator.init.as_ref());
                self.bind(&declarator.id, value);
            }
            AstKind::FormalParameter(parameter) => {
                let value = self.optional_origins(parameter.initializer.as_deref());
                self.bind(&parameter.pattern, value);
                // `constructor(private disk = fs)` also sets `this.disk`.
                if parameter.has_modifier()
                    && let BindingPattern::BindingIdentifier(id) = &parameter.pattern
                {
                    self.add_property(&id.name, value);
                }
            }
            AstKind::AssignmentExpression(assignment) => {
                let value = self.origins(&assignment.right);
                self.assign(&assignment.left, value);
            }
            AstKind::PropertyDefinition(property) => {
                let value = self.optional_origins(property.value.as_ref());
                self.add_key(&property.key, value);
            }
            AstKind::ObjectProperty(property) => {
                let value = self.origins(&property.value);
                self.add_key(&property.key, value);
            }
            // `import("node:fs").then((fs) => ...)`.
            AstKind::CallExpression(call) => {
                let parameter = call
                    .arguments
                    .first()
                    .and_then(callback_parameters)
                    .and_then(|parameters| parameters.items.first());
                if let (Some(object), Some(parameter)) = (then_object(call), parameter) {
                    let value = self.origins(object);
                    self.bind(&parameter.pattern, value);
                }
            }
            _ => {}
        }
    }

    fn add_symbol(&mut self, symbol: SymbolId, origins: Origins) {
        if !origins.is_empty() {
            let known = self.symbols.entry(symbol).or_default();
            self.changed |= !known.contains(origins);
            known.insert(origins);
        }
    }

    fn add_property(&mut self, name: &str, origins: Origins) {
        if origins.is_empty() {
            return;
        }
        if let Some(known) = self.properties.get_mut(name) {
            self.changed |= !known.contains(origins);
            known.insert(origins);
        } else {
            self.properties.insert(name.to_owned(), origins);
            self.changed = true;
        }
    }

    fn add_key(&mut self, key: &PropertyKey<'a>, origins: Origins) {
        if let Some(name) = key.name() {
            self.add_property(&name.text(), origins);
        }
    }

    fn bind(&mut self, pattern: &BindingPattern<'a>, value: Origins) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => self.add_symbol(id.symbol_id(), value),
            BindingPattern::ObjectPattern(object) => {
                for property in &object.properties {
                    let member = self.key_member(value, &property.key);
                    self.bind(&property.value, member);
                }
                if let Some(rest) = &object.rest {
                    self.bind(&rest.argument, value);
                }
            }
            BindingPattern::AssignmentPattern(pattern) => {
                let value = value.with(self.origins(&pattern.right));
                self.bind(&pattern.left, value);
            }
            BindingPattern::ArrayPattern(_) => {}
        }
    }

    fn assign(&mut self, target: &AssignmentTarget<'a>, value: Origins) {
        match target {
            AssignmentTarget::AssignmentTargetIdentifier(id) => self.assign_name(id, value),
            AssignmentTarget::ObjectAssignmentTarget(object) => {
                for property in &object.properties {
                    self.assign_property(property, value);
                }
                if let Some(rest) = &object.rest {
                    self.assign(&rest.target, value);
                }
            }
            target => {
                if let Some(name) = target.as_member_expression().and_then(member_name) {
                    self.add_property(&name, value);
                }
            }
        }
    }

    fn assign_property(&mut self, property: &AssignmentTargetProperty<'a>, object: Origins) {
        match property {
            AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(property) => {
                let value = self
                    .property(object, Some(&property.binding.name))
                    .with(self.optional_origins(property.init.as_ref()));
                self.assign_name(&property.binding, value);
            }
            AssignmentTargetProperty::AssignmentTargetPropertyProperty(property) => {
                let value = self.key_member(object, &property.name);
                match &property.binding {
                    AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(target) => {
                        let value = value.with(self.origins(&target.init));
                        self.assign(&target.binding, value);
                    }
                    binding => {
                        if let Some(target) = binding.as_assignment_target() {
                            self.assign(target, value);
                        }
                    }
                }
            }
        }
    }

    fn assign_name(&mut self, id: &IdentifierReference<'a>, value: Origins) {
        if let Some(symbol) = self.symbol(id) {
            self.add_symbol(symbol, value);
        }
    }

    fn symbol(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        let reference = id.reference_id.get()?;
        self.semantic.scoping().get_reference(reference).symbol_id()
    }

    fn is_import(&self, symbol: SymbolId) -> bool {
        self.semantic.scoping().symbol_flags(symbol).is_import()
    }

    fn optional_origins(&self, expression: Option<&Expression<'_>>) -> Origins {
        expression.map_or_else(Origins::empty, |expression| self.origins(expression))
    }

    /// The origins of the value of an expression. A promise has the origins
    /// of its result.
    fn origins(&self, expression: &Expression<'_>) -> Origins {
        match expression.get_inner_expression() {
            Expression::Identifier(id) => self.name(id),
            Expression::AwaitExpression(awaited) => self.origins(&awaited.argument),
            Expression::ImportExpression(import) => module_origins(&import.source),
            Expression::CallExpression(call) => self.call_result(call),
            Expression::AssignmentExpression(assignment) => self.origins(&assignment.right),
            Expression::SequenceExpression(sequence) => {
                self.optional_origins(sequence.expressions.last())
            }
            Expression::ConditionalExpression(condition) => self
                .origins(&condition.consequent)
                .with(self.origins(&condition.alternate)),
            Expression::LogicalExpression(logical) => self
                .origins(&logical.left)
                .with(self.origins(&logical.right)),
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::CallExpression(call) => self.call_result(call),
                ChainElement::TSNonNullExpression(inner) => self.origins(&inner.expression),
                element => element
                    .as_member_expression()
                    .map_or_else(Origins::empty, |member| self.member(member)),
            },
            expression => expression
                .as_member_expression()
                .map_or_else(Origins::empty, |member| self.member(member)),
        }
    }

    fn name(&self, id: &IdentifierReference<'_>) -> Origins {
        let Some(symbol) = self.symbol(id) else {
            return Origins::of_global(&id.name);
        };
        match self.symbols.get(&symbol) {
            Some(&origins) => origins,
            None if self.is_import(symbol) => Origins::empty(),
            None => Origins::of_injected(&id.name),
        }
    }

    fn member(&self, member: &MemberExpression<'_>) -> Origins {
        self.property(
            self.origins(member.object()),
            member_name(member).as_deref(),
        )
    }

    fn key_member(&self, object: Origins, key: &PropertyKey<'_>) -> Origins {
        let name = key.name();
        self.property(object, name.as_ref().map(JsText::text).as_deref())
    }

    /// The origins of the property `name` of an object with the origins
    /// `object`. For an object of an unknown origin, the name decides.
    fn property(&self, object: Origins, name: Option<&str>) -> Origins {
        let member = object.member(name);
        let Some(name) = name.filter(|_| member.is_empty()) else {
            return member;
        };
        if let Some(&origins) = self.properties.get(name) {
            origins
        } else if DISTINCT_SINK_MEMBERS.contains(&name) {
            Origins::SINK
        } else {
            Origins::of_injected(name)
        }
    }

    /// The origins of the result of a call that gives a module or a function.
    fn call_result(&self, call: &CallExpression<'_>) -> Origins {
        let first = call.arguments.first().and_then(Argument::as_expression);
        match callee_name(call).as_deref() {
            Some("require" | "getBuiltinModule") => {
                return first.map_or_else(Origins::empty, module_origins);
            }
            Some("promisify") => return self.optional_origins(first),
            Some("bind") => {
                let function = self.origins(&call.callee);
                // `open.bind(null, path, "w")` hides the flags from the call.
                let binds_arguments = call.arguments.len() > 1 || first.is_none();
                return if function.contains(Origins::FS_OPEN) && binds_arguments {
                    function.with(Origins::SINK)
                } else {
                    function
                };
            }
            Some("then") => {
                // `import("node:fs").then((module) => module.default)`.
                let Some(Expression::ArrowFunctionExpression(callback)) = first else {
                    return Origins::empty();
                };
                return self.optional_origins(callback.get_expression());
            }
            _ => {}
        }
        let callee = self.origins(&call.callee);
        // `$({ cwd })` and `execa({ cwd })` give a function with options.
        if callee.contains(Origins::SINK) && matches!(first, Some(Expression::ObjectExpression(_)))
        {
            Origins::SINK
        } else if callee.contains(Origins::BUN_FILE) {
            Origins::BUN_FILE_HANDLE
        } else {
            Origins::empty()
        }
    }

    /// Whether a call gets a sink function as an argument, such as
    /// `paths.forEach(fs.unlinkSync)`. `promisify(exec)` only wraps the
    /// function, and the call of its result counts.
    fn passes_sink(&self, call: &CallExpression<'_>) -> bool {
        callee_name(call).as_deref() != Some("promisify")
            && call
                .arguments
                .iter()
                .filter_map(Argument::as_expression)
                .any(|argument| self.origins(argument).contains(Origins::SINK))
    }

    /// Whether a template tag is `$` from an unknown source: a global of
    /// `zx/globals`, a parameter or a property. A `$` that another module
    /// exports does not count.
    fn is_shell_tag(&self, tag: &Expression<'_>) -> bool {
        match tag.get_inner_expression() {
            Expression::Identifier(id) => {
                id.name == SHELL_TAG && self.symbol(id).is_none_or(|symbol| !self.is_import(symbol))
            }
            tag => tag
                .as_member_expression()
                .and_then(member_name)
                .is_some_and(|name| name == SHELL_TAG),
        }
    }
}

/// The property name of a member expression, or `None` for a computed name.
fn member_name<'b>(member: &'b MemberExpression<'_>) -> Option<std::borrow::Cow<'b, str>> {
    match member {
        MemberExpression::PrivateFieldExpression(field) => Some(field.field.name.as_str().into()),
        member => member.static_property_name().map(JsText::text),
    }
}

/// The last name of the callee: `require` or `util.promisify`.
fn callee_name<'b>(call: &'b CallExpression<'_>) -> Option<std::borrow::Cow<'b, str>> {
    match call.callee.get_inner_expression() {
        Expression::Identifier(id) => Some(id.name.as_str().into()),
        callee => callee.as_member_expression().and_then(member_name),
    }
}

/// The object of a `promise.then(...)` call.
fn then_object<'b, 'a>(call: &'b CallExpression<'a>) -> Option<&'b Expression<'a>> {
    let member = call.callee.as_member_expression()?;
    (member_name(member)? == "then").then(|| member.object())
}

fn callback_parameters<'b, 'a>(argument: &'b Argument<'a>) -> Option<&'b FormalParameters<'a>> {
    match argument {
        Argument::ArrowFunctionExpression(function) => Some(&function.params),
        Argument::FunctionExpression(function) => Some(&function.params),
        _ => None,
    }
}

/// The module that a static import source names.
fn module_origins(source: &Expression<'_>) -> Origins {
    static_text(source).map_or_else(Origins::empty, |source| Origins::of_module(&source))
}

fn static_text<'b>(expression: &'b Expression<'_>) -> Option<std::borrow::Cow<'b, str>> {
    match expression.get_inner_expression() {
        Expression::StringLiteral(literal) => Some(literal.value.text()),
        Expression::TemplateLiteral(template) => template.single_quasi().map(JsText::text),
        _ => None,
    }
}

/// Whether the arguments of an `open` call can open the file for a write.
/// Flags that the module does not show as read-only can. A spread argument
/// can hold the flags.
fn opens_for_write(arguments: &[Argument<'_>]) -> bool {
    if arguments
        .iter()
        .take(2)
        .any(|argument| matches!(argument, Argument::SpreadElement(_)))
    {
        return true;
    }
    match arguments.get(1) {
        None | Some(Argument::ArrowFunctionExpression(_) | Argument::FunctionExpression(_)) => {
            false
        }
        Some(flags) => !flags
            .as_expression()
            .and_then(static_text)
            .is_some_and(|flags| READ_FLAGS.contains(&&*flags)),
    }
}

#[cfg(test)]
#[path = "side_effect_calls_tests.rs"]
mod tests;
