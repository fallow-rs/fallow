use std::fs;

use fallow_config::Severity;

use crate::common::create_config;

const APP: (&str, &str) = (
    "package.json",
    r#"{"name":"app","private":true,"main":"src/index.ts"}"#,
);

fn unused_members(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("create tempdir");
    for (relative, contents) in files {
        let path = dir.path().join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&path, contents).expect("write fixture file");
    }

    let mut config = create_config(dir.path().to_path_buf());
    config.rules.unused_protected_class_members = Severity::Error;
    let results = crate::run(&config).expect("run analysis");

    let mut names: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|finding| format!("{}.{}", finding.member.parent_name, finding.member.member_name))
        .chain(results.unused_protected_class_members.iter().map(|finding| {
            format!("{}.{}", finding.member.parent_name, finding.member.member_name)
        }))
        .collect();
    names.sort();
    names
}

#[test]
fn implementations_of_abstract_members_are_credited() {
    let unused = unused_members(&[
        APP,
        (
            "src/base.ts",
            r"
export abstract class Task {
  abstract label: string;
  abstract get size(): number;
  abstract perform(): void;
  protected abstract step(): void;
  shared(): void {}
}

export abstract class Middle extends Task {
  protected step(): void {}
}

abstract class Hidden {
  abstract hidden(): void;
}

export class OverHidden extends Hidden {
  hidden(): void {}
  dead(): void {}
}

export class Plain {
  label = 'p';
  perform(): void {}
}
",
        ),
        (
            "src/impl.ts",
            r"
import { Middle, Task } from './base';

export class Email extends Task {
  label = 'email';
  get size(): number {
    return 1;
  }
  perform(): void {}
  protected step(): void {}
  shared(): void {}
  dead(): void {}
}

export class Deep extends Middle {
  label = 'deep';
  get size(): number {
    return 2;
  }
  perform(): void {}
  dead(): void {}
}
",
        ),
        (
            "src/index.ts",
            r"
import { OverHidden, Plain } from './base';
import { Deep, Email } from './impl';

console.log(new Deep(), new Email(), new OverHidden(), new Plain());
",
        ),
    ]);

    assert_eq!(
        unused,
        vec![
            "Deep.dead",
            "Email.dead",
            "Email.shared",
            "OverHidden.dead",
            "Plain.label",
            "Plain.perform",
            "Task.shared",
        ]
    );
}
