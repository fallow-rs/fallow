use std::path::Path;

use super::script_program_files;

#[test]
fn script_program_files_reads_node_runner_programs() {
    for (script, expected) in [
        ("node build.mjs", "build.mjs"),
        ("node ./scripts/bundle", "./scripts/bundle"),
        ("NODE_ENV=production node --import tsx build.ts", "build.ts"),
        ("npx tsx scripts/build.ts --watch", "scripts/build.ts"),
        ("bun run scripts/build.ts", "scripts/build.ts"),
        ("bun --watch build.ts", "build.ts"),
        ("bun x tsx build.ts", "build.ts"),
        ("rm -rf dist && node build.mjs src/index.ts", "build.mjs"),
        (
            "tsx --tsconfig tsconfig.build.json scripts/build.ts",
            "scripts/build.ts",
        ),
        ("node scripts/contest.mjs", "scripts/contest.mjs"),
        ("node ./build", "./build"),
    ] {
        assert_eq!(
            script_program_files(script, Path::new("")),
            vec![expected],
            "{script}"
        );
    }
}

#[test]
fn script_program_files_ignores_tests_and_other_commands() {
    for script in [
        "vitest run test/plugin.test.ts",
        "node --test test/plugin.test.mjs",
        "tsx --test test/plugin.test.ts",
        "node --test-reporter=spec --test test/a.test.mjs",
        "bun test test/plugin.test.ts",
        "bun build ./src/index.ts --outdir dist",
        "bun run build",
        "node -e \"require('./build.js')\"",
        "jest test/plugin.test.ts",
        "node --import tsx test/plugin.test.ts",
        "tsx test/plugin.test.ts",
        "node test/run.mjs",
        "node tests/run.mjs",
        "node src/__tests__/run.mjs",
        "node src/plugin.spec.mjs",
        "node build",
    ] {
        assert!(
            script_program_files(script, Path::new("")).is_empty(),
            "{script}"
        );
    }
}
