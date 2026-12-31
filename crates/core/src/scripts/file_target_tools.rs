//! Tools that read their file arguments but never execute them.

use super::{could_be_file_path, looks_like_file_path, strip_surrounding_quotes, tool_name};

/// A tool that reads its file arguments but never executes them: a formatter,
/// linter, spell checker, or code-quality checker (issue #2954). Its positional
/// arguments are not entry points. The tool itself still counts as a used
/// dependency, and its `--config` argument still counts as a config file.
struct FileTargetTool {
    /// Binary names of the tool.
    names: &'static [&'static str],
    /// Flags whose value names a module that the tool loads and runs, such as
    /// a custom formatter, plugin, or parser. A path value of such a flag stays
    /// reachable.
    loading_flags: &'static [&'static str],
    /// Flags whose value names a directory of modules that the tool loads,
    /// such as a rule directory. The source files directly in that directory
    /// stay reachable.
    directory_flags: &'static [&'static str],
}

/// Every [`FileTargetTool`], sorted by first name.
const FILE_TARGET_TOOLS: &[FileTargetTool] = &[
    FileTargetTool {
        names: &["alex"],
        loading_flags: &[],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["biome", "rome"],
        loading_flags: &[],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["cspell"],
        loading_flags: &["--reporter"],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["depcruise", "dependency-cruiser"],
        loading_flags: &["--webpack-config"],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["dprint"],
        loading_flags: &[],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["editorconfig-checker", "ec", "eclint"],
        loading_flags: &[],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["ember-template-lint"],
        loading_flags: &["--config-path"],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["eslint", "eslint_d"],
        loading_flags: &["-f", "--format", "--parser"],
        directory_flags: &["--rulesdir"],
    },
    FileTargetTool {
        names: &["htmlhint"],
        loading_flags: &[],
        directory_flags: &["--rulesdir"],
    },
    FileTargetTool {
        names: &["jscpd"],
        loading_flags: &[],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["jshint"],
        loading_flags: &["--reporter"],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["madge"],
        loading_flags: &["--webpack-config", "--require-config"],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["markdownlint"],
        loading_flags: &["-r", "--rules"],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["markdownlint-cli2"],
        loading_flags: &[],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["markuplint"],
        loading_flags: &[],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["oxfmt", "oxlint"],
        loading_flags: &[],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["prettier"],
        loading_flags: &["--plugin"],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["remark"],
        loading_flags: &["-u", "--use", "-r", "--rc-path"],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["secretlint"],
        loading_flags: &["--secretlintrc"],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["standard", "semistandard", "ts-standard"],
        loading_flags: &["--parser"],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["steiger"],
        loading_flags: &[],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["stylelint"],
        loading_flags: &["--custom-formatter", "--custom-syntax"],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["textlint"],
        loading_flags: &["-f", "--format", "--rule", "--plugin", "--preset"],
        directory_flags: &["--rulesdir"],
    },
    FileTargetTool {
        names: &["tombi"],
        loading_flags: &[],
        directory_flags: &[],
    },
    FileTargetTool {
        names: &["tslint"],
        loading_flags: &[],
        directory_flags: &["-r", "--rules-dir", "-s", "--formatters-dir"],
    },
    FileTargetTool {
        names: &["xo"],
        loading_flags: &["--reporter"],
        directory_flags: &[],
    },
];

/// Return the [`FileTargetTool`] that `binary` invokes. A path such as
/// `./node_modules/.bin/eslint` resolves to its file name.
fn file_target_tool(binary: &str) -> Option<&'static FileTargetTool> {
    let name = tool_name(binary);
    FILE_TARGET_TOOLS
        .iter()
        .find(|tool| tool.names.contains(&name))
}

/// Return `true` when `binary` only reads its file arguments (a formatter,
/// linter, or checker), so those arguments must not become entry points.
#[must_use]
pub fn is_file_target_tool(binary: &str) -> bool {
    file_target_tool(binary).is_some()
}

/// Source extensions a tool loads from a rule or formatter directory.
const DIRECTORY_MODULE_GLOB: &str = "*.{js,cjs,mjs,ts,cts,mts}";

/// Return the modules that a file-target tool loads through its flags
/// (`eslint -f ./tools/fmt.js src` yields `./tools/fmt.js`). A directory flag
/// yields a glob for the source files directly in that directory
/// (`eslint --rulesdir ./rules` yields `./rules/*.{js,cjs,mjs,ts,cts,mts}`).
/// Positional targets are not returned. Both `--flag value` and
/// `--flag=value` forms are recognized, and surrounding quotes are removed.
#[must_use]
pub fn file_target_tool_loaded_files(binary: &str, args: &[&str]) -> Vec<String> {
    let Some(tool) = file_target_tool(binary) else {
        return Vec::new();
    };
    let takes_value =
        |flag: &str| tool.loading_flags.contains(&flag) || tool.directory_flags.contains(&flag);
    let mut files = Vec::new();
    let mut idx = 0;
    while idx < args.len() {
        let token = args[idx];
        idx += 1;
        let (flag, value) = if takes_value(token) {
            let Some(&next) = args.get(idx) else { break };
            idx += 1;
            (token, next)
        } else if let Some((flag, value)) = token.split_once('=')
            && takes_value(flag)
        {
            (flag, value)
        } else {
            continue;
        };
        let value = strip_surrounding_quotes(value);
        if tool.directory_flags.contains(&flag) {
            files.extend(directory_module_glob(value));
        } else if looks_like_file_path(value) {
            files.push(value.to_string());
        }
    }
    files
}

/// Return the glob for the modules directly in `dir`, or `None` when the value
/// cannot be a local directory.
fn directory_module_glob(dir: &str) -> Option<String> {
    if dir.is_empty()
        || dir.starts_with('-')
        || dir.starts_with('@')
        || dir.contains("://")
        || dir.contains(char::is_whitespace)
        || !could_be_file_path(dir)
    {
        return None;
    }
    let dir = dir.trim_end_matches('/');
    Some(match dir.trim_start_matches("./") {
        "" | "." => DIRECTORY_MODULE_GLOB.to_string(),
        _ => format!("{dir}/{DIRECTORY_MODULE_GLOB}"),
    })
}
