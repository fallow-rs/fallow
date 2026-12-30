//! Bounded expansion of the variables of a Makefile, a justfile or a task
//! file.

use std::rc::Rc;

use rustc_hash::FxHashMap;

/// The longest text that an expansion gives.
const MAX_EXPANDED_BYTES: usize = 16 * 1024;

/// The most references that one expansion follows. A chain of variables that
/// each name the next one twice grows exponentially.
const MAX_REFERENCES: usize = 1000;

/// How deep one variable can lead to another one.
const MAX_DEPTH: usize = 16;

/// The most references that all expansions of one file follow.
const MAX_FILE_REFERENCES: usize = 100_000;

/// The most text that all expansions of one file give.
const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;

/// The variables of one file.
#[derive(Debug)]
pub(super) struct Variables {
    values: FxHashMap<String, Value>,
    /// What is left for the expansions of the file.
    left: Budget,
    /// The commands that the expansions ran for their output.
    commands: Vec<String>,
}

#[derive(Debug, Clone)]
pub(super) struct Value {
    /// Shared with the saved values, because a target can hide a long value.
    #[expect(
        clippy::rc_buffer,
        reason = "`+=` adds to a text that no one shares without a copy"
    )]
    text: Rc<String>,
    /// Whether the references in the text are replaced already.
    expanded: bool,
}

/// A reference at the start of a text.
pub(super) struct Reference<'a> {
    /// The length of the reference in bytes.
    pub(super) len: usize,
    pub(super) value: ReferenceValue<'a>,
}

