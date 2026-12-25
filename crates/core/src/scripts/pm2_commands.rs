//! The apps of a PM2 ecosystem config, as the commands that start them.

use std::path::{Path, PathBuf};

use fallow_config::ResolvedConfig;
use oxc_ast::ast::{
    Argument, Expression, ObjectExpression, ObjectPropertyKind, Program, Statement,
};
use rustc_hash::FxHashSet;

use super::is_ignored;
use super::vercel_commands::exported_binding;
use crate::discover::project_read::{is_inside_scope, is_project_file, read_project_file};
use crate::plugins::config_parser::{
    array_expression, expression_to_path_string, expression_to_string, find_config_object,
    find_exported_init, find_module_export_expression, is_dirname_anchor, lexical_normalize,
    object_expression, path_to_config_string, property_expr, property_key_to_string,
};

/// The configs that `pm2 start` searches for, and the `pm2.config` names that
/// Fallow also keeps in use.
const CONFIG_FILES: &[&str] = &[
    "ecosystem.config.js",
    "ecosystem.config.cjs",
    "ecosystem.config.mjs",
    "ecosystem.json",
    "pm2.config.js",
    "pm2.config.cjs",
    "pm2.config.mjs",
];

/// The start command of each app in the PM2 configs of `dir`, relative to
/// `dir`. The name of a command is the file and the position of the app.
pub(super) fn config_commands(config: &ResolvedConfig, dir: &Path) -> Vec<(String, String)> {
    let mut commands = Vec::new();
    for name in CONFIG_FILES {
        let path = dir.join(name);
        // Most packages have no such file, and a glob match costs more than
        // the failed read.
        let Some(source) = read_project_file(dir, &path) else {
            continue;
        };
        if is_ignored(config, &path) {
            continue;
        }
        let apps = crate::plugins::config_parser::extract_from_source(&source, &path, |program| {
            Some(
                apps(program)
                    .into_iter()
                    .map(|app| start_command(app, dir))
                    .collect::<Vec<_>>(),
            )
        });
        for (index, command) in apps.into_iter().flatten().enumerate() {
            commands.extend(command.map(|command| (format!("{name}#{index}"), command)));
        }
    }
    commands
}

/// The keys that hold the list of apps, in the order of PM2.
const APP_KEYS: [&str; 2] = ["apps", "pm2"];

/// PM2 reads `apps`, `pm2`, or else the export itself, as one app or a list of
/// apps. It loads an ES module with `require`, so it reads the named exports
/// of that module and not its default export.
fn apps<'a>(program: &'a Program<'a>) -> Vec<&'a ObjectExpression<'a>> {
    let is_module = program.body.iter().any(|statement| {
        matches!(
            statement,
            Statement::ExportDefaultDeclaration(_)
                | Statement::ExportNamedDeclaration(_)
                | Statement::ExportDeclaration(_)
        )
    });
    if is_module {
        return APP_KEYS
            .iter()
            .find_map(|key| exported_binding(program, key))
            .and_then(|local| find_exported_init(program, Some(local)))
            .map(app_objects)
            .unwrap_or_default();
    }
    // Only a literal shows the apps. The result of a call, such as
    // `Object.assign(...)`, is not known.
    let config = match find_module_export_expression(program) {
        Some(Expression::Identifier(name)) => find_exported_init(program, Some(&name.name)),
        Some(export) => Some(export),
        // A JSON file has no export.
        None => {
            return find_config_object(program)
                .map(root_apps)
                .unwrap_or_default();
        }
    };
    let Some(config) = config else {
        return Vec::new();
    };
    if array_expression(config).is_some() {
        return app_objects(config);
    }
    object_expression(config).map(root_apps).unwrap_or_default()
}

/// The apps of the root object of a config.
fn root_apps<'a>(config: &'a ObjectExpression<'a>) -> Vec<&'a ObjectExpression<'a>> {
    if !is_static_object(config) {
        return Vec::new();
    }
    APP_KEYS
        .iter()
        .find_map(|key| property_expr(config, key))
        .map_or_else(|| vec![config], app_objects)
}

