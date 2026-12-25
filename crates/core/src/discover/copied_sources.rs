//! Literal file copies declared by package scripts (`cp`, `cpy`, `cpx`,
//! `copyfiles`), used to map a missing or ignored script target back to its
//! source file.

use crate::scripts::{
    ScriptCatalog, invoked_command, mentions_directory_change, split_shell_operators,
    split_unquoted_tokens,
};

struct CopiedEntry {
    source: String,
    target: String,
    /// True when the copy command has one source, so `target` can name a file
    /// rather than a directory.
    is_single: bool,
}

pub(super) struct CopiedSources {
    entries: Vec<CopiedEntry>,
}

impl CopiedSources {
    pub(super) fn of_scripts<'s>(
        scripts: impl Iterator<Item = &'s str>,
        catalog: &ScriptCatalog,
    ) -> Self {
        let mut entries = Vec::new();
        for script in scripts {
            if mentions_directory_change(script) {
                continue;
            }
            for segment in split_shell_operators(script) {
                collect_segment_copies(segment, catalog, &mut entries);
            }
        }
        Self { entries }
    }

    pub(super) fn sources_of(&self, file_ref: &str, script: &str) -> Vec<String> {
        let cleaned_ref = clean_path(file_ref);
        if cleaned_ref.is_empty() {
            return Vec::new();
        }
        let ref_name = file_name(cleaned_ref);
        let has_cd = mentions_directory_change(script);
        let mut out = Vec::new();
        for entry in &self.entries {
            let same_name = ref_name.is_some() && ref_name == file_name(&entry.source);
            let below_target = cleaned_ref
                .strip_prefix(&entry.target)
                .is_some_and(|rest| rest.starts_with('/'));
            let matches = (same_name && (below_target || has_cd))
                || (entry.is_single && cleaned_ref == entry.target);
            if matches {
                out.push(entry.source.clone());
            }
        }
        out
    }
}

fn collect_segment_copies(segment: &str, catalog: &ScriptCatalog, out: &mut Vec<CopiedEntry>) {
    let tokens = split_unquoted_tokens(segment);
    let Some(cmd) = invoked_command(&tokens, 0, catalog) else {
        return;
    };
    let mut cmd_idx = cmd.index;
    if tokens.get(cmd_idx).copied() == Some("shx") {
        cmd_idx += 1;
    }
    let Some(binary) = tokens.get(cmd_idx).copied() else {
        return;
    };
    if !matches!(binary, "cp" | "cpy" | "cpx" | "copyfiles") {
        return;
    }
    let mut paths = Vec::new();
    for &token in &tokens[cmd_idx + 1..] {
        if token == "-t"
            || token == "--target-directory"
            || token.starts_with("--target-directory=")
        {
            return;
        }
        if token.starts_with('-') {
            continue;
        }
        let cleaned = clean_path(token);
        if !cleaned.is_empty() {
            paths.push(cleaned);
        }
    }
    let Some((target, sources)) = paths.split_last() else {
        return;
    };
    if sources.is_empty() {
        return;
    }
    let is_single = sources.len() == 1;
    for &source in sources {
        if source.contains(['*', '?', '{', '[', '$']) {
            continue;
        }
        out.push(CopiedEntry {
            source: source.to_owned(),
            target: (*target).to_owned(),
            is_single,
        });
    }
}

fn clean_path(token: &str) -> &str {
    let unquoted = token.trim_matches(['"', '\'']);
    let mut s = unquoted;
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.trim_end_matches('/')
}

fn file_name(path: &str) -> Option<&str> {
    path.rsplit('/').next().filter(|name| !name.is_empty())
}