pub(super) enum ReferenceValue<'a> {
    /// The value of a variable. An unknown variable becomes the shell
    /// variable `${name}`, which the command parser reads as dynamic text.
    Variable(&'a str),
    /// Fixed text.
    Text(&'static str),
    /// A command whose output is the value.
    Command(&'a str),
    /// The arguments of a function. They give no text, and a command in them
    /// still runs.
    Arguments(&'a str),
    /// The arguments of a function that reads some of them only when it needs
    /// their value.
    Lazy(LazyFunction, &'a str),
    /// The value of a variable that `call` gives its arguments, which follow.
    Call(&'a str, &'a str),
}

/// The make functions that do not expand each argument.
#[derive(Clone, Copy)]
pub(super) enum LazyFunction {
    If,
    Or,
    And,
}

/// Finds a reference at the start of a text. The text starts with `$` or `{`.
pub(super) type FindReference = fn(&str) -> Option<Reference<'_>>;

#[derive(Debug)]
struct Budget {
    references: usize,
    bytes: usize,
}

/// The state of one expansion.
struct Expansion {
    find: FindReference,
    budget: Budget,
    out: String,
    commands: Vec<String>,
    /// Whether the text is in a command that `commands` gets.
    in_command: bool,
    /// Whether a part of the text has no known value.
    is_unknown: bool,
}

impl Expansion {
    /// Add `text`. `None` when it does not fit the budget.
    fn push(&mut self, text: &str) -> Option<()> {
        self.budget.bytes = self.budget.bytes.checked_sub(text.len())?;
        self.out.push_str(text);
        Some(())
    }
}

impl Default for Variables {
    fn default() -> Self {
        Self {
            values: FxHashMap::default(),
            left: Budget {
                references: MAX_FILE_REFERENCES,
                bytes: MAX_FILE_BYTES,
            },
            commands: Vec::new(),
        }
    }
}

impl Variables {
    /// Set a variable whose references are replaced at each use.
    pub(super) fn set(&mut self, name: &str, text: &str) {
        self.insert(name, text.to_string(), false);
    }

    /// Set a variable to a text that has no more references.
    pub(super) fn set_text(&mut self, name: &str, text: String) {
        self.insert(name, text, true);
    }

    fn insert(&mut self, name: &str, text: String, expanded: bool) {
        let text = Rc::new(text);
        self.values
            .insert(name.to_string(), Value { text, expanded });
    }

    /// The value of a variable, to restore it with [`Self::restore`].
    pub(super) fn save(&self, name: &str) -> Option<Value> {
        self.values.get(name).cloned()
    }

    pub(super) fn restore(&mut self, name: &str, value: Option<Value>) {
        match value {
            Some(value) => self.values.insert(name.to_string(), value),
            None => self.values.remove(name),
        };
    }

    pub(super) fn contains(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }

    /// Whether no more text can be expanded.
    pub(super) const fn is_spent(&self) -> bool {
        self.left.references == 0 || self.left.bytes == 0
    }

    /// The commands that the expansions so far ran for their output.
    pub(super) fn take_commands(&mut self) -> Vec<String> {
        std::mem::take(&mut self.commands)
    }

    /// Set a variable to the expanded `text`. When the expansion is not
    /// complete, the value is unknown.
    pub(super) fn set_expanded(&mut self, name: &str, text: &str, find: FindReference) {
        let text = self.expand(text, find);
        self.set_text(name, text.unwrap_or_else(|| unknown(name)));
    }

    /// Add `text` to a variable, after a space.
    pub(super) fn append(&mut self, name: &str, text: &str, find: FindReference) {
        let expanded = self.values.get(name).is_some_and(|value| value.expanded);
        let text = if expanded {
            self.expand(text, find).unwrap_or_else(|| unknown(name))
        } else {
            text.to_string()
        };
        let Some(value) = self.values.get_mut(name) else {
            self.insert(name, text, false);
            return;
        };
        if Rc::strong_count(&value.text) > 1 {
            // The next line copies the text.
            self.left.bytes = self.left.bytes.saturating_sub(value.text.len());
            if self.left.bytes == 0 {
                self.set_text(name, unknown(name));
                return;
            }
        }
        let value = Rc::make_mut(&mut value.text);
        value.push(' ');
        value.push_str(&text);
    }

    /// `text` with the references that `find` recognizes replaced. `None` when
    /// the expansion does not fit the budget, because a part of a command can
    /// name another file than the full command.
    pub(super) fn expand(&mut self, text: &str, find: FindReference) -> Option<String> {
        let references = self.left.references.min(MAX_REFERENCES);
        let bytes = self.left.bytes.min(MAX_EXPANDED_BYTES);
        let mut expansion = Expansion {
            find,
            budget: Budget { references, bytes },
            out: String::with_capacity(text.len().min(MAX_EXPANDED_BYTES)),
            commands: Vec::new(),
            in_command: false,
            is_unknown: false,
        };
        let complete = self.expand_into(text, 0, &mut expansion);
        self.left.references -= references - expansion.budget.references;
        self.left.bytes -= bytes - expansion.budget.bytes;
        complete?;
        self.commands.append(&mut expansion.commands);
        Some(expansion.out)
    }

    fn expand_into(&self, text: &str, depth: usize, expansion: &mut Expansion) -> Option<()> {
        let mut rest = text;
        loop {
            let plain = rest.find(['$', '{']).unwrap_or(rest.len());
            expansion.push(&rest[..plain])?;
            rest = &rest[plain..];
            let Some(first) = rest.chars().next() else {
                return Some(());
            };
            // A text without a reference also costs a search for its end.
            expansion.budget.references = expansion.budget.references.checked_sub(1)?;
            let len = if let Some(reference) = (expansion.find)(rest) {
                self.replace(&reference.value, depth, expansion)?;
                reference.len
            } else {
                expansion.push(&rest[..first.len_utf8()])?;
                first.len_utf8()
            };
            rest = &rest[len..];
        }
    }

    /// Add the text of a reference.
    fn replace(
        &self,
        value: &ReferenceValue<'_>,
        depth: usize,
        expansion: &mut Expansion,
    ) -> Option<()> {
        let start = expansion.out.len();
        match value {
            ReferenceValue::Text(text) => expansion.push(text),
            ReferenceValue::Arguments(arguments) => {
                self.expand_into(arguments, depth + 1, expansion)?;
                expansion.out.truncate(start);
                expansion.is_unknown = true;
                Some(())
            }
            ReferenceValue::Lazy(function, arguments) => {
                match self.read_lazy(*function, arguments, depth + 1, expansion)? {
                    Some(text) => expansion.push(&text),
                    None => {
                        expansion.is_unknown = true;
                        Some(())
                    }
                }
            }
            ReferenceValue::Call(name, arguments) => {
                self.expand_into(arguments, depth + 1, expansion)?;
                expansion.out.truncate(start);
                if let Some(value) = self.values.get(*name).filter(|_| depth < MAX_DEPTH) {
                    let text = with_arguments(&value.text, arguments)?;
                    return self.expand_into(&text, depth + 1, expansion);
                }
                expansion.is_unknown = true;
                Some(())
            }
            ReferenceValue::Command(command) => {
                expansion.is_unknown = true;
                expansion.push("$(")?;
                let outer = std::mem::replace(&mut expansion.in_command, true);
                self.expand_into(command, depth + 1, expansion)?;
                expansion.in_command = outer;
                if !outer {
                    let command = expansion.out[start + "$(".len()..].to_string();
                    expansion.commands.push(command);
                }
                expansion.push(")")
            }
            ReferenceValue::Variable(name) => {
                match self.values.get(*name).filter(|_| depth < MAX_DEPTH) {
                    Some(value) if value.expanded => expansion.push(&value.text),
                    Some(value) => self.expand_into(&value.text, depth + 1, expansion),
                    None => {
                        expansion.is_unknown = true;
                        expansion.push(&unknown(name))
                    }
                }
            }
        }
    }

    /// Expand the arguments that a function needs, and return its text. The inner
    /// value is `None` when the text depends on an unknown value.
    #[expect(
        clippy::option_option,
        reason = "an expansion above the budget, an unknown result, or a known one"
    )]
    fn read_lazy(
        &self,
        function: LazyFunction,
        arguments: &str,
        depth: usize,
        expansion: &mut Expansion,
    ) -> Option<Option<String>> {
        let mut arguments = split_arguments(arguments).into_iter();
        if matches!(function, LazyFunction::If) {
            let condition = self.evaluate(arguments.next()?, depth, expansion)?;
            let holds = condition.as_deref().map(has_text);
            let then = arguments.next().filter(|_| holds != Some(false));
            let otherwise = arguments.next().filter(|_| holds != Some(true));
            let mut result = Some(String::new());
            for branch in then.into_iter().chain(otherwise) {
                result = self.evaluate(branch, depth, expansion)?;
            }
            return Some(result.filter(|_| holds.is_some()));
        }
        let mut is_unknown = false;
        let mut last = Some(String::new());
        for argument in arguments {
            last = self.evaluate(argument, depth, expansion)?;
            match (function, last.as_deref().map(has_text)) {
                (LazyFunction::And, Some(false)) => return Some(last),
                (LazyFunction::Or, Some(true)) => break,
                (_, None) => is_unknown = true,
                _ => {}
            }
        }
        Some(last.filter(|_| !is_unknown))
    }

    /// Expand `text` without a change of the result so far. The inner value is
    /// `None` when a part of the text is unknown.
    #[expect(
        clippy::option_option,
        reason = "an expansion above the budget, an unknown result, or a known one"
    )]
    fn evaluate(
        &self,
        text: &str,
        depth: usize,
        expansion: &mut Expansion,
    ) -> Option<Option<String>> {
        let start = expansion.out.len();
        let outer = std::mem::take(&mut expansion.is_unknown);
        self.expand_into(text, depth, expansion)?;
        let result = expansion.out.split_off(start);
        let is_known = !expansion.is_unknown && !result.contains("${") && !result.contains("$(");
        expansion.is_unknown = outer;
        Some(is_known.then_some(result))
    }
}

