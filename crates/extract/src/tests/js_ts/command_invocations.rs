use crate::tests::parse_ts as parse_source;

fn commands(source: &str) -> Vec<(String, bool)> {
    parse_source(source)
        .command_invocations()
        .iter()
        .map(|invocation| (invocation.command.clone(), invocation.shell))
        .collect()
}

fn program(name: &str) -> (String, bool) {
    (name.to_string(), false)
}

fn shell(text: &str) -> (String, bool) {
    (text.to_string(), true)
}

#[test]
fn child_process_named_imports_record_program_and_shell_calls() {
    let found = commands(
        "import { spawn, spawnSync, execFile, execFileSync, exec, execSync } from 'node:child_process';\n\
         spawn('ffmpeg', ['-i']);\n\
         spawnSync('pgrep', []);\n\
         execFile('hyprctl', []);\n\
         execFileSync('tailscale', ['ip']);\n\
         exec('make build');\n\
         execSync(`git status`);",
    );
    assert_eq!(
        found,
        vec![
            program("ffmpeg"),
            program("pgrep"),
            program("hyprctl"),
            program("tailscale"),
            shell("make build"),
            shell("git status"),
        ]
    );
}

#[test]
fn child_process_namespace_default_and_require_bindings_record_calls() {
    let found = commands(
        "import * as NodeChildProcess from 'node:child_process';\n\
         import cp from 'child_process';\n\
         const { spawnSync } = require('child_process');\n\
         const childProcess = require('node:child_process');\n\
         NodeChildProcess.spawnSync('tailscale', []);\n\
         cp.execSync('hyprctl reload');\n\
         spawnSync('gnome-extensions', []);\n\
         childProcess.spawn('sips', []);",
    );
    assert_eq!(
        found,
        vec![
            program("tailscale"),
            shell("hyprctl reload"),
            program("gnome-extensions"),
            program("sips"),
        ]
    );
}

#[test]
fn execa_zx_and_bun_forms_record_calls() {
    let found = commands(
        "import { execa, execaCommand, $ } from 'execa';\n\
         import { $ as zx } from 'zx';\n\
         await execa('ffmpeg', ['-y']);\n\
         await execaCommand('pkg-config --libs x');\n\
         await $`tailscale status`;\n\
         await $({ cwd: 'a' })`hyprctl ${arg}`;\n\
         await zx`gnome-extensions pack ${dir}`;\n\
         Bun.spawn(['sips', '-z']);\n\
         Bun.spawnSync({ cmd: ['plutil', '-p'] });\n\
         await Bun.$`mkfifo ${path}`;",
    );
    assert_eq!(
        found,
        vec![
            program("ffmpeg"),
            shell("pkg-config --libs x"),
            shell("tailscale status"),
            shell("hyprctl "),
            shell("gnome-extensions pack "),
            program("sips"),
            program("plutil"),
            shell("mkfifo "),
        ]
    );
}

#[test]
fn program_name_with_whitespace_runs_through_a_shell() {
    let found = commands(
        "import { spawn } from 'node:child_process';\nspawn('git status', { shell: true });",
    );
    assert_eq!(found, vec![shell("git status")]);
}

#[test]
fn unknown_callee_dynamic_command_and_shadowed_binding_are_not_recorded() {
    let found = commands(
        "import { spawn } from 'node:child_process';\n\
         import { spawn as other } from './local';\n\
         other('not-a-process');\n\
         spawn(command, []);\n\
         spawn(`${bin} --flag`);\n\
         $`not-imported`;\n\
         import { $ as zx2 } from 'zx';\n\
         await zx2`tool${suffix} --flag`;\n\
         function f(spawn: (cmd: string) => void) { spawn('shadowed'); }\n\
         function g(Bun: { spawn: (x: string[]) => void }) { Bun.spawn(['local-bun']); }",
    );
    assert!(found.is_empty(), "unexpected commands: {found:?}");
}

#[test]
fn program_calls_capture_leading_static_arguments() {
    let module = parse_source(
        "import { spawn, execFile } from 'node:child_process';\n\
         import { execa } from 'execa';\n\
         spawn('node', ['--import', 'tsx', 'scripts/build.ts', dynamicArg, 'after']);\n\
         execFile('tsx', ['scripts/gen.ts'] as const);\n\
         execa('eslint', ['--plugin', 'foo', ...rest]);\n\
         Bun.spawn(['node', 'scripts/bun-task.mjs', dynamicFlag]);\n\
         Bun.spawnSync({ cmd: ['prettier', '--check', '.'] as const });",
    );
    let pairs: Vec<(&str, Vec<&str>, bool)> = module
        .command_invocations()
        .iter()
        .map(|inv| {
            (
                inv.command.as_str(),
                inv.args.iter().map(String::as_str).collect(),
                inv.shell,
            )
        })
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("node", vec!["--import", "tsx", "scripts/build.ts"], false),
            ("tsx", vec!["scripts/gen.ts"], false),
            ("eslint", vec!["--plugin", "foo"], false),
            ("node", vec!["scripts/bun-task.mjs"], false),
            ("prettier", vec!["--check", "."], false),
        ]
    );
}

