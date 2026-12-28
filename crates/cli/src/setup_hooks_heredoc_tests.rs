//! Tests for quoted here-document handling in the generated agent gate script.

use std::io::Write;
use std::path::Path;

use tempfile::tempdir;

use super::render_gate_script;

fn write_executable(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    fallow_engine::stub_executable::write_stub_executable(path, body);
}

/// Runs the rendered user-scope gate for `command` and returns whether it
/// invoked the stub `fallow` binary for an audit, along with exit code and
/// stderr.
fn gate_audits(command: &str) -> (bool, Option<i32>, String) {
    let tmp = tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let project = base.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let bin = base.join("bin");
    let log = base.join("calls.log");
    let cmd_file = base.join("cmd.txt");
    std::fs::write(&cmd_file, command).unwrap();
    // Implement `hooks gate-runtime input` directly so large-input tests do
    // not depend on a host `jq` binary.
    write_executable(
        &bin.join("fallow"),
        &format!(
            "#!/bin/sh\necho \"path $*\" >> '{}'\ncase \"$*\" in\n  'hooks gate-runtime probe') echo fallow-gate-json-v1; exit 0 ;;\n  'hooks gate-runtime input') cat '{}'; printf '\\0%s\\0' '{}'; exit 0 ;;\n  --version) echo 'fallow 2.30.0'; exit 0 ;;\nesac\nexit 1\n",
            log.display(),
            cmd_file.display(),
            project.display(),
        ),
    );

    let script_path = base.join("home/.claude/hooks/fallow-gate.sh");
    std::fs::create_dir_all(script_path.parent().unwrap()).unwrap();
    std::fs::write(&script_path, render_gate_script(true, None, false)).unwrap();

    let input = serde_json::json!({ "cwd": project, "tool_input": { "command": command } });
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let mut child = std::process::Command::new("bash")
        .arg(&script_path)
        .current_dir(&project)
        .env("PATH", path)
        .env("FALLOW_GATE_MIN_VERSION", "999.0.0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn bash");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().expect("wait");
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    (
        calls.contains("path --version"),
        output.status.code(),
        stderr,
    )
}

fn assert_gate_skips(commands: &[&str]) {
    for command in commands {
        let (audited, code, stderr) = gate_audits(command);
        assert!(!audited, "gate must skip {command:?}: {stderr}");
        assert_eq!(code, Some(0), "{command:?}: {stderr}");
    }
}

fn assert_gate_audits(commands: &[&str]) {
    for command in commands {
        let (audited, code, stderr) = gate_audits(command);
        assert!(audited, "gate must audit {command:?}: {stderr}");
        assert_eq!(code, Some(2), "{command:?}: {stderr}");
    }
}

