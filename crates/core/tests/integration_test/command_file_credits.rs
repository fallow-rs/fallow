//! A command in a project command file credits the script that it runs and
//! the package whose binary it runs, in every format that Fallow reads.

use super::common::create_config;

/// The unused files and the unused dev dependencies of a project with
/// `tools/gen.js`, a dev dependency on `eslint`, and `command_files`.
fn findings(command_files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp project");
    let root = dir.path();
    let mut files = vec![
        (
            "package.json",
            r#"{"name":"app","private":true,"main":"src/index.js","devDependencies":{"eslint":"9.0.0"}}"#,
        ),
        ("src/index.js", "console.log('app');\n"),
        ("tools/gen.js", "console.log('gen');\n"),
    ];
    files.extend(command_files);
    for (path, content) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, content).expect("write");
    }
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis");
    let files = results.unused_files.iter().map(|finding| {
        let path = finding.file.path.strip_prefix(root).expect("project file");
        path.to_string_lossy().replace('\\', "/")
    });
    let packages = results
        .unused_dev_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.clone());
    files.chain(packages).collect()
}

/// Project files as pairs of a path and a content.
type Files = &'static [(&'static str, &'static str)];

const COMMAND_FILES: &[(&str, &str)] = &[
    (
        ".github/workflows/ci.yml",
        "jobs:\n  a:\n    steps:\n      - run: node tools/gen.js\n      - run: npx eslint .\n",
    ),
    (
        ".gitlab-ci.yml",
        "a:\n  script:\n    - node tools/gen.js\n    - npx eslint .\n",
    ),
    (
        ".devcontainer/devcontainer.json",
        r#"{"postCreateCommand":"node tools/gen.js && npx eslint ."}"#,
    ),
    (
        ".husky/pre-commit",
        "#!/bin/sh\nnode tools/gen.js\nnpx eslint .\n",
    ),
    (
        ".vite-hooks/pre-commit",
        "node tools/gen.js\nnpx eslint .\n",
    ),
    (
        "lefthook.yml",
        "pre-commit:\n  jobs:\n    - run: node tools/gen.js {staged_files}\n    - run: npx eslint .\n",
    ),
    (
        ".simple-git-hooks.json",
        r#"{"pre-commit":"node tools/gen.js && npx eslint ."}"#,
    ),
    (
        ".lintstagedrc",
        "\"*.js\":\n  - node tools/gen.js\n  - npx eslint\n",
    ),
    (
        "lint-staged.config.mjs",
        "export default { '*.js': ['node tools/gen.js', 'npx eslint'] };\n",
    ),
    (
        ".claude/settings.json",
        r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"node \"$CLAUDE_PROJECT_DIR\"/tools/gen.js && npx eslint ."}]}]}}"#,
    ),
    (
        "Dockerfile",
        "FROM node:24\nRUN npx eslint .\nCMD [\"node\", \"tools/gen.js\"]\n",
    ),
    (
        "docker/app.Dockerfile",
        "FROM node:24\nCMD [\"sh\", \"-c\", \"npx eslint . && node tools/gen.js\"]\n",
    ),
    ("Procfile", "web: node tools/gen.js\nlint: npx eslint .\n"),
    (
        "fly.toml",
        "[deploy]\nrelease_command = \"npx eslint .\"\n[processes]\nweb = \"node tools/gen.js\"\n",
    ),
    (
        "Makefile",
        "BIN := node_modules/.bin\n\nlint: tools\n\t@$(BIN)/eslint .\n\ntools:\n\tnode tools/gen.js\n",
    ),
    (
        "justfile",
        "check:\n    @node tools/gen.js\n    npx eslint .\n",
    ),
    (
        "Taskfile.yml",
        "version: '3'\ntasks:\n  lint: npx eslint .\n  gen:\n    dir: tools\n    cmds:\n      - node gen.js\n",
    ),
    (
        ".circleci/config.yml",
        "jobs:\n  a:\n    steps:\n      - run: node tools/gen.js\n      - run:\n          name: Lint\n          command: |\n            npx eslint \\\n              .\n",
    ),
    (
        "bitbucket-pipelines.yml",
        "pipelines:\n  default:\n    - step:\n        script:\n          - node tools/gen.js\n        after-script:\n          - npx eslint .\n",
    ),
    (
        "azure-pipelines.yml",
        "steps:\n  - script: node gen.js\n    workingDirectory: $(Build.SourcesDirectory)/tools\n  - bash: npx eslint .\n",
    ),
    (
        ".buildkite/pipeline.yml",
        "steps:\n  - command: node tools/gen.js\n  - commands:\n      - npx eslint .\n",
    ),
    (
        ".drone.yml",
        "steps:\n  - commands: [node tools/gen.js]\n---\nsteps:\n  - commands: [npx eslint .]\n",
    ),
    (
        ".travis.yml",
        "script: node tools/gen.js\nafter_success:\n  - npx eslint .\n",
    ),
    (
        ".woodpecker/test.yaml",
        "steps:\n  test:\n    commands:\n      - node tools/gen.js\n      - npx eslint .\n",
    ),
];