fn app_objects<'a>(apps: &'a Expression<'a>) -> Vec<&'a ObjectExpression<'a>> {
    if let Some(list) = array_expression(apps) {
        return list
            .elements
            .iter()
            .filter_map(|item| item.as_expression().and_then(object_expression))
            .collect();
    }
    object_expression(apps).into_iter().collect()
}

/// Whether each key of an object is known and occurs once. A spread, a
/// computed key or a second key can replace the value of a key.
fn is_static_object(object: &ObjectExpression<'_>) -> bool {
    let mut keys = FxHashSet::default();
    object.properties.iter().all(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) => {
            !property.computed && keys.insert(property_key_to_string(&property.key))
        }
        ObjectPropertyKind::SpreadProperty(_) => false,
    })
}

/// The command that PM2 runs for one app, relative to `dir`, the directory of
/// the config. PM2 resolves the script from `cwd`. A script that is not a file
/// is a program on `PATH`.
fn start_command(app: &ObjectExpression<'_>, dir: &Path) -> Option<String> {
    if !is_static_object(app) {
        return None;
    }
    // The key of the PM2 schema comes first, then its aliases.
    let first = |keys: &[&str]| keys.iter().find_map(|key| property_expr(app, key));
    let dir = lexical_normalize(dir);
    let cwd = match first(&["cwd"]) {
        None => dir.clone(),
        Some(expression) => resolve_path(expression, &dir, &dir)?,
    };
    let cwd_prefix = cwd.strip_prefix(&dir).ok()?.to_path_buf();
    let in_dir = cwd_prefix.as_os_str().is_empty();

    // PM2 runs `script`, `cmd` or `command` in a shell when it has a space. It
    // reads `exec` later, as a path only.
    let is_set =
        |value: &&Expression<'_>| expression_to_string(value).is_none_or(|text| !text.is_empty());
    let shell_value = ["script", "cmd", "command"]
        .iter()
        .find_map(|key| property_expr(app, key).filter(is_set));
    if let Some(shell) = shell_value
        .and_then(expression_to_string)
        .filter(|text| text.contains(' '))
    {
        return in_dir.then_some(shell);
    }
    let script_value = shell_value.or_else(|| property_expr(app, "exec").filter(is_set))?;
    let script = resolve_path(script_value, &cwd, &dir)?;
    // A script outside `dir` gives no command, and no probe of the disk.
    let file = script
        .strip_prefix(&dir)
        .ok()
        .filter(|file| !file.as_os_str().is_empty())?;
    // A build output such as `dist/server.js` can be absent.
    if names_source_file(file) || (is_inside_scope(&dir, &script) && is_project_file(&dir, &script))
    {
        let interpreter = first(&["exec_interpreter", "interpreter", "execInterpreter"]);
        let program = interpreter_program(interpreter, file);
        let options = first(&[
            "node_args",
            "interpreter_args",
            "interpreterArgs",
            "nodeArgs",
        ])
        .filter(|_| program.is_some())
        .and_then(|value| plain_words(value, &cwd_prefix))
        .unwrap_or_default();
        // The arguments of the script are data for the app, not a command.
        // `node` gives credit to the file only.
        let program = program.unwrap_or_else(|| "node".to_owned());
        let file = path_to_config_string(file);
        let words: Vec<&str> = [program.as_str(), &options, &file]
            .into_iter()
            .filter(|word| !word.is_empty())
            .collect();
        return Some(words.join(" "));
    }
    let program = expression_to_string(script_value)?;
    let args = first(&["args"])
        .and_then(|value| plain_words(value, &cwd_prefix))
        .unwrap_or_default();
    (in_dir && !program.contains(['/', '\\']) && program != ".")
        .then(|| format!("{program} {args}").trim().to_owned())
}

