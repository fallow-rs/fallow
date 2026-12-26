//! Integration tests for `creditMergedNamespaces` (issue #7196).

use std::fs;
use std::path::Path;

use fallow_config::{FallowConfig, OutputFormat};
use fallow_core::results::AnalysisResults;

fn run_project(root: &Path, credit_merged_namespaces: bool) -> AnalysisResults {
    let config: FallowConfig = serde_json::from_value(serde_json::json!({
        "creditMergedNamespaces": credit_merged_namespaces
    }))
    .expect("parse fallow config");
    let resolved = config.resolve(root.to_path_buf(), OutputFormat::Json, 1, true, true, None);
    crate::run(&resolved).expect("analysis should succeed")
}

fn unused_export_names(results: &AnalysisResults) -> Vec<(&str, &str)> {
    let mut names: Vec<(&str, &str)> = results
        .unused_exports
        .iter()
        .map(|f| {
            let file = f
                .export
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            (file, f.export.export_name.as_str())
        })
        .collect();
    names.sort_unstable();
    names
}

fn unused_type_names(results: &AnalysisResults) -> Vec<(&str, &str)> {
    let mut names: Vec<(&str, &str)> = results
        .unused_types
        .iter()
        .map(|f| {
            let file = f
                .export
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            (file, f.export.export_name.as_str())
        })
        .collect();
    names.sort_unstable();
    names
}

const GREET_SOURCE: &str = r"export declare namespace greet {
  interface Options {
    name: string;
  }
}
export const greet = ({ name }: greet.Options) => `Hello ${name}`;

export function fnMerged(cfg: fnMerged.Config) {
  return cfg.verbose;
}
export declare namespace fnMerged {
  interface Config {
    verbose: boolean;
  }
}

export declare namespace ClassMerged {
  interface Init {
    id: number;
  }
}
export class ClassMerged {
  constructor(public init: ClassMerged.Init) {}
}

export declare namespace EnumMerged {
  type Label = string;
}
export enum EnumMerged {
  One = 1,
}

export declare namespace deadPair {
  interface Unused {
    x: number;
  }
}
export const deadPair = 42;

export declare namespace OrphanNamespace {
  interface Alone {
    a: string;
  }
}

export type SameNameAlias = { x: number };
export const SameNameAlias = { x: 1 };

export interface SameNameInterface {
  y: number;
}
export const SameNameInterface = { y: 2 };

export declare namespace TypeOnlyConsumed {
  interface Detail {
    flag: boolean;
  }
}
export const TypeOnlyConsumed = { flag: true };
";

const BARREL_TARGET_SOURCE: &str = r"export declare namespace starGreet {
  interface Opts {
    who: string;
  }
}
export const starGreet = ({ who }: starGreet.Opts) => who;

export declare namespace namedGreet {
  interface Opts {
    who: string;
  }
}
export const namedGreet = ({ who }: namedGreet.Opts) => who;
";

const INDEX_SOURCE: &str = r"import {
  greet,
  fnMerged,
  ClassMerged,
  EnumMerged,
  SameNameAlias,
  SameNameInterface,
} from './greet';
import type { TypeOnlyConsumed } from './greet';
import { starGreet, namedGreet } from './barrel';

export type Exposed = TypeOnlyConsumed.Detail;
console.log(
  greet({ name: 'Ada' }),
  fnMerged({ verbose: true }),
  new ClassMerged({ id: 1 }),
  EnumMerged.One,
  SameNameAlias.x,
  SameNameInterface.y,
  starGreet({ who: 'world' }),
  namedGreet({ who: 'world' }),
);
";

fn write_fixture(root: &Path) {
    fs::create_dir_all(root.join("src")).expect("create src");
    fs::write(
        root.join("package.json"),
        r#"{"name":"merged-ns-test","type":"module","main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    fs::write(root.join("src/greet.ts"), GREET_SOURCE).expect("write src/greet.ts");
    fs::write(root.join("src/barrel_target.ts"), BARREL_TARGET_SOURCE)
        .expect("write src/barrel_target.ts");
    fs::write(
        root.join("src/barrel.ts"),
        "export * from './barrel_target';\nexport { namedGreet } from './barrel_target';\n",
    )
    .expect("write src/barrel.ts");
    fs::write(root.join("src/index.ts"), INDEX_SOURCE).expect("write src/index.ts");
}

#[test]
fn merged_namespace_stays_reported_by_default() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_fixture(dir.path());

    let results = run_project(dir.path(), false);
    let types = unused_type_names(&results);
    let values = unused_export_names(&results);

    for name in [
        ("greet.ts", "greet"),
        ("greet.ts", "fnMerged"),
        ("greet.ts", "ClassMerged"),
        ("greet.ts", "EnumMerged"),
        ("greet.ts", "deadPair"),
        ("greet.ts", "OrphanNamespace"),
        ("greet.ts", "SameNameAlias"),
        ("greet.ts", "SameNameInterface"),
        ("barrel_target.ts", "starGreet"),
        ("barrel_target.ts", "namedGreet"),
    ] {
        assert!(
            types.contains(&name),
            "default mode must report {name:?} as unused-type, got: {types:?}"
        );
    }
    assert!(
        !types.contains(&("greet.ts", "TypeOnlyConsumed")),
        "type-only import must credit TypeOnlyConsumed namespace, got: {types:?}"
    );
    assert_eq!(
        values,
        vec![("greet.ts", "TypeOnlyConsumed"), ("greet.ts", "deadPair")],
        "only deadPair and TypeOnlyConsumed value halves should report as unused-export"
    );
}

#[test]
fn credit_merged_namespaces_credits_used_value_pairs_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_fixture(dir.path());

    let results = run_project(dir.path(), true);
    let types = unused_type_names(&results);
    let values = unused_export_names(&results);

    assert_eq!(
        types,
        vec![
            ("greet.ts", "OrphanNamespace"),
            ("greet.ts", "SameNameAlias"),
            ("greet.ts", "SameNameInterface"),
            ("greet.ts", "deadPair"),
        ],
        "used merged namespaces should be credited while dead pairs, orphans, and non-namespace types remain reported"
    );
    assert_eq!(
        values,
        vec![("greet.ts", "TypeOnlyConsumed"), ("greet.ts", "deadPair")],
        "unused value halves must stay reported"
    );
}
