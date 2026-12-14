//! The side-effect rule for the base body of a `reverted-change` mutant.
//!
//! The plan prunes a mutant in a function that calls a file system, child
//! process, network or database sink, unless the run allows side effects.
//! The sink facts of the analysis describe the head text only. A
//! `reverted-change` mutant runs the base body, which can call a sink that
//! the head body no longer calls, so the plan reads the sinks of the base
//! text with the same rule.

use std::path::Path;

use fallow_types::discover::FileId;

use super::layout::Layout;

/// The start offsets of the side-effect sinks in the base text. `database`
/// is `Some(direct)` when the head file reaches a database client, as
/// [`super::database_write::starts`] reads it.
pub(super) fn base_sink_starts(
    path: &Path,
    base: &str,
    layout: Layout,
    database: Option<bool>,
) -> Vec<u32> {
    let module = fallow_extract::parse_source_to_module(FileId(0), path, base, 0, false);
    let mut starts: Vec<u32> = module
        .security_sinks()
        .iter()
        .filter(|site| super::plan::is_side_effect_sink(&module, site))
        .map(|site| site.span_start)
        .collect();
    if let Some(direct) = database {
        starts.extend(super::database_write::starts(base, layout, direct));
    }
    starts.sort_unstable();
    starts.dedup();
    starts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_base_body_that_writes_a_file_has_a_sink_in_its_span() {
        let base = "import { writeFileSync } from \"node:fs\";\nexport function save(text) {\n  writeFileSync(\"out.txt\", text);\n  return text;\n}\n";
        let head = "import { writeFileSync } from \"node:fs\";\nexport function save(text) {\n  return text;\n}\n";
        let layout = Layout::from_path("src/save.js").expect("a script path");
        let path = Path::new("src/save.js");
        let starts = base_sink_starts(path, base, layout, None);
        let call = u32::try_from(base.find("writeFileSync(\"out").expect("call")).expect("small");
        assert_eq!(starts, vec![call]);
        assert!(base_sink_starts(path, head, layout, None).is_empty());
    }
}
