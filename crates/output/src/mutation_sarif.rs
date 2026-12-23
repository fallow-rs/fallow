//! The SARIF run of `fallow mutation`: one result for each survived mutant.
//!
//! GitHub code scanning closes each alert of a category that a new run does
//! not list. The caller therefore passes every survivor of the scope, without
//! an inline cap and without a diff filter, and a run without survivors is
//! still a run. Each scope kind has its own category, so a run over the
//! changed code does not close the alerts of a run over the whole project.

use std::path::Path;

use serde_json::{Value, json};

use crate::json_paths::encode_sarif_uri;
use crate::mutation::{MutantChange, MutationScopeKind};
use crate::mutation_ci::{MUTATION_SURVIVED_RULE, mutation_survivor_fingerprint};
use crate::sarif::{
    SARIF_CATEGORY_MUTATION, SARIF_CATEGORY_MUTATION_CHANGED, SARIF_CATEGORY_MUTATION_PATHS,
    SarifDocumentInput, SarifFindingInput, SarifSourceSnippetCache, build_sarif_document,
};
use crate::sarif_document::{SarifDocument, SarifResultSink};
use crate::survived_description;

/// The SARIF level of a survivor. A survivor is a gap in the tests, not a
/// defect in the code.
const LEVEL: &str = "note";

/// One survived mutant whose file has the digest of the mutation report.
#[derive(Debug, Clone, Copy)]
pub struct MutationSarifSurvivor<'a> {
    /// The stable id of the mutant.
    pub mutant_id: &'a str,
    /// The path relative to the root, with forward slashes.
    pub file: &'a str,
    /// The 1-based line.
    pub line: u32,
    /// The 1-based byte column.
    pub column: u32,
    /// The mutation operator.
    pub operator: &'a str,
    /// The name of the enclosing function, when it has one.
    pub function: Option<&'a str>,
    /// The token change of the mutant, when the report has it.
    pub change: Option<&'a MutantChange>,
    /// The number of tests that ran the mutated code.
    pub covering_tests: usize,
}

impl MutationSarifSurvivor<'_> {
    fn properties(&self) -> Value {
        let mut properties = json!({
            "mutant_id": self.mutant_id,
            "operator": self.operator,
        });
        if let Some(change) = self.change {
            properties["original"] = json!(change.from);
            properties["replacement"] = json!(change.to);
        }
        properties["covering_tests"] = json!(self.covering_tests);
        properties
    }

    fn push_to(&self, sink: &mut SarifResultSink<'_>, snippets: &mut SarifSourceSnippetCache) {
        let line = self.line.max(1);
        let message =
            survived_description(self.operator, self.change, self.function, self.mutant_id);
        sink.push(SarifFindingInput {
            omit_unconfirmed_column: true,
            fingerprint: Some(mutation_survivor_fingerprint(
                self.file,
                self.operator,
                self.mutant_id,
            )),
            properties: Some(self.properties()),
            finding_id: Some(self.mutant_id),
            ..SarifFindingInput::new(
                MUTATION_SURVIVED_RULE,
                LEVEL,
                &message,
                &encode_sarif_uri(self.file),
                Some((line, self.column)),
                snippets.line_text(Path::new(self.file), line),
            )
        });
    }
}

/// The input of the SARIF run of one mutation report.
#[derive(Debug, Clone)]
pub struct MutationSarifInput<'a> {
    /// The project root of the mutation run. The document reads the source
    /// line of each survivor below it.
    pub root: &'a Path,
    /// Every survivor of the scope in result order.
    pub survivors: Vec<MutationSarifSurvivor<'a>>,
    /// The scope of the run, which selects the category.
    pub scope: MutationScopeKind,
}

const fn category(scope: MutationScopeKind) -> &'static str {
    match scope {
        MutationScopeKind::All => SARIF_CATEGORY_MUTATION,
        MutationScopeKind::Changed => SARIF_CATEGORY_MUTATION_CHANGED,
        MutationScopeKind::Paths => SARIF_CATEGORY_MUTATION_PATHS,
    }
}

