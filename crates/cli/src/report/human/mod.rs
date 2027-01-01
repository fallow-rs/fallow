fallow_types::flag_set! {
    /// Display settings for human reports.
    pub(in crate::report) struct HumanFlags {
        QUIET,
        SHOW_EXPLAIN_TIP,
        EXPLAIN,
        SKIP_SCORE_AND_TREND,
        /// Whether `--css` was requested. Drives the empty-CSS explanatory note when
        /// no stylesheet was import-reachable; defaults `false` for non-css callers.
        CSS_REQUESTED,
        /// Whether a gate of this run fails it. Picks the mark of the final
        /// status line.
        RUN_FAILS,
    }
}

pub(super) mod check;
mod cross_ref;
pub(super) mod duplication;
mod duplication_range_markers;
pub(super) mod health;
mod health_crap_notes;
mod health_custom_properties;
mod health_hotspots;
mod health_large_functions;
mod health_mocked_seams;
mod health_runtime;
mod health_shallow;
mod health_status;
mod health_targets;
mod health_threshold_overrides;
mod health_type_coupling;
mod perf;
pub(super) mod traces;
pub(super) mod walkthrough;

pub(super) use check::*;
pub(super) use cross_ref::*;
pub(super) use duplication::*;
pub(super) use health::*;
pub(super) use perf::*;
pub(super) use traces::*;

use std::borrow::Cow;
use std::io::IsTerminal;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use crate::report::colorize::Colorize;
use fallow_types::finding_meta::finding_meta_by_code;
use fallow_types::suppress::{Rule, finding_kind_to_kebab};
use rustc_hash::FxHashSet;

use super::{Level, format_display_path, plural, relative_path, split_dir_filename};

/// Maximum items shown per flat section (unused files, deps, etc.).
const MAX_FLAT_ITEMS: usize = 10;

/// Format a path with dimmed directory and bold filename.
pub fn format_path(path_str: &str) -> String {
    let (dir, filename) = split_dir_filename(path_str);
    format!("{}{}", dir.dimmed(), filename.bold())
}

/// Format a number with thousands separators (e.g., 5433 → "5,433").
fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut result = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(c);
    }
    result
}

fn print_explain_tip_if_tty(has_findings: bool, quiet: bool) {
    if has_findings
        && !quiet
        && std::io::stdout().is_terminal()
        && !crate::report::sink::is_redirected()
    {
        crate::report::sink::stdoutln!(
            "{}\n",
            "Tip: run `fallow explain <rule-code>`, for example `fallow explain unused-file`."
                .dimmed()
        );
    }
}

/// The final status line of a run that has findings.
///
/// The mark follows the gate result. A run that fails shows the red failure
/// mark. A run that passes, because all of its findings are at rule severity
/// `warn`, shows the yellow warning mark.
pub fn findings_status_line(text: &str, run_fails: bool) -> String {
    if run_fails {
        format!("\u{2717} {text}").red().bold().to_string()
    } else {
        format!("\u{26a0} {text}").yellow().bold().to_string()
    }
}

/// The hint under the final status line of a dead-code report that has
/// findings and does not fail on them.
const WARN_ONLY_HINT: &str =
    "By default, warnings do not change the exit code. Set a rule to `error` to fail on it.";

/// A dead-code section can pass while the audit fails on counted warnings.
/// Describe the default behavior so the hint also applies inside an audit.
pub fn print_warn_only_hint(run_fails: bool) {
    if !run_fails {
        errln!("  {}", WARN_ONLY_HINT.dimmed());
    }
}

/// Print the final status line of a dead-code report that has findings, and
/// then the hint of [`print_warn_only_hint`].
pub fn print_check_status_line(text: &str, run_fails: bool) {
    errln!("{}", findings_status_line(text, run_fails));
    print_warn_only_hint(run_fails);
}

/// Build a colored section header with bullet, title, and count.
pub fn build_section_header(title: &str, count: usize, level: Level) -> String {
    let label = format!("{title} ({count})");
    match level {
        Level::Warn => format!("{} {}", "\u{25cf}".yellow(), label.yellow().bold()),
        Level::Info => format!("{} {}", "\u{25cf}".cyan(), label.cyan().bold()),
        Level::Error => format!("{} {}", "\u{25cf}".red(), label.red().bold()),
    }
}

/// The title in a line that [`build_section_header`] made, with or without color.
fn section_header_title(line: &str) -> Option<&str> {
    let (_, label) = line.split_once('\u{25cf}')?;
    let (title, _) = label.split_once(" (")?;
    let title = title
        .rsplit_once('\u{1b}')
        .and_then(|(_, styled)| styled.split_once('m'))
        .map_or(title, |(_, text)| text);
    Some(title.trim_start())
}

/// Section footer: description + docs URL (with anchor to specific section).
fn section_footer_text(title: &str) -> Option<(&'static str, &'static str)> {
    section_dead_code_footer_text(title)
        .or_else(|| section_dependency_footer_text(title))
        .or_else(|| section_framework_footer_text(title))
        .or_else(|| section_component_footer_text(title))
}

