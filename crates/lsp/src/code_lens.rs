use std::path::{Path, PathBuf};

use ls_types::{ClientCapabilities, CodeLens, Command, Position, Range, Uri};
use serde::Serialize;

use crate::editor::{
    EditorAnalysisResults as AnalysisResults,
    EditorInlineComplexityExceeded as InlineComplexityExceeded,
    EditorInlineComplexityFinding as InlineComplexityFinding,
};

use crate::document_state::{
    Documents, WorkspaceRootAlias, logical_uri_with_alias, navigation_uri,
};
use crate::position::PositionMapper;
use crate::publish::ClientSpellings;

const NOOP_COMMAND: &str = "fallow.noop";
const SHOW_REFERENCES_COMMAND: &str = "fallow.showReferences";

/// The lens commands that the client registers itself. The server has no
/// `executeCommandProvider`, so it can name only these commands.
///
/// A client lists them in `capabilities.experimental.commands.commands`, the
/// shape that other language servers use for client-side commands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LensCommands {
    show_references: bool,
    noop: bool,
}

impl LensCommands {
    #[must_use]
    pub fn from_client(capabilities: &ClientCapabilities) -> Self {
        let supported = capabilities
            .experimental
            .as_ref()
            .and_then(|experimental| experimental.pointer("/commands/commands"))
            .and_then(serde_json::Value::as_array);
        let supports = |name: &str| {
            supported.is_some_and(|commands| {
                commands
                    .iter()
                    .any(|command| command.as_str() == Some(name))
            })
        };
        Self {
            show_references: supports(SHOW_REFERENCES_COMMAND),
            noop: supports(NOOP_COMMAND),
        }
    }

    /// The command of a lens that only shows its title. The empty command is
    /// the convention for a client without a command for it: the editor shows
    /// the title and has nothing to run.
    fn descriptive(self) -> String {
        if self.noop {
            NOOP_COMMAND.to_string()
        } else {
            String::new()
        }
    }
}

fn complexity_exceeded_label(exceeded: InlineComplexityExceeded) -> &'static str {
    match exceeded {
        InlineComplexityExceeded::Cyclomatic => "cyclomatic",
        InlineComplexityExceeded::Cognitive => "cognitive",
        InlineComplexityExceeded::CyclomaticAndCognitive => "cyclomatic, cognitive",
    }
}

/// Typed input for building Code Lens items from editor analysis state.
#[derive(Clone, Copy)]
pub struct CodeLensInput<'a> {
    pub results: &'a AnalysisResults,
    pub complexity: &'a [InlineComplexityFinding],
    pub file_path: &'a Path,
    pub document_uri: &'a Uri,
    pub root_alias: Option<&'a WorkspaceRootAlias>,
    pub open_documents: Option<&'a Documents>,
    pub client_spellings: Option<&'a ClientSpellings>,
    /// The commands that a lens can name.
    pub commands: LensCommands,
}

impl<'a> CodeLensInput<'a> {
    #[must_use]
    pub const fn new(
        results: &'a AnalysisResults,
        complexity: &'a [InlineComplexityFinding],
        file_path: &'a Path,
        document_uri: &'a Uri,
    ) -> Self {
        Self {
            results,
            complexity,
            file_path,
            document_uri,
            root_alias: None,
            open_documents: None,
            client_spellings: None,
            commands: LensCommands {
                show_references: false,
                noop: false,
            },
        }
    }

    #[must_use]
    pub const fn with_commands(mut self, commands: LensCommands) -> Self {
        self.commands = commands;
        self
    }

    #[must_use]
    pub const fn with_uri_mapping(
        mut self,
        root_alias: Option<&'a WorkspaceRootAlias>,
        open_documents: &'a Documents,
        client_spellings: &'a ClientSpellings,
    ) -> Self {
        self.root_alias = root_alias;
        self.open_documents = Some(open_documents);
        self.client_spellings = Some(client_spellings);
        self
    }
}

