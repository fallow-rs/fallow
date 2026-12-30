use rustc_hash::FxHashMap;
use std::path::Path;

use fallow_config::OutputFormat;
use fallow_types::output_dead_code::ReachabilityCaveat;
use fallow_types::results::UnusedDependency;

use super::patches::{NeededPatch, Patches, Removal};
use super::plan::{CapturedHashes, FixPlan, SkipReason, TEST_IMPORTED_DEPENDENCY_HELP};
use super::script_binaries::{NamedBinary, PackageScripts};

/// The byte order mark that some Windows editors put at the start of a file.
const BYTE_ORDER_MARK: &str = "\u{feff}";

/// One queued `package.json` edit: which package to drop from which array,
/// plus the reachability caveats the analysis put on the finding.
///
/// `remove-dependency` is the most destructive write `fallow fix` performs,
/// and a dependency is only reported unused when NO module imports its
/// specifier. A module that did not parse cleanly can hide exactly that
/// import, so a caveated finding is withheld instead of applied, in the same
/// intentional family as the off-graph export skip: the exit code does not
/// move and `fallow dead-code` keeps reporting the finding.
struct QueuedRemoval<'a> {
    package_name: &'a str,
    location: &'static str,
    caveats: &'a [ReachabilityCaveat],
    /// True when a test-side file of a production run imports the package.
    test_imported: bool,
}

impl<'a> QueuedRemoval<'a> {
    fn in_package(&self, root: &'a Path, pkg_path: &'a Path) -> Removal<'a> {
        Removal {
            package_dir: pkg_path.parent().unwrap_or(root),
            section: self.location,
            name: self.package_name,
        }
    }
}

/// Apply dependency fixes to package.json files and return JSON fix entries.
///
/// `hashes` is accepted for signature uniformity; `package.json` files are
/// re-read and reparsed here, so the hash check is a no-op.
pub(super) struct DependencyFixInput<'a, 'reader> {
    pub(super) root: &'a Path,
    pub(super) results: &'a fallow_types::results::AnalysisResults,
    pub(super) hashes: &'a CapturedHashes,
    pub(super) plan: &'a mut FixPlan<'reader>,
    pub(super) output: OutputFormat,
    pub(super) dry_run: bool,
    pub(super) fixes: &'a mut Vec<serde_json::Value>,
}

pub(super) fn apply_dependency_fixes(input: &mut DependencyFixInput<'_, '_>) {
    let _ = input.hashes; // see doc above

    if input.results.unused_dependencies.is_empty()
        && input.results.unused_dev_dependencies.is_empty()
        && input.results.unused_optional_dependencies.is_empty()
    {
        return;
    }

    let mut deps_by_pkg: FxHashMap<&Path, Vec<QueuedRemoval<'_>>> = FxHashMap::default();
    for dep in &input.results.unused_dependencies {
        queue_dependency_removal(
            &mut deps_by_pkg,
            &dep.dep,
            "dependencies",
            &dep.reachability_caveats,
            dep.test_importers.is_some(),
        );
    }
    for dep in &input.results.unused_dev_dependencies {
        queue_dependency_removal(
            &mut deps_by_pkg,
            &dep.dep,
            "devDependencies",
            &dep.reachability_caveats,
            dep.test_importers.is_some(),
        );
    }
    for dep in &input.results.unused_optional_dependencies {
        queue_dependency_removal(
            &mut deps_by_pkg,
            &dep.dep,
            "optionalDependencies",
            &dep.reachability_caveats,
            dep.test_importers.is_some(),
        );
    }

    let planned: Vec<Removal<'_>> = deps_by_pkg
        .iter()
        .flat_map(|(pkg_path, removals)| {
            removals
                .iter()
                .filter(|removal| removal.caveats.is_empty() && !removal.test_imported)
                .map(|removal| removal.in_package(input.root, pkg_path))
        })
        .collect();
    let patches = Patches::read(input.root, &planned);
    for (&pkg_path, removals) in super::in_path_order(&deps_by_pkg) {
        process_package_dependency_removals(input, pkg_path, removals.as_slice(), &patches);
    }
}

