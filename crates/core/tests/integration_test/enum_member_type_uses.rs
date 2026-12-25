//! Types that need an enum member to compile (issue #7396). `fallow fix`
//! removes what the analysis reports, so a missed use breaks the type check of
//! the project.

use std::fs;

use fallow_config::{FallowConfig, OutputFormat};
use fallow_types::results::AnalysisResults;

fn analyze(files: &[(&str, &str)]) -> AnalysisResults {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let manifest = r#"{ "name": "type-references", "private": true, "main": "index.ts" }"#;
    for (name, source) in std::iter::once(&("package.json", manifest)).chain(files) {
        fs::write(root.join(name), source).expect("write project file");
    }
    let config = FallowConfig::default().resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        4,
        true,
        true,
        None,
    );
    crate::run(&config).expect("analysis should succeed")
}

#[test]
fn a_type_that_needs_each_enum_value_uses_each_member() {
    let results = analyze(&[
        (
            "index.ts",
            "import { Text, Level, Plain, Service, Alias, Aliased } from './enums';\n\
             import { ns } from './barrel';\n\
             export function f(x: `${Text}`): void {}\n\
             export type A = `${Alias}` | `${ns.Nested}`;\n\
             export const level: Level = 1;\n\
             export const service: Service | number = 0;\n\
             new Service().used();\n\
             console.log(Text.A, Level.Low, Plain.A, Aliased.A, ns.Nested.A);\n",
        ),
        ("barrel.ts", "export * as ns from './nested';\n"),
        ("nested.ts", "export enum Nested { A = 'a', B = 'b' }\n"),
        (
            "enums.ts",
            "export enum Text { A = 'a', B = 'b' }\n\
             export enum Level { Low, High }\n\
             export enum Plain { A, B }\n\
             export enum Aliased { A = 'a', B = 'b' }\n\
             export type Alias = Aliased;\n\
             export class Service { used() {} dead() {} }\n",
        ),
    ]);
    let members: Vec<_> = results
        .unused_enum_members
        .iter()
        .map(|finding| {
            let member = &finding.member;
            format!("{}.{}", member.parent_name, member.member_name)
        })
        .collect();
    assert_eq!(members, ["Plain.B"]);
    let methods: Vec<_> = results
        .unused_class_members
        .iter()
        .map(|finding| finding.member.member_name.as_str())
        .collect();
    assert_eq!(methods, ["dead"]);
}
