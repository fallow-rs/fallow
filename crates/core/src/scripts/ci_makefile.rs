//! The recipe commands of a `Makefile` and of a `justfile`.
//!
//! The reader finds the recipe lines and resolves the variables that hold
//! plain text. It does not run `make`: both branches of a conditional count,
//! an included file is not read, and a function call gives no text.

use std::path::Path;
use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};

use super::command_files::{CommandFile, CommandList};
use super::variables::{
    LazyFunction, Reference, ReferenceValue, Variables, is_name, template_reference,
};
use crate::discover::project_read::read_project_file;
use crate::scripts::shell_helpers::without_shell_comment;

/// The names of a makefile, in the order in which GNU make looks for them.
const MAKEFILES: &[&str] = &["GNUmakefile", "makefile", "Makefile"];

const JUSTFILES: &[&str] = &["justfile", "Justfile", "JUSTFILE", ".justfile"];

/// The largest file that Fallow reads. A larger one is generated.
const MAX_FILE_BYTES: usize = 1024 * 1024;

/// The longest line that Fallow reads, with the lines that continue it.
const MAX_LINE_BYTES: usize = 16 * 1024;

/// The most variables that Fallow sets for one target, the most target patterns
/// with variables, and the most sets of variables for which it reads a recipe.
const MAX_OVERRIDES: usize = 100;

/// The characters before a recipe command that change how make runs it.
const RECIPE_MODIFIERS: &[char] = &['@', '-', '+', ' ', '\t'];

/// The first words of a makefile line that is not a rule.
const DIRECTIVES: &[&str] = &[
    "ifeq", "ifneq", "ifdef", "ifndef", "else", "endif", "include", "-include", "sinclude",
    "define", "endef", "vpath", "undefine", "unexport",
];

/// The first words of a justfile line that is not a recipe.
const JUST_KEYWORDS: &[&str] = &["set", "alias", "import", "mod", "export"];

const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash"];

/// Finds the commands in the content of a recipe file.
type ReadCommands = fn(&str) -> CommandList;

/// The makefile and the justfile at the project root.
pub(super) fn read_recipe_files(root: &Path) -> Vec<CommandFile> {
    [
        (MAKEFILES, makefile_commands as ReadCommands),
        (JUSTFILES, justfile_commands),
    ]
    .into_iter()
    .filter_map(|(names, read)| {
        // The tool reads only the first file that exists.
        let (file, content) = names.iter().find_map(|name| {
            read_project_file(root, &root.join(name)).map(|content| (*name, content))
        })?;
        if content.len() > MAX_FILE_BYTES {
            return None;
        }
        let commands = read(&content).into_commands();
        (!commands.is_empty()).then(|| CommandFile {
            file: file.to_string(),
            commands,
            own_shell: true,
        })
    })
    .collect()
}

/// The lines of `content`, where a line that ends with `\` continues on the
/// next one. A line above the length limit is left out.
fn logical_lines(content: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut open: Option<String> = None;
    for line in content.lines() {
        let mut text = match open.take() {
            Some(mut start) => {
                start.push_str(line.trim_start());
                start
            }
            None => line.to_string(),
        };
        if text.ends_with('\\') {
            text.pop();
            text.push(' ');
            open = Some(text);
        } else {
            lines.push(text);
        }
    }
    lines.extend(open);
    lines.retain(|line| line.len() <= MAX_LINE_BYTES);
    lines
}

/// The recipe commands of a makefile, and the commands of the `$(shell ...)`
/// calls that make runs.
fn makefile_commands(content: &str) -> CommandList {
    let mut makefile = Makefile::default();
    for line in logical_lines(content) {
        makefile.read_line(&line);
    }
    makefile.commands()
}

#[derive(Default)]
struct Makefile {
    variables: Variables,
    rules: Vec<RecipeRule>,
    /// The variables that a target sets for its recipe, by target.
    overrides: FxHashMap<String, Vec<Override>>,
    /// The same for a target pattern (`test-%`).
    pattern_overrides: Vec<(String, Vec<Override>)>,
    /// The name and the lines of the open `define`.
    open_define: Option<(String, Vec<String>)>,
    /// Whether one shell runs all lines of a recipe (`.ONESHELL`).
    one_shell: bool,
    /// The number of open conditions.
    conditions: usize,
}

/// A variable assignment for one target.
#[derive(Clone, PartialEq, Eq)]
struct Override {
    name: Rc<str>,
    value: Rc<str>,
    /// `None` when the value has no more references.
    flavor: Option<Flavor>,
}