/// Whether `text` counts as true for a make function.
fn has_text(text: &str) -> bool {
    !text.trim().is_empty()
}

/// The text of a make variable with the arguments of a `call` as `$(1)`, `$(2)`
/// and so on. `None` when it becomes too long.
fn with_arguments(text: &str, arguments: &str) -> Option<String> {
    let mut text = text.to_string();
    for (index, argument) in split_arguments(arguments).iter().enumerate().take(9) {
        let number = index + 1;
        for form in [format!("$({number})"), format!("${number}")] {
            let added = text.matches(&form).count() * argument.len();
            if text.len() + added > MAX_EXPANDED_BYTES {
                return None;
            }
            text = text.replace(&form, argument);
        }
    }
    Some(text)
}

/// Split the arguments of a make function at each comma outside a reference.
fn split_arguments(arguments: &str) -> Vec<&str> {
    let mut depth = 0usize;
    let mut start = 0;
    let mut parts = Vec::new();
    for (index, ch) in arguments.char_indices() {
        match ch {
            '(' | '{' => depth += 1,
            ')' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&arguments[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&arguments[start..]);
    parts
}

/// The text of a variable without a known value.
fn unknown(name: &str) -> String {
    format!("${{{name}}}")
}

/// Whether `name` is a plain variable name.
pub(super) fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

/// A `{{ name }}` reference of a justfile or a `{{.NAME}}` reference of a
/// task file. Another expression gives no text.
pub(super) fn template_reference(text: &str) -> Option<Reference<'_>> {
    let body = text.strip_prefix("{{")?;
    let close = body.find("}}")?;
    let expression = body[..close].trim();
    let name = expression.strip_prefix('.').unwrap_or(expression);
    let value = if is_name(name) {
        ReferenceValue::Variable(name)
    } else if name == "justfile_directory()" {
        ReferenceValue::Text(".")
    } else {
        ReferenceValue::Text("")
    };
    Some(Reference {
        len: "{{".len() + close + "}}".len(),
        value,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each variable names the next one twice, so a full expansion has 2^40
    /// references.
    #[test]
    fn an_expansion_has_a_limit() {
        let mut variables = Variables::default();
        for index in 0..40 {
            let next = index + 1;
            variables.set(
                &format!("v{index}"),
                &format!("{{{{v{next}}}}}{{{{v{next}}}}}"),
            );
        }
        variables.set("loop", "x{{loop}}");
        assert_eq!(variables.expand("{{v0}}", template_reference), None);
        assert!(variables.expand("{{loop}}", template_reference).is_some());
        assert_eq!(
            variables.expand("a {{x}}", template_reference).as_deref(),
            Some("a ${x}")
        );
    }
}
