use std::path::{Path, PathBuf};

use fallow_types::discover::{EntryPoint, EntryPointSource};

use super::entry_points::{EntryProbe, resolve_script_entry_path};
use super::parse_scripts::{
    CommandRefContext, ScriptFileRefs, extract_script_file_refs_with_modules,
    looks_like_script_file,
};
use crate::scripts::{DeclaredScriptCall, MAX_SCRIPT_EXPANSIONS, MAX_SCRIPT_INDIRECTION_DEPTH};

/// Discover entry points from infrastructure config files (Dockerfile, Procfile, fly.toml).
///
/// These files reference source files as entry points for processes that run outside
/// the main JS/TS build pipeline (workers, migrations, cron jobs, etc.).
pub fn discover_infrastructure_entry_points(
    root: &Path,
    context: CommandRefContext<'_>,
) -> Vec<EntryPoint> {
    let _span = tracing::info_span!("discover_infrastructure_entry_points").entered();
    let file_refs = collect_infrastructure_file_refs(root, context);

    if file_refs.paths.is_empty() {
        return Vec::new();
    }

    let entries = resolve_infrastructure_file_refs(root, &file_refs);
    log_infrastructure_entries(&entries);
    entries
}

fn collect_infrastructure_file_refs(root: &Path, context: CommandRefContext<'_>) -> ScriptFileRefs {
    let mut file_refs = ScriptFileRefs::default();
    collect_dockerfile_refs(root, context, &mut file_refs);
    collect_procfile_refs(root, context, &mut file_refs);
    collect_fly_toml_refs(root, context, &mut file_refs);
    file_refs
}

fn collect_dockerfile_refs(
    root: &Path,
    context: CommandRefContext<'_>,
    file_refs: &mut ScriptFileRefs,
) {
    for dir in infrastructure_search_dirs(root) {
        for entry in super::project_read::read_project_dir(root, &dir)
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if is_dockerfile(&name_str)
                && let Some(content) = super::project_read::read_project_file(root, &entry.path())
            {
                file_refs.append(extract_dockerfile_file_refs(&content, context));
            }
        }
    }
}

fn infrastructure_search_dirs(root: &Path) -> Vec<PathBuf> {
    std::iter::once(root.to_path_buf())
        .chain(
            ["config", "docker", "deploy", ".docker"]
                .iter()
                .map(|d| root.join(d)),
        )
        .filter(|d| d.is_dir())
        .collect()
}

fn collect_procfile_refs(
    root: &Path,
    context: CommandRefContext<'_>,
    file_refs: &mut ScriptFileRefs,
) {
    if let Some(content) = super::project_read::read_project_file(root, &root.join("Procfile")) {
        file_refs.append(extract_procfile_file_refs(&content, context));
    }
}

fn collect_fly_toml_refs(
    root: &Path,
    context: CommandRefContext<'_>,
    file_refs: &mut ScriptFileRefs,
) {
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if (name_str == "fly.toml" || (name_str.starts_with("fly.") && name_str.ends_with(".toml")))
            && let Some(content) = super::project_read::read_project_file(root, &entry.path())
        {
            file_refs.append(extract_fly_toml_file_refs(&content, context));
        }
    }
}

/// Resolve the file references of the infrastructure commands. Only a module
/// that a script runtime runs can name a directory with an index file.
fn resolve_infrastructure_file_refs(root: &Path, file_refs: &ScriptFileRefs) -> Vec<EntryPoint> {
    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut entries: Vec<EntryPoint> = file_refs
        .paths
        .iter()
        .filter_map(|file_ref| {
            let probe = if file_refs.modules.contains(file_ref) {
                EntryProbe::ScriptModule
            } else {
                EntryProbe::ScriptPath
            };
            resolve_script_entry_path(
                root,
                file_ref,
                &canonical_root,
                EntryPointSource::InfrastructureConfig,
                probe,
            )
        })
        .collect();

    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries.dedup_by(|a, b| a.path == b.path);
    entries
}