/// A rule with its prerequisites and the lines of its recipe.
struct RecipeRule {
    target: String,
    /// Whether a later rule for a target replaces the recipe of this one. A `::`
    /// rule keeps its recipe, and only one branch of a condition counts for make.
    is_replaceable: bool,
    prerequisites: String,
    recipe: Vec<String>,
}

impl Makefile {
    fn read_line(&mut self, line: &str) {
        if let Some((name, mut lines)) = self.open_define.take() {
            if line.trim_start().starts_with("endef") {
                self.variables.set(&name, &lines.join("\n"));
            } else {
                lines.push(line.to_string());
                self.open_define = Some((name, lines));
            }
            return;
        }
        if let Some(recipe) = line.strip_prefix('\t') {
            // A line with a tab before the first rule is not a recipe line.
            if let Some(rule) = self.rules.last_mut() {
                rule.recipe.push(recipe.to_string());
            }
            return;
        }
        let line = without_comment(line.trim());
        if line.is_empty() {
            return;
        }
        if let Some((name, value, flavor)) = assignment(line) {
            self.assign(name, value, flavor);
            return;
        }
        let first = line.split([' ', '\t', '(']).next().unwrap_or_default();
        if first == "define" {
            let name = line["define".len()..].trim_end_matches([':', '?', '+', '=', ' ']);
            self.open_define = Some((name.trim().to_string(), Vec::new()));
        } else if DIRECTIVES.contains(&first) {
            if first.starts_with("if") {
                self.conditions += 1;
            } else if first == "endif" {
                self.conditions = self.conditions.saturating_sub(1);
            }
            // Make expands a condition, and a command in it runs.
            let _ = self.variables.expand(line, make_reference);
        } else if let Some(rule) = rule(line) {
            self.add_rule(&rule);
        } else {
            let _ = self.variables.expand(line, make_reference);
        }
    }

    fn add_rule(&mut self, rule: &Rule<'_>) {
        self.one_shell |= rule.target.trim() == ".ONESHELL";
        let _ = self.variables.expand(rule.target, make_reference);
        if let Some((name, value, flavor)) = assignment(rule.inputs) {
            let entry = Override {
                name: name.into(),
                value: value.into(),
                flavor: Some(flavor),
            };
            for target in rule.target.split_whitespace() {
                self.add_override(target, &entry);
            }
            return;
        }
        let prerequisites = self.variables.expand(rule.inputs, make_reference);
        self.rules.push(RecipeRule {
            target: rule.target.to_string(),
            is_replaceable: !rule.is_double && self.conditions == 0,
            prerequisites: prerequisites.unwrap_or_default(),
            recipe: rule.command.map(str::to_string).into_iter().collect(),
        });
    }

    /// Set a variable for `target`. Make expands an immediate value here, with
    /// the variables that the target has so far.
    fn add_override(&mut self, target: &str, entry: &Override) {
        let mut entry = entry.clone();
        if matches!(entry.flavor, Some(Flavor::Immediate | Flavor::Shell)) {
            let known = self.target_overrides(target);
            let value = self.with_overrides(&known, |makefile| {
                makefile.apply(&entry);
                makefile
                    .variables
                    .expand(&format!("$({})", entry.name), make_reference)
            });
            let value = value.unwrap_or_else(|| format!("${{{}}}", entry.name));
            entry.value = value.into();
            entry.flavor = None;
        }
        let overrides = if target.contains('%') {
            let patterns = &mut self.pattern_overrides;
            if let Some(index) = patterns.iter().position(|(pattern, _)| pattern == target) {
                &mut patterns[index].1
            } else if patterns.len() < MAX_OVERRIDES {
                &mut patterns.push_mut((target.to_string(), Vec::new())).1
            } else {
                return;
            }
        } else {
            self.overrides.entry(target.to_string()).or_default()
        };
        if overrides.len() < MAX_OVERRIDES {
            overrides.push(entry);
        }
    }

    /// The variables of `target`: the ones of its patterns, and then its own. The
    /// value of a longer pattern hides the one of a shorter pattern.
    fn target_overrides(&self, target: &str) -> Vec<Override> {
        let mut patterns: Vec<_> = self
            .pattern_overrides
            .iter()
            .filter(|(pattern, _)| pattern == target || matches_pattern(target, pattern))
            .collect();
        patterns.sort_by_key(|(pattern, _)| pattern.len());
        let patterns = patterns.into_iter().map(|(_, overrides)| overrides);
        let own = self.overrides.get(target);
        patterns.chain(own).flatten().cloned().collect()
    }