fn section_dead_code_footer_text(title: &str) -> Option<(&'static str, &'static str)> {
    match title {
        "Unused files" => Some((
            "Files not reachable from any entry point",
            "https://fallow.tools/docs/rules/unused-file/",
        )),
        "Unused exports" => Some((
            "Exported symbols with no known consumers",
            "https://fallow.tools/docs/rules/unused-export/",
        )),
        "Unused type exports" => Some((
            "Type exports with no known consumers",
            "https://fallow.tools/docs/rules/unused-type/",
        )),
        "Private type leaks" => Some((
            "Exported signatures that reference same-file private types",
            "https://fallow.tools/docs/rules/private-type-leak/",
        )),
        "Deprecated exports in use" => Some((
            "Exports marked @deprecated that still have consumers",
            "https://fallow.tools/docs/rules/deprecated-export-in-use/",
        )),
        "Unused dependencies" => Some((
            "Listed in dependencies but never imported",
            "https://fallow.tools/docs/rules/unused-dependency/",
        )),
        "Unused devDependencies" => Some((
            "Listed in devDependencies but never imported or referenced",
            "https://fallow.tools/docs/rules/unused-dev-dependency/",
        )),
        "Unused optionalDependencies" => Some((
            "Listed in optionalDependencies but never imported",
            "https://fallow.tools/docs/rules/unused-optional-dependency/",
        )),
        "Unused enum members" => Some((
            "Enum members never referenced outside their declaration",
            "https://fallow.tools/docs/rules/unused-enum-member/",
        )),
        "Unused class members" => Some((
            "Class methods or properties that no code uses, also not through `this`",
            "https://fallow.tools/docs/rules/unused-class-member/",
        )),
        "Unused namespace members" => Some((
            "Namespace members that no code reads",
            "https://fallow.tools/docs/rules/unused-namespace-member/",
        )),
        "Unused protected class members" => Some((
            "Protected class members that neither the class nor a subclass reads",
            "https://fallow.tools/docs/rules/unused-protected-class-member/",
        )),
        "Unused frozen object members" => Some((
            "Static keys of internal Object.freeze literal maps that no code reads",
            "https://fallow.tools/docs/rules/unused-frozen-object-member/",
        )),
        "Namespace escapes" => Some((
            "Namespace imports used as a whole value, so fallow does not check the exports of the target",
            "https://fallow.tools/docs/rules/namespace-escape/",
        )),
        "Test-only exports" => Some((
            "Exports that only test, story, fixture or other test-side files use",
            "https://fallow.tools/docs/rules/test-only-export/",
        )),
        "Test-only files" => Some((
            "Non-test source files reachable only from test-side files",
            "https://fallow.tools/docs/rules/test-only-file/",
        )),
        "Unconsumed workspace exports" => Some((
            "Concrete package.json#exports subpaths of private workspaces that no other workspace imports",
            "https://fallow.tools/docs/rules/unconsumed-workspace-export/",
        )),
        "Unused package imports" => Some((
            "Unused #... keys in package.json#imports",
            "https://fallow.tools/docs/rules/unused-package-import/",
        )),
        "Missing package targets" => Some((
            "Missing local target files referenced by package.json#imports or package.json#exports",
            "https://fallow.tools/docs/rules/missing-package-target/",
        )),
        "Low-signal tests" => Some((
            "Tests with weak or noisy verification signal",
            "https://fallow.tools/docs/rules/low-signal-test/",
        )),
        "Writes outside a transaction" => Some((
            "A database write in a transaction callback that uses the outer client, so a rollback does not undo it",
            "https://fallow.tools/docs/rules/write-outside-transaction/",
        )),
        "Missing unique constraints" => Some((
            "Creates that check for an existing row, while no unique constraint covers the checked fields",
            "https://fallow.tools/docs/rules/missing-unique-constraint/",
        )),
        "Unused store members" => Some((
            "Store state or actions never accessed by any consumer",
            "https://fallow.tools/docs/rules/unused-store-member/",
        )),
        "Unresolved imports" => Some((
            "Import paths that could not be resolved, check for missing packages or broken paths. Framework-specific imports may need a plugin: https://fallow.tools/docs/frameworks/built-in/",
            "https://fallow.tools/docs/rules/unresolved-import/",
        )),
        _ => None,
    }
}

fn section_dependency_footer_text(title: &str) -> Option<(&'static str, &'static str)> {
    match title {
        "Unlisted dependencies" => Some((
            "Packages imported in code but missing from package.json",
            "https://fallow.tools/docs/rules/unlisted-dependency/",
        )),
        "Unlisted binaries" => Some((
            "Binaries that scripts or process calls run, but that no installed package provides. Install the package, or add the name to ignoreBinaries when the system provides it",
            "https://fallow.tools/docs/rules/unlisted-binary/",
        )),
        "Duplicate exports" => Some((
            "Same export name defined in multiple files; barrel re-exports may resolve ambiguously",
            "https://fallow.tools/docs/rules/duplicate-export/",
        )),
        "Circular dependencies" => Some((
            "Import cycles that can cause initialization failures and prevent tree-shaking",
            "https://fallow.tools/docs/rules/circular-dependency/",
        )),
        "Package cycles" => Some((
            "Workspace packages that import each other in a loop and cannot be built in dependency order",
            "https://fallow.tools/docs/rules/package-cycle/",
        )),
        "Boundary violations" => Some((
            "Imports that cross defined architecture zone boundaries",
            "https://fallow.tools/docs/rules/boundary-violation/",
        )),
        "Stale suppressions" => Some((
            "Suppression comments or JSDoc tags that no longer match any finding",
            "https://fallow.tools/docs/rules/stale-suppression/",
        )),
        "Missing suppression reasons" => Some((
            "Suppression comments or JSDoc tags that omit the required `-- <reason>` explanation",
            "https://fallow.tools/docs/rules/missing-suppression-reason/",
        )),
        "Unused catalog entries" => Some((
            "pnpm-workspace.yaml catalog entries not referenced by any workspace package via the `catalog:` protocol",
            "https://fallow.tools/docs/rules/unused-catalog-entry/",
        )),
        "Unresolved catalog references" => Some((
            "`catalog:` / `catalog:<name>` references in package.json or pnpm overrides whose catalog does not declare the package (pnpm install will error)",
            "https://fallow.tools/docs/rules/unresolved-catalog-reference/",
        )),
        "Unused dependency overrides" => Some((
            "package-manager override entries whose target package is not declared by any workspace package or resolved in the lockfile",
            "https://fallow.tools/docs/rules/unused-dependency-override/",
        )),
        "Misconfigured dependency overrides" => Some((
            "package-manager override entries with an unparsable key or empty value",
            "https://fallow.tools/docs/rules/misconfigured-dependency-override/",
        )),
        t if t.starts_with("Type-only") => Some((
            "Dependencies only used for type imports; consider moving to devDependencies",
            "https://fallow.tools/docs/rules/type-only-dependency/",
        )),
        t if t.starts_with("Test-only production dependencies") => Some((
            "Production dependencies that only test files import; consider moving to devDependencies",
            "https://fallow.tools/docs/rules/test-only-dependency/",
        )),
        t if t.starts_with("Dev dependencies used in production") => Some((
            "A runtime entry point imports these devDependencies; for a tool script, use a support entry",
            "https://fallow.tools/docs/rules/dev-dependency-in-production/",
        )),
        _ => None,
    }
}

