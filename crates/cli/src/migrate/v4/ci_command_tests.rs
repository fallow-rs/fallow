//! The edits and the notes for the commands of a CI file.

use super::{CommandMode, Note, tests::gitlab, workflow};

type Migrate = fn(&str, &mut Vec<Note>, &mut CommandMode) -> String;

#[test]
fn a_command_on_several_lines_after_an_edit_gets_a_note() {
    // Each value starts after a command that the edit makes shorter.
    for value in [
        "\"fallow fix\n      --yes\"",
        "'fallow fix\n      --yes'",
        "fallow fix\n      --yes",
        "\"éééé fallow fix\n      --yes\"",
    ] {
        let list = format!("[\"fallow --baseline-mode count\", {value}]");
        let jobs = format!("job:\n  script: {list}\n");
        let steps = format!(
            "jobs:\n  a:\n    steps: [{{ run: \"fallow --baseline-mode count\" }}, {{ run: {value} }}]\n"
        );
        let migrations: [(&str, Migrate); 2] = [(&jobs, gitlab), (&steps, workflow)];
        for (source, migrate) in migrations {
            let mut notes = Vec::new();
            let after = migrate(source, &mut notes, &mut CommandMode::default());
            let expected = source.replace(" --baseline-mode count", "");
            assert_eq!(after, expected, "{source}");
            let has_step = |(_, note): &Note| note.contains("--plan fallow-fix-plan.json");
            assert!(notes.iter().any(has_step), "{source}: {notes:?}");
        }
    }
    // The lines of a folded block do not move the edits after it.
    let block = "- run: >\n          fallow fix\n          --yes\n";
    let source = format!("jobs:\n  a:\n    steps:\n      {block}      - run: fallow check\n");
    for (source, migrate) in [
        (source.clone(), workflow as Migrate),
        (
            source
                .replace("jobs:\n  a:\n    steps:", "a:\n    script:")
                .replace("run: ", ""),
            gitlab,
        ),
    ] {
        let mut notes = Vec::new();
        let after = migrate(&source, &mut notes, &mut CommandMode::default());
        assert_eq!(after, source.replace("check", "dead-code"));
        assert!(
            notes.iter().any(|(_, note)| note.contains("folded")),
            "{notes:?}"
        );
    }
}

#[test]
fn a_step_for_an_option_keeps_the_advice_for_the_other_options() {
    let source = "jobs:\n  a:\n    steps:\n      - run: fallow fix --yes --output json\n";
    let mut notes = Vec::new();
    workflow(source, &mut notes, &mut CommandMode::default());
    assert!(
        notes[0].1.contains("--plan fallow-fix-plan.json"),
        "{notes:?}"
    );
    assert!(
        notes[0].1.contains("Use `--format` for `--output`"),
        "{notes:?}"
    );
}