/// The program that gets the interpreter arguments. `None` when PM2 starts the
/// file itself, or when the program is not known.
fn interpreter_program(interpreter: Option<&Expression<'_>>, file: &Path) -> Option<String> {
    let Some(interpreter) = interpreter else {
        // PM2 selects the program by the extension. It starts TypeScript with
        // Bun or Node, which accept the same preload options.
        let extension = file.extension()?.to_str()?;
        return matches!(
            extension,
            "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx"
        )
        .then(|| "node".to_owned());
    };
    expression_to_string(interpreter).filter(|program| {
        program != "none" && !program.is_empty() && !program.contains(char::is_whitespace)
    })
}

/// The path that an expression names. A string is relative to `cwd`. A path
/// that starts at `__dirname` is relative to `dir`. Any other call gives `None`.
fn resolve_path(expression: &Expression<'_>, cwd: &Path, dir: &Path) -> Option<PathBuf> {
    if is_dirname_anchor(expression) {
        return Some(dir.to_path_buf());
    }
    if let Some(text) = expression_to_string(expression) {
        return Some(lexical_normalize(&cwd.join(text)));
    }
    let Expression::CallExpression(call) = expression else {
        return None;
    };
    let is_anchored = call
        .arguments
        .first()
        .and_then(Argument::as_expression)
        .is_some_and(is_dirname_anchor);
    let path = expression_to_path_string(expression).filter(|_| is_anchored)?;
    Some(lexical_normalize(&dir.join(path)))
}

/// Whether a script is one path with a source extension.
fn names_source_file(script: &Path) -> bool {
    script
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| crate::discover::SOURCE_EXTENSIONS.contains(&extension))
}

