//! Test IDs of low-signal test findings (issue #6273).
//!
//! The mutation runner companion names each test that the runner collects:
//! the suite titles and the test title joined with ` > `, and a ` (n)`
//! suffix for the n-th test of a file with the same full name, in the order
//! of collection (`uniqueNames` and `withTestIds` in
//! `tools/mutation-runner/src/adapters/common.mjs`). The runner collects
//! skipped and todo tests too, so they move the numbers. This module applies
//! the same rule to the tests that the source declares. The shared fixture
//! `tools/mutation-runner/test/fixtures/vitest-basic/names/low-signal-ids.json`
//! holds the IDs of a real Vitest run, and both test suites check against it.

use rustc_hash::{FxHashMap, FxHashSet};

/// The separator between the suite and test titles of a full name.
const NAME_SEPARATOR: &str = " > ";

/// The most tests that one file can name. Nested `.each` tables multiply
/// their rows, so a file can declare more tests than fallow can list. The
/// tests after the limit get no name.
const MAX_SLOTS: usize = 100_000;

/// The title text of a test or suite call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TitleText {
    /// A string literal or a template literal without expressions.
    Literal(String),
    /// The source text of a template literal with expressions. The runner
    /// title differs from it.
    Source(String),
    /// Any other title expression.
    Unknown,
}

/// How many tests or suites one call registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rows {
    /// A plain call.
    One,
    /// A `.each` call over an array literal with this many rows.
    Table(u32),
    /// A `.each` call over a table of unknown length, or a call that a loop
    /// or a callback can run more than once.
    Unknown,
}

#[derive(Debug)]
struct NameNode {
    title: TitleText,
    rows: Rows,
    start: u32,
    is_suite: bool,
    children: Vec<Self>,
}

/// The declared tests and suites of one file, in source order.
#[derive(Debug)]
pub struct NameTree {
    open: Vec<NameNode>,
    roots: Vec<NameNode>,
}

impl Default for NameTree {
    fn default() -> Self {
        Self::new()
    }
}

impl NameTree {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            open: Vec::new(),
            roots: Vec::new(),
        }
    }

    /// Opens a test or suite. The calls up to the matching `close` are its
    /// children: the tests of a suite, or the subtests of a `node:test` test.
    pub fn open(&mut self, title: TitleText, rows: Rows, start: u32, is_suite: bool) {
        self.open.push(NameNode {
            title,
            rows,
            start,
            is_suite,
            children: Vec::new(),
        });
    }

    pub fn close(&mut self) {
        if let Some(node) = self.open.pop() {
            match self.open.last_mut() {
                Some(parent) => parent.children.push(node),
                None => self.roots.push(node),
            }
        }
    }

    /// Gives the name of each test that the runner collects.
    #[must_use]
    pub fn assign(mut self) -> TestNames {
        while !self.open.is_empty() {
            self.close();
        }
        let mut slots = Vec::new();
        let mut parts = Vec::new();
        if !expand(&self.roots, &mut parts, Inherited::default(), &mut slots) {
            // The tests after the limit can repeat any name before it.
            slots.push(Slot {
                name: None,
                known_prefix: Vec::new(),
                approximate: false,
                unknown_count: false,
                many: false,
                inherited_many: false,
                later_copy: true,
                start: 0,
                row: None,
            });
        }
        number(&slots)
    }
}

/// The name of one test, without the file part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestName {
    /// The full name with its ` (n)` suffix.
    pub name: String,
    /// `false` when the runner name can differ, or when the finding covers
    /// more than one test.
    pub exact: bool,
}

/// The test names of one file, by call and row.
#[derive(Debug, Default)]
pub struct TestNames {
    by_call: FxHashMap<(u32, Option<u32>), TestName>,
}

impl TestNames {
    /// The name for a finding on the whole test call at `start`. For a
    /// `.each` test it is the name of the first row, and not exact.
    #[must_use]
    pub fn whole_test(&self, start: u32) -> Option<TestName> {
        self.by_call
            .get(&(start, None))
            .or_else(|| self.by_call.get(&(start, Some(1))))
            .cloned()
    }