#[test]
fn interpolated_template_drops_trailing_partial_word() {
    let found = commands(
        "import { $ } from 'zx';\n\
         await $`tsx src/${name}`;\n\
         await $`node scripts/build${sfx}.js`;\n\
         await $`node scripts/build.js ${arg}`;\n\
         await $`tool${suffix} arg`;",
    );
    assert_eq!(
        found,
        vec![
            shell("tsx "),
            shell("node "),
            shell("node scripts/build.js "),
        ]
    );
}

#[test]
fn a_space_of_more_than_one_byte_ends_a_word_of_a_template() {
    for space in ['\u{a0}', '\u{3000}', '\u{2028}'] {
        let found = commands(&format!(
            "import {{ $ }} from 'zx';\nawait $`echo{space}a${{x}}`;"
        ));
        assert_eq!(found, vec![shell(&format!("echo{space}"))], "{space:?}");
    }
}

#[test]
fn node_executable_and_forwarders_respect_local_bindings() {
    let source = r"
        import { spawn } from 'node:child_process';
        const run = (cmd, args) => spawn(cmd, args);
        const swapped = (cmd, args) => spawn(args, cmd);
        const fake = (spawn, args) => spawn(spawn, args);
        spawn(process.execPath, ['direct.js']);
        run(process.execPath, ['forwarded.js']);
        function shadow(process, run) {
            spawn(process.execPath, ['local.js']);
            run('node', ['shadowed.js']);
        }
        try {} catch (process) { spawn(process.execPath, ['caught.js']); }
        for (const run of runners) { run('node', ['loop.js']); }
        swapped('node', ['wrong.js']);
        fake('node', ['fake.js']);
    ";
    assert_eq!(commands(source), vec![program("node"), program("node")]);
    let local = "import { spawn } from 'node:child_process'; function f() { spawn(process.execPath, ['local.js']); } const process = {}; f();";
    assert!(commands(local).is_empty());
}

#[test]
fn imported_node_process_exec_path_is_accepted_and_other_specifiers_rejected() {
    for import_stmt in [
        "import process from 'node:process';",
        "import process from 'process';",
        "import * as process from 'node:process';",
        "import * as process from 'process';",
        "import { default as process } from 'node:process';",
        "import { default as process } from 'process';",
    ] {
        let source = format!(
            "import {{ spawn }} from 'node:child_process';\n\
             {import_stmt}\n\
             spawn(process.execPath, ['scripts/run.mjs']);"
        );
        assert_eq!(commands(&source), vec![program("node")], "{import_stmt}");
    }

    // Shadowing a real `node:process` import in an inner scope still rejects `process.execPath`.
    let shadowed_inner = r"
        import { spawn } from 'node:child_process';
        import process from 'node:process';
        function f(process) {
            spawn(process.execPath, ['scripts/shadowed.mjs']);
        }
        f({});
    ";
    assert!(commands(shadowed_inner).is_empty());

    // Imports from any other specifier or non-default named exports of `node:process` remain rejected.
    for rejected_import in [
        "import process from './process';",
        "import * as process from './process';",
        "import { default as process } from './process';",
        "import { argv as process } from 'node:process';",
        "import { process } from 'node:process';",
    ] {
        let source = format!(
            "import {{ spawn }} from 'node:child_process';\n\
             {rejected_import}\n\
             spawn(process.execPath, ['scripts/other.mjs']);"
        );
        assert!(commands(&source).is_empty(), "{rejected_import}");
    }
}

#[test]
fn namespace_scoped_forwarder_does_not_leak_to_module_scope() {
    let source = r"
        import { spawn } from 'node:child_process';
        namespace N {
            const run = (cmd: string, args: string[]) => spawn(cmd, args);
            export const keep = run;
        }
        declare function run(cmd: string, args: string[]): void;
        run('node', ['scripts/leaked.mjs']);
    ";
    assert!(commands(source).is_empty());
}

#[test]
fn a_resolved_runner_cli_of_a_node_call_is_the_program() {
    let info = parse_source(
        "import { spawn } from 'node:child_process';\n\
         spawn(process.execPath, [require.resolve('tsx/cli'), 'worker.ts', port], {});\n\
         spawn('node', [require.resolve('ts-node/dist/bin.js'), 'a.ts']);\n\
         spawn(process.execPath, [require.resolve('other/cli'), 'b.ts']);\n\
         spawn('deno', [require.resolve('tsx/cli'), 'c.ts']);\n\
         function local(require) { spawn('node', [require.resolve('tsx/cli'), 'd.ts']); }",
    );
    let found: Vec<(&str, &[String])> = info
        .command_invocations()
        .iter()
        .map(|invocation| (invocation.command.as_str(), invocation.args.as_slice()))
        .collect();
    assert_eq!(
        found,
        [
            ("tsx", &["worker.ts".to_string()][..]),
            ("ts-node", &["a.ts".to_string()][..]),
            ("node", &[][..]),
            ("deno", &[][..]),
            ("node", &[][..]),
        ]
    );
}
