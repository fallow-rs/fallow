//! The dispositions of a function whose guarded call reaches outside the
//! process, for each way to name the callee.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use super::super::tests::plan_all;
use super::super::{MutantDisposition, PruneReason};

/// A row: the module code, and the guarded statement in the function
/// `act(k, p)` of the same module.
type Row = (&'static str, &'static str);

/// Plans one project with a module for each row, and returns the
/// dispositions of the mutants in each `act` function.
fn dispositions(rows: &[Row]) -> Vec<BTreeSet<MutantDisposition>> {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(dir.path()).expect("root");
    std::fs::create_dir_all(root.join("src")).expect("create dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"sinks","private":true,"type":"module","devDependencies":{"vitest":"^4.1.0"}}"#,
    )
    .expect("write");
    let mut test = "import { expect, test } from \"vitest\";\n".to_owned();
    for (index, (module, call)) in rows.iter().enumerate() {
        std::fs::write(
            root.join(format!("src/row{index}.ts")),
            format!(
                "{module}\nexport async function act(this: any, k: boolean, p: any) {{\n  if (k) {{ {call}; }}\n  return k;\n}}\n"
            ),
        )
        .expect("write");
        write!(
            test,
            "import {{ act as act{index} }} from \"./row{index}\";\ntest(\"{index}\", async () => expect(await act{index}(false, 1)).toBe(false));\n"
        )
        .expect("write to a string");
    }
    std::fs::write(root.join("src/rows.test.ts"), test).expect("write");
    let mut by_file: BTreeMap<String, BTreeSet<MutantDisposition>> = BTreeMap::new();
    for entry in &plan_all(&root).mutants {
        let name = entry
            .function
            .as_ref()
            .and_then(|function| function.name.as_deref());
        if name == Some("act") {
            by_file
                .entry(entry.file.clone())
                .or_default()
                .insert(entry.disposition);
        }
    }
    (0..rows.len())
        .map(|index| {
            by_file
                .remove(&format!("src/row{index}.ts"))
                .unwrap_or_default()
        })
        .collect()
}

/// The rows whose `act` mutants do not all have the disposition `expected`.
fn mismatches(rows: &[Row], expected: MutantDisposition) -> Vec<(Row, Vec<MutantDisposition>)> {
    rows.iter()
        .zip(dispositions(rows))
        .filter(|(_, found)| *found != BTreeSet::from([expected]))
        .map(|(row, found)| (*row, found.into_iter().collect()))
        .collect()
}