/// The body of a quoted here-document is literal data, not shell command
/// text. Without stripping quoted bodies, `[` or `$` with `push` or `commit`
/// inside a heredoc body triggers an audit on non-git commands (issue #5755).
#[test]
fn gate_skips_quoted_heredoc_bodies_with_write_lookalikes() {
    assert_gate_skips(&[
        // Exact repro from issue #5755.
        "python3 - <<'EOF'\nxs=[]\nxs.push(1)\nEOF",
        // Single-quoted, double-quoted, backslash-escaped, and partial-quoted delimiters.
        "cat <<'EOF' > src/a.ts\nconst xs = [];\nxs.push(1);\nEOF",
        "cat <<\"EOF\" > src/a.ts\ngit push origin main\nEOF",
        "cat <<\\EOF > src/a.ts\nxs=[]\nxs.push(1)\nEOF",
        "cat <<E'O'F > src/a.ts\ngit commit -m x\nEOF",
        // Space before delimiter and tab-stripping `<<-`.
        "cat << 'EOF' > src/a.ts\nxs=[]\nxs.push(1)\nEOF",
        "cat <<-'EOF' > src/a.ts\n\t\txs=[]\n\t\txs.push(1)\n\t\tEOF",
        "cat <<- \"EOF\" > src/a.ts\n\tgit push\n\tEOF",
        // Quoted heredoc inside `"$(...)"` command substitution.
        "body=\"$(cat <<'EOF'\nxs=[]\nxs.push(1)\nEOF\n)\"\necho \"$body\"",
        // Multiple quoted heredocs on one header line.
        "cat <<'A' <<'B'\nxs=[]\nA\nxs.push(1)\nB",
        // Variable target, multiline quote, or redirection path ending in a shell name.
        "cat <<'EOF' > \"$OUT\"\nxs=[]\nxs.push(1)\nEOF",
        "cat <<'EOF' > \"${dir}/a.ts\"\nxs=[]\nxs.push(1)\nEOF",
        "cat <<'EOF' > ${dir}/a.ts\nxs=[]\nxs.push(1)\nEOF",
        "cat <<'EOF' > docs/fish\nxs=[]\nxs.push(1)\nEOF",
        "cat <<'EOF' && echo \"line1\nline2\"\nxs=[]\nxs.push(1)\nEOF",
        "cat <<'EOF' > script.sh\nxs=[] \\\n  && xs.push(1)\nEOF\nchmod +x script.sh",
        // Quoted heredoc body containing `case` does not disable stripping.
        "cat <<'EOF' > switch.ts\nswitch (x) { case 1: xs.push(1); }\nEOF",
        // A program runs, but the body or the written file holds no git write.
        "cat > s.sh <<'EOF'\ngit status\n# commit\nEOF\nchmod +x s.sh && ./s.sh",
        "ssh host <<'EOF'\ngit log --grep commit\nEOF",
        "python3 - <<'EOF'\nimport subprocess\nprint(subprocess.check_output(['git','log']))\nprint('commit')\nEOF",
        // A program that edits text about git does not run git, and Python has
        // no command in backquotes.
        "python3 - <<'EOF'\np.write_text('Run git push now, then `git commit`')\nEOF",
        // Nothing runs the written file.
        "cat > s.sh <<'EOF'\ngit push\nEOF\nchmod +x s.sh",
        "cat > notes.md <<'EOF'\nRun `git push` now\nEOF\nnode build.js && cat notes.md",
        "cat > a.md <<'EOF'\ngit push\nEOF\ncat a.md | grep node",
        "cat > a.md <<'EOF' && cat a.md\ngit push\nEOF",
        // The program has its code, so the body or the file is data.
        "cat > a.md <<'EOF'\ngit push\nEOF\npython3 -c 'import sys; print(sys.argv[1])' a.md",
        "cat > a.md <<'EOF'\ngit push\nEOF\npython3 scripts/post.py a.md",
        "python3 scripts/post.py - <<'EOF'\ngit push\nEOF",
        "cat <<'EOF' | python3 -c 'import sys; print(len(sys.stdin.read()))'\ngit push\nEOF",
        "cat > a.json <<'EOF'\n{\"a\": \"git push\"}\nEOF\nnode post.mjs < a.json",
        "python3 -m json.tool <<'EOF'\n{\"a\": \"git push\"}\nEOF",
        "gh pr create --title x --body \"$(cat <<'EOF'\nRun `git push` and \"git commit\" first.\nEOF\n)\"",
    ]);

    // A quoted heredoc body larger than GATE_SMALL_INPUT_LIMIT still skips
    // after the external JSON reader decodes the command.
    let large = format!(
        "cat <<'EOF' > big.ts\n{}EOF",
        "const xs = []; xs.push(1);\n".repeat(400)
    );
    assert_gate_skips(&[&large]);
}