    /// Call `read` while the variables of `overrides` hide those of the file.
    fn with_overrides<T>(
        &mut self,
        overrides: &[Override],
        read: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let saved: Vec<_> = overrides
            .iter()
            .map(|entry| (&entry.name, self.variables.save(&entry.name)))
            .collect();
        for entry in overrides {
            self.apply(entry);
        }
        let result = read(self);
        for (name, value) in saved {
            self.variables.restore(name, value);
        }
        result
    }

    fn apply(&mut self, entry: &Override) {
        match entry.flavor {
            Some(flavor) => self.assign(&entry.name, &entry.value, flavor),
            None => self
                .variables
                .set_text(&entry.name, entry.value.to_string()),
        }
    }

    fn assign(&mut self, name: &str, value: &str, flavor: Flavor) {
        let variables = &mut self.variables;
        match flavor {
            Flavor::Default if variables.contains(name) => {}
            Flavor::Deferred | Flavor::Default => variables.set(name, value),
            Flavor::Immediate => variables.set_expanded(name, value, make_reference),
            Flavor::Append => variables.append(name, value, make_reference),
            Flavor::Shell => {
                variables.set_expanded(name, &format!("$(shell {value})"), make_reference);
            }
        }
    }

    fn commands(mut self) -> CommandList {
        let mut commands = CommandList::default();
        for command in self.variables.take_commands() {
            commands.push(None, command);
        }
        let mut rules = std::mem::take(&mut self.rules);
        drop_replaced_recipes(&mut rules);
        for rule in rules {
            if commands.is_full() || self.variables.is_spent() {
                break;
            }
            if !rule.recipe.is_empty() {
                self.push_rule(&rule, &mut commands);
            }
        }
        for command in self.variables.take_commands() {
            commands.push(None, command);
        }
        commands
    }

    /// Add the recipe of a rule. It runs once for each target, so it counts once
    /// for each set of variables that its targets have.
    fn push_rule(&mut self, rule: &RecipeRule, commands: &mut CommandList) {
        let mut variants: Vec<Vec<Override>> = Vec::new();
        for target in rule.target.split_whitespace() {
            let overrides = self.target_overrides(target);
            if !variants.contains(&overrides) {
                variants.push(overrides);
            }
            if variants.len() >= MAX_OVERRIDES {
                break;
            }
        }
        for overrides in variants {
            self.with_overrides(&overrides, |makefile| makefile.push_recipe(rule, commands));
        }
    }

    fn push_recipe(&mut self, rule: &RecipeRule, commands: &mut CommandList) {
        let first = rule.prerequisites.split_whitespace().next();
        self.variables
            .set_text("<", first.unwrap_or_default().to_string());
        self.variables.set_text("^", rule.prerequisites.clone());
        let mut script = String::new();
        for line in &rule.recipe {
            if commands.is_full() || self.variables.is_spent() {
                return;
            }
            let line = self.variables.expand(line, make_reference);
            if self.one_shell {
                // A script with an unknown line can run in an unknown directory.
                let Some(line) = line else { return };
                script.push_str(line.trim_start_matches(RECIPE_MODIFIERS));
                script.push('\n');
            } else if let Some(text) = line {
                // A `define` gives more than one line.
                for line in text.lines() {
                    push_command(line, None, commands);
                }
            }
        }
        if !script.is_empty() {
            commands.push(None, script);
        }
    }
}

/// Remove each target whose recipe a later rule replaces.
fn drop_replaced_recipes(rules: &mut Vec<RecipeRule>) {
    let mut replaced: FxHashSet<String> = FxHashSet::default();
    for rule in rules.iter_mut().rev() {
        if !rule.is_replaceable || rule.recipe.is_empty() || rule.target.contains(['%', '$']) {
            continue;
        }
        let targets: Vec<&str> = rule
            .target
            .split_whitespace()
            .filter(|target| !replaced.contains(*target))
            .collect();
        let targets = targets.join(" ");
        replaced.extend(targets.split_whitespace().map(str::to_string));
        rule.target = targets;
    }
    rules.retain(|rule| !rule.target.trim().is_empty());
}

/// Whether `target` has the form of `pattern`, where `%` is any text.
fn matches_pattern(target: &str, pattern: &str) -> bool {
    pattern.split_once('%').is_some_and(|(start, end)| {
        target
            .strip_prefix(start)
            .is_some_and(|rest| rest.len() > end.len() && rest.ends_with(end))
    })
}

