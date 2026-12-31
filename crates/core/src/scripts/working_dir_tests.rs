use super::*;

/// Each command of `script` with its directory, or `None` when Fallow follows
/// no `cd`. The directories `app`, `app/lib` and `web` exist.
fn dirs(script: &str) -> Option<Vec<(&str, String)>> {
    let commands = locate(script, ScriptCatalog::EMPTY, &|dir| match dir {
        "app" | "app/lib" | "web" => Target::Project,
        _ => Target::Unknown,
    })?;
    Some(
        commands
            .into_iter()
            .map(|command| (command.text.trim(), command.dir))
            .filter(|(text, _)| !text.starts_with("cd "))
            .collect(),
    )
}

/// A command after a certain `cd` runs in the new directory (issue #7304).
#[test]
fn a_cd_in_a_plain_list_moves_the_commands_after_it() {
    for (script, expected) in [
        ("cd app && b", vec![("b", "app")]),
        ("a && cd app && b", vec![("a", ""), ("b", "app")]),
        ("cd ./app/ && cd '../web' && b", vec![("b", "web")]),
        ("cd app && cd lib && b", vec![("b", "app/lib")]),
        ("cd app && b && cd .. && c", vec![("b", "app"), ("c", "")]),
        ("cd app 2>/dev/null && b", vec![("b", "app")]),
        // A child shell runs the quoted command.
        (
            "cd app && sh -c 'cd lib && b' && c",
            vec![("sh -c 'cd lib && b'", "app"), ("c", "app")],
        ),
    ] {
        let expected = expected
            .into_iter()
            .map(|(text, dir)| (text, dir.to_string()))
            .collect();
        assert_eq!(dirs(script), Some(expected), "{script}");
    }
}

/// A wrong directory reports a used file as unused, so any other form keeps
/// the start directory for the whole script.
#[test]
fn a_cd_in_another_form_moves_no_command() {
    for script in [
        "a && b",
        "cd $DIR && b",
        "cd /srv && b",
        "cd - && b",
        "cd -P app && b",
        "cd absent && b",
        "cd app/../web && b",
        "cd app lib && b",
        "cd app < missing && b; c",
        "cd app; b",
        "cd app && b; c",
        "cd app && b | c",
        "cd app && b || c",
        "cd app && b & c",
        "cd app && b $(c)",
        "cd app && b `c`",
        "cd app\nb",
        "cd app && b\nc",
        "(cd app && b)",
        "{ cd app && b; }",
        "! cd app && b",
        "if cd app && b; then c; fi",
        "X=1 cd app && b",
        "command cd app && b",
        "pushd app && b",
        "cd app && popd && b",
        "cd app && eval 'cd lib' && b",
        "cd app && . ./env.sh && b",
        "cd app && sudo -c 'cd lib && b'",
        "sh -c 'cd app && b'",
    ] {
        assert_eq!(dirs(script), None, "{script}");
    }
}