    /// The name of the row `row` (1-based) of the `.each` test at `start`.
    #[must_use]
    pub fn row(&self, start: u32, row: u32) -> Option<TestName> {
        self.by_call.get(&(start, Some(row))).cloned()
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Inherited {
    /// A title of an enclosing suite is not the runner title.
    approximate: bool,
    /// An enclosing suite registers an unknown number of copies.
    unknown_count: bool,
    /// An enclosing suite registers more than one copy.
    many: bool,
    /// The slot is in a later copy of an enclosing `.each` suite.
    later_copy: bool,
}

#[derive(Debug)]
struct Slot {
    /// The full name, `None` when a title is unknown.
    name: Option<String>,
    /// For an unknown name: the known titles before the unknown one.
    known_prefix: Vec<String>,
    approximate: bool,
    unknown_count: bool,
    /// More than one test registers from the same call and copy.
    many: bool,
    inherited_many: bool,
    later_copy: bool,
    start: u32,
    row: Option<u32>,
}

/// Lists the tests of `nodes` in collection order. Gives `false` when the
/// list reaches `MAX_SLOTS`.
fn expand(
    nodes: &[NameNode],
    parts: &mut Vec<Option<String>>,
    inherited: Inherited,
    out: &mut Vec<Slot>,
) -> bool {
    for node in nodes {
        let (text, title_approximate) = match &node.title {
            TitleText::Literal(text) => (
                Some(text.clone()),
                node.rows != Rows::One && has_format_placeholder(text),
            ),
            TitleText::Source(text) => (Some(text.clone()), true),
            TitleText::Unknown => (None, false),
        };
        let copies = match node.rows {
            Rows::One | Rows::Unknown => 1,
            Rows::Table(rows) => rows,
        };
        let many = !matches!(node.rows, Rows::One | Rows::Table(1));
        let unknown_count = inherited.unknown_count || node.rows == Rows::Unknown;
        let approximate = inherited.approximate || title_approximate;
        parts.push(text);
        for copy in 0..copies {
            if out.len() >= MAX_SLOTS {
                parts.pop();
                return false;
            }
            let later_copy = inherited.later_copy || (node.is_suite && copy > 0);
            if !node.is_suite {
                out.push(slot(
                    parts,
                    approximate,
                    unknown_count,
                    many,
                    inherited,
                    later_copy,
                    node,
                    copy,
                ));
            }
            let child = Inherited {
                approximate,
                unknown_count,
                many: inherited.many || many,
                later_copy: later_copy || (!node.is_suite && copy > 0),
            };
            if !expand(&node.children, parts, child, out) {
                parts.pop();
                return false;
            }
        }
        parts.pop();
    }
    true
}

#[expect(
    clippy::too_many_arguments,
    reason = "one slot gathers the state of every level"
)]
fn slot(
    parts: &[Option<String>],
    approximate: bool,
    unknown_count: bool,
    many: bool,
    inherited: Inherited,
    later_copy: bool,
    node: &NameNode,
    copy: u32,
) -> Slot {
    let known: Option<Vec<&str>> = parts.iter().map(Option::as_deref).collect();
    let known_prefix = parts.iter().map_while(Clone::clone).collect();
    Slot {
        name: known.map(|titles| titles.join(NAME_SEPARATOR)),
        known_prefix,
        approximate,
        unknown_count,
        many,
        inherited_many: inherited.many,
        later_copy,
        start: node.start,
        row: (node.rows != Rows::One).then_some(copy + 1),
    }
}

/// Gives each named slot its ` (n)` suffix, as the runner does in collection
/// order. An approximate name gets no suffix. A name loses `exact` when an
/// earlier slot with the same name has an unknown count, or when an earlier
/// slot with an unknown title can have the same name.
fn number(slots: &[Slot]) -> TestNames {
    let mut counts: FxHashMap<&str, u32> = FxHashMap::default();
    let mut uncertain: FxHashSet<&str> = FxHashSet::default();
    let mut unknown_prefixes: FxHashSet<String> = FxHashSet::default();
    let mut names = TestNames::default();
    for slot in slots {
        let Some(name) = slot.name.as_deref() else {
            unknown_prefixes.insert(slot.known_prefix.join(NAME_SEPARATOR));
            continue;
        };
        // The runner formats an approximate title per row, so the source
        // text has no count of its own.
        let count = if slot.approximate {
            1
        } else {
            let count = counts.entry(name).or_insert(0);
            *count += 1;
            *count
        };
        let full = if count == 1 {
            name.to_owned()
        } else {
            format!("{name} ({count})")
        };
        let shifted = uncertain.contains(name) || has_unknown_prefix(name, &unknown_prefixes);
        if slot.unknown_count {
            uncertain.insert(name);
        }
        if slot.later_copy {
            continue;
        }
        let exact = !slot.approximate && !shifted && !slot.inherited_many;
        let key = (slot.start, slot.row);
        if slot.row == Some(1) {
            names
                .by_call
                .entry((slot.start, None))
                .or_insert_with(|| TestName {
                    name: full.clone(),
                    exact: exact && !slot.many,
                });
        }
        names
            .by_call
            .entry(key)
            .or_insert_with(|| TestName { name: full, exact });
    }
    names
}

/// True when a test with an unknown title under one of `prefixes` can have
/// the full name `name`: a prefix is empty, or it is the part of `name` before
/// a separator.
fn has_unknown_prefix(name: &str, prefixes: &FxHashSet<String>) -> bool {
    if prefixes.is_empty() {
        return false;
    }
    prefixes.contains("")
        || name
            .match_indices(NAME_SEPARATOR)
            .any(|(index, _)| prefixes.contains(&name[..index]))
}

