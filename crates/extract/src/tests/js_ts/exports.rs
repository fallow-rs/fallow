use fallow_types::extract::ExportName;

use crate::tests::parse_ts as parse_source;

#[test]
fn function_overloads_deduplicated_to_single_export() {
    let info = parse_source(
        "export function parse(): void;\nexport function parse(input: string): void;\nexport function parse(input?: string): void {}",
    );
    assert_eq!(
        info.exports.len(),
        1,
        "Function overloads should produce exactly 1 export, got {}",
        info.exports.len()
    );
    assert_eq!(info.exports[0].name, ExportName::Named("parse".to_string()));
}

#[test]
fn line_offsets_populated_for_ts_file() {
    let info = parse_source("const a = 1;\nconst b = 2;\nconst c = 3;\n");
    assert!(
        !info.line_offsets.is_empty(),
        "Line offsets should be populated after parsing"
    );
    assert_eq!(info.line_offsets[0], 0, "First line starts at byte 0");
}

fn is_type_only_export(info: &fallow_types::extract::ModuleInfo, name: &ExportName) -> bool {
    info.exports
        .iter()
        .find(|export| &export.name == name)
        .unwrap_or_else(|| panic!("no export {name:?}"))
        .is_type_only()
}

#[test]
fn local_export_of_a_type_is_type_only() {
    let info = parse_source(
        "type Shape = { w: number };\ninterface Box { h: number }\nexport { Shape, Box as Container };",
    );
    assert!(is_type_only_export(
        &info,
        &ExportName::Named("Shape".to_string())
    ));
    assert!(is_type_only_export(
        &info,
        &ExportName::Named("Container".to_string())
    ));
}

#[test]
fn local_export_of_a_value_or_merged_name_keeps_its_value() {
    let info = parse_source(
        "interface Token { id: string }\nconst Token = {};\nclass Engine {}\nenum Mode { A }\nexport { Token, Engine, Mode };",
    );
    for name in ["Token", "Engine", "Mode"] {
        assert!(
            !is_type_only_export(&info, &ExportName::Named(name.to_string())),
            "{name} has a value meaning"
        );
    }
}

#[test]
fn local_export_of_a_default_class_name_keeps_its_value() {
    let info = parse_source(
        "interface Foo { a: number }\nexport default class Foo {}\nexport { Foo as Bar };",
    );
    assert!(!is_type_only_export(
        &info,
        &ExportName::Named("Bar".to_string())
    ));
}

#[test]
fn default_export_of_an_interface_is_type_only() {
    let info = parse_source("export default interface Options { enabled: boolean }");
    assert!(is_type_only_export(&info, &ExportName::Default));
    let class = parse_source("export default class Options {}");
    assert!(!is_type_only_export(&class, &ExportName::Default));
}

#[test]
fn ambient_value_declarations_stay_in_value_space() {
    let info = parse_source(
        "export declare function fn(): void;\n\
         export declare const constant: number;\n\
         export declare let mutable: string;\n\
         export declare var legacy: boolean;\n\
         export declare class Service {}\n\
         export declare abstract class BaseService {}\n\
         export declare enum Mode { A }\n\
         export declare const enum Flags { Read = 1 }\n\
         export declare type Alias = string;\n\
         export declare interface Shape { id: string }\n\
         export declare namespace Ns { export type Inner = number }",
    );
    for value_name in [
        "fn",
        "constant",
        "mutable",
        "legacy",
        "Service",
        "BaseService",
        "Mode",
        "Flags",
    ] {
        assert!(
            !is_type_only_export(&info, &ExportName::Named(value_name.to_string())),
            "ambient value declaration `{value_name}` must not be type-only"
        );
    }
    for type_name in ["Alias", "Shape", "Ns"] {
        assert!(
            is_type_only_export(&info, &ExportName::Named(type_name.to_string())),
            "ambient type declaration `{type_name}` must stay type-only"
        );
    }
}