/// The arguments of a string or of a list of strings. A `./` or `../` path is
/// relative to `cwd`, so it gets the prefix. A list with a character that is
/// special in a shell gives `None`, because PM2 starts no shell for it.
fn plain_words(expression: &Expression<'_>, cwd: &Path) -> Option<String> {
    let words: Vec<String> = match array_expression(expression) {
        Some(list) => list
            .elements
            .iter()
            .map(|item| item.as_expression().and_then(expression_to_string))
            .collect::<Option<_>>()?,
        None => expression_to_string(expression)?
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
    };
    let is_plain = |word: &String| {
        !word.is_empty()
            && word
                .chars()
                .all(|ch| ch.is_alphanumeric() || "-_./:=@,+%".contains(ch))
    };
    if !words.iter().all(is_plain) {
        return None;
    }
    let words: Vec<String> = words
        .into_iter()
        .map(|word| {
            // `--import=./hook.js` holds the path after the flag.
            let (flag, path) = match word.split_once('=') {
                Some((flag, path)) => (format!("{flag}="), path),
                None => (String::new(), word.as_str()),
            };
            let is_relative = path.starts_with("./") || path.starts_with("../");
            if is_relative && !cwd.as_os_str().is_empty() {
                format!("{flag}./{}", path_to_config_string(&cwd.join(path)))
            } else {
                word
            }
        })
        .collect();
    Some(words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(source: &str) -> Vec<String> {
        let project = tempfile::tempdir().expect("temp dir");
        for file in ["server/web.js", "jobs/worker.ts", "jobs/worker.py"] {
            let path = project.path().join(file);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
            std::fs::write(path, "").expect("write file");
        }
        std::fs::write(project.path().join("ecosystem.config.js"), source).expect("write config");
        let config = fallow_config::FallowConfig::default().resolve(
            project.path().to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        config_commands(&config, project.path())
            .into_iter()
            .map(|(_, command)| command)
            .collect()
    }

    #[test]
    fn starts_each_app_from_its_directory() {
        assert_eq!(
            commands(
                r"const path = require('path');
                module.exports = { apps: [
                    { name: 'web', script: './server/web.js', args: '--port 3000', cwd: __dirname },
                    { name: 'worker', script: 'worker.ts', cwd: './jobs', interpreter: 'tsx', args: './in.js' },
                    { name: 'hook', script: 'server/web.js', cwd: 'jobs', node_args: ['--import', './hook.js', '--require=./pre.js'] },
                    { name: 'anchor', script: path.join(__dirname, 'server/web.js'), cwd: 'jobs' },
                    { name: 'alias', cmd: 'server/web.js', exec: 'dead.js', exec_interpreter: 'node', interpreter: 'tsx' },
                    { name: 'words', command: 'server/web.js', args: ['--config', 'dead.js', 'cross-env'] },
                    { name: 'built', script: 'dist/main.js' },
                    { name: 'next', script: 'npm', args: ['run', 'start'] },
                    { name: 'shell', script: 'node server/web.js --once' },
                    { name: 'none', script: 'server/web.js', interpreter: 'none', node_args: ['--import', './dead.js'] },
                    { name: 'dynamic', script: 'server/web.js', interpreter: process.env.RUN, node_args: ['--import', './dead.js'] },
                    { name: 'python', script: 'jobs/worker.py', node_args: ['-r', './dead.js'] },
                    { name: 'order', script: 'server/web.js', interpreterArgs: '-r ./dead.js', interpreter_args: '-r ./used.js' },
                    { name: 'exec', script: '', exec: 'server/web.js' },
                ] };"
            ),
            [
                "node server/web.js",
                "tsx jobs/worker.ts",
                "node --import ./jobs/./hook.js --require=./jobs/./pre.js jobs/server/web.js",
                "node server/web.js",
                "node server/web.js",
                "node server/web.js",
                "node dist/main.js",
                "npm run start",
                "node server/web.js --once",
                "node server/web.js",
                "node server/web.js",
                "node jobs/worker.py",
                "node -r ./used.js server/web.js",
                "node server/web.js",
            ]
        );
    }

    #[test]
    fn a_value_that_is_not_static_gives_no_command() {
        assert!(
            commands(
                r"module.exports = { apps: [
                    { script: process.env.ENTRY },
                    { script: 'server/web.js', cwd: process.env.HOME },
                    { script: 'server/web.js', cwd: '/var/www/app' },
                    { script: '../web.js' },
                    { script: 'server/web.js', ...overrides() },
                    { script: 'server/web.js', script: process.env.ENTRY },
                    { name: 'no-script' },
                    { script: '', args: ['tsx', './dead.ts'] },
                    { script: '.', args: ['./dead.js'] },
                    { exec: 'node server/web.js --once' },
                ] };"
            )
            .is_empty()
        );
    }

    #[test]
    fn reads_one_app_and_a_list_as_the_export() {
        assert_eq!(
            commands("module.exports = { script: 'server/web.js' };"),
            ["node server/web.js"]
        );
        assert_eq!(
            commands("module.exports = [{ script: 'server/web.js' }];"),
            ["node server/web.js"]
        );
        assert_eq!(
            commands("module.exports = { pm2: [{ script: 'server/web.js' }] };"),
            ["node server/web.js"]
        );
        assert_eq!(
            commands(
                "const config = { apps: { script: 'server/web.js' } }; module.exports = config;"
            ),
            ["node server/web.js"]
        );
        assert!(
            commands(
                "module.exports = Object.assign({ apps: [{ script: 'server/web.js' }] }, other);"
            )
            .is_empty()
        );
    }

    #[test]
    fn reads_the_named_export_of_a_module() {
        assert!(
            commands(
                "const apps = [{ script: 'server/web.js' }]; export { apps } from './real.mjs';"
            )
            .is_empty()
        );
        assert_eq!(
            commands("export const apps = [{ script: 'server/web.js' }];"),
            ["node server/web.js"]
        );
        assert!(commands("export default { apps: [{ script: 'server/web.js' }] };").is_empty());
    }
}