/// True when the runner formats the title of a `.each` row: a `printf`
/// placeholder or a `$name` reference to a field of an object row.
fn has_format_placeholder(title: &str) -> bool {
    let bytes = title.as_bytes();
    bytes.windows(2).any(|pair| match pair {
        [b'%', next] => b"sdifjoOc#$%".contains(next),
        [b'$', next] => next.is_ascii_alphabetic() || *next == b'_',
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::{NameTree, Rows, TitleText};

    fn literal(text: &str) -> TitleText {
        TitleText::Literal(text.to_owned())
    }

    fn leaf(tree: &mut NameTree, title: TitleText, rows: Rows, start: u32) {
        tree.open(title, rows, start, false);
        tree.close();
    }

    fn name(names: &super::TestNames, start: u32) -> (String, bool) {
        let name = names.whole_test(start).expect("a name");
        (name.name, name.exact)
    }

    #[test]
    fn a_repeated_name_gets_a_suffix_in_source_order() {
        let mut tree = NameTree::new();
        tree.open(literal("cart"), Rows::One, 0, true);
        leaf(&mut tree, literal("adds"), Rows::One, 1);
        leaf(&mut tree, literal("adds"), Rows::One, 2);
        tree.close();
        let names = tree.assign();
        assert_eq!(name(&names, 1), ("cart > adds".to_owned(), true));
        assert_eq!(name(&names, 2), ("cart > adds (2)".to_owned(), true));
    }

    #[test]
    fn each_rows_without_a_placeholder_share_the_name() {
        let mut tree = NameTree::new();
        leaf(&mut tree, literal("row"), Rows::Table(2), 1);
        leaf(&mut tree, literal("row"), Rows::One, 2);
        let names = tree.assign();
        assert_eq!(name(&names, 1), ("row".to_owned(), false));
        let second = names.row(1, 2).expect("row 2");
        assert_eq!((second.name.as_str(), second.exact), ("row (2)", true));
        assert_eq!(name(&names, 2), ("row (3)".to_owned(), true));
    }

    #[test]
    fn a_placeholder_or_template_is_not_exact() {
        let mut tree = NameTree::new();
        leaf(&mut tree, literal("adds %i"), Rows::Table(2), 1);
        leaf(
            &mut tree,
            TitleText::Source("adds ${a}".to_owned()),
            Rows::One,
            2,
        );
        leaf(&mut tree, literal("costs 5%"), Rows::One, 3);
        let names = tree.assign();
        assert_eq!(name(&names, 1), ("adds %i".to_owned(), false));
        let second = names.row(1, 2).expect("row 2");
        assert_eq!((second.name.as_str(), second.exact), ("adds %i", false));
        assert_eq!(name(&names, 2), ("adds ${a}".to_owned(), false));
        assert_eq!(name(&names, 3), ("costs 5%".to_owned(), true));
    }

    #[test]
    fn an_unknown_count_or_title_makes_later_numbers_inexact() {
        let mut tree = NameTree::new();
        leaf(&mut tree, literal("dup"), Rows::Unknown, 1);
        leaf(&mut tree, literal("dup"), Rows::One, 2);
        leaf(&mut tree, literal("other"), Rows::One, 3);
        tree.open(literal("suite"), Rows::One, 4, true);
        leaf(&mut tree, TitleText::Unknown, Rows::One, 5);
        leaf(&mut tree, literal("after"), Rows::One, 6);
        tree.close();
        leaf(&mut tree, literal("outside"), Rows::One, 7);
        let names = tree.assign();
        assert_eq!(name(&names, 2), ("dup (2)".to_owned(), false));
        assert!(name(&names, 3).1);
        assert!(names.whole_test(5).is_none());
        assert_eq!(name(&names, 6), ("suite > after".to_owned(), false));
        assert_eq!(name(&names, 7), ("outside".to_owned(), true));
    }

    #[test]
    fn nested_each_tables_stop_at_the_slot_limit() {
        let mut tree = NameTree::new();
        tree.open(literal("outer"), Rows::Table(10_000), 0, true);
        tree.open(literal("inner"), Rows::Table(10_000), 1, true);
        leaf(&mut tree, literal("case"), Rows::Table(10_000), 2);
        tree.close();
        tree.close();
        leaf(&mut tree, literal("after"), Rows::One, 3);
        let names = tree.assign();
        assert_eq!(name(&names, 2), ("outer > inner > case".to_owned(), false));
        assert!(names.whole_test(3).is_none());
    }

    #[test]
    fn a_test_in_an_each_suite_counts_once_per_row_and_is_not_exact() {
        let mut tree = NameTree::new();
        tree.open(literal("suite"), Rows::Table(2), 0, true);
        leaf(&mut tree, literal("case"), Rows::One, 1);
        tree.close();
        leaf(&mut tree, literal("suite > case"), Rows::One, 2);
        let names = tree.assign();
        assert_eq!(name(&names, 1), ("suite > case".to_owned(), false));
        assert_eq!(name(&names, 2), ("suite > case (3)".to_owned(), true));
    }
}