fn log_infrastructure_entries(entries: &[EntryPoint]) {
    if !entries.is_empty() {
        tracing::info!(
            count = entries.len(),
            "infrastructure entry points discovered"
        );
    }
}

/// Check if a filename is a Dockerfile.
fn is_dockerfile(name: &str) -> bool {
    name == "Dockerfile"
        || (name.starts_with("Dockerfile.") && !name.ends_with(".dockerignore"))
        || name.ends_with(".Dockerfile")
}

/// Return `true` when any discovered Dockerfile under `root` runs a
/// production-only package install (`--prod`, `--production`, `--omit=dev`).
#[must_use]
pub fn has_production_only_install_dockerfile(root: &Path) -> bool {
    for dir in infrastructure_search_dirs(root) {
        for entry in super::project_read::read_project_dir(root, &dir)
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if is_dockerfile(&name_str)
                && let Some(content) = super::project_read::read_project_file(root, &entry.path())
                && dockerfile_installs_production_only(&content)
            {
                return true;
            }
        }
    }
    false
}

/// Return `true` when any `RUN` instruction in `content` runs a production-only
/// package install.
fn dockerfile_installs_production_only(content: &str) -> bool {
    dockerfile_instructions(content, &["RUN "])
        .any(|cmd| crate::scripts::command_args::script_installs_production_only(&cmd))
}

/// Strip leading BuildKit `RUN` flags such as `--mount=type=cache,...`,
/// `--network=...`, or `--security=...`.
fn strip_dockerfile_run_flags(mut command: &str) -> &str {
    loop {
        let trimmed = command.trim_start();
        if let Some(rest) = trimmed
            .strip_prefix("--mount=")
            .or_else(|| trimmed.strip_prefix("--network="))
            .or_else(|| trimmed.strip_prefix("--security="))
        {
            command = rest
                .split_once(char::is_whitespace)
                .map_or("", |(_, tail)| tail);
        } else {
            return trimmed;
        }
    }
}

/// Extract normalized commands from Dockerfile instructions matching `keywords`.
///
/// Joins `\` line continuations, strips BuildKit `RUN` flags, and decodes JSON
/// exec form (`["cmd", "arg"]`).
fn dockerfile_instructions<'a>(
    content: &'a str,
    keywords: &'a [&'a str],
) -> impl Iterator<Item = String> + 'a {
    let lines: Vec<&'a str> = content.lines().collect();
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < lines.len() {
            let line = lines[i].trim();
            if line.is_empty() || line.starts_with('#') {
                i += 1;
                continue;
            }
            let Some(instruction_end) = strip_dockerfile_keywords(line, keywords) else {
                i += 1;
                continue;
            };
            let mut full_cmd = instruction_end.to_string();
            while full_cmd.ends_with('\\') {
                full_cmd.truncate(full_cmd.len() - 1);
                i += 1;
                if i >= lines.len() {
                    break;
                }
                full_cmd.push(' ');
                full_cmd.push_str(lines[i].trim());
            }
            i += 1;
            let cmd_str = strip_dockerfile_run_flags(full_cmd.trim());
            let command = if cmd_str.starts_with('[') {
                parse_exec_form(cmd_str)
            } else {
                cmd_str.to_string()
            };
            return Some(command);
        }
        None
    })
}

/// Extract file path references from Dockerfile RUN/CMD/ENTRYPOINT instructions.
///
/// Handles both shell form (`CMD node file.js`) and exec form (`CMD ["node", "file.js"]`).
/// Multi-line commands with `\` continuation are joined.
fn extract_dockerfile_file_refs(content: &str, context: CommandRefContext<'_>) -> ScriptFileRefs {
    let mut refs = ScriptFileRefs::default();
    for command in dockerfile_instructions(content, &["RUN ", "CMD ", "ENTRYPOINT "]) {
        refs.append(extract_script_file_refs_with_modules(&command, context));
        refs.extend(extract_flag_value_file_refs(&command, context), false);
    }
    refs
}