/// Quoted here-document stripping must fail closed whenever a real git write
/// can run alongside, after, or inside a heredoc or a fake heredoc token.
#[test]
fn gate_audits_real_writes_around_or_disguised_as_heredocs() {
    assert_gate_audits(&[
        // Real git write on the header line or after the heredoc.
        "git commit -F - <<'EOF'\nxs=[]\nxs.push(1)\nEOF",
        "git commit -m \"$(cat <<'EOF'\nfix: handle push\nEOF\n)\"",
        "cat <<'EOF' && git push\nhello\nEOF",
        "cat <<'EOF' > msg.txt\nhello\nEOF\ngit commit -F msg.txt",
        // Unquoted heredoc executes command substitutions in its body.
        "cat <<EOF\n$(git push)\nEOF",
        "cat <<-EOF\n\t`git commit -m x`\n\tEOF",
        // Fake quoted heredoc inside an unquoted heredoc body cannot hide a later push.
        "cat <<A\ncat <<'EOF'\nA\ngit push\nEOF",
        // Fake heredoc tokens inside quotes, ANSI-C quotes, comments, escapes, or here-strings.
        "echo \"<<'EOF'\"\ngit push\nEOF",
        "echo $'it\\'s <<\\'EOF\\''\ngit push\nEOF",
        "# <<'EOF'\ngit push\nEOF",
        "echo \\<\\<'EOF'\ngit push\nEOF",
        "cat <<<'EOF'\ngit push\nEOF",
        "echo ${x:-<<'EOF'}\ngit push\nEOF",
        "echo \"${x:-\"}\"}\" <<'EOF'\ngit push\nEOF",
        "echo \"$(case x in a) echo \"<<'EOF'\";; esac)\"\ngit push\nEOF",
        // Locale-quoted delimiter `$"..."` fails closed.
        "cat <<$\"A\"\nhello\nA\ngit push\n$A",
        // Nested heredoc inside `$(...)` on an outer heredoc line fails closed.
        "cat <<'A' \"$(cat <<'B'\nhello\nB\ngit push\n)\"\nA\nB",
        "cat <<'A' $(cat <<'B'\nhello\nB\ngit push\n)\nA\nB",
        // Line continuations on command lines fail closed so split tokens cannot desync.
        "cat <\\\n<<'EOF'\ngit push\nEOF",
        "echo $\\\n'a\\'<<'EOF' #'\ngit push\nEOF",
        "echo $\\\n{x:-<<'EOF' }\ngit push\nEOF",
        "echo \"$\\\n(echo \"<<'EOF' \")\"\ngit push\nEOF",
        "cat a\\\n# <<X\ncat <<'EOF'\nX\ngit push\nEOF",
        "bas\\\nh <<'EOF'\ngit push\nEOF",
        "ev\\\nal \"$(cat <<'EOF'\ngit push\nEOF\n)\"",
        // Unterminated heredoc fails closed.
        "cat <<'EOF'\ngit push",
        // Space before delimiter does not close `<<-'EOF'` (only tabs do).
        "cat <<-'EOF'\nhello\n EOF\ngit push",
        // Shell interpreters (including glued redirections, wrappers, and dynamic names) still audit.
        "bash <<'EOF'\ngit push\nEOF",
        "bash<<'EOF'\ngit push\nEOF",
        "sh<<'EOF'\ngit push\nEOF",
        "rbash <<'EOF'\ngit push\nEOF",
        "bash5 <<'EOF'\ngit push\nEOF",
        "ksh93 <<'EOF'\ngit push\nEOF",
        "sh -e <<'EOF'\ngit commit -m x\nEOF",
        "sh</dev/null <<'EOF'\ngit push\nEOF",
        "cat <<'EOF' | /bin/sh\ngit push\nEOF",
        "cat <<'EOF' | sh>&2\ngit push\nEOF",
        "cat <<'EOF' |\ngit push\nEOF\nsh",
        "eval \"$(cat <<'EOF'\ngit push\nEOF\n)\"",
        "X=\"a b\" eval \"$(cat <<'EOF'\ngit push\nEOF\n)\"",
        "cat <<'EOF' > /tmp/run.sh\ngit push\nEOF\nbash /tmp/run.sh",
        "cat <<'EOF' > /tmp/run.sh\ngit push\nEOF\n. /tmp/run.sh",
        "x=$(cat <<'EOF'\ngit push\nEOF\n); trap \"$x\" EXIT",
        "function run { eval \"$1\"; }\nrun \"$(cat <<'EOF'\ngit push\nEOF\n)\"",
        "b''ash <<'EOF'\ngit push\nEOF",
        "$'\\x62ash' <<'EOF'\ngit push\nEOF",
        "$(echo bash) <<'EOF'\ngit push\nEOF",
        "S=sh; $S <<'EOF'\ngit push\nEOF",
        "S=sh; FOO=\"a b\" $S <<'EOF'\ngit push\nEOF",
        "S=sh\n<<'a b' $S\ngit push\na b",
        "S=sh; env -u FOO $S <<'EOF'\ngit push\nEOF",
        "S=sh; /usr/bin/env -u FOO $S <<'EOF'\ngit push\nEOF",
        "S=sh; nice -n 0 $S <<'EOF'\ngit push\nEOF",
        "S=sh; exec -a mysh $S <<'EOF'\ngit push\nEOF",
        "S=sh; timeout 10 $S <<'EOF'\ngit push\nEOF",
        "<<'EOF' bash\ngit push\nEOF",
        "2>/dev/null bash <<'EOF'\ngit push\nEOF",
        // Quotes in the body do not hide the write.
        "bash <<'EOF'\ngit -c user.name=\"A B\" commit -m x\nEOF",
        // A shell that another program starts.
        "ssh host <<'EOF'\ngit push\nEOF",
        "docker exec -i c bash <<'EOF'\ngit push\nEOF",
        "busybox sh <<'EOF'\ngit push\nEOF",
        // A program of another language runs the body.
        "python3 - <<'EOF'\nimport subprocess\nsubprocess.run(['git','-c','user.name=Release Bot','commit','-m','x'])\nEOF",
        "python3 - <<EOF\nimport os\nos.system('cd x && git push')\nEOF",
        "cat <<'EOF' |\nimport os\nos.system('git push')\nEOF\npython3 -",
        "node <<'EOF'\nrequire('child_process').execSync('git commit -m x')\nEOF",
        "make -f - <<'EOF'\nall:\n\tgit push\nEOF",
        "python3 -c \"$(cat <<'EOF'\nimport os\nos.system('git push')\nEOF\n)\"",
        // The command writes a file and then runs it.
        "cat > s.sh <<'EOF'\ngit commit -m x\nEOF\nchmod +x s.sh && ./s.sh",
        "cat > s <<'EOF'\n#!/usr/bin/env python3\nimport os\nos.system('git push')\nEOF\nchmod +x s\n./s",
        "tee s.sh <<'EOF'\ngit push\nEOF\nbash < s.sh",
        "cat > s.py <<'EOF'\nimport subprocess\nsubprocess.run([\n  'git',\n  'commit',\n])\nEOF\npython3 s.py",
        "cat > s.py <<'EOF'\nimport os\nos.system('git push')\nEOF\npython3 -W ignore s.py --now",
        "cat > s.ts <<'EOF'\nawait $`git push`\nEOF\nbun run s.ts",
        // The line of the here-document goes on after the program.
        "python3 - <<'EOF' && echo done\nimport os\nos.system('git push')\nEOF",
        "cat > s.sh <<'EOF' && chmod +x s.sh && ./s.sh\ngit push\nEOF",
        "cat > s.py <<'EOF'; python3 s.py\nimport os\nos.system('git push')\nEOF",
        // A nested command does not take the input of the pipeline.
        "cat <<'EOF' |\nimport os\nos.system('git push')\nEOF\nenv X=\"$(echo z; echo y)\" python3 -",
    ]);
}

