//! Literal commands of process-spawning calls, for the `unlisted-binaries`
//! detector.
//!
//! Calls can reach a known process API through an import, a `require()`
//! binding, a direct forwarder, or the `Bun` global. A binding
//! that a nested scope shadows is not a process API.

use oxc_ast::ast::*;

use crate::js_text::JsText;
use fallow_types::extract::CommandInvocation;

use super::is_child_process_source;
use crate::ImportedName;
use crate::visitor::ModuleInfoExtractor;

/// The kind of process API that a local binding names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CommandApi {
    /// The first argument names a program (`spawn`, `execFile`, `execa`).
    Program,
    /// The first argument is shell text (`exec`, `execSync`, `execaCommand`).
    Shell,
    /// A template tag that runs shell-like text (`$` of `zx`, `execa`, `bun`).
    Template,
    /// The `Bun.spawn` form, which takes an argument array.
    BunSpawn,
    /// A `child_process` namespace whose members are process APIs.
    ChildProcessNamespace,
}

/// The packages with a CLI of the same name that runs a script file.
const SCRIPT_RUNNER_PACKAGES: &[&str] = &["tsx", "ts-node", "jiti", "esno", "vite-node"];

/// The global that exposes the Bun process APIs.
const BUN_GLOBAL: &str = "Bun";

/// Whether `source` is Node's built-in `process` module specifier.
fn is_node_process_source(source: &str) -> bool {
    matches!(source, "node:process" | "process")
}

/// Whether `import` binds the real Node `process` module (`import process`,
/// `import * as process`, or `import { default as process }`).
fn is_node_process_import(import: &crate::ImportInfo) -> bool {
    !import.is_type_only
        && is_node_process_source(&import.source)
        && matches!(
            import.imported_name(),
            ImportedName::Default | ImportedName::Namespace | ImportedName::Named("default")
        )
}

/// The process API that the export `name` of the module `source` is.
fn command_api_export(source: &str, name: &str) -> Option<CommandApi> {
    if is_child_process_source(source) {
        return child_process_member(name);
    }
    match (source, name) {
        ("execa", "execa" | "execaSync") => Some(CommandApi::Program),
        ("execa", "execaCommand" | "execaCommandSync") => Some(CommandApi::Shell),
        ("execa" | "zx" | "bun", "$") => Some(CommandApi::Template),
        _ => None,
    }
}

/// The process API that a member of the `child_process` namespace is.
fn child_process_member(name: &str) -> Option<CommandApi> {
    match name {
        "spawn" | "spawnSync" | "execFile" | "execFileSync" => Some(CommandApi::Program),
        "exec" | "execSync" => Some(CommandApi::Shell),
        _ => None,
    }
}

/// The static text of a string literal or of a template without
/// expressions, and the start offset of the literal.
fn static_string(expr: &Expression<'_>) -> Option<(String, u32)> {
    match expr {
        Expression::StringLiteral(lit) => Some((lit.value.text().to_string(), lit.span.start)),
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => {
            template_head(tpl).map(|head| (head, tpl.span.start))
        }
        Expression::ParenthesizedExpression(paren) => static_string(&paren.expression),
        Expression::TSAsExpression(ts_as) => static_string(&ts_as.expression),
        Expression::TSSatisfiesExpression(sat) => static_string(&sat.expression),
        Expression::TSNonNullExpression(nn) => static_string(&nn.expression),
        _ => None,
    }
}

/// The static text of a template up to its first expression.
fn template_head(tpl: &TemplateLiteral<'_>) -> Option<String> {
    let quasi = tpl.quasis.first()?;
    let text = quasi.value.cooked.map_or_else(
        || quasi.value.raw.as_str().to_string(),
        |cooked| cooked.text().to_string(),
    );
    Some(text)
}

/// The complete words of a text before a placeholder: `tsx src/${x}` gives
/// `tsx `. `None` when the placeholder is a part of the first word.
fn complete_words(mut head: String) -> Option<String> {
    let end = head.trim_end_matches(|c: char| !c.is_whitespace()).len();
    head.truncate(end);
    (!head.trim().is_empty()).then_some(head)
}

impl ModuleInfoExtractor {
    /// The process API that a callee or a template tag names.
    pub(super) fn command_api_of(&self, callee: &Expression<'_>) -> Option<CommandApi> {
        match callee {
            Expression::Identifier(ident) => self.bound_command_api(ident.name.as_str()),
            Expression::StaticMemberExpression(member) => {
                let Expression::Identifier(object) = &member.object else {
                    return None;
                };
                let property = member.property.name.as_str();
                if object.name == BUN_GLOBAL
                    && !self.nested_scope_shadows(BUN_GLOBAL)
                    && !self.has_imported_local(BUN_GLOBAL)
                {
                    return match property {
                        "spawn" | "spawnSync" => Some(CommandApi::BunSpawn),
                        "$" => Some(CommandApi::Template),
                        _ => None,
                    };
                }
                match self.bound_command_api(object.name.as_str())? {
                    CommandApi::ChildProcessNamespace => child_process_member(property),
                    _ => None,
                }
            }
            Expression::ParenthesizedExpression(paren) => self.command_api_of(&paren.expression),
            _ => None,
        }
    }