/// Add a recipe line without its modifiers and its comment.
fn push_command(line: &str, dir: Option<&str>, commands: &mut CommandList) {
    let command = without_shell_comment(line.trim_start_matches(RECIPE_MODIFIERS)).trim_end();
    if !command.is_empty() {
        commands.push(dir, command.to_string());
    }
}

/// `line`, which is not a recipe line, without its comment. The text after the
/// `;` of a rule is a command, and the shell reads a `#` in it.
fn without_comment(line: &str) -> &str {
    let Some(comment) = separator(line, '#') else {
        return line;
    };
    let text = &line[..comment];
    let has_command = separator(text, ';').is_some() && assignment(text).is_none();
    if has_command { line } else { text.trim_end() }
}

/// When make expands the value of an assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flavor {
    /// `=`: at each use.
    Deferred,
    /// `:=`, `::=` and `:::=`: at the assignment.
    Immediate,
    /// `?=`: as for `=`, and only when the variable has no value.
    Default,
    /// `+=`: as for the assignment that it extends.
    Append,
    /// `!=`: the value is a command, and its output is the text.
    Shell,
}

/// The name, the value and the flavor of a variable assignment. `None` for a
/// rule, also for one that sets a variable for its target (`a: X = 1`).
fn assignment(line: &str) -> Option<(&str, &str, Flavor)> {
    let mut line = line;
    while let Some(rest) = ["export ", "override ", "private "]
        .iter()
        .find_map(|word| line.strip_prefix(word))
    {
        line = rest.trim_start();
    }
    let (left, value) = line.split_once('=')?;
    let flavor = match left.chars().next_back() {
        Some(':') => Flavor::Immediate,
        Some('?') => Flavor::Default,
        Some('+') => Flavor::Append,
        Some('!') => Flavor::Shell,
        _ => Flavor::Deferred,
    };
    let name = left.trim_end_matches([':', '?', '+', '!']).trim();
    is_name(name).then(|| (name, value.trim(), flavor))
}

/// The parts of a rule line.
struct Rule<'a> {
    target: &'a str,
    /// Whether the rule has two colons.
    is_double: bool,
    /// The prerequisites.
    inputs: &'a str,
    /// The command after the `;`.
    command: Option<&'a str>,
}

/// The parts of `line` when it is a rule. The line is not an assignment.
fn rule(line: &str) -> Option<Rule<'_>> {
    let colon = separator(line, ':')?;
    let end = separator(&line[colon..], ';').map(|end| colon + end);
    let head = &line[..end.unwrap_or(line.len())];
    let target = &line[..colon];
    let is_double = head[colon..].starts_with("::");
    let inputs = head[colon..].trim_start_matches(':');
    if assignment(inputs.trim()).is_some() {
        // The rule sets a variable for its target and has no recipe.
        return Some(Rule {
            target,
            is_double,
            inputs: inputs.trim(),
            command: None,
        });
    }
    Some(Rule {
        target,
        is_double,
        inputs: inputs.split('|').next().unwrap_or_default().trim(),
        command: end.map(|end| &line[end + 1..]),
    })
}

/// The position of the first `separator` outside `$(...)` and `${...}`,
/// without a `\` before it.
fn separator(text: &str, separator: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        match ch {
            '(' | '{' => depth += 1,
            ')' | '}' => depth = depth.saturating_sub(1),
            ch if ch == separator && depth == 0 && !escaped => return Some(index),
            _ => {}
        }
        escaped = ch == '\\';
    }
    None
}

/// A make reference: `$(NAME)`, `${NAME}`, `$X`, `$$` or a function call.
fn make_reference(text: &str) -> Option<Reference<'_>> {
    let rest = text.strip_prefix('$')?;
    let first = rest.chars().next()?;
    let close = match first {
        '(' => ')',
        '{' => '}',
        '$' => {
            return Some(Reference {
                len: 2,
                value: ReferenceValue::Text("$"),
            });
        }
        // An automatic variable that depends on the target has no value here.
        '@' | '*' | '?' | '+' | '%' | '|' => return None,
        _ => {
            let end = first.len_utf8();
            return Some(Reference {
                len: 1 + end,
                value: ReferenceValue::Variable(&rest[..end]),
            });
        }
    };
    let body = &rest[1..];
    let end = closing(body, first, close)?;
    let inner = body[..end].trim();
    let value = if matches!(inner, "CURDIR" | "PWD") {
        ReferenceValue::Text(".")
    } else if is_name(inner) || matches!(inner, "<" | "^") {
        ReferenceValue::Variable(inner)
    } else if let Some(command) = inner.strip_prefix("shell ") {
        ReferenceValue::Command(command.trim())
    } else {
        make_function(inner)
    };
    Some(Reference {
        len: 2 + end + 1,
        value,
    })
}