fn section_framework_footer_text(title: &str) -> Option<(&'static str, &'static str)> {
    match title {
        "Invalid client exports" => Some((
            "Server-only or route-config exports in a \"use client\" file (Next.js rejects this at build time)",
            "https://fallow.tools/docs/rules/invalid-client-export/",
        )),
        "Mixed client/server barrels" => Some((
            "Barrel re-exports both a \"use client\" module and a server-only module (one import drags the other's directive across the boundary)",
            "https://fallow.tools/docs/rules/mixed-client-server-barrel/",
        )),
        "Misplaced directives" => Some((
            "A \"use client\" / \"use server\" directive sits below an import, so the RSC bundler ignores it (move it above every import)",
            "https://fallow.tools/docs/rules/misplaced-directive/",
        )),
        "Unprovided injects" => Some((
            "A Vue inject / Svelte getContext whose key is provided nowhere in the project, so at runtime it returns undefined",
            "https://fallow.tools/docs/rules/unprovided-inject/",
        )),
        _ => None,
    }
}

fn section_component_footer_text(title: &str) -> Option<(&'static str, &'static str)> {
    match title {
        "Unrendered components" => Some((
            "A Vue / Svelte component reachable through a barrel but rendered nowhere in the project (render it somewhere or remove it)",
            "https://fallow.tools/docs/rules/unrendered-component/",
        )),
        "Unused return keys" => Some((
            "Check each value for side effects before you remove its key",
            "https://fallow.tools/docs/rules/unused-return-key/",
        )),
        "Unused argument keys" => Some((
            "The called function never reads these keys; check each value for side effects before you remove a key",
            "https://fallow.tools/docs/rules/unused-argument-key/",
        )),
        "Absent component slots" => Some((
            "A named Vue slot that no inspected reachable caller fills (keep the fallback content when you remove the slot); opt-in, off by default",
            "https://fallow.tools/docs/rules/absent-component-slot/",
        )),
        "Absent component listeners" => Some((
            "A Vue component emits this event, but no inspected reachable caller listens to it (first check whether a caller misses a handler); opt-in, off by default",
            "https://fallow.tools/docs/rules/absent-component-listener/",
        )),
        "Constant parameters" => Some((
            "Each visible call passes this parameter in one way; review the parameter and its callers manually",
            "https://fallow.tools/docs/rules/constant-parameter/",
        )),
        "Absent optional component props" => Some((
            "Known reachable callers omit this used optional prop; review defaults and API intent manually",
            "https://fallow.tools/docs/rules/absent-component-prop/",
        )),
        "Unused component props" => Some((
            "A Vue, Svelte, or React component prop referenced nowhere inside its own component (remove it or use it)",
            "https://fallow.tools/docs/rules/unused-component-prop/",
        )),
        "Prop drilling" => Some((
            "A React/Preact prop forwarded unused through two or more intermediate components before a component consumes it (colocate the consumer or lift it to a context); opt-in, off by default",
            "https://fallow.tools/docs/rules/prop-drilling/",
        )),
        "Thin wrappers" => Some((
            "A React/Preact component whose whole body forwards props to a single child (return <Child {...props}/>); inline it at call sites or delete it; opt-in, off by default",
            "https://fallow.tools/docs/rules/thin-wrapper/",
        )),
        "Duplicate prop shapes" => Some((
            "Three or more React/Preact components across two or more files declaring an identical prop-name set (after stripping common DOM props); extract a shared Props type or base component; opt-in, off by default",
            "https://fallow.tools/docs/rules/duplicate-prop-shape/",
        )),
        "Unused component emits" => Some((
            "A Vue <script setup> defineEmits event emitted nowhere inside its own component (remove it or emit it)",
            "https://fallow.tools/docs/rules/unused-component-emit/",
        )),
        "Unused component inputs" => Some((
            "An Angular @Input() / signal input() declaration read nowhere inside its own component (remove it or use it)",
            "https://fallow.tools/docs/rules/unused-component-input/",
        )),
        "Unused component outputs" => Some((
            "An Angular @Output() / signal output() declaration emitted nowhere inside its own component (remove it or emit it)",
            "https://fallow.tools/docs/rules/unused-component-output/",
        )),
        "Unused Svelte events" => Some((
            "A Svelte component dispatching a createEventDispatcher event whose name is listened to nowhere in the project (remove it or listen for it)",
            "https://fallow.tools/docs/rules/unused-svelte-event/",
        )),
        "Unused Effect layers" => Some((
            "An Effect layer composed only into layers that nothing uses (remove the unused consumers, then this layer)",
            "https://fallow.tools/docs/rules/unused-effect-layer/",
        )),
        "Unused tagged errors" => Some((
            "An Effect tagged error that only types or catchTag handlers reference; no code constructs or fails with it",
            "https://fallow.tools/docs/rules/unused-tagged-error/",
        )),
        "Unproduced catch tags" => Some((
            "A catchTag handler for a project tag that no code produces (remove the handler or fail with the error)",
            "https://fallow.tools/docs/rules/unproduced-catch-tag/",
        )),
        "Unused server actions" => Some((
            "A Next.js Server Action exported from a \"use server\" file that no code in the project references (wire it to a consumer or remove it)",
            "https://fallow.tools/docs/rules/unused-server-action/",
        )),
        "Unused load data keys" => Some((
            "A SvelteKit load() or React Router / Remix loader return-object key no consumer reads (no data.<key>, page.data.<key> or useLoaderData() read); delete the key or wire a consumer",
            "https://fallow.tools/docs/rules/unused-load-data-key/",
        )),
        _ => None,
    }
}