    /// The process API that the module-scope binding `name` names: an import
    /// or a `require()` of a process module that no nested scope shadows.
    fn bound_command_api(&self, name: &str) -> Option<CommandApi> {
        if !self.node_runtime_cache.has_command_api || self.nested_scope_shadows(name) {
            return None;
        }
        let imported = self.imports_for_local(name).find_map(|import| {
            if import.is_type_only {
                return None;
            }
            match import.imported_name() {
                ImportedName::Named(imported) => command_api_export(&import.source, imported),
                ImportedName::Default | ImportedName::Namespace => {
                    is_child_process_source(&import.source)
                        .then_some(CommandApi::ChildProcessNamespace)
                }
                ImportedName::SideEffect => None,
            }
        });
        imported.or_else(|| {
            self.require_calls.iter().find_map(|require| {
                if require.local_name.as_deref() == Some(name) {
                    return is_child_process_source(&require.source)
                        .then_some(CommandApi::ChildProcessNamespace);
                }
                require
                    .destructured_names
                    .iter()
                    .any(|destructured| destructured == name)
                    .then(|| command_api_export(&require.source, name))
                    .flatten()
            })
        })
    }

    /// A module-level const can forward a program and argument array unchanged.
    /// Only accept a direct call with the same two parameters in the same order.
    pub(in crate::visitor) fn record_program_forwarder(
        &mut self,
        decl: &VariableDeclaration<'_>,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        let Expression::ArrowFunctionExpression(arrow) = init else {
            return;
        };
        if !self.is_module_scope()
            || self.local_namespace_depth > 0
            || self.ambient_module_depth > 0
            || decl.kind != VariableDeclarationKind::Const
            || arrow.params.rest.is_some()
        {
            return;
        }
        let BindingPattern::BindingIdentifier(binding) = &declarator.id else {
            return;
        };
        let Some(Expression::CallExpression(call)) = arrow.body.as_expression() else {
            return;
        };
        let Expression::Identifier(callee) = &call.callee else {
            return;
        };
        if arrow.params.items.len() != 2 || call.arguments.len() != 2 {
            return;
        }
        for (param, arg) in arrow.params.items.iter().zip(&call.arguments) {
            let (BindingPattern::BindingIdentifier(id), Argument::Identifier(value)) =
                (&param.pattern, arg)
            else {
                return;
            };
            if id.name != value.name || id.name == callee.name || param.initializer.is_some() {
                return;
            }
        }
        self.sync_node_runtime_binding_cache();
        if self.bound_command_api(callee.name.as_str()) == Some(CommandApi::Program) {
            self.node_runtime_cache
                .program_forwarders
                .push(binding.name.to_string());
        }
    }

    fn is_unshadowed_node_process(&self) -> bool {
        if self.module_value_names.contains("process")
            || self.local_binding_shadows("process")
            || self.shadowed_reads.module_vars.contains("process")
        {
            return false;
        }
        !self.has_imported_local("process")
            || self
                .imports_for_local("process")
                .filter(|import| !import.is_type_only)
                .all(is_node_process_import)
    }

    fn program_name(&self, expr: &Expression<'_>) -> Option<(String, u32)> {
        if let Expression::StaticMemberExpression(member) = expr
            && member.property.name == "execPath"
            && matches!(&member.object, Expression::Identifier(id) if id.name == "process")
            && self.is_unshadowed_node_process()
        {
            return Some(("node".to_string(), member.span.start));
        }
        static_string(expr)
    }

    /// The runner command of a Node call whose first argument is the resolved
    /// CLI file of a script runner:
    /// `spawn(process.execPath, [require.resolve("tsx/cli"), "worker.ts"])`
    /// starts the same program as `spawn("tsx", ["worker.ts"])`.
    fn resolved_runner_invocation(
        &self,
        program: &str,
        args: Option<&Expression<'_>>,
        span_start: u32,
    ) -> Option<CommandInvocation> {
        if program != "node" {
            return None;
        }
        let (cli, rest) = unwrap_array_expression(args?)?.elements.split_first()?;
        let specifier = self.required_file_specifier(cli.as_expression()?)?;
        let package = specifier.split('/').next()?;
        SCRIPT_RUNNER_PACKAGES
            .contains(&package)
            .then(|| CommandInvocation {
                command: package.to_string(),
                args: static_string_prefix(rest),
                shell: false,
                span_start,
            })
    }

    /// Record the literal command of a process-spawning call.
    pub(super) fn try_record_command_call(&mut self, expr: &CallExpression<'_>) {
        let Some(first) = expr.arguments.first().and_then(Argument::as_expression) else {
            return;
        };
        let Some(api) = self.command_api_of(&expr.callee).or_else(|| {
            if let Expression::Identifier(id) = &expr.callee
                && self
                    .node_runtime_cache
                    .program_forwarders
                    .iter()
                    .any(|name| name == id.name.as_str())
                && !self.local_binding_shadows(id.name.as_str())
            {
                return Some(CommandApi::Program);
            }
            None
        }) else {
            return;
        };
        let invocation = match api {
            // `$("cmd", args)` of execa runs a program like `execa("cmd", args)`.
            CommandApi::Program | CommandApi::Template => {
                let second = expr.arguments.get(1).and_then(Argument::as_expression);
                self.program_name(first).map(|(command, span_start)| {
                    self.resolved_runner_invocation(&command, second, span_start)
                        .unwrap_or_else(|| program_invocation(command, second, span_start))
                })
            }
            CommandApi::Shell => {
                static_string(first).map(|(command, span_start)| CommandInvocation {
                    command,
                    args: Vec::new(),
                    shell: true,
                    span_start,
                })
            }
            CommandApi::BunSpawn => bun_spawn_program(first),
            CommandApi::ChildProcessNamespace => None,
        };
        if let Some(invocation) = invocation.filter(|i| !i.command.trim().is_empty()) {
            self.command_invocations.push(invocation);
        }
    }

    /// Record the static head of a process template (`` $`cmd ${arg}` ``).
    pub(in crate::visitor) fn try_record_command_template(
        &mut self,
        expr: &TaggedTemplateExpression<'_>,
    ) {
        self.sync_node_runtime_binding_cache();
        let tag_api = match &expr.tag {
            // `$({ cwd })`cmd`` configures the tag before the template runs.
            Expression::CallExpression(call) => self.command_api_of(&call.callee),
            tag => self.command_api_of(tag),
        };
        if !matches!(tag_api, Some(CommandApi::Template | CommandApi::Program)) {
            return;
        }
        let Some(head) = template_head(&expr.quasi) else {
            return;
        };
        // `` $`tool${suffix}` `` builds the program name at runtime, and
        // `` $`tsx src/${x}` `` / `` $`node scripts/build${sfx}.js` `` end
        // mid-word on an interpolated argument. Drop any trailing partial word
        // before the first interpolation so only complete tokens are recorded.
        let head = if expr.quasi.expressions.is_empty() {
            Some(head).filter(|head| !head.trim().is_empty())
        } else {
            complete_words(head)
        };
        let Some(head) = head else {
            return;
        };
        self.command_invocations.push(CommandInvocation {
            command: head,
            args: Vec::new(),
            shell: true,
            span_start: expr.quasi.span.start,
        });
    }
}