/// Build the SARIF document of one mutation report. It has one run with the
/// category of the scope.
///
/// `rule_builder` makes the rule object from the rule id, a fallback
/// description and the default level.
#[must_use]
pub fn mutation_sarif_document<'a>(
    input: MutationSarifInput<'a>,
    rule_builder: &dyn Fn(&str, &str, &str) -> Value,
) -> SarifDocument<'a> {
    let MutationSarifInput {
        root,
        survivors,
        scope,
    } = input;
    let rule = rule_builder(
        MUTATION_SURVIVED_RULE,
        "A small code change made no test fail",
        LEVEL,
    );
    let mut document = build_sarif_document(
        SarifDocumentInput {
            rules: vec![rule],
            tool_version: env!("CARGO_PKG_VERSION"),
        },
        move |sink| {
            let mut snippets = SarifSourceSnippetCache::with_root(root);
            for survivor in &survivors {
                survivor.push_to(sink, &mut snippets);
            }
        },
    );
    document.envelope_mut()["runs"][0]["automationDetails"] = json!({ "id": category(scope) });
    document
}

#[cfg(test)]
mod tests {
    use super::*;

    fn survivor<'a>(id: &'a str, change: Option<&'a MutantChange>) -> MutationSarifSurvivor<'a> {
        MutationSarifSurvivor {
            mutant_id: id,
            file: "src/age.ts",
            line: 1,
            column: 1,
            operator: "relational-operator",
            function: None,
            change,
            covering_tests: 3,
        }
    }

    fn render(root: &Path, survivors: Vec<MutationSarifSurvivor<'_>>) -> Value {
        mutation_sarif_document(
            MutationSarifInput {
                root,
                survivors,
                scope: MutationScopeKind::All,
            },
            &|id, _, level| json!({ "id": id, "defaultConfiguration": { "level": level } }),
        )
        .to_value()
    }

    /// `é` is 2 bytes and 1 UTF-16 unit, and `😀` is 4 bytes and 2 units. The
    /// operator starts at byte 12 (0-based), after 9 units, so the 1-based
    /// SARIF column is 10.
    #[test]
    fn the_start_column_counts_utf16_units() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(dir.path().join("src")).expect("src dir");
        std::fs::write(dir.path().join("src/age.ts"), "f(\"é😀\", >= 1)\n").expect("source");
        let at = |column| MutationSarifSurvivor {
            column,
            ..survivor("m1", None)
        };
        let region = |column| {
            render(dir.path(), vec![at(column)])["runs"][0]["results"][0]["locations"][0]["physicalLocation"]
                ["region"]
                .clone()
        };
        assert_eq!("f(\"é😀\", ".len(), 12, "the byte offset of the operator");
        assert_eq!(region(13), json!({ "startLine": 1, "startColumn": 10 }));
        assert_eq!(
            region(6),
            json!({ "startLine": 1, "startColumn": 5 }),
            "the column after `é`"
        );
        assert_eq!(
            region(7),
            json!({ "startLine": 1 }),
            "a column inside a character is left out"
        );
    }

    #[test]
    fn a_survivor_without_a_change_has_no_token_properties() {
        let change = MutantChange {
            from: ">=".to_owned(),
            to: ">".to_owned(),
        };
        let document = render(
            Path::new("/fallow-no-such-root"),
            vec![survivor("m1", Some(&change)), survivor("m2", None)],
        );
        let results = &document["runs"][0]["results"];
        assert_eq!(
            results[0]["properties"],
            json!({
                "mutant_id": "m1", "operator": "relational-operator",
                "original": ">=", "replacement": ">", "covering_tests": 3
            })
        );
        assert_eq!(
            results[1]["properties"],
            json!({ "mutant_id": "m2", "operator": "relational-operator", "covering_tests": 3 })
        );
    }

    /// Two mutants at one position are two alerts.
    #[test]
    fn the_fingerprints_of_two_mutants_at_one_position_differ() {
        let document = render(
            Path::new("/fallow-no-such-root"),
            vec![survivor("m1", None), survivor("m2", None)],
        );
        let print = |index: usize| {
            document["runs"][0]["results"][index]["partialFingerprints"]["primaryLocationLineHash/v1"]
                .clone()
        };
        assert_eq!(
            print(0),
            mutation_survivor_fingerprint("src/age.ts", "relational-operator", "m1")
        );
        assert_ne!(print(0), print(1));
    }
}
