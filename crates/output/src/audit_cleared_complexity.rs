//! Facts about a complexity finding that a change cleared.
//!
//! A split into helpers always lowers the score of the function, so the score
//! cannot say how a finding was cleared. Two facts stay comparable across a
//! split: the cognitive total of the function with its single-use helpers
//! read inline, and the data that each new helper shares with its caller.
//!
//! Both are facts, not findings. A flat total and a coupled helper also occur
//! in refactors that reviewers keep. This section never gates and gives no
//! verdict.

use fallow_types::extract::{FileSplitFacts, SplitFunction};
use fallow_types::sort_rows;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;

/// Split facts per root-relative path, for one revision.
pub type SplitSnapshot = FxHashMap<String, FileSplitFacts>;

/// Share of the base total, in percent, at or above which the head total
/// counts as flat.
pub const DEFAULT_FLAT_TOTAL_PERCENT: u32 = 90;

/// Parameter count at or above which a new helper counts as coupled.
pub const DEFAULT_COUPLED_HELPER_PARAMETERS: u8 = 4;

/// One number on the two revisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ClearedComplexityMetric {
    /// Value on the base revision.
    pub previous: u32,
    /// Value on the head revision.
    pub current: u32,
}

/// A function that exists on head, is reached from the function of a cleared
/// finding, and has a name that no function of the file had on base.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The JSON format defines separate fields for these values"
)]
pub struct NewHelper {
    /// Function name.
    pub name: String,
    /// 1-based line of the helper on head.
    pub line: u32,
    /// Number of calls of the helper name in the file.
    pub call_sites: u32,
    /// Number of parameters of the helper.
    pub parameters: u32,
    /// The expanded total of the caller reads this helper inline: the file
    /// calls its name one time and has no other reference to its name, its
    /// declaration has no `export` keyword, and it is not on a call cycle.
    pub read_inline: bool,
    /// The helper assigns to a member of a parameter, calls a mutating method
    /// on a parameter, or passes a parameter as the target of `Object.assign`.
    pub writes_to_argument: bool,
    /// The helper assigns to a binding that it does not declare, assigns to a
    /// member of such a binding, or calls a mutating method on one.
    pub writes_to_outer_binding: bool,
    /// The helper returns two or more distinct string or number literals.
    pub status_code_return: bool,
}

impl NewHelper {
    fn of(function: &SplitFunction) -> Self {
        Self {
            name: function.name.clone(),
            line: function.line,
            call_sites: u32::from(function.facts.call_sites),
            parameters: u32::from(function.parameters),
            read_inline: function.facts.single_use,
            writes_to_argument: function.facts.writes_to_argument,
            writes_to_outer_binding: function.facts.writes_to_outer_binding,
            status_code_return: function.facts.status_code_return,
        }
    }

    /// Whether the helper shares data with its caller beyond a few inputs and
    /// one result.
    #[must_use]
    pub fn is_coupled(&self, parameters: u8) -> bool {
        self.parameters >= u32::from(parameters)
            || self.writes_to_argument
            || self.writes_to_outer_binding
            || self.status_code_return
    }
}

/// One function whose complexity finding the change cleared.
///
/// The function had a finding over the cyclomatic or the cognitive threshold
/// on base, has no such finding on head, and has a lower cognitive score on
/// head. A function that shares its name with another function of the file,
/// on base or on head, is not reported.
///
/// `cognitive` is the score of the function alone. `expanded_cognitive` is
/// the total with the single-use helpers and the inline callbacks of the
/// function read inline, which stays comparable when code moves between the
/// function and its helpers.
///
/// Every cognitive number here excludes the prop-count and hook-density
/// increments of a React component, so it can be lower than the cognitive
/// score that the complexity finding reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ClearedComplexity {
    /// Root-relative path.
    pub path: String,
    /// Function name.
    pub name: String,
    /// 1-based line of the function on head.
    pub line: u32,
    /// Cognitive complexity of the function alone.
    pub cognitive: ClearedComplexityMetric,
    /// Cognitive complexity with the single-use helpers and the inline
    /// callbacks of the function read inline. `NewHelper::read_inline` gives
    /// the conditions for a helper. An increment of a helper that carries a
    /// nesting penalty also gets the nesting depth of the call site.
    pub expanded_cognitive: ClearedComplexityMetric,
    /// Number of helpers that `expanded_cognitive.current` reads inline.
    pub inlined_helpers: u32,
    /// The functions that the function reaches on head and that are new in
    /// the file, sorted by line.
    pub new_helpers: Vec<NewHelper>,
    /// `expanded_cognitive.current` is `flat_total_percent` percent or more of
    /// `expanded_cognitive.previous`.
    pub flat_total: bool,
    /// A new helper has `coupled_helper_parameters` or more parameters, a
    /// write to an argument, a write to an outer binding, or a status code
    /// return.
    pub coupled_helper: bool,
}