/// Owned per-file snapshot for building Code Lens items on a blocking thread.
///
/// Captures only the findings for one file and pre-resolves reference URIs
/// under short async read locks so `PositionMapper` disk reads run off the
/// Tokio runtime worker threads.
pub struct CodeLensSnapshot {
    export_usages: Vec<ExportUsageLensData>,
    complexity: Vec<InlineComplexityFinding>,
    react_components: Vec<crate::editor::editor_results::ReactComponentIntel>,
    document_uri: Uri,
    commands: LensCommands,
    open_file_text: Option<(PathBuf, String)>,
}

struct ExportUsageLensData {
    path: PathBuf,
    line: u32,
    col: u32,
    reference_count: usize,
    references: Vec<ResolvedReferenceLocation>,
}

struct ResolvedReferenceLocation {
    path: PathBuf,
    uri: Uri,
    line: u32,
    col: u32,
}

impl CodeLensSnapshot {
    /// Extract all Code Lens inputs for `input.file_path` into an owned value.
    #[must_use]
    pub fn from_input(input: CodeLensInput<'_>, open_file_text: Option<String>) -> Self {
        let export_usages = input
            .results
            .export_usages
            .iter()
            // An export without importers gets no lens: the unused-export
            // diagnostic already reports it, and a "0" lens repeats that finding.
            .filter(|usage| usage.path == input.file_path && usage.reference_count > 0)
            .map(|usage| ExportUsageLensData {
                path: usage.path.clone(),
                line: usage.line,
                col: usage.col,
                reference_count: usage.reference_count,
                references: usage
                    .reference_locations
                    .iter()
                    .filter_map(|loc| resolve_reference_location(loc, &input))
                    .collect(),
            })
            .collect();
        let complexity = input
            .complexity
            .iter()
            .filter(|finding| finding.path == input.file_path)
            .cloned()
            .collect();
        let react_components = input
            .results
            .react_component_intel
            .iter()
            .filter(|intel| intel.path == input.file_path)
            .cloned()
            .collect();

        Self {
            export_usages,
            complexity,
            react_components,
            document_uri: input.document_uri.clone(),
            commands: input.commands,
            open_file_text: open_file_text.map(|text| (input.file_path.to_path_buf(), text)),
        }
    }

    /// Returns true when the file has no Code Lens candidates.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.export_usages.is_empty()
            && self.complexity.is_empty()
            && self.react_components.is_empty()
    }

    /// Build Code Lens items, performing UTF-16 column lookups via `PositionMapper`.
    #[must_use]
    pub fn build(self) -> Vec<CodeLens> {
        let mut mapper = PositionMapper::default();
        if let Some((path, text)) = self.open_file_text {
            mapper.insert_text(path, text);
        }
        let mut lenses: Vec<CodeLens> = self
            .export_usages
            .iter()
            .map(|usage| {
                export_usage_code_lens(usage, &self.document_uri, self.commands, &mut mapper)
            })
            .collect();
        lenses.extend(
            self.complexity
                .iter()
                .map(|finding| complexity_code_lens(finding, self.commands, &mut mapper)),
        );
        lenses.extend(
            self.react_components
                .iter()
                .map(|intel| react_component_code_lens(intel, self.commands, &mut mapper)),
        );
        lenses
    }
}

/// Build Code Lens items for a file. Each lens above an export declaration
/// shows the number of files that import it.
#[cfg(test)]
pub fn build_code_lenses(input: CodeLensInput<'_>) -> Vec<CodeLens> {
    CodeLensSnapshot::from_input(input, None).build()
}