/// The decorator metadata names of `source`, sorted, with `?` after a name
/// that TypeScript emits only without `strictNullChecks`.
fn metadata_names(source: &str) -> Vec<String> {
    let mut names: Vec<String> = parse_source(source)
        .semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            fallow_types::extract::SemanticFact::DecoratorMetadataReference(fact) => {
                Some(if fact.without_strict_null_checks {
                    format!("{}?", fact.local)
                } else {
                    fact.local.clone()
                })
            }
            _ => None,
        })
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn decorated_members_emit_metadata_names() {
    let source = "
        @C() export class A {
            @P() property: Property;
            @P() accessor auto: Auto;
            constructor(ctor: Ctor) {}
            @M() method(this: This, param: Param, ...rest: Rest[]): Return { return x; }
            @M() generic(...items: Array<Item>): Promise<Hidden> { return x; }
            // A parameter decorator also emits the return type of its method.
            withParam(@P() decorated: Decorated, other: Other): ParamReturn { return x; }
            @P() get getter(): Getter { return x; }
            @P() set setter(value: Setter) {}
            @P() set paired(value) {}
            get paired(): Paired { return x; }
            @P() qualified: ns.Inner;
        }
    ";
    assert_eq!(
        metadata_names(source),
        [
            "Auto",
            "Ctor",
            "Decorated",
            "Getter",
            "Item",
            "Other",
            "Paired",
            "Param",
            "ParamReturn",
            "Promise",
            "Property",
            "Rest",
            "Return",
            "Setter",
            "This",
            "ns",
        ]
    );
}

#[test]
fn undecorated_and_non_emitted_positions_emit_no_metadata_names() {
    // A generic type emits only its outer name, so `Promise<Hidden[]>`
    // emits `Promise` and never `Hidden`.
    let source = "
        export class Plain {
            constructor(ctor: Ctor) {}
            method(param: Param): Return { return x; }
            property: Property;
        }
        export class Members {
            constructor(ctor: Ctor) {}
            @M() list(): Promise<Hidden[]> { return x; }
            @M() array(items: Hidden[], fn: () => Hidden, text: string): Hidden[] { return x; }
            @M() overload(a: Hidden): void;
            @P() mixed: First | Second;
            @P() qualifiedUnion: ns.Inner | ns.Inner;
            @P() withKeyword: Hidden | string;
            @P() unknown: unknown;
        }
        const Expression = @C() class { constructor(ctor: Ctor) {} };
        declare class Ambient { @P() property: Property; }
    ";
    assert_eq!(metadata_names(source), ["Promise"]);
}

#[test]
fn unions_emit_one_shared_name() {
    let source = "
        export class A {
            @P() same: Same | Same;
            @P() never: Never | never;
            @P() nullable: Nullable | null;
            @P() optional: (Optional | undefined);
            @P() nested: (Nested | null) | Nested;
            @P() conditional: T extends U ? Branch : Branch;
            @P() qualifiedNullable: ns.Inner | null;
            @P() both: Both | null;
            @P() strictBoth: Both;
        }
    ";
    assert_eq!(
        metadata_names(source),
        [
            "Both",
            "Branch",
            "Nested?",
            "Never",
            "Nullable?",
            "Optional?",
            "Same",
            "ns?",
        ]
    );
}

#[test]
fn merged_interface_and_class_export_assigns_members_only_to_value_export() {
    for source in [
        "export interface NodeRouter { (): void }\nexport class NodeRouter { delete(): void {} }",
        "export class NodeRouter { delete(): void {} }\nexport interface NodeRouter { (): void }",
        "export interface NodeRouter { (): void }\nclass NodeRouter { delete(): void {} }\nexport { NodeRouter };",
    ] {
        let info = parse_source(source);
        let matching: Vec<_> = info
            .exports
            .iter()
            .filter(|export| export.name == ExportName::Named("NodeRouter".to_string()))
            .collect();
        assert_eq!(matching.len(), 2, "source:\n{source}");

        let type_export = matching
            .iter()
            .find(|export| export.is_type_only())
            .expect("interface export");
        let value_export = matching
            .iter()
            .find(|export| !export.is_type_only())
            .expect("class export");

        assert!(
            type_export.members().is_empty(),
            "merged interface export must not duplicate class members:\n{source}"
        );
        let value_member_names: Vec<&str> = value_export
            .members()
            .iter()
            .map(|member| member.name.as_str())
            .collect();
        assert_eq!(value_member_names, ["delete"], "source:\n{source}");
    }
}

#[test]
fn local_class_value_aliases_keep_members() {
    let source = "class Service { run(): void {} }\nexport { Service as ApiService };\nexport default Service;";
    let info = parse_source(source);
    let alias = info
        .exports
        .iter()
        .find(|export| export.name == ExportName::Named("ApiService".to_string()))
        .expect("named alias");
    let default = info
        .exports
        .iter()
        .find(|export| export.name == ExportName::Default)
        .expect("default alias");

    assert_eq!(alias.members().len(), 1);
    assert_eq!(alias.members()[0].name, "run");
    assert_eq!(default.members().len(), 1);
    assert_eq!(default.members()[0].name, "run");
}
