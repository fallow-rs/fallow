//! The v3 CI default failed on any clone. A combined run can also have
//! warnings from other analyses, so only a duplication step can opt in here.

use super::{
    CommandMode, Kind, dynamic_value, key_line, line_of, split_names, support::yaml::YamlNode,
};

pub(super) struct CloneStep {
    line: usize,
    command_line: Option<usize>,
    insertion: Option<Insertion>,
    conditional: bool,
    promotion: &'static str,
    host: &'static str,
}

enum Insertion {
    SharedDefaults,
    Input(usize),
    Variables(usize),
}

impl CloneStep {
    pub(super) fn action(
        source: &str,
        inputs: Option<YamlNode<'_>>,
        line: usize,
        pin: &str,
    ) -> Option<Self> {
        let major = pin
            .trim_start_matches('v')
            .split('.')
            .next()?
            .parse::<u32>();
        if major.is_ok_and(|value| value >= 4) {
            return None;
        }
        Self::new(source, inputs, None, line, Kind::Workflow)
    }

    /// The same step with a note and no new input.
    pub(super) fn without_edit(self) -> Self {
        Self {
            insertion: None,
            ..self
        }
    }

    pub(super) fn new(
        source: &str,
        inputs: Option<YamlNode<'_>>,
        defaults: Option<YamlNode<'_>>,
        line: usize,
        kind: Kind,
    ) -> Option<Self> {
        // An earlier migration can have written the v4 names.
        type Names = &'static [&'static str; 2];
        let (command, fail, promote, only, skip, promotion): (_, Names, _, Names, Names, _) =
            match kind {
                Kind::Workflow => (
                    "command",
                    &["fail-on-issues", "findings-gate"],
                    "fail-on-findings",
                    &["only", "only-analyses"],
                    &["skip", "skip-analyses"],
                    "fail-on-findings: true",
                ),
                Kind::GitLab => (
                    "FALLOW_COMMAND",
                    &["FALLOW_FAIL_ON_ISSUES", "FALLOW_FINDINGS_GATE"],
                    "FALLOW_FAIL_ON_FINDINGS",
                    &["FALLOW_ONLY", "FALLOW_ONLY_ANALYSES"],
                    &["FALLOW_SKIP", "FALLOW_SKIP_ANALYSES"],
                    "FALLOW_FAIL_ON_FINDINGS: \"true\"",
                ),
                Kind::PackageJson => return None,
            };
        let get = |key| {
            inputs
                .and_then(|node| node.get(key))
                .or_else(|| defaults.and_then(|node| node.get(key)))
        };
        if get(promote).is_some() {
            return None;
        }
        let get_any = |names: Names| names.iter().find_map(|name| get(name));
        let conditional = [get(command), get_any(fail), get_any(only), get_any(skip)]
            .into_iter()
            .any(|node| {
                node.and_then(|value| value.as_str())
                    .is_some_and(dynamic_value)
            });
        if !conditional
            && get_any(fail)
                .is_some_and(|node| node.as_bool() != Some(true) && node.as_str() != Some("true"))
        {
            return None;
        }
        let command_line = match get(command) {
            _ if conditional => None,
            Some(node) if matches!(node.as_str(), Some("dupes" | "duplication")) => {
                Some(line_of(source, node.byte_range()?.start))
            }
            Some(node) if !node.is_null() && node.as_str() != Some("") => return None,
            _ => {
                let includes = |value: &str| {
                    split_names(value)
                        .iter()
                        .any(|name| matches!(*name, "dupes" | "duplication"))
                };
                if get_any(only)
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| !v.is_empty() && !includes(v))
                    || get_any(skip).and_then(|v| v.as_str()).is_some_and(includes)
                {
                    return None;
                }
                None
            }
        };
        let insertion = command_line.and_then(|number| match inputs {
            Some(map) if map.get(command).is_some() => Some(Insertion::Input(number)),
            // A GitLab job can inherit the command. Add the option to
            // the job so other jobs keep their own gate policy.
            Some(map) => {
                let first = map.as_mapping()?.iter().next()?.0.byte_range()?.start;
                let start = source[..first].rfind('\n').map_or(0, |at| at + 1);
                source[start..first]
                    .trim()
                    .is_empty()
                    .then(|| Insertion::Input(line_of(source, first)))
            }
            None => Some(Insertion::Variables(line)),
        });
        Some(Self {
            line,
            command_line,
            insertion,
            conditional,
            promotion,
            host: if matches!(kind, Kind::GitLab) {
                "GitLab template"
            } else {
                "Action"
            },
        })
    }

    /// Includes can add jobs that inherit a global gate variable.
    pub(super) fn shared_defaults(mut self) -> Self {
        self.insertion = self.insertion.map(|_| Insertion::SharedDefaults);
        self
    }

    fn insert(&self, lines: &mut [String]) -> bool {
        let Some(command) = self.command_line.and_then(|at| key_line(&lines[at - 1])) else {
            return false;
        };
        if command.value != "duplication" {
            return false;
        }
        let (number, variables) = match self.insertion {
            Some(Insertion::Input(at)) => (at, false),
            Some(Insertion::Variables(at)) => (at, true),
            Some(Insertion::SharedDefaults) | None => return false,
        };
        let line = &mut lines[number - 1];
        let Some(key) = key_line(line) else {
            return false;
        };
        if variables && key.key != "extends" {
            return false;
        }
        let indent = key.indent;
        let newline = if line.ends_with("\r\n") { "\r\n" } else { "\n" };
        let prefix = if variables {
            format!("variables:{newline}{indent}  ")
        } else {
            String::new()
        };
        line.insert_str(0, &format!("{indent}{prefix}{}{newline}", self.promotion));
        true
    }
}

impl CommandMode {
    pub(super) fn apply_clone_gates(&mut self, lines: &mut [String], steps: Vec<CloneStep>) {
        for step in steps {
            if step.conditional {
                self.notices.push((step.line, format!("Check the dynamic inputs. The v3 {} failed on any clone group when it checked duplication with the gate on. In v4 a group fails the run when `code-duplication` is `error`. Set `rules.code-duplication: error` or `{}` for those runs.", step.host, step.promotion)));
            } else if matches!(step.insertion, Some(Insertion::SharedDefaults)) {
                self.notices.push((step.line, format!("The v3 GitLab template failed on any clone group. In v4 a clone group fails the run when `code-duplication` is `error`. Check jobs in `.gitlab-ci.yml` and its included files. Set `rules.code-duplication: error` or add `{}` only to duplication jobs.", step.promotion)));
            } else if self.health_gates.preserve && step.insert(lines) {
                self.notices.push((step.line, format!("Added `{}` to fail on any clone group. This also promotes `invalid-suppression-marker` and `stale-suppression` warnings to errors.", step.promotion)));
            } else {
                self.notices.push((step.line, format!("The v3 {} failed on any clone group. In v4 a clone group fails the run when `code-duplication` is `error`. Set `rules.code-duplication: error` or `{}` to keep that behavior.", step.host, step.promotion)));
            }
        }
    }
}