#[cfg(test)]
fn build_code_lenses_for_test(
    results: &AnalysisResults,
    complexity: &[InlineComplexityFinding],
    file_path: &Path,
    document_uri: &Uri,
) -> Vec<CodeLens> {
    build_code_lenses(
        CodeLensInput::new(results, complexity, file_path, document_uri).with_commands(
            LensCommands {
                show_references: true,
                noop: true,
            },
        ),
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ReferenceCommandPosition {
    line: u32,
    character: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ReferenceCommandRange {
    start: ReferenceCommandPosition,
    end: ReferenceCommandPosition,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ReferenceLocationPayload {
    uri: String,
    range: ReferenceCommandRange,
}

fn react_component_code_lens(
    intel: &crate::editor::editor_results::ReactComponentIntel,
    commands: LensCommands,
    mapper: &mut PositionMapper,
) -> CodeLens {
    let position = Position {
        line: intel.anchor_line.saturating_sub(1),
        character: mapper.utf16_col(
            &intel.path,
            intel.anchor_line.saturating_sub(1),
            intel.anchor_col,
        ),
    };
    CodeLens {
        range: Range {
            start: position,
            end: position,
        },
        command: Some(Command {
            title: react_component_lens_title(intel),
            command: commands.descriptive(),
            arguments: None,
        }),
        data: None,
    }
}

/// Compose the component summary title from the non-zero segments:
/// `rendered 12x (8 parents) · 5 props · 9 hooks (4 state, 3 effect, ...)`.
/// A segment whose count is zero is omitted (no `· 0 props`); singular/plural is
/// honored (`1 prop`, `1 parent`). A component with no render sites, no props,
/// and no hooks falls back to a bare `component` label so the lens is never
/// empty.
fn react_component_lens_title(
    intel: &crate::editor::editor_results::ReactComponentIntel,
) -> String {
    let mut segments: Vec<String> = Vec::new();

    if intel.render_sites > 0 {
        let parents = pluralize(intel.distinct_parents, "parent");
        segments.push(format!("rendered {}x ({parents})", intel.render_sites));
    }
    if intel.prop_count > 0 {
        segments.push(pluralize(u32::from(intel.prop_count), "prop"));
    }

    if let Some(hooks) = react_hook_segment(&intel.hooks) {
        segments.push(hooks);
    }

    if segments.is_empty() {
        return "component".to_string();
    }
    segments.join(" · ")
}

/// Build the `N hooks (a state, b effect, ...)` segment, or `None` when the
/// component uses no hooks. Each kind sub-count is omitted when zero.
///
/// Shared with the hover summary (`crate::hover::react_component_summary`) so
/// the lens title and the hover line cannot describe the same
/// `ReactComponentIntel` differently.
pub fn react_hook_segment(
    hooks: &crate::editor::editor_results::ReactHookSummary,
) -> Option<String> {
    let total = u32::from(hooks.state)
        + u32::from(hooks.effect)
        + u32::from(hooks.memo)
        + u32::from(hooks.callback)
        + u32::from(hooks.builtin)
        + u32::from(hooks.custom);
    if total == 0 {
        return None;
    }

    let mut breakdown: Vec<String> = Vec::new();
    for (count, label) in [
        (hooks.state, "state"),
        (hooks.effect, "effect"),
        (hooks.memo, "memo"),
        (hooks.callback, "callback"),
        (hooks.builtin, "builtin"),
        (hooks.custom, "custom"),
    ] {
        if count > 0 {
            breakdown.push(format!("{count} {label}"));
        }
    }

    let head = pluralize(total, "hook");
    if breakdown.is_empty() {
        Some(head)
    } else {
        Some(format!("{head} ({})", breakdown.join(", ")))
    }
}

/// `count + " " + noun`, appending `s` when the count is not 1.
///
/// Shared with the hover summary so both React surfaces pluralize identically.
pub fn pluralize(count: u32, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

fn resolve_reference_location(
    loc: &crate::editor::editor_results::ReferenceLocation,
    input: &CodeLensInput<'_>,
) -> Option<ResolvedReferenceLocation> {
    let key = Uri::from_file_path(&loc.path)?;
    let uri = match (input.open_documents, input.client_spellings) {
        (Some(open_documents), Some(spellings)) => {
            navigation_uri(&key, open_documents, spellings, input.root_alias)
        }
        _ => logical_uri_with_alias(&key, input.root_alias),
    };
    Some(ResolvedReferenceLocation {
        path: loc.path.clone(),
        uri,
        line: loc.line,
        col: loc.col,
    })
}

fn export_usage_code_lens(
    usage: &ExportUsageLensData,
    document_uri: &Uri,
    commands: LensCommands,
    mapper: &mut PositionMapper,
) -> CodeLens {
    let line = usage.line.saturating_sub(1);
    // "imported by", not "references": the TypeScript lens also says
    // "references" but counts every use, also uses in the same file. Fallow
    // counts distinct importing files, so a different word avoids two
    // different numbers under one name.
    let title = if usage.reference_count == 1 {
        "imported by 1 file".to_string()
    } else {
        format!("imported by {} files", usage.reference_count)
    };
    let export_position = Position {
        line,
        character: mapper.utf16_col(&usage.path, line, usage.col),
    };
    let ref_locations: Vec<ReferenceLocationPayload> = usage
        .references
        .iter()
        .map(|loc| reference_location_payload(loc, mapper))
        .collect();
    let (command_name, arguments) =
        reference_command(document_uri, export_position, &ref_locations, commands);

    CodeLens {
        range: Range {
            start: export_position,
            end: export_position,
        },
        command: Some(Command {
            title,
            command: command_name,
            arguments,
        }),
        data: None,
    }
}

fn reference_location_payload(
    loc: &ResolvedReferenceLocation,
    mapper: &mut PositionMapper,
) -> ReferenceLocationPayload {
    let ref_line = loc.line.saturating_sub(1);
    let position = ReferenceCommandPosition {
        line: ref_line,
        character: mapper.utf16_col(&loc.path, ref_line, loc.col),
    };
    ReferenceLocationPayload {
        uri: loc.uri.as_str().to_string(),
        range: ReferenceCommandRange {
            start: position.clone(),
            end: position,
        },
    }
}

fn reference_command(
    document_uri: &Uri,
    export_position: Position,
    ref_locations: &[ReferenceLocationPayload],
    commands: LensCommands,
) -> (String, Option<Vec<serde_json::Value>>) {
    if ref_locations.is_empty() || !commands.show_references {
        return (commands.descriptive(), None);
    }

    (
        SHOW_REFERENCES_COMMAND.to_string(),
        reference_command_arguments(document_uri, export_position, ref_locations),
    )
}

fn reference_command_arguments(
    document_uri: &Uri,
    export_position: Position,
    ref_locations: &[ReferenceLocationPayload],
) -> Option<Vec<serde_json::Value>> {
    let export_position = ReferenceCommandPosition {
        line: export_position.line,
        character: export_position.character,
    };
    Some(vec![
        serde_json::to_value(document_uri.as_str()).ok()?,
        serde_json::to_value(export_position).ok()?,
        serde_json::to_value(ref_locations).ok()?,
    ])
}

fn complexity_code_lens(
    finding: &InlineComplexityFinding,
    commands: LensCommands,
    mapper: &mut PositionMapper,
) -> CodeLens {
    let line = finding.line.saturating_sub(1);
    let position = Position {
        line,
        character: mapper.utf16_col(&finding.path, line, finding.col),
    };
    CodeLens {
        range: Range {
            start: position,
            end: position,
        },
        command: Some(Command {
            title: format!(
                "{} complexity: {} cyc, {} cog ({})",
                finding.name,
                finding.cyclomatic,
                finding.cognitive,
                complexity_exceeded_label(finding.exceeded)
            ),
            command: commands.descriptive(),
            arguments: None,
        }),
        data: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use crate::editor::editor_results::{
        ExportUsage, ReactComponentIntel, ReactHookSummary, ReactPropIntel, ReferenceLocation,
    };

    fn react_intel(path: PathBuf) -> ReactComponentIntel {
        ReactComponentIntel {
            path,
            component_name: "Card".to_string(),
            anchor_line: 7,
            anchor_col: 13,
            render_sites: 12,
            distinct_parents: 8,
            prop_count: 5,
            hooks: ReactHookSummary {
                state: 4,
                effect: 3,
                memo: 1,
                callback: 1,
                builtin: 0,
                custom: 0,
            },
            props: vec![ReactPropIntel {
                name: "title".to_string(),
                anchor_line: 7,
                anchor_col: 2,
                used_in_body: true,
                passed_from_sites: 3,
                drill: None,
            }],
        }
    }

    fn test_root() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from("C:\\project")
        } else {
            PathBuf::from("/project")
        }
    }

    #[test]
    fn no_lenses_for_unrelated_file() {
        let root = test_root();
        let mod_path = root.join("src/mod.ts");
        let mut results = AnalysisResults::default();
        results.export_usages.push(ExportUsage {
            path: root.join("src/other.ts"),
            export_name: "foo".to_string(),
            line: 1,
            col: 0,
            reference_count: 3,
            reference_locations: vec![],
        });

        let uri = Uri::from_file_path(&mod_path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &[], &mod_path, &uri);
        assert!(lenses.is_empty());
    }

    #[test]
    fn zero_references_shows_no_lens() {
        let root = test_root();
        let utils_path = root.join("src/utils.ts");
        let mut results = AnalysisResults::default();
        results.export_usages.push(ExportUsage {
            path: utils_path.clone(),
            export_name: "unused".to_string(),
            line: 1,
            col: 0,
            reference_count: 0,
            reference_locations: vec![],
        });

        let uri = Uri::from_file_path(&utils_path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &[], &utils_path, &uri);
        assert!(
            lenses.is_empty(),
            "the unused-export diagnostic already reports an export without importers"
        );
    }

    #[test]
    fn lens_position_matches_export_span() {
        let root = test_root();
        let utils_path = root.join("src/utils.ts");
        let mut results = AnalysisResults::default();
        results.export_usages.push(ExportUsage {
            path: utils_path.clone(),
            export_name: "myExport".to_string(),
            line: 15, // 1-based
            col: 4,
            reference_count: 2,
            reference_locations: vec![],
        });

        let uri = Uri::from_file_path(&utils_path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &[], &utils_path, &uri);
        assert_eq!(lenses.len(), 1);

        assert_eq!(lenses[0].range.start.line, 14);
        assert_eq!(lenses[0].range.start.character, 4);
        assert_eq!(lenses[0].range.end.line, 14);
        assert_eq!(lenses[0].range.end.character, 4);
    }

    /// An editor without the commands of the VS Code extension gets each lens
    /// with its title and no command that it cannot run (#7120).
    #[test]
    fn a_client_gets_only_the_commands_that_it_lists() {
        let commands = |experimental: serde_json::Value| {
            LensCommands::from_client(&ClientCapabilities {
                experimental: Some(experimental),
                ..ClientCapabilities::default()
            })
        };
        let none = LensCommands::from_client(&ClientCapabilities::default());
        let only_noop = commands(serde_json::json!({
            "commands": { "commands": ["other.showReferences", "fallow.noop"] }
        }));
        let both = commands(serde_json::json!({
            "commands": { "commands": ["fallow.noop", "fallow.showReferences"] }
        }));
        assert_eq!(commands(serde_json::json!({ "commands": true })), none);

        let root = test_root();
        let path = root.join("src/Card.tsx");
        let mut results = AnalysisResults::default();
        results
            .react_component_intel
            .push(react_intel(path.clone()));
        results.export_usages.push(ExportUsage {
            path: path.clone(),
            export_name: "Card".to_string(),
            line: 7,
            col: 13,
            reference_count: 1,
            reference_locations: vec![ReferenceLocation {
                path: root.join("src/app.ts"),
                line: 3,
                col: 10,
            }],
        });
        let complexity = [InlineComplexityFinding {
            path: path.clone(),
            name: "Card".to_string(),
            line: 7,
            col: 13,
            cyclomatic: 31,
            cognitive: 26,
            exceeded: InlineComplexityExceeded::Cyclomatic,
        }];
        let uri = Uri::from_file_path(&path).unwrap();

        for (commands, expected) in [
            (none, ["", "", ""]),
            (only_noop, ["fallow.noop"; 3]),
            (
                both,
                ["fallow.showReferences", "fallow.noop", "fallow.noop"],
            ),
        ] {
            let lenses = build_code_lenses(
                CodeLensInput::new(&results, &complexity, &path, &uri).with_commands(commands),
            );
            let sent: Vec<&Command> = lenses
                .iter()
                .map(|lens| lens.command.as_ref().expect("a lens has a title"))
                .collect();
            let names: Vec<&str> = sent
                .iter()
                .map(|command| command.command.as_str())
                .collect();
            assert_eq!(names, expected);
            assert_eq!(sent[0].title, "imported by 1 file");
            assert_eq!(sent[0].arguments.is_some(), commands.show_references);
            assert!(sent.iter().all(|command| !command.title.is_empty()));
        }
    }

    #[test]
    fn noop_command_when_no_reference_locations() {
        let root = test_root();
        let utils_path = root.join("src/utils.ts");
        let mut results = AnalysisResults::default();
        results.export_usages.push(ExportUsage {
            path: utils_path.clone(),
            export_name: "x".to_string(),
            line: 1,
            col: 0,
            reference_count: 3,
            reference_locations: vec![],
        });

        let uri = Uri::from_file_path(&utils_path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &[], &utils_path, &uri);
        assert_eq!(lenses.len(), 1);

        let cmd = lenses[0].command.as_ref().unwrap();
        assert_eq!(cmd.command, "fallow.noop");
        assert!(cmd.arguments.is_none());
    }

    #[test]
    fn show_references_command_with_reference_locations() {
        let root = test_root();
        let utils_path = root.join("src/utils.ts");
        let mut results = AnalysisResults::default();
        results.export_usages.push(ExportUsage {
            path: utils_path.clone(),
            export_name: "helper".to_string(),
            line: 5,
            col: 7,
            reference_count: 2,
            reference_locations: vec![
                ReferenceLocation {
                    path: root.join("src/app.ts"),
                    line: 3,
                    col: 10,
                },
                ReferenceLocation {
                    path: root.join("src/main.ts"),
                    line: 8,
                    col: 0,
                },
            ],
        });

        let uri = Uri::from_file_path(&utils_path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &[], &utils_path, &uri);
        assert_eq!(lenses.len(), 1);

        let cmd = lenses[0].command.as_ref().unwrap();
        assert_eq!(cmd.command, "fallow.showReferences");

        let args = cmd.arguments.as_ref().unwrap();
        assert_eq!(args.len(), 3);

        assert_eq!(args[0], serde_json::json!(uri.as_str()));
        assert_eq!(args[1]["line"], 4); // 1-based 5 → 0-based 4
        assert_eq!(args[1]["character"], 7);
        let ref_locs = args[2].as_array().unwrap();
        assert_eq!(ref_locs.len(), 2);
        let app_uri = Uri::from_file_path(root.join("src/app.ts")).unwrap();
        assert_eq!(ref_locs[0]["uri"], app_uri.as_str());
        assert_eq!(ref_locs[0]["range"]["start"]["line"], 2);
        assert_eq!(ref_locs[0]["range"]["start"]["character"], 10);
    }

    #[test]
    fn multiple_exports_produce_multiple_lenses() {
        let root = test_root();
        let mut results = AnalysisResults::default();
        let path = root.join("src/utils.ts");
        results.export_usages.push(ExportUsage {
            path: path.clone(),
            export_name: "foo".to_string(),
            line: 1,
            col: 0,
            reference_count: 1,
            reference_locations: vec![],
        });
        results.export_usages.push(ExportUsage {
            path: path.clone(),
            export_name: "bar".to_string(),
            line: 10,
            col: 0,
            reference_count: 3,
            reference_locations: vec![],
        });
        results.export_usages.push(ExportUsage {
            path: path.clone(),
            export_name: "baz".to_string(),
            line: 20,
            col: 0,
            reference_count: 0,
            reference_locations: vec![],
        });

        let uri = Uri::from_file_path(&path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &[], &path, &uri);
        assert_eq!(lenses.len(), 2);

        let titles: Vec<&str> = lenses
            .iter()
            .map(|l| l.command.as_ref().unwrap().title.as_str())
            .collect();
        assert_eq!(titles, vec!["imported by 1 file", "imported by 3 files"]);

        let lines: Vec<u32> = lenses.iter().map(|l| l.range.start.line).collect();
        assert_eq!(lines, vec![0, 9]);
    }

    #[test]
    fn line_zero_saturates_correctly() {
        let root = test_root();
        let edge_path = root.join("src/edge.ts");
        let mut results = AnalysisResults::default();
        results.export_usages.push(ExportUsage {
            path: edge_path.clone(),
            export_name: "x".to_string(),
            line: 0,
            col: 0,
            reference_count: 1,
            reference_locations: vec![],
        });

        let uri = Uri::from_file_path(&edge_path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &[], &edge_path, &uri);
        assert_eq!(lenses.len(), 1);
        assert_eq!(lenses[0].range.start.line, 0);
    }

    #[test]
    fn reference_locations_with_mixed_valid_invalid_paths() {
        let root = test_root();
        let utils_path = root.join("src/utils.ts");
        let mut results = AnalysisResults::default();
        results.export_usages.push(ExportUsage {
            path: utils_path.clone(),
            export_name: "helper".to_string(),
            line: 5,
            col: 7,
            reference_count: 2,
            reference_locations: vec![
                ReferenceLocation {
                    path: root.join("src/app.ts"),
                    line: 3,
                    col: 10,
                },
                ReferenceLocation {
                    path: std::path::PathBuf::new(),
                    line: 1,
                    col: 0,
                },
            ],
        });

        let uri = Uri::from_file_path(&utils_path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &[], &utils_path, &uri);
        assert_eq!(lenses.len(), 1);

        let cmd = lenses[0].command.as_ref().unwrap();
        assert_eq!(cmd.command, "fallow.showReferences");

        let args = cmd.arguments.as_ref().unwrap();
        let ref_locs = args[2].as_array().unwrap();
        assert_eq!(ref_locs.len(), 1);
    }

    #[test]
    fn complexity_lens_is_anchored_to_function_start() {
        let root = test_root();
        let utils_path = root.join("src/utils.ts");
        let results = AnalysisResults::default();
        let complexity = vec![InlineComplexityFinding {
            path: utils_path.clone(),
            name: "parseConfig".to_string(),
            line: 12,
            col: 2,
            cyclomatic: 31,
            cognitive: 26,
            exceeded: InlineComplexityExceeded::CyclomaticAndCognitive,
        }];

        let uri = Uri::from_file_path(&utils_path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &complexity, &utils_path, &uri);

        assert_eq!(lenses.len(), 1);
        assert_eq!(lenses[0].range.start.line, 11);
        assert_eq!(lenses[0].range.start.character, 2);
        let command = lenses[0].command.as_ref().expect("complexity lens command");
        assert_eq!(command.command, "fallow.noop");
        assert_eq!(
            command.title,
            "parseConfig complexity: 31 cyc, 26 cog (cyclomatic, cognitive)"
        );
    }

    #[test]
    fn complexity_lens_uses_utf16_columns() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path();
        let path = root.join("src/non_ascii.ts");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        let source = "const emoji = \"🎉\"; function parseConfig() {}\n";
        std::fs::write(&path, source).expect("write fixture");
        let byte_col = source.find("parseConfig").expect("parseConfig") as u32;
        let utf16_col = source[..byte_col as usize].encode_utf16().count() as u32;
        let results = AnalysisResults::default();
        let complexity = vec![InlineComplexityFinding {
            path: path.clone(),
            name: "parseConfig".to_string(),
            line: 1,
            col: byte_col,
            cyclomatic: 31,
            cognitive: 26,
            exceeded: InlineComplexityExceeded::CyclomaticAndCognitive,
        }];

        let uri = Uri::from_file_path(&path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &complexity, &path, &uri);

        assert_eq!(lenses.len(), 1);
        assert_eq!(lenses[0].range.start.character, utf16_col);
        assert_eq!(lenses[0].range.end.character, utf16_col);
    }

    #[test]
    fn complexity_lens_ignores_unrelated_file() {
        let root = test_root();
        let utils_path = root.join("src/utils.ts");
        let other_path = root.join("src/other.ts");
        let results = AnalysisResults::default();
        let complexity = vec![InlineComplexityFinding {
            path: other_path,
            name: "parseConfig".to_string(),
            line: 12,
            col: 2,
            cyclomatic: 31,
            cognitive: 26,
            exceeded: InlineComplexityExceeded::CyclomaticAndCognitive,
        }];

        let uri = Uri::from_file_path(&utils_path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &complexity, &utils_path, &uri);

        assert!(lenses.is_empty());
    }

    #[test]
    fn react_component_lens_full_summary() {
        let root = test_root();
        let path = root.join("src/Card.tsx");
        let mut results = AnalysisResults::default();
        results
            .react_component_intel
            .push(react_intel(path.clone()));

        let uri = Uri::from_file_path(&path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &[], &path, &uri);
        assert_eq!(lenses.len(), 1);

        let cmd = lenses[0].command.as_ref().unwrap();
        assert_eq!(
            cmd.title,
            "rendered 12x (8 parents) · 5 props · 9 hooks (4 state, 3 effect, 1 memo, 1 callback)"
        );
        // Anchored at the component definition (1-based line 7 -> 0-based 6).
        assert_eq!(lenses[0].range.start.line, 6);
        assert_eq!(lenses[0].range.start.character, 13);
        assert_eq!(cmd.command, "fallow.noop");
    }

    #[test]
    fn react_component_lens_omits_zero_segments_and_singularizes() {
        let root = test_root();
        let path = root.join("src/Solo.tsx");
        let mut results = AnalysisResults::default();
        let mut intel = react_intel(path.clone());
        intel.component_name = "Solo".to_string();
        intel.render_sites = 1;
        intel.distinct_parents = 1;
        intel.prop_count = 1;
        intel.hooks = ReactHookSummary {
            state: 1,
            ..ReactHookSummary::default()
        };
        results.react_component_intel.push(intel);

        let uri = Uri::from_file_path(&path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &[], &path, &uri);
        let cmd = lenses[0].command.as_ref().unwrap();
        // Singular "1 parent" / "1 prop" / "1 hook", no zero memo/effect/etc.
        assert_eq!(
            cmd.title,
            "rendered 1x (1 parent) · 1 prop · 1 hook (1 state)"
        );
    }

    #[test]
    fn react_component_lens_omits_render_and_prop_when_zero() {
        let root = test_root();
        let path = root.join("src/Bare.tsx");
        let mut results = AnalysisResults::default();
        let mut intel = react_intel(path.clone());
        intel.component_name = "Bare".to_string();
        intel.render_sites = 0;
        intel.distinct_parents = 0;
        intel.prop_count = 0;
        intel.props = vec![];
        intel.hooks = ReactHookSummary::default();
        results.react_component_intel.push(intel);

        let uri = Uri::from_file_path(&path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &[], &path, &uri);
        let cmd = lenses[0].command.as_ref().unwrap();
        // No segments -> the bare "component" fallback (never "rendered 0x").
        assert_eq!(cmd.title, "component");
    }

    #[test]
    fn react_component_lens_ignores_unrelated_file() {
        let root = test_root();
        let path = root.join("src/Card.tsx");
        let other = root.join("src/Other.tsx");
        let mut results = AnalysisResults::default();
        results.react_component_intel.push(react_intel(other));

        let uri = Uri::from_file_path(&path).unwrap();
        let lenses = build_code_lenses_for_test(&results, &[], &path, &uri);
        assert!(lenses.is_empty());
    }

    #[test]
    fn snapshot_with_open_file_text_maps_utf16_columns_without_disk_file() {
        let root = test_root();
        let path = root.join("src/nonexistent_in_memory.ts");
        let source = "const emoji = \"🎉\"; export const used = 1;\n";
        let byte_col = source.find("used").expect("used") as u32;
        let utf16_col = source[..byte_col as usize].encode_utf16().count() as u32;
        assert_ne!(byte_col, utf16_col, "UTF-8 byte column differs from UTF-16");

        let mut results = AnalysisResults::default();
        results.export_usages.push(ExportUsage {
            path: path.clone(),
            export_name: "used".to_string(),
            line: 1,
            col: byte_col,
            reference_count: 1,
            reference_locations: vec![],
        });
        let uri = Uri::from_file_path(&path).unwrap();
        let snapshot = CodeLensSnapshot::from_input(
            CodeLensInput::new(&results, &[], &path, &uri),
            Some(source.to_string()),
        );
        assert!(!snapshot.is_empty());
        let lenses = snapshot.build();
        assert_eq!(lenses.len(), 1);
        assert_eq!(lenses[0].range.start.character, utf16_col);
    }
}