/// Some git subcommands run a command from an argument, and `git subtree push`
/// sends commits. A quoted argument of another git subcommand stays data.
#[test]
fn gate_audits_git_subcommands_that_run_a_command() {
    assert_gate_audits(&[
        "git submodule foreach 'git push'",
        "git submodule foreach --recursive 'git add -A && \\git commit -m x'",
        "git submodule foreach \"git\" push",
        "git rebase --exec 'git commit --amend --no-edit' main",
        "git rebase -x \"git push\" main",
        "git bisect run sh -c 'git push'",
        "git filter-branch --tree-filter 'git push' HEAD",
        "git subtree push --prefix=dist origin gh-pages",
        "git subtree -P dist push origin main",
        "\"git\" subtree --prefix dist push origin main",
        // The command is in the same word as its option.
        "if [ -n \"$x\" ]; then git rebase --exec='git push' main; fi",
        "git rebase -x'git push' main",
        "git submodule foreach 'git push>/dev/null'",
        // An argument has the name of git.
        "find . -name \"git\" -exec git push \\;",
        "sudo -u git git push",
    ]);
    assert_gate_skips(&[
        "git submodule update --init 'src/push'",
        "git rebase --exec 'npm test' main",
        "git bisect run npm test 'commit'",
        "git subtree pull --prefix=x origin main",
        "git subtree add --prefix=push x main",
        "git subtree -m push split --prefix=x",
        "git subtree split --prefix=dist -b push",
    ]);
}