/// Use a project-relative path with `/` separators in the fix report.
/// Only the private `__target` field carries the absolute path for the applier.
fn relative_package_path(root: &Path, pkg_path: &Path) -> String {
    pkg_path
        .strip_prefix(root)
        .unwrap_or(pkg_path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Read, edit, and stage one `package.json` for the
/// queued dependency removals targeting it. Pushes a fix entry per removed
/// package while retaining the original document's formatting.
fn process_package_dependency_removals(
    input: &mut DependencyFixInput<'_, '_>,
    pkg_path: &Path,
    removals: &[QueuedRemoval<'_>],
    patches: &Patches,
) {
    let Ok(Some(content)) = input.plan.read_document(pkg_path) else {
        return;
    };
    // A JSON parser rejects a leading byte order mark. Keep it apart from the
    // text that the fixer edits, and write it back in front of the result.
    let (bom, manifest) = content
        .strip_prefix(BYTE_ORDER_MARK)
        .map_or(("", content.as_str()), |rest| (BYTE_ORDER_MARK, rest));
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(manifest) else {
        return;
    };
    let package_dir = pkg_path.parent().unwrap_or(input.root);
    let scripts = PackageScripts::read(input.root, package_dir, &parsed);
    let mut document = manifest.to_owned();
    let mut changed = false;
    for removal in removals {
        let properties = dependency_ranges(&document, removal);
        // A package that the manifest no longer declares has no removal to
        // plan, so it must not count as a withheld write either.
        if properties.is_empty() {
            continue;
        }
        if removal.test_imported {
            push_test_imported_entry(input, pkg_path, removal);
            continue;
        }
        if !removal.caveats.is_empty() {
            push_withheld_dependency_entry(input, pkg_path, removal);
            continue;
        }
        let package_name = removal.package_name;
        let location = removal.location;
        if let Some(kept) = Kept::reason(
            input.root,
            &removal.in_package(input.root, pkg_path),
            &parsed,
            patches,
            &scripts,
        ) {
            push_kept_entry(input, pkg_path, removal, &kept);
            continue;
        }
        for range in properties.into_iter().rev() {
            document.replace_range(range, "");
        }
        let relative = relative_package_path(input.root, pkg_path);
        changed = true;
        if input.dry_run {
            if !matches!(input.output, OutputFormat::Json) {
                input.plan.messages.push(format!(
                    "Would remove `{package_name}` from {location} in {relative}"
                ));
            }
            input.fixes.push(serde_json::json!({
                "type": "remove_dependency",
                "package": package_name,
                "location": location,
                "file": relative,
            }));
        } else {
            input.fixes.push(serde_json::json!({
                "type": "remove_dependency",
                "package": package_name,
                "location": location,
                "file": relative,
                "applied": true,
                "__target": pkg_path.display().to_string(),
            }));
        }
    }

    if changed {
        input.plan.stage_existing(
            pkg_path.to_path_buf(),
            content.as_bytes(),
            [bom, document.as_str()].concat().into_bytes(),
        );
    }
}

struct Property {
    key: String,
    span: std::ops::Range<usize>,
    value: usize,
}

/// Walk a validated JSON object in source order. A value map loses duplicate
/// keys and cannot preserve the spaces around the remaining properties.
fn properties(source: &str, start: usize) -> Option<Vec<Property>> {
    if source.as_bytes().get(start) != Some(&b'{') {
        return None;
    }
    let mut cursor = start + 1;
    let mut fields = Vec::new();
    loop {
        cursor = source.len() - source.get(cursor..)?.trim_start().len();
        if source.as_bytes().get(cursor) == Some(&b'}') {
            return Some(fields);
        }
        let mut keys =
            serde_json::Deserializer::from_str(source.get(cursor..)?).into_iter::<String>();
        let key = keys.next()?.ok()?;
        let tail = source
            .get(cursor + keys.byte_offset()..)?
            .trim_start()
            .strip_prefix(':')?
            .trim_start();
        let value = source.len() - tail.len();
        let mut values =
            serde_json::Deserializer::from_str(tail).into_iter::<serde::de::IgnoredAny>();
        values.next()?.ok()?;
        let end = value + values.byte_offset();
        fields.push(Property {
            key,
            span: cursor..end,
            value,
        });
        cursor = source.len() - source.get(end..)?.trim_start().len();
        if source.as_bytes().get(cursor) != Some(&b',') {
            return Some(fields);
        }
        cursor += 1;
    }
}

fn dependency_ranges(source: &str, removal: &QueuedRemoval<'_>) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let first = source.len() - source.trim_start().len();
    for section in properties(source, first).unwrap_or_default() {
        if section.key == removal.location
            && let Some(fields) = properties(source, section.value)
        {
            section_ranges(source, &section, &fields, removal.package_name, &mut ranges);
        }
    }
    ranges.sort_by_key(|range| range.start);
    ranges
}

/// Remove the comma after each key. A run at the end has no final comma,
/// so remove the comma after the last retained key as a separate edit.
fn section_ranges(
    source: &str,
    section: &Property,
    fields: &[Property],
    package: &str,
    ranges: &mut Vec<std::ops::Range<usize>>,
) {
    let Some(last_kept) = fields.iter().rposition(|field| field.key != package) else {
        if !fields.is_empty() {
            ranges.push(section.value + 1..section.span.end - 1);
        }
        return;
    };
    if last_kept + 1 < fields.len() {
        let start = fields[last_kept].span.end;
        if let Some(offset) = source[start..fields[last_kept + 1].span.start].find(',') {
            let comma = start + offset;
            ranges.push(comma..comma + 1);
        }
    }
    for (index, field) in fields.iter().enumerate() {
        if field.key != package {
            continue;
        }
        let start = source[..field.span.start]
            .trim_end_matches([' ', '\t'])
            .len();
        let limit = fields
            .get(index + 1)
            .map_or(section.span.end - 1, |next| next.span.start);
        let separator = &source[field.span.end..limit];
        let comma = separator.find(',').map_or(0, |i| i + 1);
        let mut end = field.span.end + comma;
        if !separator[..comma].contains('\n')
            && let Some(newline) = separator[comma..].find('\n')
        {
            end += newline + 1;
        }
        ranges.push(start..end);
    }
}

/// Emit the skip entry for a dependency whose verdict the run itself flagged,
/// and say so on stderr. The entry carries both the shared `skip_reason` an
/// agent already branches on and the caveat tokens, so a caller can gate on
/// the marker instead of inferring it from the reason string.
fn push_withheld_dependency_entry(
    input: &mut DependencyFixInput<'_, '_>,
    pkg_path: &Path,
    removal: &QueuedRemoval<'_>,
) {
    let package_name = removal.package_name;
    let location = removal.location;
    let relative = relative_package_path(input.root, pkg_path);
    let has_peer = removal
        .caveats
        .contains(&ReachabilityCaveat::IncompletePeerDependencies);
    let has_source = removal.caveats.iter().any(|caveat| {
        matches!(
            caveat,
            ReachabilityCaveat::IncompleteFileAnalysis | ReachabilityCaveat::IncompleteImportGraph
        )
    });
    // Gated exactly like the `Would remove` line above: format only, never
    // `--quiet`. A removal fallow WILL make survived `--quiet` while a removal
    // it REFUSED did not, so the quiet plan read as complete when it was
    // partial. A refusal is a measurement, not progress chatter.
    if !matches!(input.output, OutputFormat::Json) {
        // The message names the caveat the finding actually carries. Naming
        // one cause ("did not parse cleanly") sent a reader of a run degraded
        // by the size guard hunting for parse errors that do not exist.
        let reason = fallow_types::output_dead_code::caveat_labels(removal.caveats)
            .unwrap_or_else(|| "incomplete analysis".to_string());
        let consequence = match (has_source, has_peer) {
            (false, true) => "so a used package may still require it as a peer dependency",
            (true, true) => "so an unseen import or peer dependency may still require it",
            _ => "so the import that would credit it may never have been seen",
        };
        input.plan.messages.push(format!(
            "Kept `{package_name}` in {location} in {relative}: {reason}, {consequence}."
        ));
    }
    let tokens: Vec<&str> = removal
        .caveats
        .iter()
        .map(|caveat| ReachabilityCaveat::token(*caveat))
        .collect();
    let help = match (has_source, has_peer) {
        (false, true) => peer_withhold_help(input.root),
        (true, true) => format!(
            "{} {}",
            SkipReason::LowConfidenceIncompleteAnalysis.help(),
            peer_install_sentence(input.root)
        ),
        _ => SkipReason::LowConfidenceIncompleteAnalysis
            .help()
            .to_string(),
    };
    input.fixes.push(serde_json::json!({
        "type": "remove_dependency",
        "package": package_name,
        "location": location,
        "file": relative,
        "applied": false,
        "skipped": true,
        "skip_reason": SkipReason::LowConfidenceIncompleteAnalysis.as_wire_str(),
        "help": help,
        "reachability_caveats": tokens,
    }));
}

/// Why the fixer keeps a dependency that the analysis reports as unused.
struct Kept {
    /// The end of the sentence "Kept `x` in ...".
    message: String,
    help: String,
}

impl Kept {
    /// Why `removal` must stay, or `None` when nothing needs it.
    fn reason(
        root: &Path,
        removal: &Removal<'_>,
        manifest: &serde_json::Value,
        patches: &Patches,
        scripts: &PackageScripts,
    ) -> Option<Self> {
        for field in ["bundleDependencies", "bundledDependencies"] {
            let bundled = match manifest.get(field) {
                Some(serde_json::Value::Bool(true)) => removal.section == "dependencies",
                Some(serde_json::Value::Array(names)) => {
                    names.iter().any(|name| name == removal.name)
                }
                Some(serde_json::Value::Object(names)) => names.contains_key(removal.name),
                _ => false,
            };
            if bundled {
                return Some(Self {
                    message: format!("`{field}` includes this package in the npm bundle"),
                    help: format!(
                        "The `{field}` field includes this package in the npm bundle. Check the bundle before you remove the dependency."
                    ),
                });
            }
        }
        let specifier = manifest
            .get(removal.section)
            .and_then(|section| section.get(removal.name))
            .and_then(serde_json::Value::as_str);
        if let Some(patch) = patches.needing(removal, specifier) {
            return Some(Self::for_patch(root, &patch));
        }
        scripts
            .naming_binary_of(removal.name, specifier)
            .map(|named| Self::for_script_binary(root, &named))
    }

    /// A package script names a binary of the dependency.
    fn for_script_binary(root: &Path, named: &NamedBinary) -> Self {
        let NamedBinary {
            manifest,
            script,
            binary,
        } = named;
        let script_file = relative_package_path(root, manifest);
        Self {
            message: format!(
                "the `{script}` script in {script_file} names its binary `{binary}`, so the script may still run it"
            ),
            help: format!(
                "Preserved because the `{script}` script in {script_file} names `{binary}`, a binary of this package, and fallow does not know if the script runs it. If the script does not need the package, remove the package by hand. If it does, add the package to `ignoreDependencies` in the fallow config."
            ),
        }
    }

    /// `patchedDependencies` names a package that only this dependency installs.
    fn for_patch(root: &Path, patch: &NeededPatch) -> Self {
        let key = &patch.key;
        let file = relative_package_path(root, &patch.file);
        Self {
            message: format!(
                "`patchedDependencies` in {file} has a patch for `{key}`, and `pnpm install` stops when a patch has no package"
            ),
            help: format!(
                "Preserved because `patchedDependencies` in {file} has a patch for `{key}`, and `pnpm install` stops when a patch has no package. If the project does not need the package, remove the patch entry and its patch file first. Then remove the package. If it does, add the package to `ignoreDependencies` in the fallow config."
            ),
        }
    }
}

/// Emit the skip entry for a dependency that a test-side file imports.
fn push_test_imported_entry(
    input: &mut DependencyFixInput<'_, '_>,
    pkg_path: &Path,
    removal: &QueuedRemoval<'_>,
) {
    let package_name = removal.package_name;
    let location = removal.location;
    let relative = relative_package_path(input.root, pkg_path);
    if !matches!(input.output, OutputFormat::Json) {
        input.plan.messages.push(format!(
            "Kept `{package_name}` in {location} in {relative}: a file that production mode excludes imports it."
        ));
    }
    input.fixes.push(serde_json::json!({
        "type": "remove_dependency",
        "package": package_name,
        "location": location,
        "file": relative,
        "applied": false,
        "skipped": true,
        "skip_reason": SkipReason::TestImporters.as_wire_str(),
        "help": TEST_IMPORTED_DEPENDENCY_HELP,
    }));
}

/// Emit the skip entry for a dependency that the fixer keeps.
fn push_kept_entry(
    input: &mut DependencyFixInput<'_, '_>,
    pkg_path: &Path,
    removal: &QueuedRemoval<'_>,
    kept: &Kept,
) {
    let package_name = removal.package_name;
    let location = removal.location;
    let relative = relative_package_path(input.root, pkg_path);
    let Kept { message, help } = kept;
    if !matches!(input.output, OutputFormat::Json) {
        input.plan.messages.push(format!(
            "Kept `{package_name}` in {location} in {relative}: {message}."
        ));
    }
    input.fixes.push(serde_json::json!({
        "type": "remove_dependency",
        "package": package_name,
        "location": location,
        "file": relative,
        "applied": false,
        "skipped": true,
        "skip_reason": SkipReason::LowConfidenceOffGraph.as_wire_str(),
        "help": help,
    }));
}

fn peer_install_command(root: &Path) -> String {
    fallow_config::PackageManager::detect_nearest(root)
        .unwrap_or(fallow_config::PackageManager::Npm)
        .install_command()
}

fn peer_install_sentence(root: &Path) -> String {
    format!(
        "Install dependencies with `{}` so peer relationships can be verified.",
        peer_install_command(root)
    )
}

fn peer_withhold_help(root: &Path) -> String {
    format!(
        "Preserved because installed package manifests for this package root are missing or unreadable, so peer dependencies of used packages could not be verified. {} Then run `fallow fix --dry-run` and review the new preview.",
        peer_install_sentence(root)
    )
}

fn queue_dependency_removal<'a>(
    deps_by_pkg: &mut FxHashMap<&'a Path, Vec<QueuedRemoval<'a>>>,
    dep: &'a UnusedDependency,
    location: &'static str,
    caveats: &'a [ReachabilityCaveat],
    test_imported: bool,
) {
    if dep.used_in_workspaces.is_empty() {
        deps_by_pkg
            .entry(&dep.path)
            .or_default()
            .push(QueuedRemoval {
                package_name: &dep.package_name,
                location,
                caveats,
                test_imported,
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_fix_deps(
        root: &Path,
        results: &fallow_types::results::AnalysisResults,
        output: OutputFormat,
        dry_run: bool,
        fixes: &mut Vec<serde_json::Value>,
    ) -> bool {
        let mut plan = FixPlan::for_root(root).unwrap();
        let hashes = CapturedHashes::default();
        apply_dependency_fixes(&mut DependencyFixInput {
            root,
            results,
            hashes: &hashes,
            plan: &mut plan,
            output,
            dry_run,
            fixes,
        });
        if dry_run {
            return false;
        }
        !plan.commit().failed.is_empty()
    }

    fn unused_dep(pkg_path: &Path, name: &str) -> UnusedDependency {
        UnusedDependency {
            package_name: name.into(),
            location: fallow_types::results::DependencyLocation::Dependencies,
            path: pkg_path.to_path_buf(),
            line: 5,
            used_in_workspaces: Vec::new(),
            declared_and_imported_in: Vec::new(),
        }
    }

    #[test]
    fn dependency_fixes_follow_package_path_order() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut results = fallow_types::results::AnalysisResults::default();
        for name in ["h", "c", "f", "a", "g", "b", "e", "d"] {
            let package_dir = root.join("packages").join(name);
            std::fs::create_dir_all(&package_dir).unwrap();
            let path = package_dir.join("package.json");
            std::fs::write(&path, "{\"dependencies\":{\"unused-package\":\"1\"}}").unwrap();
            results.unused_dependencies.push(
                fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(unused_dep(
                    &path,
                    "unused-package",
                )),
            );
        }
        let mut fixes = Vec::new();
        run_fix_deps(root, &results, OutputFormat::Json, true, &mut fixes);

        let paths: Vec<&str> = fixes
            .iter()
            .map(|fix| fix["file"].as_str().unwrap())
            .collect();
        let expected: Vec<String> = ["a", "b", "c", "d", "e", "f", "g", "h"]
            .iter()
            .map(|name| format!("packages/{name}/package.json"))
            .collect();
        assert_eq!(paths, expected);
    }

    #[test]
    fn duplicate_trailing_keys_keep_the_previous_line_ending() {
        let mut document = "{\r\n  \"dependencies\": {\r\n    \"keep\": \"1\" ,\r\n    \"drop\": \"2\",\r\n    \"drop\": \"3\"\r\n  }\r\n}".to_owned();
        let removal = QueuedRemoval {
            package_name: "drop",
            location: "dependencies",
            caveats: &[],
            test_imported: false,
        };
        for range in dependency_ranges(&document, &removal).into_iter().rev() {
            document.replace_range(range, "");
        }
        assert_eq!(
            document,
            "{\r\n  \"dependencies\": {\r\n    \"keep\": \"1\" \r\n  }\r\n}"
        );
    }

    #[test]
    fn dependency_fix_removes_target_from_every_duplicate_section() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("package.json");
        let original = "{\"dependencies\":{\"unused-package\":\"1\",\"keep\":\"1\"},\"description\":\"preserve\",\"dependencies\":{\"keep\":\"2\",\"unused-package\":\"2\"}}";
        let expected = "{\"dependencies\":{\"keep\":\"1\"},\"description\":\"preserve\",\"dependencies\":{\"keep\":\"2\"}}";
        std::fs::write(&path, original).unwrap();
        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(unused_dep(
                &path,
                "unused-package",
            )),
        );
        let mut preview = Vec::new();
        run_fix_deps(root, &results, OutputFormat::Json, true, &mut preview);
        assert_eq!(preview.len(), 1);
        assert_eq!(preview[0]["package"], "unused-package");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        let mut applied = Vec::new();
        assert!(!run_fix_deps(
            root,
            &results,
            OutputFormat::Json,
            false,
            &mut applied
        ));
        assert_eq!(applied.len(), 1);
        assert_eq!(applied[0]["applied"], true);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        let mut repeated = Vec::new();
        assert!(!run_fix_deps(
            root,
            &results,
            OutputFormat::Json,
            false,
            &mut repeated
        ));
        assert!(repeated.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
    }

    #[test]
    fn dependency_removal_keeps_a_leading_byte_order_mark() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("package.json");
        std::fs::write(
            &path,
            "\u{feff}{\"dependencies\":{\"drop\":\"1\",\"keep\":\"1\"}}",
        )
        .unwrap();
        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(unused_dep(
                &path, "drop",
            )),
        );

        let mut fixes = Vec::new();
        assert!(!run_fix_deps(
            root,
            &results,
            OutputFormat::Json,
            false,
            &mut fixes
        ));

        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0]["applied"], true);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "\u{feff}{\"dependencies\":{\"keep\":\"1\"}}"
        );
    }

    #[test]
    fn dependency_removal_preserves_multiple_sections_and_empty_objects() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("package.json");
        let original = "{\"name\":\"formatting\",\"dependencies\":{\"first\":\"1\",\"keep\":\"1\",\"last\":\"1\"},\"devDependencies\":{\"only\":\"1\"},\"optionalDependencies\":{\"before\":\"1\",\"middle\":\"1\",\"after\":\"1\"}}";
        std::fs::write(&path, original).unwrap();
        let finding = |name| {
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(unused_dep(
                &path, name,
            ))
        };
        let results = fallow_types::results::AnalysisResults {
            unused_dependencies: vec![finding("first"), finding("last")],
            unused_dev_dependencies: vec![
                fallow_types::output_dead_code::UnusedDevDependencyFinding::with_actions(
                    unused_dep(&path, "only"),
                ),
            ],
            unused_optional_dependencies: vec![
                fallow_types::output_dead_code::UnusedOptionalDependencyFinding::with_actions(
                    unused_dep(&path, "middle"),
                ),
            ],
            ..Default::default()
        };
        let mut fixes = Vec::new();
        assert!(!run_fix_deps(
            root,
            &results,
            OutputFormat::Json,
            false,
            &mut fixes
        ));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"name\":\"formatting\",\"dependencies\":{\"keep\":\"1\"},\"devDependencies\":{},\"optionalDependencies\":{\"before\":\"1\",\"after\":\"1\"}}"
        );
        assert!(fixes.iter().all(|fix| fix["applied"] == true));
        assert!(fixes.iter().any(|fix| fix["package"] == "first"));
        assert!(fixes.iter().any(|fix| fix["package"] == "last"));
        assert!(fixes.iter().any(|fix| fix["package"] == "only"));
        assert!(fixes.iter().any(|fix| fix["package"] == "middle"));
    }

    /// `remove-dependency` is the most destructive write `fallow fix` has, and
    /// a package is reported unused only because no module imported it. A file
    /// that did not parse cleanly can hide exactly that import, so a caveated
    /// finding must leave `package.json` untouched.
    #[test]
    fn a_caveated_dependency_is_not_removed_from_package_json() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        let original = r#"{"dependencies": {"lodash": "^4.0.0"}}"#;
        std::fs::write(&pkg_path, original).unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        let mut finding = fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
            unused_dep(&pkg_path, "lodash"),
        );
        finding.reachability_caveats = vec![ReachabilityCaveat::IncompleteImportGraph];
        results.unused_dependencies.push(finding);

        let mut fixes = Vec::new();
        run_fix_deps(root, &results, OutputFormat::Json, false, &mut fixes);

        assert_eq!(
            std::fs::read_to_string(&pkg_path).unwrap(),
            original,
            "the manifest must be byte-identical after a withheld removal"
        );
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0]["applied"], false);
        assert_eq!(fixes[0]["skipped"], true);
        assert_eq!(
            fixes[0]["skip_reason"],
            "low_confidence_incomplete_analysis"
        );
        assert_eq!(
            fixes[0]["reachability_caveats"],
            serde_json::json!(["incomplete-import-graph"]),
            "the entry carries the marker so a caller gates on it instead of inferring"
        );
    }

    /// The preview an agent runs first must not plan the removal either.
    #[test]
    fn a_caveated_dependency_is_withheld_in_dry_run() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        let original = r#"{"dependencies": {"lodash": "^4.0.0"}}"#;
        std::fs::write(&pkg_path, original).unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        let mut finding = fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
            unused_dep(&pkg_path, "lodash"),
        );
        finding.reachability_caveats = vec![ReachabilityCaveat::IncompleteImportGraph];
        results.unused_dependencies.push(finding);

        let mut fixes = Vec::new();
        run_fix_deps(root, &results, OutputFormat::Json, true, &mut fixes);

        assert_eq!(std::fs::read_to_string(&pkg_path).unwrap(), original);
        assert_eq!(
            fixes[0]["skip_reason"],
            "low_confidence_incomplete_analysis"
        );
        assert_ne!(
            fixes[0]["applied"],
            serde_json::json!(true),
            "a preview must never advertise a withheld removal as planned"
        );
    }

    /// The withholding is per finding, not per run: a package with no caveat
    /// still gets removed even when a sibling entry carries one.
    #[test]
    fn an_uncaveated_dependency_is_still_removed_alongside_a_caveated_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        std::fs::write(
            &pkg_path,
            r#"{"dependencies": {"lodash": "^4.0.0", "left-pad": "^1.0.0"}}"#,
        )
        .unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        let mut caveated = fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
            unused_dep(&pkg_path, "lodash"),
        );
        caveated.reachability_caveats = vec![ReachabilityCaveat::IncompleteImportGraph];
        results.unused_dependencies.push(caveated);
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(unused_dep(
                &pkg_path, "left-pad",
            )),
        );

        let mut fixes = Vec::new();
        run_fix_deps(root, &results, OutputFormat::Json, false, &mut fixes);

        let written = std::fs::read_to_string(&pkg_path).unwrap();
        assert!(written.contains("lodash"), "the caveated package survives");
        assert!(
            !written.contains("left-pad"),
            "the clean package is still removed: {written}"
        );
    }

    /// Run the fixer for `package` in the root manifest. `installed` is the
    /// manifest of the installed package.
    fn fix_one_dependency(
        package: &str,
        manifest: &str,
        installed: Option<&str>,
        output: OutputFormat,
    ) -> (serde_json::Value, bool) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        std::fs::write(&pkg_path, manifest).unwrap();
        if let Some(installed) = installed {
            let package_dir = root.join("node_modules").join(package);
            std::fs::create_dir_all(&package_dir).unwrap();
            std::fs::write(package_dir.join("package.json"), installed).unwrap();
        }
        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(unused_dep(
                &pkg_path, package,
            )),
        );
        let mut fixes = Vec::new();
        run_fix_deps(root, &results, output, false, &mut fixes);
        assert_eq!(fixes.len(), 1, "{fixes:?}");
        let written: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&pkg_path).unwrap()).unwrap();
        let removed = written["dependencies"].get(package).is_none();
        (fixes.remove(0), removed)
    }

    #[test]
    fn bundled_dependency_is_kept() {
        for field in ["bundleDependencies", "bundledDependencies"] {
            for (value, bundled) in [
                (serde_json::json!(["other", "left-pad"]), true),
                (serde_json::json!({"left-pad": "1.3.0"}), true),
                (serde_json::json!(true), true),
                (serde_json::json!(["other"]), false),
                (serde_json::json!(false), false),
            ] {
                let manifest = serde_json::json!({
                    "dependencies": {"left-pad": "1.3.0", "other": "1.0.0"},
                    field: value,
                })
                .to_string();
                let (fix, removed) =
                    fix_one_dependency("left-pad", &manifest, None, OutputFormat::Json);
                assert_eq!(removed, !bundled, "{manifest}: {fix}");
                if bundled {
                    assert_eq!(fix["skipped"], true);
                    assert_eq!(fix["applied"], false);
                    assert_eq!(fix["skip_reason"], "low_confidence_off_graph");
                    assert!(fix["help"].as_str().unwrap().contains(field));
                }
            }
        }
    }

    #[test]
    fn a_dependency_whose_binary_a_script_names_is_withheld() {
        for (package, specifier, script, installed) in [
            (
                "@acme/cli",
                "1.0.0",
                "custom-runner acme-build --watch",
                Some(r#"{"name":"@acme/cli","bin":{"acme-build":"./b.js"}}"#),
            ),
            (
                "@acme/tool",
                "1.0.0",
                "custom-runner -- tool",
                Some(r#"{"name":"@acme/tool","bin":"./b.js"}"#),
            ),
            (
                "runner",
                "npm:@acme/build@1",
                "custom-runner build",
                Some(r#"{"name":"@acme/build","bin":"./b.js"}"#),
            ),
            (
                "@acme/unnamed",
                "1.0.0",
                "custom-runner unnamed",
                Some(r#"{"name":"","bin":"./b.js"}"#),
            ),
            (
                "wait-on",
                "1.0.0",
                "with-server 'wait-on http://localhost'",
                None,
            ),
            ("@acme/tool", "1.0.0", "a&&RUN=tool custom-runner", None),
            ("tool", "1.0.0", "node ./node_modules/.bin/tool", None),
            ("tool", "1.0.0", r"wrap .\\node_modules\\.bin\\tool", None),
            (
                "tool",
                "1.0.0",
                r"wrap .\\node_modules\\.bin\\tool.exe",
                None,
            ),
            ("tool", "1.0.0", r"wrap .\node_modules\tool", None),
            ("@org/tool", "1.0.0", "wrap ./node_modules/@org/tool", None),
            (
                "@acme/cli",
                "1.0.0",
                r"custom-runner .\node_modules\.bin\acme-build.CmD --watch",
                Some(r#"{"name":"@acme/cli","bin":{"acme-build":"./b.js"}}"#),
            ),
            ("tool", "1.0.0", "custom-runner tool.exe", None),
            ("tool", "1.0.0", "custom-runner tool.bat", None),
            (
                "tool",
                "1.0.0",
                "custom-runner ./node_modules/.bin/tool.ps1",
                None,
            ),
            ("tool", "1.0.0", "custom-runner tool.com", None),
            ("tool.cmd", "1.0.0", "custom-runner tool.cmd", None),
            ("runner", "npm:@acme/build@1", "custom-runner build", None),
            ("runner", "npm:@acme/build@1", "custom-runner runner", None),
        ] {
            let manifest = serde_json::json!({
                "scripts": { "build": script },
                "dependencies": { package: specifier, "react": "1.0.0" },
            })
            .to_string();
            let (fix, removed) =
                fix_one_dependency(package, &manifest, installed, OutputFormat::Json);
            assert!(!removed, "{script}: {fix}");
            assert_eq!(fix["applied"], false, "{script}: {fix}");
            assert_eq!(fix["skipped"], true, "{script}: {fix}");
            assert_eq!(fix["skip_reason"], "low_confidence_off_graph", "{script}");
            let count = super::super::confidence::count_withheld_dependency_fixes(
                std::slice::from_ref(&fix),
            );
            assert_eq!(count, 1, "{script}: {fix}");
            let help = fix["help"].as_str().unwrap();
            assert!(help.contains("`build`"), "{help}");
        }
    }

    #[test]
    fn a_dependency_with_a_pnpm_patch_is_withheld() {
        let workspace_yaml = "patchedDependencies:\n  is-odd@3.0.1: patches/is-odd.patch\n";
        for (package, specifier, pnpm, yaml, file) in [
            (
                "is-odd",
                "3.0.1",
                None,
                Some(workspace_yaml),
                "pnpm-workspace.yaml",
            ),
            (
                "odd",
                "npm:is-odd@3.0.1",
                None,
                Some(workspace_yaml),
                "pnpm-workspace.yaml",
            ),
            ("is-odd", "3.0.1", Some("is-odd"), None, "package.json"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let pkg_path = dir.path().join("package.json");
            let mut manifest =
                serde_json::json!({ "dependencies": { package: specifier, "react": "1.0.0" } });
            if let Some(key) = pnpm {
                manifest["pnpm"] = serde_json::json!({ "patchedDependencies": { key: "p.patch" } });
            }
            let original = manifest.to_string();
            std::fs::write(&pkg_path, &original).unwrap();
            if let Some(yaml) = yaml {
                std::fs::write(dir.path().join("pnpm-workspace.yaml"), yaml).unwrap();
            }
            let mut results = fallow_types::results::AnalysisResults::default();
            results.unused_dependencies.push(
                fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(unused_dep(
                    &pkg_path, package,
                )),
            );

            let mut fixes = Vec::new();
            run_fix_deps(dir.path(), &results, OutputFormat::Json, false, &mut fixes);

            assert_eq!(std::fs::read_to_string(&pkg_path).unwrap(), original);
            assert_eq!(fixes[0]["applied"], false, "{fixes:?}");
            assert_eq!(fixes[0]["skip_reason"], "low_confidence_off_graph");
            let help = fixes[0]["help"].as_str().unwrap();
            assert!(help.contains(file), "{help}");
        }
    }

    #[test]
    fn a_root_dependency_whose_binary_a_workspace_script_names_is_withheld() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        let original = r#"{"workspaces":["packages/*"],"dependencies":{"tool":"1.0.0"}}"#;
        std::fs::write(&pkg_path, original).unwrap();
        std::fs::create_dir_all(root.join("packages/app")).unwrap();
        std::fs::write(
            root.join("packages/app/package.json"),
            r#"{"name":"app","scripts":{"build":"custom-runner tool"}}"#,
        )
        .unwrap();
        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(unused_dep(
                &pkg_path, "tool",
            )),
        );

        let mut fixes = Vec::new();
        run_fix_deps(root, &results, OutputFormat::Json, false, &mut fixes);

        assert_eq!(std::fs::read_to_string(&pkg_path).unwrap(), original);
        let help = fixes[0]["help"].as_str().unwrap();
        assert!(help.contains("packages/app/package.json"), "{help}");
    }

    #[test]
    fn a_dependency_whose_binary_a_wireit_command_names_is_withheld() {
        for (scripts, kept) in [
            (serde_json::json!({ "build": "wireit" }), true),
            // A wireit entry without a script runs as a dependency of another.
            (serde_json::json!({}), true),
            // wireit does not run the entry of a script that does not call it.
            (serde_json::json!({ "build": "toolbox build" }), false),
        ] {
            let manifest = serde_json::json!({
                "scripts": scripts,
                "wireit": {
                    "build": { "command": "custom-runner tool" },
                    "all": { "dependencies": ["build"] },
                },
                "dependencies": { "tool": "1.0.0", "react": "1.0.0" },
            })
            .to_string();
            let (fix, removed) = fix_one_dependency("tool", &manifest, None, OutputFormat::Json);
            assert_eq!(!removed, kept, "{manifest}: {fix}");
        }
    }

    /// Plan the removal of `runner` in `packages/a` below a root that holds
    /// `files`. Returns whether the plan keeps it.
    fn keeps_runner(specifier: &str, script: &str, files: &[(&str, &str)]) -> bool {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("packages/a/package.json");
        let manifest = serde_json::json!({
            "name": "a",
            "scripts": { "build": script },
            "dependencies": { "runner": specifier },
        })
        .to_string();
        for (path, content) in files
            .iter()
            .chain(&[("packages/a/package.json", manifest.as_str())])
        {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(unused_dep(
                &pkg_path, "runner",
            )),
        );
        let mut fixes = Vec::new();
        run_fix_deps(root, &results, OutputFormat::Json, false, &mut fixes);
        std::fs::read_to_string(&pkg_path).unwrap() == manifest
    }

    #[test]
    fn an_alias_from_a_catalog_is_withheld_for_the_binary_of_its_target() {
        let pnpm = "packages: ['packages/*']\ncatalog:\n  runner: npm:@acme/build@1\ncatalogs:\n  tools:\n    runner: npm:@acme/pack@1\n";
        let pnpm = [("pnpm-workspace.yaml", pnpm)];
        assert!(keeps_runner("catalog:", "wrap build", &pnpm));
        assert!(keeps_runner("catalog:tools", "wrap pack", &pnpm));
        assert!(!keeps_runner("catalog:tools", "wrap build", &pnpm));
        assert!(!keeps_runner("catalog:missing", "wrap build", &pnpm));
        let bun = r#"{"workspaces":{"packages":["packages/*"],"catalog":{"runner":"npm:@acme/build@1"}}}"#;
        assert!(keeps_runner(
            "catalog:",
            "wrap build",
            &[("package.json", bun)]
        ));
    }

    #[test]
    fn an_unrelated_package_with_the_name_of_an_alias_does_not_hide_the_alias() {
        let unrelated = (
            "packages/node_modules/runner/package.json",
            r#"{"name":"runner","bin":{"other":"./b.js"}}"#,
        );
        let alias = (
            "node_modules/runner/package.json",
            r#"{"name":"@acme/build","bin":{"acme":"./b.js"}}"#,
        );
        let spec = "npm:@acme/build@1";
        assert!(keeps_runner(spec, "wrap build", &[unrelated]));
        assert!(keeps_runner(spec, "wrap acme", &[unrelated, alias]));
        assert!(!keeps_runner(spec, "wrap build", &[unrelated, alias]));
        assert!(!keeps_runner("1.0.0", "wrap build", &[unrelated]));
        let unnamed = ("node_modules/runner/package.json", "{}");
        assert!(keeps_runner(spec, "wrap build", &[unnamed]));
        // Yarn writes a version range or a tag after `npm:`.
        assert!(keeps_runner("npm:^1.0.0", "wrap other", &[unrelated]));
        assert!(keeps_runner("npm:latest", "wrap other", &[unrelated]));
        assert!(!keeps_runner("npm:^1.0.0", "wrap runner", &[unrelated]));
    }

    #[test]
    fn a_manifest_with_a_byte_order_mark_still_names_its_binaries() {
        let installed = (
            "node_modules/runner/package.json",
            "\u{feff}{\"name\":\"runner\",\"bin\":{\"acme\":\"./b.js\"}}",
        );
        assert!(keeps_runner("1.0.0", "wrap acme", &[installed]));
    }

    #[test]
    fn a_dependency_whose_binary_no_script_names_is_removed() {
        for (package, script, installed) in [
            ("tool", "toolbox run ./src/tool.ts tool-extra", None),
            ("tool", r"wrap .\scripts\tool.cmd ./scripts/tool.exe", None),
            ("@org/tool", r"wrap .\node_modules\@other\tool", None),
            (
                "tool",
                "wrap toolbox.cmd tool.cmd.js tool.js tool.cmd.exe",
                None,
            ),
            (
                "tool",
                "wrap tool.cmd",
                Some(r#"{"name":"tool","bin":{"other":"./b.js"}}"#),
            ),
            (
                "tool",
                "custom-runner tool",
                Some(r#"{"name":"tool","version":"1.0.0"}"#),
            ),
            (
                "tool",
                "custom-runner tool",
                Some(r#"{"name":"tool","bin":{"other":"./b.js"}}"#),
            ),
        ] {
            let manifest = serde_json::json!({
                "scripts": { "build": script },
                "dependencies": { package: "1.0.0", "react": "1.0.0" },
            })
            .to_string();
            let (fix, removed) =
                fix_one_dependency(package, &manifest, installed, OutputFormat::Json);
            assert!(removed, "{script}: {fix}");
            assert_eq!(fix["applied"], true, "{script}: {fix}");
        }
    }

    #[test]
    fn dependency_fix_dry_run_does_not_modify_package_json() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        let original =
            r#"{"dependencies": {"lodash": "^4.0.0"}, "devDependencies": {"jest": "^29.0.0"}}"#;
        std::fs::write(&pkg_path, original).unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "lodash".into(),
                    location: fallow_types::results::DependencyLocation::Dependencies,
                    path: pkg_path.clone(),
                    line: 5,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );

        let mut fixes = Vec::new();
        run_fix_deps(root, &results, OutputFormat::Json, true, &mut fixes);

        assert_eq!(std::fs::read_to_string(&pkg_path).unwrap(), original);
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0]["type"], "remove_dependency");
        assert_eq!(fixes[0]["package"], "lodash");
    }

    #[test]
    fn dependency_fix_removes_unused_dep_from_package_json() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        std::fs::write(
            &pkg_path,
            r#"{"dependencies": {"lodash": "^4.0.0", "react": "^18.0.0"}}"#,
        )
        .unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "lodash".into(),
                    location: fallow_types::results::DependencyLocation::Dependencies,
                    path: pkg_path.clone(),
                    line: 5,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );

        let mut fixes = Vec::new();
        let had_error = run_fix_deps(root, &results, OutputFormat::Human, false, &mut fixes);

        assert!(!had_error);
        let content = std::fs::read_to_string(&pkg_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        let deps = parsed["dependencies"].as_object().unwrap();
        assert!(!deps.contains_key("lodash"));
        assert!(deps.contains_key("react"));
    }

    #[test]
    fn dependency_fix_preserves_manifest_changed_before_commit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        let original = r#"{"dependencies":{"lodash":"^4.0.0"}}"#;
        let external = r#"{"dependencies":{"react":"^18.0.0"}}"#;
        std::fs::write(&pkg_path, original).unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "lodash".into(),
                    location: fallow_types::results::DependencyLocation::Dependencies,
                    path: pkg_path.clone(),
                    line: 1,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );
        let hashes = CapturedHashes::default();
        let mut fixes = Vec::new();
        let mut plan = FixPlan::for_root(root).unwrap();
        apply_dependency_fixes(&mut DependencyFixInput {
            root,
            results: &results,
            hashes: &hashes,
            plan: &mut plan,
            output: OutputFormat::Json,
            dry_run: false,
            fixes: &mut fixes,
        });
        std::fs::write(&pkg_path, external).unwrap();

        let outcome = plan.commit();

        assert!(outcome.written.is_empty());
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(outcome.failed[0].0, pkg_path);
        assert_eq!(std::fs::read_to_string(&pkg_path).unwrap(), external);
    }

    #[test]
    fn dependency_fix_skips_dep_used_in_another_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("packages/shared/package.json");
        std::fs::create_dir_all(pkg_path.parent().unwrap()).unwrap();
        std::fs::write(
            &pkg_path,
            r#"{"dependencies": {"lodash-es": "^4.17.21", "react": "^18.0.0"}}"#,
        )
        .unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "lodash-es".into(),
                    location: fallow_types::results::DependencyLocation::Dependencies,
                    path: pkg_path.clone(),
                    line: 5,
                    used_in_workspaces: vec![root.join("packages/consumer")],
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );

        let mut fixes = Vec::new();
        let had_error = run_fix_deps(root, &results, OutputFormat::Human, false, &mut fixes);

        assert!(!had_error);
        assert!(fixes.is_empty());
        let content = std::fs::read_to_string(&pkg_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        let deps = parsed["dependencies"].as_object().unwrap();
        assert!(deps.contains_key("lodash-es"));
        assert!(deps.contains_key("react"));
    }

    #[test]
    fn dependency_fix_empty_results_returns_early() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let results = fallow_types::results::AnalysisResults::default();
        let mut fixes = Vec::new();
        let had_error = run_fix_deps(root, &results, OutputFormat::Human, false, &mut fixes);
        assert!(!had_error);
        assert!(fixes.is_empty());
    }

    #[test]
    fn dependency_fix_removes_dev_dependency() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        std::fs::write(
            &pkg_path,
            r#"{"bundleDependencies": true, "devDependencies": {"jest": "^29.0.0", "vitest": "^1.0.0"}}"#,
        )
        .unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dev_dependencies.push(
            fallow_types::output_dead_code::UnusedDevDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "jest".into(),
                    location: fallow_types::results::DependencyLocation::DevDependencies,
                    path: pkg_path.clone(),
                    line: 3,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );

        let mut fixes = Vec::new();
        let had_error = run_fix_deps(root, &results, OutputFormat::Human, false, &mut fixes);

        assert!(!had_error);
        let content = std::fs::read_to_string(&pkg_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        let dev_deps = parsed["devDependencies"].as_object().unwrap();
        assert!(!dev_deps.contains_key("jest"));
        assert!(dev_deps.contains_key("vitest"));
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0]["location"], "devDependencies");
        assert_eq!(fixes[0]["applied"], true);
    }

    #[test]
    fn dependency_fix_removes_optional_dependency() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        std::fs::write(
            &pkg_path,
            r#"{"optionalDependencies": {"sharp": "^0.33.0", "canvas": "^2.0.0"}}"#,
        )
        .unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_optional_dependencies.push(
            fallow_types::output_dead_code::UnusedOptionalDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "sharp".into(),
                    location: fallow_types::results::DependencyLocation::OptionalDependencies,
                    path: pkg_path.clone(),
                    line: 3,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );

        let mut fixes = Vec::new();
        let had_error = run_fix_deps(root, &results, OutputFormat::Human, false, &mut fixes);

        assert!(!had_error);
        let content = std::fs::read_to_string(&pkg_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        let opt_deps = parsed["optionalDependencies"].as_object().unwrap();
        assert!(!opt_deps.contains_key("sharp"));
        assert!(opt_deps.contains_key("canvas"));
    }

    #[test]
    fn dependency_fix_removes_from_multiple_sections() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        std::fs::write(
            &pkg_path,
            r#"{"dependencies": {"lodash": "^4.0.0"}, "devDependencies": {"jest": "^29.0.0"}}"#,
        )
        .unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "lodash".into(),
                    location: fallow_types::results::DependencyLocation::Dependencies,
                    path: pkg_path.clone(),
                    line: 3,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );
        results.unused_dev_dependencies.push(
            fallow_types::output_dead_code::UnusedDevDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "jest".into(),
                    location: fallow_types::results::DependencyLocation::DevDependencies,
                    path: pkg_path.clone(),
                    line: 5,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );

        let mut fixes = Vec::new();
        let had_error = run_fix_deps(root, &results, OutputFormat::Human, false, &mut fixes);

        assert!(!had_error);
        let content = std::fs::read_to_string(&pkg_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        let deps = parsed["dependencies"].as_object().unwrap();
        assert!(!deps.contains_key("lodash"));
        let dev_deps = parsed["devDependencies"].as_object().unwrap();
        assert!(!dev_deps.contains_key("jest"));
        assert_eq!(fixes.len(), 2);
    }

    #[test]
    fn dependency_fix_removes_last_dep_leaves_empty_object() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        std::fs::write(&pkg_path, r#"{"dependencies": {"lodash": "^4.0.0"}}"#).unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "lodash".into(),
                    location: fallow_types::results::DependencyLocation::Dependencies,
                    path: pkg_path.clone(),
                    line: 3,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );

        let mut fixes = Vec::new();
        let had_error = run_fix_deps(root, &results, OutputFormat::Human, false, &mut fixes);

        assert!(!had_error);
        let content = std::fs::read_to_string(&pkg_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        let deps = parsed["dependencies"].as_object().unwrap();
        assert!(deps.is_empty());
    }

    #[test]
    fn dependency_fix_dep_not_in_package_json() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        let original = r#"{"dependencies": {"react": "^18.0.0"}}"#;
        std::fs::write(&pkg_path, original).unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "nonexistent".into(),
                    location: fallow_types::results::DependencyLocation::Dependencies,
                    path: pkg_path,
                    line: 3,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );

        let mut fixes = Vec::new();
        let had_error = run_fix_deps(root, &results, OutputFormat::Human, false, &mut fixes);

        assert!(!had_error);
        assert!(fixes.is_empty());
    }

    #[test]
    fn dependency_fix_dry_run_with_human_output() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        let original = r#"{"dependencies": {"lodash": "^4.0.0"}}"#;
        std::fs::write(&pkg_path, original).unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "lodash".into(),
                    location: fallow_types::results::DependencyLocation::Dependencies,
                    path: pkg_path.clone(),
                    line: 3,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );

        let mut fixes = Vec::new();
        run_fix_deps(root, &results, OutputFormat::Human, true, &mut fixes);

        assert_eq!(std::fs::read_to_string(&pkg_path).unwrap(), original);
        assert_eq!(fixes.len(), 1);
        assert!(fixes[0].get("applied").is_none());
    }

    #[test]
    fn dependency_fix_invalid_json_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        std::fs::write(&pkg_path, "not valid json").unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "lodash".into(),
                    location: fallow_types::results::DependencyLocation::Dependencies,
                    path: pkg_path,
                    line: 3,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );

        let mut fixes = Vec::new();
        let had_error = run_fix_deps(root, &results, OutputFormat::Human, false, &mut fixes);

        assert!(!had_error);
        assert!(fixes.is_empty());
    }

    #[test]
    fn dependency_fix_nonexistent_package_json_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json"); // Does not exist

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "lodash".into(),
                    location: fallow_types::results::DependencyLocation::Dependencies,
                    path: pkg_path,
                    line: 3,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );

        let mut fixes = Vec::new();
        let had_error = run_fix_deps(root, &results, OutputFormat::Human, false, &mut fixes);

        assert!(!had_error);
        assert!(fixes.is_empty());
    }

    #[test]
    fn dependency_fix_missing_section_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        let original = r#"{"name": "test"}"#;
        std::fs::write(&pkg_path, original).unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "lodash".into(),
                    location: fallow_types::results::DependencyLocation::Dependencies,
                    path: pkg_path,
                    line: 3,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );

        let mut fixes = Vec::new();
        let had_error = run_fix_deps(root, &results, OutputFormat::Human, false, &mut fixes);

        assert!(!had_error);
        assert!(fixes.is_empty());
    }

    #[test]
    fn dependency_fix_preserves_missing_trailing_newline() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        std::fs::write(
            &pkg_path,
            r#"{"dependencies": {"lodash": "^4.0.0", "react": "^18.0.0"}}"#,
        )
        .unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                UnusedDependency {
                    package_name: "lodash".into(),
                    location: fallow_types::results::DependencyLocation::Dependencies,
                    path: pkg_path.clone(),
                    line: 3,
                    used_in_workspaces: Vec::new(),
                    declared_and_imported_in: Vec::new(),
                },
            ),
        );

        let mut fixes = Vec::new();
        run_fix_deps(root, &results, OutputFormat::Human, false, &mut fixes);

        let content = std::fs::read_to_string(&pkg_path).unwrap();
        assert_eq!(content, r#"{"dependencies": { "react": "^18.0.0"}}"#);
    }

    /// Every `remove_dependency` entry, in all three of its states, must report
    /// the manifest the same way `remove_export` reports a source file: as a
    /// project-relative path. An agent consuming one `fixes` array cannot be
    /// asked to guess which entries are relative to the project and which are
    /// absolute on the machine that ran the analysis.
    #[test]
    fn every_dependency_entry_reports_a_project_relative_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_dir = root.join("packages").join("app");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        let pkg_path = pkg_dir.join("package.json");

        for (dry_run, caveated) in [(true, false), (false, false), (true, true)] {
            std::fs::write(&pkg_path, r#"{"dependencies": {"lodash": "^4.0.0"}}"#).unwrap();

            let mut results = fallow_types::results::AnalysisResults::default();
            let mut finding = fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(
                unused_dep(&pkg_path, "lodash"),
            );
            if caveated {
                finding.reachability_caveats = vec![ReachabilityCaveat::IncompleteImportGraph];
            }
            results.unused_dependencies.push(finding);

            let mut fixes = Vec::new();
            run_fix_deps(root, &results, OutputFormat::Json, dry_run, &mut fixes);

            assert_eq!(fixes.len(), 1, "dry_run={dry_run} caveated={caveated}");
            assert_eq!(
                fixes[0]["file"], "packages/app/package.json",
                "dry_run={dry_run} caveated={caveated}: {}",
                fixes[0]
            );
        }
    }

    /// Relativizing the reported path must not disturb the private correlation
    /// field the applier matches on, which is an absolute host path.
    #[test]
    fn the_applied_entry_keeps_an_absolute_private_target() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_path = root.join("package.json");
        std::fs::write(&pkg_path, r#"{"dependencies": {"lodash": "^4.0.0"}}"#).unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        results.unused_dependencies.push(
            fallow_types::output_dead_code::UnusedDependencyFinding::with_actions(unused_dep(
                &pkg_path, "lodash",
            )),
        );

        let mut fixes = Vec::new();
        run_fix_deps(root, &results, OutputFormat::Json, false, &mut fixes);

        assert_eq!(fixes[0]["file"], "package.json");
        assert_eq!(
            fixes[0]["__target"],
            serde_json::json!(pkg_path.display().to_string()),
            "the applier resolves the real file through __target"
        );
    }

    /// A manifest outside the project root has no relative form. Reporting the
    /// absolute path is better than reporting a wrong relative one, so the
    /// fallback must be the path itself rather than a truncated stem.
    #[test]
    fn a_manifest_outside_the_root_keeps_its_full_path() {
        let outside = Path::new("/elsewhere/package.json");
        assert_eq!(
            relative_package_path(Path::new("/project"), outside),
            "/elsewhere/package.json"
        );
    }

    #[test]
    fn incomplete_peer_caveat_withholds_dependency_with_install_guidance() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();
        let pkg_path = root.join("package.json");
        let original = r#"{"devDependencies": {"esbuild": "^0.25.0"}}"#;
        std::fs::write(&pkg_path, original).unwrap();

        let mut results = fallow_types::results::AnalysisResults::default();
        let mut finding = fallow_types::output_dead_code::UnusedDevDependencyFinding::with_actions(
            UnusedDependency {
                package_name: "esbuild".into(),
                location: fallow_types::results::DependencyLocation::DevDependencies,
                path: pkg_path.clone(),
                line: 1,
                used_in_workspaces: Vec::new(),
                declared_and_imported_in: Vec::new(),
            },
        );
        finding.reachability_caveats = vec![ReachabilityCaveat::IncompletePeerDependencies];
        results.unused_dev_dependencies.push(finding);

        let mut fixes = Vec::new();
        let mut plan = FixPlan::for_root(root).unwrap();
        let hashes = CapturedHashes::default();
        apply_dependency_fixes(&mut DependencyFixInput {
            root,
            results: &results,
            hashes: &hashes,
            plan: &mut plan,
            output: OutputFormat::Human,
            dry_run: true,
            fixes: &mut fixes,
        });

        assert_eq!(std::fs::read_to_string(&pkg_path).unwrap(), original);
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0]["skipped"], true);
        assert_eq!(
            fixes[0]["reachability_caveats"],
            serde_json::json!(["incomplete-peer-dependencies"])
        );
        assert!(
            fixes[0]["help"]
                .as_str()
                .is_some_and(|help| help.contains("pnpm install") && help.contains("peer")),
            "{}",
            fixes[0]
        );
        assert!(
            plan.messages
                .iter()
                .any(|message| message.contains("peer dependency")),
            "{:?}",
            plan.messages
        );
    }
}