/// The value of a function call without its parentheses.
fn make_function(call: &str) -> ReferenceValue<'_> {
    let (name, arguments) = call.split_once([' ', '\t']).unwrap_or((call, ""));
    match name {
        "if" => ReferenceValue::Lazy(LazyFunction::If, arguments),
        "or" => ReferenceValue::Lazy(LazyFunction::Or, arguments),
        "and" => ReferenceValue::Lazy(LazyFunction::And, arguments),
        "call" => {
            let (name, arguments) = arguments.split_once(',').unwrap_or((arguments, ""));
            ReferenceValue::Call(name.trim(), arguments)
        }
        _ => ReferenceValue::Arguments(call),
    }
}

/// The position of the `close` that ends a reference body.
fn closing(body: &str, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    for (index, ch) in body.char_indices() {
        if ch == open {
            depth += 1;
        } else if ch == close {
            if depth == 0 {
                return Some(index);
            }
            depth -= 1;
        }
    }
    None
}

/// The recipe commands of a justfile. A recipe that starts with a shebang or has
/// the `[script]` attribute is one script: a shell script gives its commands, and
/// a script in another language gives none.
fn justfile_commands(content: &str) -> CommandList {
    let (mut variables, recipes) = justfile_recipes(content);
    let mut commands = CommandList::default();
    for recipe in recipes {
        if commands.is_full() || variables.is_spent() {
            break;
        }
        let dir = recipe.dir.as_deref();
        let shebang = recipe
            .lines
            .first()
            .and_then(|line| line.strip_prefix("#!"));
        let interpreter = shebang.or(recipe.interpreter.as_deref());
        let lines = recipe
            .lines
            .iter()
            .map(|line| variables.expand(line, template_reference));
        match interpreter {
            Some(name) if is_shell(name) => {
                // A script with an unknown line can run in an unknown directory.
                if let Some(script) = lines.collect::<Option<Vec<String>>>() {
                    commands.push(dir, script.join("\n"));
                }
            }
            Some(_) => {}
            None => {
                for line in lines.flatten() {
                    push_command(&line, dir, &mut commands);
                }
            }
        }
    }
    commands
}

/// A recipe of a justfile.
#[derive(Default)]
struct JustRecipe {
    lines: Vec<String>,
    /// The program of the `[script]` attribute.
    interpreter: Option<String>,
    /// The directory of the `[working-directory]` attribute, or of the setting.
    dir: Option<String>,
}

impl JustRecipe {
    /// Read a line of attributes, such as `[script('bash'), unix]`.
    fn read_attributes(&mut self, line: &str) {
        let line = line.trim_start_matches('[').trim_end_matches(']');
        for attribute in line.split(',') {
            let end = attribute.find([':', '(']).unwrap_or(attribute.len());
            let value = attribute[end..].trim_matches([':', '(', ')', ' ']);
            let value = quoted(value).map(str::to_string);
            match attribute[..end].trim() {
                "script" => self.interpreter = Some(value.unwrap_or_else(|| "sh".to_string())),
                "working-directory" => {
                    self.dir = match (self.dir.take(), value) {
                        (Some(outer), Some(dir)) => Some(format!("{outer}/{dir}")),
                        (outer, dir) => dir.or(outer),
                    };
                }
                _ => {}
            }
        }
    }
}

/// The variables of a justfile that hold plain text, and its recipes.
fn justfile_recipes(content: &str) -> (Variables, Vec<JustRecipe>) {
    let mut variables = Variables::default();
    let mut recipes: Vec<JustRecipe> = Vec::new();
    let mut in_recipe = false;
    let lines = logical_lines(content);
    let dir = lines.iter().find_map(|line| {
        let (name, value) = line.split_once(":=")?;
        let is_directory = name.split_whitespace().eq(["set", "working-directory"]);
        quoted(value.trim())
            .filter(|_| is_directory)
            .map(str::to_string)
    });
    let new_recipe = || JustRecipe {
        dir: dir.clone(),
        ..JustRecipe::default()
    };
    let mut next = new_recipe();
    for line in &lines {
        if line.starts_with([' ', '\t']) {
            if in_recipe && let Some(recipe) = recipes.last_mut() {
                recipe.lines.push(line.trim().to_string());
            }
            continue;
        }
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            in_recipe = false;
            next.read_attributes(line);
            continue;
        }
        let first = line.split_whitespace().next().unwrap_or_default();
        let assignment = line.split_once(":=");
        in_recipe = assignment.is_none()
            && line.contains(':')
            && !line.starts_with('#')
            && !JUST_KEYWORDS.contains(&first);
        if in_recipe {
            recipes.push(std::mem::replace(&mut next, new_recipe()));
        } else if let Some((name, value)) = assignment {
            let name = name.trim().trim_start_matches("export ").trim();
            if let Some(value) = quoted(value.trim())
                && is_name(name)
            {
                variables.set_text(name, value.to_string());
            }
        }
    }
    (variables, recipes)
}