impl ClearedComplexity {
    /// Whether the human output shows a line for this function: the change
    /// added a helper, and one of the two facts is true.
    #[must_use]
    pub const fn is_reportable(&self) -> bool {
        !self.new_helpers.is_empty() && (self.flat_total || self.coupled_helper)
    }
}

/// The cleared complexity findings of a change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ClearedComplexityReport {
    /// The functions whose complexity finding the change cleared, sorted by
    /// path and line. The entries are facts and not findings.
    pub functions: Vec<ClearedComplexity>,
    /// Number of functions that this list does not describe: a function that
    /// was over the limit on base, has no such finding on head, and has no
    /// facts on one of the revisions. Such a function shares its name with
    /// another function of its file, has no name of its own, or is not in
    /// the file on head.
    pub not_compared: u32,
    /// Threshold of `flat_total`, in percent of the base total. Published so
    /// that a consumer can reproduce the flag.
    pub flat_total_percent: u32,
    /// Threshold of the parameter count in `coupled_helper`.
    pub coupled_helper_parameters: u32,
}

impl ClearedComplexityReport {
    /// Compare the split facts of two revisions.
    ///
    /// Both maps use the same root-relative keys, with base-side renames
    /// remapped onto head paths.
    #[must_use]
    pub fn compare(base: &SplitSnapshot, head: &SplitSnapshot) -> Self {
        let mut functions = Vec::new();
        let mut not_compared = 0;
        for (path, base_file) in base {
            let Some(head_file) = head.get(path) else {
                continue;
            };
            for name in &base_file.over_limit {
                if head_file.over_limit.binary_search(name).is_ok() {
                    continue;
                }
                match cleared(path, name, base_file, head_file) {
                    Comparison::Cleared(function) => functions.push(*function),
                    Comparison::NoFacts => not_compared += 1,
                    Comparison::NotLower => {}
                }
            }
        }
        sort_rows(&mut functions, |a, b| {
            a.path.cmp(&b.path).then_with(|| a.line.cmp(&b.line))
        });
        Self {
            functions,
            not_compared,
            flat_total_percent: DEFAULT_FLAT_TOTAL_PERCENT,
            coupled_helper_parameters: u32::from(DEFAULT_COUPLED_HELPER_PARAMETERS),
        }
    }

    /// The functions that the human output shows.
    pub fn reportable(&self) -> impl Iterator<Item = &ClearedComplexity> {
        self.functions
            .iter()
            .filter(|function| function.is_reportable())
    }
}

/// The comparison of one function that lost its finding.
enum Comparison {
    Cleared(Box<ClearedComplexity>),
    /// One of the revisions has no facts for the name.
    NoFacts,
    /// The cognitive score did not fall, so a suppression comment or a
    /// threshold change removed the finding.
    NotLower,
}

fn cleared(
    path: &str,
    name: &str,
    base_file: &FileSplitFacts,
    head_file: &FileSplitFacts,
) -> Comparison {
    let find = |file: &FileSplitFacts| file.functions.iter().position(|f| f.name == name);
    let (Some(before), Some(after)) = (find(base_file), find(head_file)) else {
        return Comparison::NoFacts;
    };
    let (before, after) = (&base_file.functions[before], &head_file.functions[after]);
    if after.facts.cognitive >= before.facts.cognitive {
        return Comparison::NotLower;
    }
    let new_helpers = new_helpers(after, base_file, head_file);
    let expanded_cognitive = ClearedComplexityMetric {
        previous: before.facts.expanded_cognitive,
        current: after.facts.expanded_cognitive,
    };
    Comparison::Cleared(Box::new(ClearedComplexity {
        path: path.to_owned(),
        name: name.to_owned(),
        line: after.line,
        cognitive: ClearedComplexityMetric {
            previous: u32::from(before.facts.cognitive),
            current: u32::from(after.facts.cognitive),
        },
        expanded_cognitive,
        inlined_helpers: u32::from(after.facts.inlined_helpers),
        flat_total: is_flat(expanded_cognitive, DEFAULT_FLAT_TOTAL_PERCENT),
        coupled_helper: new_helpers
            .iter()
            .any(|helper| helper.is_coupled(DEFAULT_COUPLED_HELPER_PARAMETERS)),
        new_helpers,
    }))
}