/// Extract file path references from flag values like `--alias:name=./path.ts`.
///
/// Build tools (esbuild, webpack, etc.) use flag values that reference source files.
/// This extracts paths from `--key=value` patterns where the value looks like a source file.
/// A segment that calls a declared package.json script
/// (`npm run gen -- --input=src/a.ts`) resolves to the command it runs first,
/// so `ignoreCommandEntries` applies to the command of the script body.
fn extract_flag_value_file_refs(command: &str, context: CommandRefContext<'_>) -> Vec<String> {
    let mut refs = Vec::new();
    let mut expansions = 0;
    collect_flag_value_file_refs(command, context, 0, &mut expansions, &mut refs);
    refs
}

fn collect_flag_value_file_refs(
    command: &str,
    context: CommandRefContext<'_>,
    depth: usize,
    expansions: &mut usize,
    refs: &mut Vec<String>,
) {
    for segment in command.split(&['&', '|', ';'][..]) {
        let tokens: Vec<&str> = segment.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        match crate::scripts::declared_script_call(&tokens, context.scripts) {
            Some(DeclaredScriptCall::NoFileRefs) => continue,
            Some(DeclaredScriptCall::Command(body)) => {
                if depth < MAX_SCRIPT_INDIRECTION_DEPTH && *expansions < MAX_SCRIPT_EXPANSIONS {
                    *expansions += 1;
                    collect_flag_value_file_refs(&body, context, depth + 1, expansions, refs);
                }
                continue;
            }
            Some(DeclaredScriptCall::InPackages(commands)) => {
                for command in &commands {
                    if depth >= MAX_SCRIPT_INDIRECTION_DEPTH || *expansions >= MAX_SCRIPT_EXPANSIONS
                    {
                        break;
                    }
                    *expansions += 1;
                    let scripts = context.scripts.for_package_command(command);
                    let mut package_refs = Vec::new();
                    collect_flag_value_file_refs(
                        &command.command,
                        CommandRefContext {
                            ignored: context.ignored,
                            scripts: &scripts,
                        },
                        depth + 1,
                        expansions,
                        &mut package_refs,
                    );
                    refs.extend(
                        package_refs
                            .iter()
                            .map(|path| crate::scripts::rebase_path(&command.dir, path)),
                    );
                }
                continue;
            }
            Some(DeclaredScriptCall::UnknownBody) | None => {}
        }
        let invoked = crate::scripts::invoked_command(&tokens, 0, context.scripts);
        if let Some(invoked) = &invoked
            && (context.ignored.contains(tokens[invoked.index]) || invoked.runs_in_other_packages())
        {
            continue;
        }
        // A script runtime gives its flag values to no file, except the
        // modules that its loading flags name. `extract_script_file_refs_with_modules`
        // reads those (issue #3967).
        let binary = invoked
            .as_ref()
            .map_or(tokens[0], |invoked| tokens[invoked.index]);
        if crate::scripts::is_script_runtime(binary) {
            continue;
        }
        for token in tokens {
            if !token.starts_with('-') {
                continue;
            }
            if let Some((_key, value)) = token.split_once('=')
                && looks_like_script_file(value)
                && !crate::scripts::is_glob(value)
            {
                refs.extend(match &invoked {
                    Some(invoked) => invoked.file_refs(value),
                    None => vec![value.to_string()],
                });
            }
        }
    }
}

/// Strip a matching Dockerfile instruction keyword and return the rest.
fn strip_dockerfile_keywords<'a>(line: &'a str, keywords: &[&str]) -> Option<&'a str> {
    for keyword in keywords {
        // `get` returns `None` when the keyword length falls inside a
        // multi-byte character, so non-ASCII lines cannot panic here.
        if let Some(prefix) = line.get(..keyword.len())
            && prefix.eq_ignore_ascii_case(keyword)
        {
            return Some(&line[keyword.len()..]);
        }
    }
    None
}