/// Map a human-output section title to the finding kind it reports.
///
/// This title-to-kind map is the only hand-maintained association; every
/// suppression token and file-level flag is then derived from the registry in
/// [`fallow_types::rules::RULES`], so the printed hint can never
/// drift from what [`fallow_types::suppress::parse_suppression_target`] accepts.
fn section_finding_kind(title: &str) -> Option<Rule> {
    Some(match title {
        "Unused files" => Rule::UnusedFile,
        "Unused exports" => Rule::UnusedExport,
        "Unused type exports" => Rule::UnusedType,
        "Private type leaks" => Rule::PrivateTypeLeak,
        "Deprecated exports in use" => Rule::DeprecatedExportInUse,
        "Unused dependencies" => Rule::UnusedDependency,
        "Unused devDependencies" => Rule::UnusedDevDependency,
        // Optional dependencies live in package.json, which has no inline suppression.
        "Unused enum members" => Rule::UnusedEnumMember,
        "Unused class members" => Rule::UnusedClassMember,
        "Unused namespace members" => Rule::UnusedNamespaceMember,
        "Unused protected class members" => Rule::UnusedProtectedClassMember,
        "Namespace escapes" => Rule::NamespaceEscape,
        "Test-only exports" => Rule::TestOnlyExport,
        "Test-only files" => Rule::TestOnlyFile,
        "Unconsumed workspace exports" => Rule::UnconsumedWorkspaceExport,
        "Unused package imports" => Rule::UnusedPackageImport,
        "Missing package targets" => Rule::MissingPackageTarget,
        "Low-signal tests" => Rule::LowSignalTest,
        "Missing unique constraints" => Rule::MissingUniqueConstraint,
        "Unused store members" => Rule::UnusedStoreMember,
        "Unresolved imports" => Rule::UnresolvedImport,
        "Unlisted dependencies" => Rule::UnlistedDependency,
        "Duplicate exports" => Rule::DuplicateExport,
        "Circular dependencies" => Rule::CircularDependency,
        "Package cycles" => Rule::PackageCycle,
        "Boundary violations" => Rule::BoundaryViolation,
        "Unused catalog entries" => Rule::UnusedCatalogEntry,
        "Unresolved catalog references" => Rule::UnresolvedCatalogReference,
        "Unused dependency overrides" => Rule::UnusedDependencyOverride,
        "Misconfigured dependency overrides" => Rule::MisconfiguredDependencyOverride,
        "Invalid client exports" => Rule::InvalidClientExport,
        "Mixed client/server barrels" => Rule::MixedClientServerBarrel,
        "Misplaced directives" => Rule::MisplacedDirective,
        "Unprovided injects" => Rule::UnprovidedInject,
        "Writes outside a transaction" => Rule::WriteOutsideTransaction,
        "Unrendered components" => Rule::UnrenderedComponent,
        "Unused component props" => Rule::UnusedComponentProp,
        "Prop drilling" => Rule::PropDrilling,
        "Thin wrappers" => Rule::ThinWrapper,
        "Duplicate prop shapes" => Rule::DuplicatePropShape,
        "Unused component emits" => Rule::UnusedComponentEmit,
        "Unused component inputs" => Rule::UnusedComponentInput,
        "Unused component outputs" => Rule::UnusedComponentOutput,
        "Unused Svelte events" => Rule::UnusedSvelteEvent,
        "Unused Effect layers" => Rule::UnusedEffectLayer,
        "Unused tagged errors" => Rule::UnusedTaggedError,
        "Unproduced catch tags" => Rule::UnproducedCatchTag,
        "Unused server actions" => Rule::UnusedServerAction,
        "Unused load data keys" => Rule::UnusedLoadDataKey,
        _ => return None,
    })
}

/// Map a section title to the fallow-ignore suppression token to print, derived
/// from the finding registry so it always parses back to the same kind.
///
/// Returns `None` when the section's findings have no inline suppression surface:
/// a kind with no dedicated `suppress_token` whose findings live in package.json
/// (the dependency sections) would otherwise print a token that parses but points
/// at a comment the user cannot place. Catalog references and dependency
/// overrides (config-entry surface) keep a hint, routed through
/// [`is_config_only_suppression`]. Catalog entries have their own token and
/// print a YAML comment, see [`is_yaml_comment_only`].
fn section_suppress_rule(title: &str) -> Option<&'static str> {
    let kind = section_finding_kind(title)?;
    let meta = kind.descriptor();
    let token = finding_kind_to_kebab(kind);
    if meta.suppress_token().is_none()
        && !is_yaml_comment_only(token)
        && !is_config_only_suppression(token)
    {
        return None;
    }
    Some(token)
}

/// Rules that only support file-level suppression (not next-line), derived from
/// the finding registry's `suppress_file_level` flag so the printed hint form
/// matches how each kind's detector actually consumes suppressions.
fn is_file_level_only(rule: &str) -> bool {
    finding_meta_by_code(rule).is_some_and(|meta| meta.suppress_file_level())
}

/// Rules whose findings live in YAML files (so the suppression comment must
/// use `#` rather than `//`).
fn is_yaml_comment_only(rule: &str) -> bool {
    matches!(rule, "unused-catalog-entry")
}