fn is_flat(total: ClearedComplexityMetric, percent: u32) -> bool {
    u64::from(total.current) * 100 >= u64::from(total.previous) * u64::from(percent)
}

/// The functions that `target` reaches through calls on head and that have no
/// function of the same name on base. The walk continues through a new
/// helper, and stops at a function that the file already had.
fn new_helpers(
    target: &SplitFunction,
    base_file: &FileSplitFacts,
    head_file: &FileSplitFacts,
) -> Vec<NewHelper> {
    let existed: FxHashSet<&str> = base_file
        .functions
        .iter()
        .map(|function| function.name.as_str())
        .collect();
    let by_name: FxHashMap<&str, &SplitFunction> = head_file
        .functions
        .iter()
        .map(|function| (function.name.as_str(), function))
        .collect();
    let mut seen: FxHashSet<&str> = FxHashSet::default();
    seen.insert(target.name.as_str());
    let mut queue = vec![target];
    let mut helpers = Vec::new();
    while let Some(function) = queue.pop() {
        for callee in &function.facts.callees {
            if existed.contains(callee.as_str()) {
                continue;
            }
            let Some(helper) = by_name.get(callee.as_str()) else {
                continue;
            };
            if seen.insert(helper.name.as_str()) {
                helpers.push(NewHelper::of(helper));
                queue.push(helper);
            }
        }
    }
    sort_rows(&mut helpers, |a, b| {
        a.line.cmp(&b.line).then_with(|| a.name.cmp(&b.name))
    });
    helpers
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::extract::FunctionSplitFacts;

    fn function(name: &str, line: u32, cognitive: u16, expanded: u32) -> SplitFunction {
        SplitFunction {
            name: name.to_owned(),
            line,
            parameters: 1,
            facts: FunctionSplitFacts {
                cognitive,
                expanded_cognitive: expanded,
                call_sites: 1,
                ..FunctionSplitFacts::default()
            },
        }
    }

    fn calls(mut function: SplitFunction, callees: &[&str]) -> SplitFunction {
        function.facts.callees = callees.iter().map(|name| (*name).to_owned()).collect();
        function
    }

    fn file(functions: Vec<SplitFunction>, over_limit: &[&str]) -> FileSplitFacts {
        FileSplitFacts {
            functions,
            over_limit: over_limit.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    fn snapshot(path: &str, file: FileSplitFacts) -> SplitSnapshot {
        std::iter::once((path.to_owned(), file)).collect()
    }

    fn compare_one(base: FileSplitFacts, head: FileSplitFacts) -> ClearedComplexityReport {
        ClearedComplexityReport::compare(&snapshot("src/a.ts", base), &snapshot("src/a.ts", head))
    }

    #[test]
    fn a_split_with_a_flat_total_sets_flat_total() {
        let base = file(vec![function("parse", 1, 59, 59)], &["parse"]);
        let head = file(
            vec![
                calls(function("parse", 1, 12, 60), &["readHeader"]),
                function("readHeader", 40, 20, 20),
            ],
            &[],
        );

        let report = compare_one(base, head);

        let finding = &report.functions[0];
        assert_eq!(
            (finding.path.as_str(), finding.name.as_str()),
            ("src/a.ts", "parse")
        );
        assert_eq!(
            (finding.cognitive.previous, finding.cognitive.current),
            (59, 12)
        );
        assert_eq!(
            (
                finding.expanded_cognitive.previous,
                finding.expanded_cognitive.current
            ),
            (59, 60)
        );
        assert!(finding.flat_total);
        assert!(!finding.coupled_helper);
        assert_eq!(finding.new_helpers[0].name, "readHeader");
        assert!(finding.is_reportable());
        assert_eq!(report.flat_total_percent, 90);
        assert_eq!(report.coupled_helper_parameters, 4);
    }

    #[test]
    fn the_flat_threshold_is_ninety_percent_of_the_base_total() {
        let at = ClearedComplexityMetric {
            previous: 50,
            current: 45,
        };
        let under = ClearedComplexityMetric {
            previous: 50,
            current: 44,
        };
        assert!(is_flat(at, DEFAULT_FLAT_TOTAL_PERCENT));
        assert!(!is_flat(under, DEFAULT_FLAT_TOTAL_PERCENT));
    }

    #[test]
    fn a_lower_total_with_plain_helpers_is_listed_and_not_reportable() {
        let base = file(vec![function("parse", 1, 59, 59)], &["parse"]);
        let head = file(
            vec![
                calls(function("parse", 1, 12, 30), &["readHeader"]),
                function("readHeader", 40, 8, 8),
            ],
            &[],
        );

        let report = compare_one(base, head);

        assert_eq!(report.functions.len(), 1);
        assert!(!report.functions[0].flat_total);
        assert!(!report.functions[0].is_reportable());
        assert_eq!(report.reportable().count(), 0);
    }

    #[test]
    fn each_coupling_fact_sets_coupled_helper() {
        let coupled = |change: &dyn Fn(&mut SplitFunction)| {
            let mut helper = function("step", 40, 8, 8);
            change(&mut helper);
            let base = file(vec![function("parse", 1, 59, 59)], &["parse"]);
            let head = file(
                vec![calls(function("parse", 1, 12, 30), &["step"]), helper],
                &[],
            );
            compare_one(base, head).functions[0].coupled_helper
        };

        assert!(!coupled(&|_| {}));
        assert!(!coupled(&|helper| helper.parameters = 3));
        assert!(coupled(&|helper| helper.parameters = 4));
        assert!(coupled(&|helper| helper.facts.writes_to_argument = true));
        assert!(coupled(
            &|helper| helper.facts.writes_to_outer_binding = true
        ));
        assert!(coupled(&|helper| helper.facts.status_code_return = true));
    }

    #[test]
    fn a_helper_that_the_file_already_had_is_not_new() {
        let base = file(
            vec![
                function("parse", 1, 59, 59),
                function("readHeader", 40, 8, 8),
            ],
            &["parse"],
        );
        let head = file(
            vec![
                calls(function("parse", 1, 12, 60), &["readHeader"]),
                calls(function("readHeader", 40, 8, 8), &["deep"]),
                function("deep", 60, 4, 4),
            ],
            &[],
        );

        let report = compare_one(base, head);

        assert!(
            report.functions[0].new_helpers.is_empty(),
            "the walk stops at a function that the file already had"
        );
        assert!(!report.functions[0].is_reportable());
    }

    #[test]
    fn a_helper_of_a_new_helper_is_new() {
        let base = file(vec![function("parse", 1, 59, 59)], &["parse"]);
        let head = file(
            vec![
                calls(function("parse", 1, 12, 60), &["outer"]),
                calls(function("outer", 40, 8, 20), &["inner", "parse"]),
                function("inner", 60, 4, 4),
            ],
            &[],
        );

        let names: Vec<String> = compare_one(base, head).functions[0]
            .new_helpers
            .iter()
            .map(|helper| helper.name.clone())
            .collect();

        assert_eq!(names, ["outer", "inner"]);
    }

    #[test]
    fn a_function_that_is_still_over_the_limit_is_not_cleared() {
        let base = file(vec![function("parse", 1, 59, 59)], &["parse"]);
        let head = file(vec![function("parse", 1, 40, 40)], &["parse"]);
        assert!(compare_one(base, head).functions.is_empty());
    }

    #[test]
    fn a_function_with_the_same_score_is_not_cleared() {
        // A suppression comment or a higher threshold removes the finding and
        // leaves the function as it was.
        let base = file(vec![function("parse", 1, 59, 59)], &["parse"]);
        let head = file(vec![function("parse", 1, 59, 59)], &[]);
        assert!(compare_one(base, head).functions.is_empty());
    }

    #[test]
    fn a_function_without_facts_on_one_side_is_counted_and_not_listed() {
        let base = file(vec![function("other", 1, 5, 5)], &["parse"]);
        let head = file(vec![function("parse", 1, 12, 12)], &[]);
        let report = compare_one(base, head);
        assert!(report.functions.is_empty());
        assert_eq!(report.not_compared, 1);
    }

    #[test]
    fn a_file_that_is_missing_on_head_gives_no_finding() {
        let base = snapshot(
            "src/a.ts",
            file(vec![function("parse", 1, 59, 59)], &["parse"]),
        );
        let report = ClearedComplexityReport::compare(&base, &SplitSnapshot::default());
        assert!(report.functions.is_empty());
    }
}