/// Parse Docker/TOML exec form `["cmd", "arg1", "arg2"]` into a shell-like command string.
///
/// Handles commas inside quoted strings correctly.
fn parse_exec_form(s: &str) -> String {
    let inner = s.trim().trim_start_matches('[').trim_end_matches(']');
    let mut parts = Vec::new();
    let mut in_quotes = false;
    let mut current = String::new();
    for ch in inner.chars() {
        match ch {
            '"' | '\'' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                let t = current.trim().to_string();
                if !t.is_empty() {
                    parts.push(t);
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    let t = current.trim().to_string();
    if !t.is_empty() {
        parts.push(t);
    }
    parts.join(" ")
}

/// Extract file path references from a Procfile.
///
/// Format: `process_type: command`
fn extract_procfile_file_refs(content: &str, context: CommandRefContext<'_>) -> ScriptFileRefs {
    let mut refs = ScriptFileRefs::default();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((_process_type, command)) = line.split_once(':') {
            refs.append(extract_script_file_refs_with_modules(
                command.trim(),
                context,
            ));
        }
    }
    refs
}

/// Extract file path references from fly.toml.
///
/// Parses `release_command`, `cmd` at any level, and all keys under `[processes]`.
fn extract_fly_toml_file_refs(content: &str, context: CommandRefContext<'_>) -> ScriptFileRefs {
    let mut refs = ScriptFileRefs::default();
    let mut in_processes_section = false;

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        if line.starts_with('[') {
            in_processes_section =
                line.trim_start_matches('[').trim_end_matches(']').trim() == "processes";
            continue;
        }

        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            let value = value.trim().trim_matches('"').trim_matches('\'');

            if matches!(key, "release_command" | "cmd") || in_processes_section {
                let command = if value.starts_with('[') {
                    parse_exec_form(value)
                } else {
                    value.to_string()
                };
                refs.append(extract_script_file_refs_with_modules(&command, context));
            }
        }
    }

    refs
}

#[cfg(test)]
#[path = "infrastructure_unicode_span_oracle.rs"]
mod unicode_span_oracle;

#[cfg(test)]
mod tests {
    use super::*;

    fn extract_dockerfile_file_refs(content: &str, context: CommandRefContext<'_>) -> Vec<String> {
        super::extract_dockerfile_file_refs(content, context).paths
    }

    fn extract_procfile_file_refs(content: &str, context: CommandRefContext<'_>) -> Vec<String> {
        super::extract_procfile_file_refs(content, context).paths
    }

    fn extract_fly_toml_file_refs(content: &str, context: CommandRefContext<'_>) -> Vec<String> {
        super::extract_fly_toml_file_refs(content, context).paths
    }

    /// A Procfile or a Dockerfile that links out of the project is not read.
    #[test]
    #[cfg(unix)]
    fn infrastructure_files_that_link_out_of_the_project_are_not_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::write(root.join("src/server.js"), "").expect("write");
        std::fs::write(outside.join("Procfile"), "web: node src/server.js\n").expect("write");
        std::fs::write(outside.join("Dockerfile"), "CMD node src/server.js\n").expect("write");
        std::os::unix::fs::symlink(outside.join("Procfile"), root.join("Procfile")).expect("link");
        std::os::unix::fs::symlink(&outside, root.join("docker")).expect("link");