/// Rules whose findings live in a file format that does not support comments
/// at all (e.g., `unresolved-catalog-reference` lives in `package.json`), or
/// whose findings can live in either YAML or JSON (`*-dependency-override`),
/// so an inline suppression mechanism would be format-dependent. Suppression
/// for these MUST go through a fallow config entry.
fn is_config_only_suppression(rule: &str) -> bool {
    matches!(
        rule,
        "unresolved-catalog-reference"
            | "unused-dependency-override"
            | "misconfigured-dependency-override"
    )
}

/// Render the config-only suppression hint for a rule that has no inline
/// suppression path.
fn config_only_suppression_hint(rule: &str) -> &'static str {
    match rule {
        "unresolved-catalog-reference" => {
            "To suppress: add an entry to ignoreCatalogReferences in your fallow config"
        }
        "unused-dependency-override" | "misconfigured-dependency-override" => {
            "To suppress: add an entry to ignoreDependencyOverrides in your fallow config"
        }
        _ => "To suppress: add an override in your fallow config",
    }
}

/// Categories that support `fallow fix --dry-run` auto-fix.
fn is_auto_fixable(title: &str) -> bool {
    matches!(
        title,
        "Unused exports" | "Unused type exports" | "Unused enum members"
    )
}

/// Width a section footer line renders within, including its indent.
const FOOTER_LINE_WIDTH: usize = 80;

/// Indent of every section footer line.
const FOOTER_INDENT: &str = "  ";

/// Push a dimmed docs footer: the description wrapped inside
/// `FOOTER_LINE_WIDTH`, then the docs URL on its own line.
///
/// The footer is one entry with embedded newlines, so that a caller that
/// deduplicates footers (the `--group-by` report) keeps or skips the
/// description and the URL together. Two sections that share a URL but have
/// different descriptions stay different entries.
///
/// A URL cannot break, so a line that holds only a long URL can be wider than
/// `FOOTER_LINE_WIDTH`. Every other footer line fits.
fn push_docs_footer(lines: &mut Vec<String>, description: &str, url: &str) {
    let budget = FOOTER_LINE_WIDTH - FOOTER_INDENT.len();
    let mut footer: Vec<String> = wrap_words(description, budget)
        .into_iter()
        .map(|chunk| format!("{FOOTER_INDENT}{}", chunk.dimmed()))
        .collect();
    footer.push(format!("{FOOTER_INDENT}{}", url.dimmed()));
    let footer = footer.join("\n");
    docs_footers()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(footer.clone());
    lines.push(footer);
}

/// The footer entries that [`push_docs_footer`] built from fallow's own text.
/// Such an entry holds line breaks on purpose, so [`report_line`] prints it as
/// it is.
fn docs_footers() -> &'static Mutex<FxHashSet<String>> {
    static FOOTERS: OnceLock<Mutex<FxHashSet<String>>> = OnceLock::new();
    FOOTERS.get_or_init(|| Mutex::new(FxHashSet::default()))
}

/// One entry of a human report as printed text. Every entry other than a
/// docs footer can hold a project string (a path, a name, a specifier), so a
/// control character in it becomes a visible escape and cannot start a new
/// output line.
///
/// With colors off, the renderer adds no terminal sequence, so every escape
/// character is escaped. With colors on, the color sequences stay; the
/// [`crate::report::colorize::Colorize`] methods escaped each colored value before they
/// added its color.
fn report_line(entry: &str) -> Cow<'_, str> {
    let is_footer = entry.contains('\n')
        && docs_footers()
            .lock()
            .is_ok_and(|footers| footers.contains(entry));
    if is_footer {
        Cow::Borrowed(entry)
    } else if colored::control::SHOULD_COLORIZE.should_colorize() {
        fallow_output::display_line(entry)
    } else {
        fallow_output::display_text(entry)
    }
}

/// Greedily wrap text at word boundaries to `width` columns. A word that is
/// wider than `width` (such as a URL) gets a line of its own and is not cut.
fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if !current.is_empty() && current.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// Push a dimmed section footer: the description and docs URL, plus suppression hint.
///
/// The `item_count` controls whether the suppress hint is shown (only for sections
/// with 3+ items, to reduce noise for power users scanning many small sections).
fn push_section_footer_with_count(lines: &mut Vec<String>, title: &str, item_count: usize) {
    push_section_footer_impl(lines, title, item_count, false, None);
}

fn push_section_footer_with_fixability(
    lines: &mut Vec<String>,
    title: &str,
    item_count: usize,
    has_auto_fixable_action: bool,
) {
    push_section_footer_impl(
        lines,
        title,
        item_count,
        false,
        Some(has_auto_fixable_action),
    );
}

/// Push section footer for directory-rollup sections (suggests ignorePatterns config).
fn push_section_footer_rollup(lines: &mut Vec<String>, title: &str, item_count: usize) {
    push_section_footer_impl(lines, title, item_count, true, None);
}

fn push_section_footer_impl(
    lines: &mut Vec<String>,
    title: &str,
    item_count: usize,
    rollup: bool,
    auto_fixable_override: Option<bool>,
) {
    if let Some((desc, url)) = section_footer_text(title) {
        push_docs_footer(lines, desc, url);
    }
    if item_count >= 3 {
        if auto_fixable_override.unwrap_or_else(|| is_auto_fixable(title)) {
            lines.push(format!(
                "  {}",
                "To auto-fix: fallow fix --dry-run".dimmed()
            ));
        }
        if let Some(rule) = section_suppress_rule(title) {
            let comment = if rollup {
                "To suppress a directory: add to ignorePatterns in .fallowrc.json".to_string()
            } else if is_file_level_only(rule) {
                format!("To suppress: // fallow-ignore-file {rule}")
            } else if is_yaml_comment_only(rule) {
                format!("To suppress: # fallow-ignore-next-line {rule}")
            } else if is_config_only_suppression(rule) {
                config_only_suppression_hint(rule).to_string()
            } else {
                format!("To suppress: // fallow-ignore-next-line {rule}")
            };
            lines.push(format!("  {}", comment.dimmed()));
        }
    }
}

