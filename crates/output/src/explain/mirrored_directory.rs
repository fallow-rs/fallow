//! Explain the mirrored directory pairs of `fallow duplication`. A pair is a
//! grouping of clone families, not a rule with a severity of its own.
pub fn explain() -> crate::ExplainOutput {
    crate::ExplainOutput {
        id: "fallow/mirrored-directory".to_owned(),
        name: "Mirrored directory".to_owned(),
        summary: "Two directories whose same-named files are mostly copies".to_owned(),
        rationale: "`fallow duplication` reports two directories as mirrored when at least 3 files with the same name in both directories are copies of each other. A file counts as a copy when clone instances cover at least 80% of its code lines in both directories. Blank lines, comment-only lines and import lines are not code lines. A file that shares only some functions with its namesake does not count. A clone that `duplication.ignoredClones`, a suppression comment or `minOccurrences` hides does not count either. A mirror is often a vendored copy, a build output, or an old version of the code that someone keeps next to the new one. A change to one side then needs the same change on the other side. The pair check runs on the clone families of the analyzed code, so `--top` does not change the pairs. It does not change the clone groups, the duplication statistics or the gates.".to_owned(),
        example: "src/helpers/util.ts       and deno/lib/helpers/util.ts       are copies\nsrc/helpers/parseUtil.ts  and deno/lib/helpers/parseUtil.ts  are copies\nsrc/helpers/enumUtil.ts   and deno/lib/helpers/enumUtil.ts   are copies\n\n● Mirrored: deno/lib/helpers/ ↔ src/helpers/ (3 files, 414 lines)".to_owned(),
        example_files: Vec::new(),
        example_base_files: Vec::new(),
        how_to_fix: "When one directory is generated from the other, add the generated directory to `duplication.ignore`. When both directories hold source code, keep one copy and import it from the other place, or generate the second copy in the build. When the copies must stay apart, for example two supported major versions, add the directory to `duplication.ignore`.".to_owned(),
        docs: "https://fallow.tools/docs/cli/duplication".to_owned(),
    }
}