/// Guarded statements that write a file, run a command, stop a process or
/// reach the network.
const SINK_ROWS: &[Row] = &[
    // The import source decides, not the local name.
    ("import fsp from \"node:fs/promises\";", "await fsp.rm(p)"),
    (
        "import * as fsp from \"node:fs/promises\";",
        "await fsp.rm(p)",
    ),
    ("import disk from \"fs\";", "disk.rmSync(p)"),
    ("import { rmSync as wipe } from \"fs\";", "wipe(p)"),
    (
        "import { promises as disk } from \"node:fs\";",
        "await disk.unlink(p)",
    ),
    (
        "import { default as disk } from \"node:fs\";",
        "disk.mkdirSync(p)",
    ),
    (
        "import fs from \"node:fs\";\nconst { rmSync } = fs;",
        "rmSync(p)",
    ),
    (
        "import fs from \"node:fs\";\nconst { promises: { rename } } = fs;",
        "await rename(p, \"x\")",
    ),
    (
        "import fs from \"node:fs\";\nconst f = fs.promises;",
        "await f.rm(p)",
    ),
    (
        "import fs from \"node:fs\";\nlet f: any;\nf = fs.promises;",
        "await f.rm(p)",
    ),
    (
        "import fs from \"node:fs\";\nlet cp: any;\n({ cp } = fs);",
        "cp(p, \"x\")",
    ),
    (
        "const disk = require(\"fs\");",
        "disk.symlinkSync(p, \"x\")",
    ),
    ("const { rm } = require(\"fs/promises\");", "await rm(p)"),
    ("import disk = require(\"fs\");", "disk.rmdirSync(p)"),
    ("", "require(\"node:fs\").promises.rm(p)"),
    ("", "(await import(\"node:fs\")).rmSync(p)"),
    (
        "",
        "const { rm } = await import(\"node:fs/promises\"); await rm(p)",
    ),
    (
        "",
        "await import(\"node:fs\").then((disk) => disk.rmSync(p))",
    ),
    ("", "process.getBuiltinModule(\"node:fs\").rmSync(p)"),
    // A wrapped or indirect callee.
    ("import disk from \"node:fs\";", "disk?.[\"rmSync\"]?.(p)"),
    ("import disk from \"node:fs\";", "(disk as any).rmSync!(p)"),
    (
        "import disk from \"node:fs\";",
        "disk.rm.call(disk, p, () => {})",
    ),
    ("import { rmSync } from \"node:fs\";", "[p].forEach(rmSync)"),
    (
        "import { exec } from \"node:child_process\";\nimport { promisify } from \"node:util\";\nconst run = promisify(exec);",
        "await run(\"rm -rf build\")",
    ),
    (
        "import disk from \"node:fs\";\nconst io = { drop: disk.rmSync };",
        "io.drop(p)",
    ),
    // An injected file system.
    ("", "this.fs.rmSync(p)"),
    ("", "await this.fs.rm(p)"),
    ("", "p.files.rmSync(\"x\")"),
    ("", "this.fs.writeFileSync(p, \"x\")"),
    ("", "this.fs.utimesSync(p, 0, 0)"),
    ("", "p.host.writeFileSync(\"x\", \"y\")"),
    // A literal argument deletes too.
    (
        "import fs from \"node:fs\";",
        "fs.unlinkSync(\"./data.json\")",
    ),
    (
        "import { unlink } from \"node:fs/promises\";",
        "await unlink(\"./data.db\")",
    ),
    (
        "import { execSync } from \"node:child_process\";",
        "execSync(\"rm -rf build\")",
    ),
    (
        "import * as child from \"child_process\";",
        "child.fork(\"./worker.js\")",
    ),
    (
        "import { open } from \"node:fs/promises\";",
        "await open(\"x\", \"w\")",
    ),
    (
        "import { open } from \"node:fs/promises\";",
        "await open(\"x\", p)",
    ),
    ("import { openSync } from \"node:fs\";", "openSync(...p)"),
    (
        "import { openSync } from \"node:fs\";\nconst create = openSync.bind(null, \"x\", \"w\");",
        "create()",
    ),
    // Process control.
    ("", "process.kill(p)"),
    ("", "process.kill(-p, \"SIGKILL\")"),
    ("", "process.exit(1)"),
    ("", "globalThis.process.abort()"),
    ("import { chdir } from \"node:process\";", "chdir(\"/\")"),
    // Packages.
    ("import fse from \"fs-extra\";", "await fse.remove(p)"),
    (
        "import { emptyDir } from \"fs-extra/esm\";",
        "await emptyDir(p)",
    ),
    ("import rimraf from \"rimraf\";", "rimraf(p)"),
    (
        "import { rimrafSync } from \"rimraf\";",
        "rimrafSync(\"dist\")",
    ),
    ("import { execa } from \"execa\";", "await execa(p)"),
    ("import { $ } from \"zx\";", "await $`rm ${p}`"),
    ("import { $ as sh } from \"zx\";", "await sh`rm ${p}`"),
    ("import { $ } from \"bun\";", "await $`rm ${p}`"),
    (
        "import { $ } from \"execa\";",
        "await $({ shell: true })`rm ${p}`",
    ),
    ("import \"zx/globals\";", "await $`rm ${p}`"),
    ("", "await Bun.$`rm ${p}`"),
    ("", "await Bun.write(\"x\", p)"),
    ("", "await Bun.file(\"x\").delete()"),
    // The security catalogue still prunes these.
    ("import fs from \"node:fs\";", "fs.rmSync(p)"),
    ("import { rm } from \"node:fs/promises\";", "await rm(p)"),
    ("import fs from \"node:fs\";", "await fs.promises.rm(p)"),
    ("", "await fetch(p)"),
    (
        "import { spawn } from \"node:child_process\";",
        "spawn(\"rm\", [p])",
    ),
];

#[test]
fn a_guarded_call_that_reaches_outside_the_process_is_pruned() {
    let pruned = MutantDisposition::Pruned(PruneReason::SideEffectSink);
    assert_eq!(mismatches(SINK_ROWS, pruned), []);
}

#[test]
fn a_guarded_call_that_only_reads_or_stays_in_the_process_is_planned() {
    let rows: &[Row] = &[
        ("import fs from \"node:fs\";", "fs.readFileSync(p)"),
        (
            "import fs from \"node:fs\";",
            "fs.readFileSync(\"./data.json\")",
        ),
        (
            "import { readFileSync } from \"node:fs\";",
            "readFileSync(p)",
        ),
        (
            "import fsp from \"node:fs/promises\";",
            "await fsp.readFile(p)",
        ),
        ("import fs from \"node:fs\";", "fs.existsSync(p)"),
        ("import fs from \"node:fs\";", "fs.realpathSync.native(p)"),
        (
            "import { open } from \"node:fs/promises\";",
            "await open(p, \"r\")",
        ),
        ("import fse from \"fs-extra\";", "await fse.readJson(p)"),
        ("", "this.fs.statSync(p)"),
        // A config object with the name of a file system.
        ("", "p.server.fs.deny.map(String)"),
        ("", "process.cwd()"),
        ("", "process.stdout.write(\"x\")"),
        // A local binding hides the global or the import.
        (
            "const process = { exit: (code: number) => code };",
            "process.exit(1)",
        ),
        (
            "import { rmSync } from \"node:fs\";\nexport const drop = () => rmSync(\"x\");",
            "{ const rmSync = (x: any) => x; rmSync(p); }",
        ),
        ("import { $ } from \"./sql\";", "$`select ${p}`"),
        ("", "p.list.remove(1)"),
        ("", "/x/.exec(p)"),
    ];
    assert_eq!(mismatches(rows, MutantDisposition::Planned), []);
}