/// Build items grouped by file path, sorted by count descending, with truncation.
struct GroupedByFileInput<'out, 'items, T, P, F>
where
    P: Fn(&'items T) -> &'items Path,
{
    lines: &'out mut Vec<String>,
    items: &'items [T],
    root: &'out Path,
    get_path: P,
    format_detail: &'out F,
    max_files: usize,
    max_items_per_file: usize,
}

fn build_grouped_by_file<'out, 'items, T, P, F, D>(input: GroupedByFileInput<'out, 'items, T, P, F>)
where
    P: Fn(&'items T) -> &'items Path,
    F: Fn(&T) -> D,
    D: Into<DetailLines>,
{
    let GroupedByFileInput {
        lines,
        items,
        root,
        get_path,
        format_detail,
        max_files,
        max_items_per_file,
    } = input;

    let mut file_groups = group_item_indices_by_file(items, root, get_path);
    fallow_types::sort_rows(&mut file_groups, |a, b| {
        b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0))
    });

    let total_files = file_groups.len();
    let shown_files = total_files.min(max_files);

    for (file_str, indices) in &file_groups[..shown_files] {
        push_grouped_file_lines(
            lines,
            file_str,
            indices,
            items,
            format_detail,
            max_items_per_file,
        );
    }

    if total_files > max_files {
        let hidden_files = total_files - max_files;
        let hidden_items: usize = file_groups[max_files..]
            .iter()
            .map(|(_, indices)| indices.len())
            .sum();
        lines.push(format!(
            "  {}",
            format!(
                "... and {} more in {} file{} (--format json for full list)",
                hidden_items,
                hidden_files,
                plural(hidden_files)
            )
            .dimmed()
        ));
    }
}

/// Group item indices by their relative file path, preserving first-seen order.
fn group_item_indices_by_file<'items, T, P>(
    items: &'items [T],
    root: &Path,
    get_path: P,
) -> Vec<(String, Vec<usize>)>
where
    P: Fn(&'items T) -> &'items Path,
{
    let mut file_groups: Vec<(String, Vec<usize>)> = Vec::new();
    let mut file_map: rustc_hash::FxHashMap<String, usize> = rustc_hash::FxHashMap::default();

    for (i, item) in items.iter().enumerate() {
        let file_str = format_display_path(get_path(item), root);
        if let Some(&group_idx) = file_map.get(&file_str) {
            file_groups[group_idx].1.push(i);
        } else {
            file_map.insert(file_str.clone(), file_groups.len());
            file_groups.push((file_str, vec![i]));
        }
    }
    file_groups
}

/// The report lines of one grouped item. Each line is a report entry of its
/// own, because [`report_line`] escapes a line break inside an entry.
struct DetailLines(Vec<String>);

impl From<String> for DetailLines {
    fn from(line: String) -> Self {
        Self(vec![line])
    }
}

/// Render one file's header and its (truncated) per-item detail lines.
fn push_grouped_file_lines<T, F, D>(
    lines: &mut Vec<String>,
    file_str: &str,
    indices: &[usize],
    items: &[T],
    format_detail: &F,
    max_items_per_file: usize,
) where
    F: Fn(&T) -> D,
    D: Into<DetailLines>,
{
    let count_tag = if indices.len() > 1 {
        format!(" ({})", indices.len()).dimmed().to_string()
    } else {
        String::new()
    };
    lines.push(format!("  {}{}", format_path(file_str), count_tag));

    let shown_items = indices.len().min(max_items_per_file);
    for &i in &indices[..shown_items] {
        let DetailLines(detail) = format_detail(&items[i]).into();
        lines.extend(detail.into_iter().map(|line| format!("    {line}")));
    }
    if indices.len() > max_items_per_file {
        lines.push(format!(
            "    {}",
            format!(
                "... and {} more (--format json for full list)",
                indices.len() - max_items_per_file
            )
            .dimmed()
        ));
    }
}

/// Strip ANSI escape sequences from a string, leaving only the printable text.
#[cfg(test)]
fn strip_ansi(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for inner in chars.by_ref() {
                if inner == 'm' {
                    break;
                }
            }
        } else {
            result.push(c);
        }
    }
    result
}