/// Unwrap parenthesized and TypeScript type-assertion wrappers around an array
/// expression (`['scripts/build.js'] as const`).
fn unwrap_array_expression<'a>(expr: &'a Expression<'a>) -> Option<&'a ArrayExpression<'a>> {
    match expr {
        Expression::ArrayExpression(array) => Some(array),
        Expression::ParenthesizedExpression(paren) => unwrap_array_expression(&paren.expression),
        Expression::TSAsExpression(ts_as) => unwrap_array_expression(&ts_as.expression),
        Expression::TSSatisfiesExpression(sat) => unwrap_array_expression(&sat.expression),
        _ => None,
    }
}

/// Collect leading static string literal elements from `elements`, stopping
/// before the first spread or non-static expression so downstream flag parsing
/// cannot associate a later argument with an earlier flag.
fn static_string_prefix(elements: &[ArrayExpressionElement<'_>]) -> Vec<String> {
    let mut out = Vec::new();
    for element in elements {
        let Some(expr) = element.as_expression() else {
            break;
        };
        let Some((value, _)) = static_string(expr) else {
            break;
        };
        out.push(value);
    }
    out
}

/// A program call. A program name with whitespace runs through a shell
/// (`spawn("git status", { shell: true })`), so the shell parser reads it.
fn program_invocation(
    command: String,
    args_expr: Option<&Expression<'_>>,
    span_start: u32,
) -> CommandInvocation {
    let shell = command.trim().contains(char::is_whitespace);
    let args = if shell {
        Vec::new()
    } else {
        args_expr
            .and_then(unwrap_array_expression)
            .map_or_default(|array| static_string_prefix(&array.elements))
    };
    CommandInvocation {
        command,
        args,
        shell,
        span_start,
    }
}

/// The program of `Bun.spawn(["cmd", ...])` or `Bun.spawn({ cmd: ["cmd"] })`.
fn bun_spawn_program(first: &Expression<'_>) -> Option<CommandInvocation> {
    let array = match first {
        Expression::ArrayExpression(array) => array,
        Expression::ObjectExpression(object) => object.properties.iter().find_map(|prop| {
            let ObjectPropertyKind::ObjectProperty(prop) = prop else {
                return None;
            };
            if prop.key.static_name().is_none_or(|name| name != "cmd") {
                return None;
            }
            unwrap_array_expression(&prop.value)
        })?,
        _ => unwrap_array_expression(first)?,
    };
    let element = array.elements.first()?.as_expression()?;
    let (command, span_start) = static_string(element)?;
    let args = if array.elements.len() > 1 {
        static_string_prefix(&array.elements[1..])
    } else {
        Vec::new()
    };
    Some(CommandInvocation {
        command,
        args,
        shell: false,
        span_start,
    })
}
