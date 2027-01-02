// The only worker waits for the parser. If the parser sends work back to
// the pool, both threads stop. A child process isolates the global pool.
// See #6483 and #6488. A Mocha config also builds a glob index on the parser
// thread.
#[test]
fn config_extends_finishes_with_one_rayon_worker() {
    use fallow_process::{BoundedOutput, output_with_timeout};

    let cases = [
        "eslint_extends_crediting::extends_subpath_credits_the_config_package",
        "runner_config_commands::mocha_workspace_shared_script_config_credits_package_dependencies",
        "stylelint_config_strings::config_files_credit_named_packages_and_keep_local_modules",
    ];
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .env("RAYON_NUM_THREADS", "1")
        .args([
            "--exact",
            "--test-threads=1",
            "--format=pretty",
            "--color=never",
        ])
        .args(cases);
    let output = output_with_timeout(&mut command, std::time::Duration::from_secs(30)).unwrap();
    let output = match output {
        BoundedOutput::Exited(output) => output,
        BoundedOutput::TimedOut(captured) => {
            panic!(
                "Config analysis did not finish with one Rayon worker.\n{}\n{}",
                String::from_utf8_lossy(&captured.stdout),
                String::from_utf8_lossy(&captured.stderr),
            );
        }
    };
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    for case in cases {
        assert!(
            stdout.contains(&format!("{case} ... ok")),
            "The child did not run {case}. {output:?}"
        );
    }
}