/// Join report lines into a single string with ANSI codes stripped.
#[cfg(test)]
pub(super) fn plain(lines: &[String]) -> String {
    lines
        .iter()
        .map(|l| strip_ansi(l))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Assert that `lines` holds one docs footer for `url` in the shared layout:
/// the description wrapped inside `FOOTER_LINE_WIDTH` without an em-dash,
/// then the URL on its own line.
#[cfg(test)]
fn assert_docs_footer_layout(lines: &[String], url: &str) {
    let entry = lines
        .iter()
        .map(|line| strip_ansi(line))
        .find(|line| line.contains(url))
        .unwrap_or_else(|| panic!("no footer holds {url}"));
    let footer: Vec<&str> = entry.lines().collect();
    let (url_line, description) = footer
        .split_last()
        .unwrap_or_else(|| panic!("empty footer for {url}"));
    assert_eq!(
        *url_line,
        format!("{FOOTER_INDENT}{url}"),
        "footer: {entry}"
    );
    assert!(
        !description.is_empty(),
        "footer has no description: {entry}"
    );
    for line in description {
        assert!(
            line.chars().count() <= FOOTER_LINE_WIDTH,
            "footer line is wider than {FOOTER_LINE_WIDTH} columns: {line:?}"
        );
        assert!(
            !line.contains('\u{2014}'),
            "footer line has an em-dash: {line:?}"
        );
        assert!(
            !line.contains("fallow.tools/docs/"),
            "URL not on its own line: {line:?}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thousands_small() {
        assert_eq!(thousands(999), "999");
    }

    #[test]
    fn thousands_irregular() {
        assert_eq!(thousands(12345), "12,345");
    }

    #[test]
    fn format_path_with_directory() {
        let result = strip_ansi(&format_path("src/components/Button.tsx"));
        assert!(result.ends_with("Button.tsx"));
        assert!(result.contains("src/components/"));
    }

    #[test]
    fn report_line_keeps_a_docs_footer_and_escapes_other_line_breaks() {
        let mut lines = Vec::new();
        push_docs_footer(
            &mut lines,
            "Files not reachable from any entry point",
            "https://fallow.tools/docs/rules/unused-file/",
        );
        let footer = &lines[0];
        assert_eq!(report_line(footer), footer.as_str());

        let forged = format!("  src/a.ts\n::notice::x\n{footer}");
        assert!(!report_line(&forged).contains('\n'));
        assert_eq!(
            strip_ansi(&report_line("  :1 ./helper\n::notice::x")),
            "  :1 ./helper\\n::notice::x"
        );
    }

    #[test]
    fn format_path_no_directory() {
        let result = strip_ansi(&format_path("index.ts"));
        assert_eq!(result, "index.ts");
    }

    #[test]
    fn strip_ansi_removes_color_codes() {
        let colored_str = "hello".red().bold().to_string();
        assert_eq!(strip_ansi(&colored_str), "hello");
    }

    #[test]
    fn strip_ansi_preserves_plain_text() {
        assert_eq!(strip_ansi("plain text"), "plain text");
    }

    #[test]
    fn section_header_uses_bullet_indicator() {
        let header = build_section_header("Test section", 3, Level::Error);
        let text = strip_ansi(&header);
        assert!(text.contains("\u{25cf}"));
        assert!(text.contains("Test section (3)"));
    }

    #[test]
    fn section_header_formats_for_all_levels() {
        for level in [Level::Error, Level::Warn, Level::Info] {
            let header = build_section_header("Items", 7, level);
            let text = strip_ansi(&header);
            assert!(
                text.contains("Items (7)"),
                "Missing title for level {level:?}"
            );
        }
    }

    /// Every human-output footer section title. Drives the suppression-token
    /// guards below over the whole surface. A section added to
    /// `section_footer_text` without an entry here leaves its hint untested; an
    /// entry here that names no real footer trips `section_footer_text`.
    const ALL_FOOTER_SECTION_TITLES: &[&str] = &[
        "Unused files",
        "Unused exports",
        "Unused type exports",
        "Private type leaks",
        "Unused dependencies",
        "Unused devDependencies",
        "Unused optionalDependencies",
        "Unused enum members",
        "Unused class members",
        "Unused store members",
        "Unresolved imports",
        "Unlisted dependencies",
        "Duplicate exports",
        "Circular dependencies",
        "Package cycles",
        "Boundary violations",
        "Stale suppressions",
        "Missing suppression reasons",
        "Unused catalog entries",
        "Unresolved catalog references",
        "Unused dependency overrides",
        "Misconfigured dependency overrides",
        "Type-only dependencies",
        "Test-only production dependencies (consider moving to devDependencies)",
        "Dev dependencies used in production (consider moving to dependencies)",
        "Invalid client exports",
        "Mixed client/server barrels",
        "Misplaced directives",
        "Unprovided injects",
        "Writes outside a transaction",
        "Unrendered components",
        "Unused component props",
        "Prop drilling",
        "Thin wrappers",
        "Duplicate prop shapes",
        "Unused component emits",
        "Unused component inputs",
        "Unused component outputs",
        "Unused Svelte events",
        "Unused Effect layers",
        "Unused tagged errors",
        "Unproduced catch tags",
        "Unused server actions",
        "Unused load data keys",
    ];

    /// The core issue #1828 guard: every token `section_suppress_rule` can emit
    /// must parse via `parse_suppression_target`, and its file-level flag must
    /// match the kind's registry entry. Adding a section whose token does not
    /// parse (or whose file-level form disagrees with the registry) fails here.
    #[test]
    fn every_section_suppress_token_parses_and_matches_registry_file_level() {
        use fallow_types::suppress::parse_suppression_target;

        for &title in ALL_FOOTER_SECTION_TITLES {
            assert!(
                section_footer_text(title).is_some(),
                "{title:?} is listed as a footer section but section_footer_text does not recognize it",
            );

            let Some(rule) = section_suppress_rule(title) else {
                // Sections with no inline suppression surface (dependency sections
                // whose findings live in package.json, plus stale-suppression and
                // type-only-dependency, which carry no suppress token) print no hint.
                continue;
            };

            assert!(
                parse_suppression_target(rule).is_some(),
                "{title:?} prints suppress token {rule:?}, which parse_suppression_target rejects",
            );

            let kind = section_finding_kind(title)
                .expect("a section with a suppress rule has a mapped finding kind");
            let registry_file_level = kind.descriptor().suppress_file_level();
            assert_eq!(
                is_file_level_only(rule),
                registry_file_level,
                "{title:?} token {rule:?}: is_file_level_only disagrees with registry suppress_file_level",
            );
        }
    }

    #[test]
    fn explain_describes_every_dead_code_section() {
        for &title in ALL_FOOTER_SECTION_TITLES {
            assert!(
                check::check_explain_for_header(&build_section_header(title, 1, Level::Warn))
                    .is_some(),
                "--explain has no description for {title:?}",
            );
        }
    }

    /// The rendered footer hint must embed the parseable token and use the
    /// file-level comment form exactly when the kind is file-level-only.
    #[test]
    fn printed_footer_hint_uses_registry_file_level_form() {
        use fallow_types::suppress::parse_suppression_target;

        for &title in ALL_FOOTER_SECTION_TITLES {
            let mut lines = Vec::new();
            // 3 items clears the >= 3 threshold that gates the suppress hint.
            push_section_footer_with_count(&mut lines, title, 3);
            let rendered = lines
                .iter()
                .map(|l| strip_ansi(l))
                .collect::<Vec<_>>()
                .join("\n");

            let Some(rule) = section_suppress_rule(title) else {
                assert!(
                    !rendered.contains("fallow-ignore"),
                    "{title:?} has no suppress rule but printed a fallow-ignore hint: {rendered:?}",
                );
                continue;
            };

            // Config-only sections print a config-entry hint, not a comment token.
            if is_config_only_suppression(rule) {
                assert!(
                    !rendered.contains("fallow-ignore"),
                    "{title:?} is config-only but printed a fallow-ignore hint: {rendered:?}",
                );
                continue;
            }

            let hint_line = rendered
                .lines()
                .find(|l| l.contains("fallow-ignore"))
                .unwrap_or_else(|| {
                    panic!("{title:?} has suppress token {rule:?} but no fallow-ignore hint: {rendered:?}")
                });

            let printed_token = hint_line
                .rsplit(' ')
                .next()
                .expect("hint line ends with the token");
            assert_eq!(
                printed_token, rule,
                "{title:?} printed token differs from section_suppress_rule",
            );
            assert!(
                parse_suppression_target(printed_token).is_some(),
                "{title:?} printed token {printed_token:?} does not parse",
            );

            let uses_file_form = hint_line.contains("fallow-ignore-file");
            assert_eq!(
                uses_file_form,
                is_file_level_only(rule),
                "{title:?} hint {hint_line:?}: file-level form does not match is_file_level_only",
            );
        }
    }

    #[test]
    fn finding_fixability_overrides_category_level_auto_fix_hint() {
        let mut disabled = Vec::new();
        push_section_footer_with_fixability(&mut disabled, "Unused exports", 3, false);
        let disabled = disabled
            .iter()
            .map(|line| strip_ansi(line))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!disabled.contains("To auto-fix"));

        let mut enabled = Vec::new();
        push_section_footer_with_fixability(&mut enabled, "Unused class members", 3, true);
        let enabled = enabled
            .iter()
            .map(|line| strip_ansi(line))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(enabled.contains("To auto-fix: fallow fix --dry-run"));
    }

    /// Regression for the eight sections issue #1828 verified broken: the six with
    /// an inline comment surface now emit the singular registered token, and the
    /// two dependency sections emit no hint at all.
    #[test]
    fn previously_unparseable_sections_are_fixed() {
        use fallow_types::suppress::parse_suppression_target;

        let fixed = [
            ("Unused exports", "unused-export"),
            ("Unused type exports", "unused-type"),
            ("Unused enum members", "unused-enum-member"),
            ("Unused class members", "unused-class-member"),
            ("Unresolved imports", "unresolved-import"),
            ("Duplicate exports", "duplicate-export"),
        ];
        for (title, expected) in fixed {
            let rule = section_suppress_rule(title)
                .unwrap_or_else(|| panic!("{title:?} should still print a suppress token"));
            assert_eq!(rule, expected, "{title:?} token drifted");
            assert!(
                parse_suppression_target(rule).is_some(),
                "{title:?} token {rule:?} still does not parse",
            );
        }

        for title in ["Unused dependencies", "Unlisted dependencies"] {
            assert!(
                section_suppress_rule(title).is_none(),
                "{title:?} should emit no suppress hint (package.json finding)",
            );
        }
    }

    /// Documents the `is_file_level_only` audit against the registry: the
    /// file-level-only kinds among footer sections, and the multi-file kinds that
    /// still honor next-line suppression.
    #[test]
    fn is_file_level_only_matches_registry_for_footer_kinds() {
        assert!(is_file_level_only(
            section_suppress_rule("Unused files").unwrap()
        ));
        // The registry keeps duplicate-export file-level-only, so the footer
        // gives the form that hides the finding with one comment.
        assert!(is_file_level_only(
            section_suppress_rule("Duplicate exports").unwrap()
        ));
        // circular-dependency and boundary-violation honor next-line suppression,
        // so they are NOT file-level-only despite spanning multiple files.
        assert!(!is_file_level_only(
            section_suppress_rule("Circular dependencies").unwrap()
        ));
        assert!(!is_file_level_only(
            section_suppress_rule("Boundary violations").unwrap()
        ));
    }

    /// Assert that rendered footer lines fit the 80-column rule. A line that
    /// holds only a URL is the one exception, because a URL cannot break.
    fn assert_footer_lines_fit(context: &str, lines: &[String]) {
        for line in lines.iter().flat_map(|l| {
            strip_ansi(l)
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        }) {
            assert!(
                !line.contains('\u{2014}'),
                "{context}: footer line contains an em-dash: {line:?}",
            );
            let text = line.trim_start();
            let url_only = text.starts_with("https://") && !text.contains(' ');
            assert!(
                url_only || line.chars().count() <= 80,
                "{context}: footer line is {} columns wide: {line:?}",
                line.chars().count(),
            );
        }
    }

    #[test]
    fn every_section_footer_fits_eighty_columns_without_em_dash() {
        for &title in ALL_FOOTER_SECTION_TITLES {
            for rollup in [false, true] {
                let mut lines = Vec::new();
                push_section_footer_impl(&mut lines, title, 3, rollup, Some(true));
                assert_footer_lines_fit(title, &lines);
            }
        }
    }

    #[test]
    fn section_footer_puts_docs_url_on_its_own_line() {
        let mut lines = Vec::new();
        push_section_footer_with_count(&mut lines, "Package cycles", 1);
        let rendered: Vec<String> = lines.iter().map(|l| strip_ansi(l)).collect();
        assert_eq!(
            rendered,
            vec![
                [
                    "  Workspace packages that import each other in a loop and cannot be built in",
                    "  dependency order",
                    "  https://fallow.tools/docs/rules/package-cycle/",
                ]
                .join("\n"),
            ],
        );
    }
}