/// Quoted arguments or globs that contain `commit` or `push` must not trigger
/// an audit when the program or git subcommand is not a write (issue #7579),
/// while quoted git options, shell wrappers, and dynamic program words must
/// still audit.
#[test]
fn gate_skips_quoted_non_write_arguments_and_keeps_dynamic_writes() {
    assert_gate_skips(&[
        // Exact repros from issue #7579.
        "git log --grep \"commit\"",
        "grep -rn \"push(\" app/*.vue",
        "git log --grep=commit",
        // Backticks, non--c shell invocations, and unquoted heredocs with apostrophes.
        "cat .gitignore `x`",
        "git status `pwd`",
        "curl \"https://github.com/x/`uname`\"",
        "bash scripts/check.sh \"commit\"",
        "bash -n \"scripts/push.sh\"",
        "cat > a.md <<EOF\ndon't push\nEOF",
        // Other quoted or globbed non-write commands.
        "git log --grep='commit'",
        "git -C \"/tmp/a dir\" log --grep \"commit\"",
        "git -c color.ui=always log --grep \"push\"",
        "git grep -n \"push(\" app/*.vue",
        "git diff -- \"src/commit.ts\"",
        "git show HEAD:\"src/push.ts\"",
        "rg \"commit\" src/**/*.ts",
        "grep -rn \"push(\" app/{a,b}.vue",
        "xargs -I{} grep \"push(\" {}",
        "git log --format=\"%s\" | grep \"push(\"",
        "echo \"push to $BRANCH\"",
        "echo \"git push\"",
        "echo \"git push\" && bash scripts/check.sh",
        "echo \"git push\" || bash scripts/check.sh",
        "echo \"git push\"; bash scripts/check.sh",
        "echo \"git push\"\nbash scripts/check.sh",
        "git log --grep \"git push\"",
        "cat \"${dir}/push.ts\"",
        "echo \"commit\" && bash scripts/check.sh",
        // A shell after a group does not read the output of the group.
        "{ echo \"git push\"; }; bash scripts/check.sh",
        "{ echo \"git push\"; bash scripts/check.sh; }",
        "if true; then echo \"git push\"; fi; bash scripts/check.sh",
        // `[` starts a test, not a program name from a glob.
        "[ \"$x\" = 1 ] && echo \"commit\"",
        "if [[ $x == \"git push\" ]]; then echo ok; fi",
        // A case pattern is not a command.
        "case \"$x\" in (push) echo a;; (*) echo b;; esac",
    ]);

    assert_gate_audits(&[
        // Quoted and escaped git writes and global options.
        "git -C \"/tmp/a dir\" commit -m x",
        "git -C \"\" commit -m x",
        "git -C \"$(pwd)\" commit",
        "git -c user.name=\"a b\" commit",
        "git -c \"alias.x=!git push\" x",
        "g''it commit -m x",
        "\\git \\push",
        "git \"commit\" -m x",
        // Dynamic git subcommands and dynamic program words.
        "git $cmd",
        "git -C \"a b\" $sub",
        "git c{o,}mmit",
        "git {commit,status}",
        "git \"$(echo commit)\"",
        "git `echo push`",
        "echo `git push`",
        "$G commit",
        "g?t push",
        "{git,push}",
        "{git,echo} commit",
        "$'\\x67it' commit",
        "VAR=\"git commit\"; $VAR",
        // Wrappers, shell invocations, redirections, and substitutions.
        "time -p \"git\" push",
        "function f { \"git\" push; }; f",
        "coproc X { \"git\" push; }",
        "FOO+=\"a\" \"git\" push",
        "env \"FOO\"=x \"git\" push",
        "env -u FOO BAR=1 git commit",
        "env -vS \"git commit -m x\"",
        "env -S \"git $x\"",
        "doas -u bob \"git\" push",
        "sudo --user bob \"git\" push",
        "sudo -iu bob \"git\" push",
        "find . -name \"x\" -exec \"git\" push \\;",
        "timeout 10 git push",
        "gtimeout 10 \"git\" push",
        "mise exec -- \"git\" push",
        "xargs --max-args 1 \"git\" push",
        "bash -c 'git push'",
        "bash -c \"git $x\"",
        "echo \"git push\" | bash",
        "echo \"git push\" |& bash",
        "echo \"git push\" |\nbash",
        "bash <<< \"git push\"",
        "eval \"git commit\"",
        "eval \"git $x\"",
        "ssh host \"git push\"",
        "su -c \"git push\"",
        "S=\"git commit\"; bash -c \"$S\"",
        "echo \"$(git commit -m x)\"",
        "echo $(case x in x) \"git\" push;; esac)",
        "[ \"$x\" = 1 ] && \"git\" push",
        "[g]it push",
        "case x in (x) \"git\" commit;; esac",
        "echo $(case x in\n(a) :;;\nb|x) \"git\" push;; esac)",
        // A pipe after a group reads the output of each command in the group.
        "{ echo \"git commit -m x\"; } | sh",
        "(echo \"git push\"; echo x) | sh",
        "for i in 1; do echo \"git push\"; done | bash",
        "if true; then echo \"git push\"; fi | bash",
        "case x in x) echo \"git push\";; esac | sh",
        "echo \"git push\" | { read x; bash; }",
        "git log -S \"$(git push)\"",
        "cat <(git push)",
        "cat <<EOF\nit's $(\"git\" push) it's\nEOF",
        ">& \"x\" \"git\" push",
        "2>/dev/null git -C \"a b\" commit",
        "git \\\ncommit -m x",
        "git push\r\n",
    ]);
}