        assert!(discover_infrastructure_entry_points(&root, CommandRefContext::NONE).is_empty());
    }

    #[test]
    fn dockerfile_detection() {
        assert!(is_dockerfile("Dockerfile"));
        assert!(is_dockerfile("Dockerfile.worker"));
        assert!(is_dockerfile("Dockerfile.dev"));
        assert!(is_dockerfile("app.Dockerfile"));
        assert!(!is_dockerfile("Dockerfile.dockerignore"));
        assert!(!is_dockerfile("README.md"));
        assert!(!is_dockerfile("docker-compose.yml"));
    }

    #[test]
    fn dockerfile_cmd_exec_form() {
        let refs = extract_dockerfile_file_refs(
            r#"CMD ["node", "scripts/server.js"]"#,
            CommandRefContext::NONE,
        );
        assert_eq!(refs, vec!["scripts/server.js"]);
    }

    #[test]
    fn dockerfile_entrypoint_exec_form() {
        let refs = extract_dockerfile_file_refs(
            r#"ENTRYPOINT ["node", "src/index.ts"]"#,
            CommandRefContext::NONE,
        );
        assert_eq!(refs, vec!["src/index.ts"]);
    }

    #[test]
    fn dockerfile_run_esbuild() {
        let refs = extract_dockerfile_file_refs(
            "RUN npx esbuild src/server/jobs/worker.ts --outfile=dist-worker/worker.mjs --bundle",
            CommandRefContext::NONE,
        );
        assert_eq!(
            refs,
            vec!["src/server/jobs/worker.ts", "dist-worker/worker.mjs"]
        );
    }

    #[test]
    fn dockerfile_multiline_run() {
        let refs = extract_dockerfile_file_refs(
            "RUN node \\\n  scripts/db-migrate.mjs \\\n  --verbose",
            CommandRefContext::NONE,
        );
        assert_eq!(refs, vec!["scripts/db-migrate.mjs"]);
    }

    #[test]
    fn dockerfile_skips_comments_and_other_instructions() {
        let content =
            "FROM node:20\n# This is a comment\nCOPY . .\nRUN node scripts/seed.ts\nEXPOSE 3000";
        let refs = extract_dockerfile_file_refs(content, CommandRefContext::NONE);
        assert_eq!(refs, vec!["scripts/seed.ts"]);
    }

    #[test]
    fn dockerfile_case_insensitive() {
        let refs =
            extract_dockerfile_file_refs("run node scripts/migrate.ts", CommandRefContext::NONE);
        assert_eq!(refs, vec!["scripts/migrate.ts"]);
    }

    #[test]
    fn dockerfile_non_ascii_after_short_prefix_does_not_panic() {
        // Regression for #2896: a multi-byte char that straddles the keyword
        // length must not split a UTF-8 boundary.
        let content = "      \\'あいうえお\\',\nRUN node scripts/seed.ts\nCMDé\nRUNあ";
        let refs = extract_dockerfile_file_refs(content, CommandRefContext::NONE);
        assert_eq!(refs, vec!["scripts/seed.ts"]);
    }

    #[test]
    fn dockerfile_no_file_refs() {
        let content = "FROM node:20\nRUN npm install\nRUN npm run build\nCMD [\"npm\", \"start\"]";
        let refs = extract_dockerfile_file_refs(content, CommandRefContext::NONE);
        assert!(refs.is_empty());
    }

    #[test]
    fn procfile_with_comments() {
        let refs = extract_procfile_file_refs(
            "# comment\nweb: node src/index.ts",
            CommandRefContext::NONE,
        );
        assert_eq!(refs, vec!["src/index.ts"]);
    }

    #[test]
    fn procfile_empty() {
        let refs = extract_procfile_file_refs("", CommandRefContext::NONE);
        assert!(refs.is_empty());
    }

    #[test]
    fn fly_toml_process_commands() {
        let content = "[processes]\nweb = \"node dist/server.js\"\nworker = \"node src/worker.ts\"";
        let refs = extract_fly_toml_file_refs(content, CommandRefContext::NONE);
        assert_eq!(refs, vec!["dist/server.js", "src/worker.ts"]);
    }

    #[test]
    fn fly_toml_cmd() {
        let refs =
            extract_fly_toml_file_refs(r#"cmd = "node src/index.js""#, CommandRefContext::NONE);
        assert_eq!(refs, vec!["src/index.js"]);
    }

    #[test]
    fn fly_toml_ignores_non_process_keys() {
        let refs = extract_fly_toml_file_refs(r#"app = "my-app""#, CommandRefContext::NONE);
        assert!(refs.is_empty());
    }

    #[test]
    fn fly_toml_comments_and_sections() {
        let content = "# deploy config\n[deploy]\nrelease_command = \"node scripts/migrate.mjs\"";
        let refs = extract_fly_toml_file_refs(content, CommandRefContext::NONE);
        assert_eq!(refs, vec!["scripts/migrate.mjs"]);
    }

    #[test]
    fn exec_form_with_commas_in_args() {
        assert_eq!(
            parse_exec_form(r#"["node", "--require=a,b", "server.js"]"#),
            "node --require=a,b server.js"
        );
    }

    #[test]
    fn fly_toml_exec_form_array() {
        let content = r#"cmd = ["node", "src/index.js"]"#;
        let refs = extract_fly_toml_file_refs(content, CommandRefContext::NONE);
        assert_eq!(refs, vec!["src/index.js"]);
    }

    #[test]
    fn fly_toml_section_switching() {
        let content =
            "[processes]\nworker = \"node src/worker.ts\"\n[env]\nNODE_ENV = \"production\"";
        let refs = extract_fly_toml_file_refs(content, CommandRefContext::NONE);
        assert_eq!(refs, vec!["src/worker.ts"]);
    }

    #[test]
    fn dockerfile_runtime_loader_values_after_equals_stay_refs() {
        let mut refs = extract_dockerfile_file_refs(
            "RUN node --import=./app/instrument.mjs app/server.js\n\
             CMD [\"node\", \"--require=./app/setup.js\", \"app/worker.js\"]\n",
            CommandRefContext::NONE,
        );
        refs.sort();
        refs.dedup();
        assert_eq!(
            refs,
            vec![
                "./app/instrument.mjs",
                "./app/setup.js",
                "app/server.js",
                "app/worker.js"
            ]
        );
    }

    #[test]
    fn flag_value_file_refs_alias() {
        let refs = extract_flag_value_file_refs(
            "esbuild --alias:helper=./src/helper.ts app.js",
            CommandRefContext::NONE,
        );
        assert_eq!(refs, vec!["./src/helper.ts"]);
    }

    #[test]
    fn flag_value_file_refs_no_flags() {
        let refs = extract_flag_value_file_refs("node src/server.js", CommandRefContext::NONE);
        assert!(refs.is_empty(), "non-flag tokens should not match");
    }

    #[test]
    fn flag_value_file_refs_flag_without_file() {
        let refs = extract_flag_value_file_refs(
            "node --max-old-space-size=4096 server.js",
            CommandRefContext::NONE,
        );
        assert!(
            refs.is_empty(),
            "flag values that are not file paths should not match"
        );
    }

    #[test]
    fn exec_form_empty() {
        assert_eq!(parse_exec_form("[]"), "");
    }

    #[test]
    fn exec_form_single_quotes() {
        assert_eq!(parse_exec_form("['node', 'server.js']"), "node server.js");
    }

    mod integration {
        use super::*;

        #[test]
        fn discovers_dockerfile_cmd_entry_point() {
            let dir = tempfile::tempdir().expect("create temp dir");
            let src = dir.path().join("src");
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(src.join("server.ts"), "export const s = 1;").unwrap();

            let dockerfile = "FROM node:20\nCOPY . .\nCMD node src/server.ts";
            std::fs::write(dir.path().join("Dockerfile"), dockerfile).unwrap();

            let entries = discover_infrastructure_entry_points(dir.path(), CommandRefContext::NONE);
            assert_eq!(entries.len(), 1);
            assert!(entries[0].path.ends_with("src/server.ts"));
            assert!(matches!(
                entries[0].source,
                EntryPointSource::InfrastructureConfig
            ));
        }

        #[test]
        fn discovers_procfile_entry_points() {
            let dir = tempfile::tempdir().expect("create temp dir");
            std::fs::write(dir.path().join("server.js"), "// server").unwrap();
            std::fs::write(dir.path().join("worker.js"), "// worker").unwrap();

            let procfile = "web: node server.js\nworker: node worker.js";
            std::fs::write(dir.path().join("Procfile"), procfile).unwrap();

            let entries = discover_infrastructure_entry_points(dir.path(), CommandRefContext::NONE);
            assert_eq!(entries.len(), 2);

            let paths: Vec<String> = entries
                .iter()
                .map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned())
                .collect();
            assert!(paths.contains(&"server.js".to_string()));
            assert!(paths.contains(&"worker.js".to_string()));
        }

        #[test]
        fn no_infrastructure_files_returns_empty() {
            let dir = tempfile::tempdir().expect("create temp dir");
            let entries = discover_infrastructure_entry_points(dir.path(), CommandRefContext::NONE);
            assert!(entries.is_empty());
        }

        #[test]
        fn discovers_variant_dockerfile_names() {
            let dir = tempfile::tempdir().expect("create temp dir");
            let scripts = dir.path().join("scripts");
            std::fs::create_dir_all(&scripts).unwrap();
            std::fs::write(scripts.join("migrate.ts"), "// migrate").unwrap();

            let dockerfile = "FROM node:20\nRUN node scripts/migrate.ts";
            std::fs::write(dir.path().join("Dockerfile.worker"), dockerfile).unwrap();

            let entries = discover_infrastructure_entry_points(dir.path(), CommandRefContext::NONE);
            assert_eq!(entries.len(), 1);
            assert!(entries[0].path.ends_with("scripts/migrate.ts"));
        }

        #[test]
        fn detects_production_only_install_in_dockerfile() {
            let dir = tempfile::tempdir().expect("create temp dir");
            std::fs::write(dir.path().join("Dockerfile"), "FROM node:22\nRUN npm ci\n").unwrap();
            assert!(!has_production_only_install_dockerfile(dir.path()));

            std::fs::write(
                dir.path().join("Dockerfile"),
                "FROM node:22\nRUN --mount=type=cache,id=pnpm,target=/pnpm/store \\\n  pnpm install --frozen-lockfile --prod\n",
            )
            .unwrap();
            assert!(has_production_only_install_dockerfile(dir.path()));

            std::fs::write(
                dir.path().join("Dockerfile"),
                "FROM oven/bun:1\nRUN [\"bun\", \"install\", \"--production\"]\n",
            )
            .unwrap();
            assert!(has_production_only_install_dockerfile(dir.path()));

            std::fs::write(
                dir.path().join("Dockerfile"),
                "FROM node:22\nRUN --mount=type=cache,target=/root/.npm [\"npm\",\"ci\",\"--omit=dev\"]\n",
            )
            .unwrap();
            assert!(has_production_only_install_dockerfile(dir.path()));

            std::fs::write(
                dir.path().join("Dockerfile"),
                "FROM node:22\nRUN corepack pnpm -w install --prod\n",
            )
            .unwrap();
            assert!(has_production_only_install_dockerfile(dir.path()));

            std::fs::write(
                dir.path().join("Dockerfile"),
                "FROM node:22\nRUN sh -c 'npm ci --omit=dev'\n",
            )
            .unwrap();
            assert!(has_production_only_install_dockerfile(dir.path()));
        }

        #[test]
        fn deduplicates_entry_points() {
            let dir = tempfile::tempdir().expect("create temp dir");
            std::fs::write(dir.path().join("server.js"), "// server").unwrap();

            std::fs::write(
                dir.path().join("Dockerfile"),
                "FROM node:20\nCMD node server.js",
            )
            .unwrap();
            std::fs::write(dir.path().join("Procfile"), "web: node server.js").unwrap();

            let entries = discover_infrastructure_entry_points(dir.path(), CommandRefContext::NONE);
            assert_eq!(
                entries.len(),
                1,
                "duplicate entry points should be deduplicated"
            );
        }
    }
}