/// The text in the quotes of a plain string.
fn quoted(value: &str) -> Option<&str> {
    ['"', '\''].iter().find_map(|quote| {
        value
            .strip_prefix(*quote)?
            .strip_suffix(*quote)
            .filter(|text| !text.contains(*quote))
    })
}

fn is_shell(interpreter: &str) -> bool {
    interpreter
        .split_whitespace()
        .filter_map(|word| word.rsplit('/').next())
        .any(|word| SHELLS.contains(&word))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(commands: CommandList) -> Vec<String> {
        let commands = commands.into_commands();
        commands.into_iter().map(|command| command.text).collect()
    }

    #[test]
    fn makefile_recipes_give_commands_with_plain_variables() {
        let makefile = "\tnode not-a-recipe.js\n\
            BIN ?= node_modules/.bin\n\
            FLAGS := --quiet\n\
            FLAGS += --fix\n\
            Q := @\n\
            VERSION := $(shell node scripts/version.js \"$(FLAGS)\")\n\
            lint\\:all: X = npx not-a-command\n\
            help: # npx comment; npx comment\n\
            lint: $(SRC) ; npx inline-tool\n\
            \t# npx comment-tool\n\
            \techo \"#\" # npx comment-tool\n\
            \t$(call log,\"npx text-tool\")\n\
            \t$(Q)$(BIN)/eslint $(FLAGS) \\\n\
            \t  $$FILES $(UNKNOWN)\n\
            ifeq ($(CI),true)\n\
            \t-cd web && node build.js > $@\n\
            endif\n\
            GEN := scripts/gen.js\n\
            out.json: $(GEN) $(SRC) | dir\n\
            GEN := scripts/other.js\n\
            GEN ?= scripts/another.js\n\
            \tnode $< $(CURDIR)/a.js\n";
        assert_eq!(
            texts(makefile_commands(makefile)),
            [
                "node scripts/version.js \"--quiet --fix\"",
                "npx inline-tool",
                "echo \"#\"",
                "node_modules/.bin/eslint --quiet --fix  $FILES ${UNKNOWN}",
                "cd web && node build.js > $@",
                "node scripts/gen.js ./a.js",
            ]
        );
    }

    /// A generated or hostile makefile repeats a long text many times.
    #[test]
    fn a_makefile_gives_a_limited_amount_of_text() {
        let long = "x ".repeat(5_000);
        let rules = format!("V := {long}\na: {long}\n");
        for line in ["\tnode $(V)\n", "\tnode $^\n", "\tnode x.js\n"] {
            let makefile = format!("{rules}{}", line.repeat(20_000));
            let commands = texts(makefile_commands(&makefile));
            let bytes: usize = commands.iter().map(String::len).sum();
            assert!(
                commands.len() <= 10_000 && bytes < 2 * 1024 * 1024,
                "{line}"
            );
        }
    }

    #[test]
    fn justfile_recipes_give_commands_and_a_script_recipe_is_one_script() {
        let justfile = "set shell := [\"bash\", \"-c\"]\n\
            alias b := build\n\
            runner := \"npx tsx\"\n\
            \n\
            # Build it.\n\
            [private]\n\
            build target='all': lint\n    \
                @{{runner}} build.ts {{ target }}\n    \
                -node {{justfile_directory()}}/a.js\n\
            \n\
            script:\n    \
                #!/usr/bin/env bash\n    \
                set -e\n    \
                node b.js\n\
            \n\
            other:\n    \
                #!/usr/bin/env node\n    \
                node('c.js')\n";
        assert_eq!(
            texts(justfile_commands(justfile)),
            [
                "npx tsx build.ts ${target}",
                "node ./a.js",
                "#!/usr/bin/env bash\nset -e\nnode b.js",
            ]
        );
    }
}