#[test]
fn a_command_file_credits_its_scripts_and_its_packages() {
    assert_eq!(findings(&[]), ["tools/gen.js", "eslint"]);

    let uncredited: Vec<_> = COMMAND_FILES
        .iter()
        .map(|file| (file.0, findings(&[*file])))
        .filter(|(_, findings)| !findings.is_empty())
        .collect();
    assert!(uncredited.is_empty(), "{uncredited:#?}");
}

/// Texts that decide which file a command runs, or whether it runs at all:
/// the case, the files, and the findings that stay.
const COMMAND_CONTEXTS: &[(&str, Files, &[&str])] = &[
    (
        "the words after `sh -c` are its positional parameters",
        &[(
            "Dockerfile",
            "FROM node:24\nRUN npx eslint .\nCMD [\"sh\", \"-c\", \"exec \\\"$@\\\"\", \"sh\", \"node\", \"tools/gen.js\"]\n",
        )],
        &[],
    ),
    (
        "a parameter in single quotes or in an argument runs no package",
        &[(
            "Dockerfile",
            "FROM node:24\nCMD [\"bash\", \"-eo\", \"pipefail\", \"-c\", \"echo '$1'; npx \\\"$2\\\" .\", \"sh\", \"x; node tools/gen.js\", \"$3\", \"eslint\"]\n",
        )],
        &["eslint"],
    ),
    (
        "a sourced file does not hide the command after it",
        &[(
            ".husky/pre-push",
            ". ./env.sh && node tools/gen.js && npx eslint .\n",
        )],
        &[],
    ),
    (
        "a file next to the hooks is not a hook",
        &[(".husky/README", "node tools/gen.js\nnpx eslint .\n")],
        &["tools/gen.js"],
    ),
    (
        "a command name can be equal to a data key",
        &[(
            "lefthook.yml",
            "pre-commit:\n  commands:\n    env:\n      run: node tools/gen.js && npx eslint .\n",
        )],
        &[],
    ),
    (
        "a variable of a task file is not a command",
        &[(
            "Taskfile.yml",
            "vars:\n  cmd: node tools/gen.js && npx eslint .\ntasks:\n  a: echo\n",
        )],
        &["tools/gen.js", "eslint"],
    ),
    (
        "one shell runs a block of a task file",
        &[(
            "Taskfile.yml",
            "tasks:\n  a:\n    cmds:\n      - |\n        cd tools\n        node gen.js\n        npx eslint .\n",
        )],
        &[],
    ),
    (
        "one shell runs a script recipe of a justfile",
        &[(
            "justfile",
            "a:\n    #!/bin/sh\n    cd tools\n    node gen.js\n    npx eslint .\n",
        )],
        &[],
    ),
    (
        "make expands `:=` at the assignment",
        &[(
            "Makefile",
            "T := tools/gen.js\nG := $(T)\nT := x.js\na:\n\tnode $(G) && npx eslint .\n",
        )],
        &[],
    ),
    (
        "make runs a `$(shell)` call only when it expands the text",
        &[(
            "Makefile",
            "T := yes\nT ?= $(shell node tools/gen.js)\nV = $(strip $(shell npx eslint .))\na:\n\techo $(T) $(V)\n",
        )],
        &["tools/gen.js"],
    ),
    (
        "a `define` is a recipe only where a recipe uses it",
        &[(
            "Makefile",
            "define HELP\nusage:\n\tnode tools/gen.js\nendef\nexport HELP\ndefine LINT\n@npx eslint .\nendef\nhelp:\n\t@echo \"$$HELP\"\nlint:\n\t$(LINT)\n",
        )],
        &["tools/gen.js"],
    ),
    (
        "a target and a task can hide a variable of the file",
        &[
            (
                "Makefile",
                "RUN = node tools/gen.js\na: RUN = echo\na:\n\t$(RUN)\n",
            ),
            (
                "Taskfile.yml",
                "vars:\n  RUN: npx eslint .\ntasks:\n  a:\n    vars: {RUN: echo}\n    cmds: ['{{.RUN}}']\n",
            ),
        ],
        &["tools/gen.js", "eslint"],
    ),
    (
        "an unknown directory does not hide the package of a hook helper",
        &[
            (".husky/pre-commit", "cd \"$APP\"\nsh ci/lint.sh\n"),
            ("ci/lint.sh", "echo Issue\\ #1 && npx eslint .\n"),
        ],
        &["tools/gen.js"],
    ),
    (
        "a comment of a shell form is not a command",
        &[
            ("Dockerfile", "FROM node:24\nRUN echo # && npx eslint .\n"),
            (
                "Taskfile.yml",
                "tasks:\n  a:\n    cmds:\n      - |\n        echo # && node tools/gen.js\n",
            ),
        ],
        &["tools/gen.js", "eslint"],
    ),
    (
        "a recipe can use the first prerequisite through a variable",
        &[(
            "Makefile",
            "RUN = node $(<)\na: tools/gen.js\n\t$(RUN) # npx eslint .; npx eslint .\n",
        )],
        &["eslint"],
    ),
    (
        "the default of an object parameter is data",
        &[(
            "azure-pipelines.yml",
            "parameters:\n  - name: a\n    type: object\n    default:\n      script: node tools/gen.js\n  - name: b\n    type: stepList\n    default:\n      - script: npx eslint .\n",
        )],
        &["tools/gen.js"],
    ),
    (
        "PowerShell takes a backslash in a path",
        &[(
            "azure-pipelines.yml",
            "steps:\n  - pwsh: node .\\gen.js && npx eslint .\n    workingDirectory: $(Build.SourcesDirectory)\\tools\n",
        )],
        &[],
    ),
    (
        "a log message and a comment of a staged-file config are not commands",
        &[
            (
                "lint-staged.config.mjs",
                "console.log('Checking tools/gen.js');\nexport default { '*.js': 'npx eslint' };\n",
            ),
            (
                ".lintstagedrc.yaml",
                "'*.js': 'npx eslint' # node tools/gen.js\n",
            ),
        ],
        &["tools/gen.js"],
    ),
    (
        "an argument that a script reads in another form keeps its file",
        &[(
            "Dockerfile",
            "FROM node:24\nRUN npx eslint .\nENTRYPOINT [\"sh\", \"-c\", \"shift; exec node $1\", \"--\", \"-\", \"tools/gen.js\"]\n",
        )],
        &[],
    ),
    (
        "the here-document of `RUN` is a script and the one of `COPY` is data",
        &[(
            "Dockerfile",
            "FROM node:24\nCOPY <<EOF /help.txt\nRUN node tools/gen.js\nEOF\nRUN <<EOF\ncd web\nnode tools/gen.js\nnpx eslint .\nEOF\nRUN <<EOF cat > a.sh\nnode tools/gen.js\nEOF\n",
        )],
        &["tools/gen.js"],
    ),
    (
        "make stops at the first argument of `or` that has text",
        &[(
            "Makefile",
            "X := $(or $(if yes,local),$(shell node tools/gen.js))\na:\n\t$(if $(X),npx eslint .)\n",
        )],
        &["tools/gen.js"],
    ),
    (
        "make expands a `:=` variable of a target where the file sets it",
        &[(
            "Makefile",
            "RUN = echo\na: CMD := $(RUN)\nt-%: RUN = npx eslint .\nRUN = node tools/gen.js\na:\n\t$(CMD)\nt-1:\n\t$(RUN)\n",
        )],
        &["tools/gen.js"],
    ),
    (
        "a list that a template does not read is data",
        &[
            (
                "azure-pipelines.yml",
                "steps:\n  - template: ci/t.yml\n    parameters:\n      notes:\n        - script: node tools/gen.js\n      before:\n        - script: npx eslint .\n",
            ),
            (
                "ci/t.yml",
                "parameters:\n  notes: []\n  before: []\nsteps:\n  - ${{ parameters.before }}\n",
            ),
        ],
        &["tools/gen.js"],
    ),
    (
        "a later key hides the command of a spread",
        &[(
            "lint-staged.config.mjs",
            "const base = { '*.js': 'node tools/gen.js' };\nexport default { ...base, '*.js': 'npx eslint' };\n",
        )],
        &["tools/gen.js"],
    ),
    (
        "one shell runs the commands of a CI step, so `cd` moves the next ones",
        &[
            (
                ".circleci/config.yml",
                "jobs:\n  a:\n    steps:\n      - run: |\n          cd web\n          sh run.sh\n",
            ),
            (
                ".drone.yml",
                "steps:\n  - commands:\n      - cd tools\n      - node gen.js\n",
            ),
            ("web/run.sh", "echo\n"),
            ("run.sh", "npx eslint .\n"),
        ],
        &["eslint"],
    ),
    (
        "Task reads only the first task file",
        &[
            ("Taskfile.yml", "tasks:\n  a: npx eslint .\n"),
            ("Taskfile.dist.yml", "tasks:\n  a: node tools/gen.js\n"),
        ],
        &["tools/gen.js"],
    ),
    (
        "the longer target pattern of a makefile sets the variable",
        &[(
            "Makefile",
            "lib/%.o: RUN = npx eslint .\n%.o: RUN = node tools/gen.js\nlib/a.o:\n\t$(RUN)\n",
        )],
        &["tools/gen.js"],
    ),
    (
        "one shell runs all phases of a Travis CI job",
        &[
            (
                ".travis.yml",
                "before_install: cd web\nscript:\n  - sh run.sh\n  - cd $TRAVIS_BUILD_DIR/web/lib\n  - node $TRAVIS_BUILD_DIR/tools/gen.js\n",
            ),
            ("web/run.sh", "echo\n"),
            ("web/lib/run.sh", "echo\n"),
            ("run.sh", "npx eslint .\n"),
        ],
        &["eslint"],
    ),
    (
        "a template that converts a list to text does not run it",
        &[
            (
                "azure-pipelines.yml",
                "steps:\n  - template: ci/t.yml\n    parameters:\n      notes:\n        - script: node tools/gen.js\n      after:\n        - script: npx eslint .\n",
            ),
            (
                "ci/t.yml",
                "steps:\n  - script: echo $NOTES\n    env:\n      NOTES: ${{ convertToJson(parameters.notes) }}\n  - ${{ each step in parameters.after }}:\n    - ${{ step }}\n",
            ),
        ],
        &["tools/gen.js"],
    ),
    (
        "a later rule replaces the recipe of a target",
        &[(
            "Makefile",
            "a:\n\tnode tools/gen.js\na:\n\techo\nifdef CI\nb:\n\tnpx eslint .\nelse\nb:\n\techo\nendif\n",
        )],
        &["tools/gen.js"],
    ),
    (
        "the attributes of a just recipe set its shell and its directory",
        &[
            (
                "justfile",
                "[script]\na:\n    cd web\n    node tools/gen.js\n[working-directory: 'web']\nb:\n    sh run.sh\n",
            ),
            ("web/tools/gen.js", "console.log('web');\n"),
            ("web/run.sh", "echo\n"),
            ("run.sh", "npx eslint .\n"),
        ],
        &["tools/gen.js", "eslint"],
    ),
    (
        "the success of a Travis CI job does not move the commands of its failure",
        &[(
            ".travis.yml",
            "script: npx eslint .\nafter_success: cd web\nafter_failure: node tools/gen.js\n",
        )],
        &[],
    ),
    (
        "a disabled step still names its script",
        &[
            (
                "azure-pipelines.yml",
                "steps:\n  - script: node tools/gen.js\n    enabled: false\n",
            ),
            (
                "lefthook.yml",
                "pre-commit:\n  commands:\n    a:\n      skip: true\n      run: npx eslint .\n",
            ),
        ],
        &[],
    ),
    (
        "a script file in the arguments of an exec form counts in each form",
        &[(
            "Dockerfile",
            "FROM node:24\nRUN npx eslint .\nCMD [\"env\", \"CI=1\", \"sh\", \"-c\", \"f=$(echo \\\"$1\\\"); exec node $f\", \"--\", \"tools/gen.js\"]\n",
        )],
        &[],
    ),
    (
        "an infrastructure command keeps the config file of its tool",
        &[
            (
                "Dockerfile",
                "FROM node:24\nRUN npx eslint --config tools/a.js .\n",
            ),
            ("Procfile", "lint: npx eslint --config tools/b.js .\n"),
            (
                "fly.toml",
                "[deploy]\nrelease_command = \"npx eslint -c tools/c.js .\"\n",
            ),
            ("tools/a.js", "export default [];\n"),
            ("tools/b.js", "export default [];\n"),
            ("tools/c.js", "export default [];\n"),
        ],
        &["tools/gen.js"],
    ),
    (
        "`cd ..` leads from the directory of a task or a hook into the project",
        &[
            (
                "Taskfile.yml",
                "tasks:\n  a:\n    dir: app\n    cmds:\n      - cd .. && node tools/gen.js\n      - |\n        cd ..\n        node tools/lines.js\n",
            ),
            (
                "lefthook.yml",
                "pre-commit:\n  commands:\n    a:\n      root: app\n      run: cd .. && node tools/hook.js && node_modules/.bin/eslint .\n",
            ),
            (
                "justfile",
                "[working-directory: 'app/lib']\na:\n    cd ../.. && node tools/just.js\n",
            ),
            ("app/lib/x.txt", ""),
            ("tools/lines.js", "console.log('lines');\n"),
            ("tools/hook.js", "console.log('hook');\n"),
            ("tools/just.js", "console.log('just');\n"),
        ],
        &[],
    ),
    (
        "a job in a plain directory runs the scripts of the nearest package",
        &[
            (
                "package.json",
                r#"{"name":"app","private":true,"main":"src/index.js","scripts":{"gen":"node"},"workspaces":["packages/*"],"devDependencies":{"eslint":"9.0.0"}}"#,
            ),
            (
                "packages/api/package.json",
                r#"{"name":"api","scripts":{"gen":"node"}}"#,
            ),
            ("packages/api/seed.js", "console.log('api');\n"),
            (
                ".circleci/config.yml",
                "jobs:\n  a:\n    working_directory: ~/project/web\n    steps:\n      - checkout:\n          path: ~/project\n      - run: npm run gen -- tools/gen.js\n      - run: npm --workspaces run gen -- seed.js && npx eslint .\n",
            ),
            ("web/x.txt", ""),
        ],
        &[],
    ),
    (
        "the pattern of `grep -c` is not a config file",
        &[(
            "Dockerfile",
            "FROM node:24\nRUN /usr/bin/grep -c \"tools/*.js\" package.json && grep -c tools/gen.js package.json && npx eslint .\n",
        )],
        &["tools/gen.js"],
    ),
    (
        "a `cd` out of the project gives no file and keeps the package",
        &[
            (
                "Taskfile.yml",
                "tasks:\n  a:\n    dir: app\n    cmds:\n      - cd ../.. && node tools/gen.js && npx eslint .\n      - |\n        cd ../..\n        node tools/gen.js\n",
            ),
            ("app/tools/gen.js", "console.log('app');\n"),
        ],
        &["app/tools/gen.js", "tools/gen.js"],
    ),
];

#[test]
fn the_context_of_a_command_decides_what_it_credits() {
    let wrong: Vec<_> = COMMAND_CONTEXTS
        .iter()
        .map(|(case, files, expected)| (case, findings(files), expected))
        .filter(|(_, findings, expected)| findings != *expected)
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The helpers of other commands use the whole file budget before Fallow
/// reads the hook.
#[test]
fn a_hook_keeps_its_credits_in_a_project_with_many_shell_helpers() {
    let helpers: Vec<String> = (0..260).map(|index| format!("ci/{index}.sh")).collect();
    let makefile = format!("a:\n\tsh {}\n", helpers.join("\n\tsh "));
    let mut files = vec![
        ("Makefile", makefile.as_str()),
        (".husky/pre-commit", "node tools/gen.js\nsh ci/lint.sh\n"),
        ("ci/lint.sh", "npx eslint .\n"),
    ];
    files.extend(helpers.iter().map(|file| (file.as_str(), "echo\n")));
    assert!(findings(&files).is_empty());
}
