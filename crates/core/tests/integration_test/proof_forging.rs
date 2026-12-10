//! Proof type forging (`noProofForging`) and the prover forms of
//! `noExportedProvers` that need a declarator or a default export fact.

use crate::policy_violations::{analyze_gdp_project, matched_by_file};

const STRICT_TSCONFIG: (&str, &str) = ("tsconfig.json", r#"{"compilerOptions":{"strict":true}}"#);

fn pair(file: &str, matched: &str) -> (String, String) {
    (file.to_owned(), matched.to_owned())
}

fn gdp_rule() -> serde_json::Value {
    serde_json::json!([{"id":"trusted-producers","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"]}])
}

const ADMIN_PROOF: (&str, &str) = (
    "src/proofs/admin.ts",
    "import { defineProof, type Proof } from '@gdp-ts/core';\n\
     const UserIsAdmin = defineProof('UserIsAdmin');\n\
     export interface UserIsAdmin<U> extends Proof<'UserIsAdmin', [U]> {}\n\
     export function userIsAdmin<U>(user: U): UserIsAdmin<U> | null {\n\
       return user ? (UserIsAdmin.prove(user) as UserIsAdmin<U>) : null;\n\
     }\n",
);

#[test]
fn gdp_producer_reports_proof_forging_through_type_imports_and_barrels() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            ADMIN_PROOF,
            (
                "src/proofs/index.ts",
                "export type { UserIsAdmin } from './admin';\n",
            ),
            (
                "src/forge.ts",
                "import type { UserIsAdmin } from './proofs';\n\
                 import type * as P from './proofs/admin';\n\
                 import type { Named } from '@gdp-ts/core';\n\
                 export const a = {} as UserIsAdmin<1>;\n\
                 export const b = null as unknown as P.UserIsAdmin<1>;\n\
                 export const c = <UserIsAdmin<2>>{};\n\
                 export let d!: UserIsAdmin<3>;\n\
                 declare const e: Array<UserIsAdmin<4>>;\n\
                 declare function f(): UserIsAdmin<5> | null;\n\
                 export const n = 'x' as unknown as Named<1, string>;\n\
                 declare module './proofs/admin' {\n\
                   interface UserIsAdmin<U> { extra: U }\n\
                 }\n\
                 // fallow-ignore-next-line policy-violation proof-policy/trusted-producers\n\
                 export const suppressed = {} as UserIsAdmin<6>;\n\
                 export { e, f };\n",
            ),
            (
                "src/clean.ts",
                "import type { UserIsAdmin } from './proofs';\n\
                 type Local = { id: string };\n\
                 export const checked = {} satisfies Partial<UserIsAdmin<1>>;\n\
                 export const frozen = [1] as const;\n\
                 export const local = {} as Local;\n\
                 export const handler = ((user: UserIsAdmin<1>) => user) as (user: UserIsAdmin<1>) => unknown;\n\
                 export function use(proof: UserIsAdmin<1>): UserIsAdmin<1> { return proof; }\n",
            ),
            (
                "src/index.ts",
                "export * from './forge';\nexport * from './clean';\nexport { userIsAdmin } from './proofs/admin';\n",
            ),
        ],
        gdp_rule(),
    );
    assert_eq!(
        matched_by_file(&results),
        [
            pair(
                "src/forge.ts",
                "forged proof ./proofs/admin (declare module)"
            ),
            pair("src/forge.ts", "forged proof Named (as)"),
            pair("src/forge.ts", "forged proof P.UserIsAdmin (as)"),
            pair("src/forge.ts", "forged proof UserIsAdmin (as)"),
            pair("src/forge.ts", "forged proof UserIsAdmin (declare const)"),
            pair(
                "src/forge.ts",
                "forged proof UserIsAdmin (declare function)"
            ),
            pair(
                "src/forge.ts",
                "forged proof UserIsAdmin (definite assignment)"
            ),
            pair("src/forge.ts", "forged proof UserIsAdmin (type assertion)"),
        ]
    );
    let line_of_a = results
        .policy_violations
        .iter()
        .find(|finding| finding.violation.matched == "forged proof UserIsAdmin (as)")
        .map(|finding| finding.violation.line);
    assert_eq!(line_of_a, Some(4));
}

#[test]
fn gdp_producer_keeps_proof_forging_quiet_when_disabled() {
    let rule = serde_json::json!([{"id":"trusted-producers","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"],"noProofForging":false}]);
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            ADMIN_PROOF,
            (
                "src/index.ts",
                "import type { UserIsAdmin } from './proofs/admin';\nexport const a = {} as UserIsAdmin<1>;\n",
            ),
        ],
        rule,
    );
    assert!(
        matched_by_file(&results).is_empty(),
        "{:?}",
        matched_by_file(&results)
    );
}

#[test]
fn proof_producer_reports_forged_brands_and_listed_proof_types_when_enabled() {
    let files = [
        STRICT_TSCONFIG,
        (
            "src/brands/user.ts",
            "import { Brand } from 'effect';\n\
             export type UserId = string & Brand.Brand<'UserId'>;\n\
             const UserId = Brand.nominal<UserId>();\n\
             export const toUserId = (id: string): UserId => UserId(id);\n",
        ),
        (
            "src/index.ts",
            "import type { Brand } from 'effect';\n\
             import type { UserId } from './brands/user';\n\
             export const user = 'u' as UserId;\n\
             export const raw = 'r' as string & Brand.Brand<'Raw'>;\n",
        ),
    ];
    let rule = |extra: serde_json::Value| {
        let mut rule = serde_json::json!({
            "id":"brands",
            "kind":"proof-producer",
            "factories":[{"package":"effect","export":"Brand.nominal"}],
            "allowedFiles":["src/brands/**"]
        });
        for (key, value) in extra.as_object().unwrap() {
            rule[key] = value.clone();
        }
        serde_json::json!([rule])
    };
    assert!(matched_by_file(&analyze_gdp_project(&files, rule(serde_json::json!({})))).is_empty());
    assert_eq!(
        matched_by_file(&analyze_gdp_project(
            &files,
            rule(serde_json::json!({"noProofForging": true}))
        )),
        [pair("src/index.ts", "forged proof UserId (as)")]
    );
    assert_eq!(
        matched_by_file(&analyze_gdp_project(
            &files,
            rule(serde_json::json!({
                "noProofForging": true,
                "proofTypes": [{"package":"effect","export":"Brand.Brand"}]
            }))
        )),
        [
            pair("src/index.ts", "forged proof Brand.Brand (as)"),
            pair("src/index.ts", "forged proof UserId (as)"),
        ]
    );
}

#[test]
fn gdp_producer_reports_default_export_provers_and_their_re_exports() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "src/proofs/forged.ts",
                "import { defineProof } from '@gdp-ts/core';\nexport default defineProof('Forged');\n",
            ),
            (
                "src/index.ts",
                "export { default as Forged } from './proofs/forged';\n",
            ),
        ],
        gdp_rule(),
    );
    assert_eq!(
        matched_by_file(&results),
        [
            pair("src/index.ts", "re-exported prover Forged"),
            pair("src/proofs/forged.ts", "exported prover default"),
        ]
    );
}

#[test]
fn proof_producer_reports_provers_of_a_factory_in_the_same_file() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "src/brands/mint.ts",
                "export function mint(tag: string) { return { tag }; }\n\
                 export const Admin = mint('Admin');\n",
            ),
            ("src/index.ts", "export { Admin } from './brands/mint';\n"),
        ],
        serde_json::json!([{
            "id":"brands",
            "kind":"proof-producer",
            "factories":[{"module":"src/brands/mint.ts","export":"mint"}],
            "allowedFiles":["src/brands/**"],
            "noExportedProvers":true
        }]),
    );
    assert_eq!(
        matched_by_file(&results),
        [
            pair("src/brands/mint.ts", "exported prover Admin"),
            pair("src/index.ts", "re-exported prover Admin"),
        ]
    );
}

#[test]
fn gdp_producer_does_not_treat_a_let_binding_as_a_prover() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "src/proofs/loose.ts",
                "import { defineProof } from '@gdp-ts/core';\n\
                 let Loose = defineProof('Loose');\n\
                 Loose = { prove: () => null } as unknown as typeof Loose;\n\
                 export { Loose };\n",
            ),
            ("src/index.ts", "export { Loose } from './proofs/loose';\n"),
        ],
        gdp_rule(),
    );
    assert!(
        matched_by_file(&results).is_empty(),
        "{:?}",
        matched_by_file(&results)
    );
}

const BRAND_PROOF: (&str, &str) = (
    "src/proofs/brand.ts",
    "export interface Brand { readonly __brand: 'Brand' }\n\
     export function check(value: unknown): Brand | null {\n\
       return value ? (value as Brand) : null;\n\
     }\n",
);

fn brand_rule() -> serde_json::Value {
    serde_json::json!([{"id":"brands","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"]}])
}

fn brand_project(extra: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut files = vec![
        STRICT_TSCONFIG,
        BRAND_PROOF,
        ("src/index.ts", "export { check } from './proofs/brand';\n"),
    ];
    files.extend_from_slice(extra);
    matched_by_file(&analyze_gdp_project(&files, brand_rule()))
}

#[test]
fn gdp_producer_does_not_treat_a_call_on_a_factory_result_as_a_prover() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "src/proofs/checked.ts",
                "import { defineProof } from '@gdp-ts/core';\n\
                 export default defineProof('Checked').prove(42);\n",
            ),
            (
                "src/proofs/value.ts",
                "import { defineProof } from '@gdp-ts/core';\n\
                 export const checked = defineProof('Value').prove(42);\n",
            ),
            (
                "src/index.ts",
                "export { checked } from './proofs/value';\n\
                 export { default as fromDefault } from './proofs/checked';\n",
            ),
        ],
        gdp_rule(),
    );
    assert!(
        matched_by_file(&results).is_empty(),
        "{:?}",
        matched_by_file(&results)
    );
}

#[test]
fn proof_forging_ignores_names_that_shadow_the_imported_proof_type() {
    assert_eq!(
        brand_project(&[(
            "src/use.ts",
            "import type { Brand } from './proofs/brand';\n\
             export function generic<Brand>(item: unknown) { return item as Brand; }\n\
             export function alias(item: unknown) { type Brand = { id: string }; return item as Brand; }\n\
             export function shape(item: unknown) { interface Brand { id: string } return item as Brand; }\n\
             export class Box<Brand> { read(item: unknown) { return item as Brand; } }\n\
             export const real = {} as Brand;\n",
        )]),
        [pair("src/use.ts", "forged proof Brand (as)")]
    );
}

#[test]
fn proof_forging_reports_only_type_positions_that_make_a_proof_value() {
    assert_eq!(
        brand_project(&[(
            "src/use.ts",
            "import type { Brand } from './proofs/brand';\n\
             type Sink<T> = (value: T) => void;\n\
             export const key = '__brand' as keyof Brand;\n\
             export const field = 'Brand' as Brand['__brand'];\n\
             export const sink = (() => {}) as Sink<Brand>;\n\
             export const conditional = 1 as Brand extends object ? 1 : 2;\n\
             export const mapped = {} as { [K in keyof Brand]: string };\n\
             export const literal = {} as { inner: Brand };\n\
             export const query = {} as typeof field;\n\
             export const array = [] as Brand[];\n\
             export const tuple = [] as unknown as readonly [string, Brand];\n\
             export const promise = null as unknown as Promise<Brand>;\n\
             export const union = null as unknown as (Brand | null);\n",
        )]),
        [
            pair("src/use.ts", "forged proof Brand (as)"),
            pair("src/use.ts", "forged proof Brand (as)"),
            pair("src/use.ts", "forged proof Brand (as)"),
            pair("src/use.ts", "forged proof Brand (as)"),
        ]
    );
}

#[test]
fn proof_forging_follows_type_star_re_exports_and_namespace_members() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "src/types.ts",
                "export interface FromStar { readonly star: 1 }\n",
            ),
            ("src/proofs/index.ts", "export type * from '../types';\n"),
            (
                "src/proofs/vocabulary.ts",
                "export namespace Vocabulary { export interface Nested { readonly nested: 1 } }\n",
            ),
            (
                "src/index.ts",
                "import type { FromStar } from './proofs';\n\
                 import type { Vocabulary } from './proofs/vocabulary';\n\
                 export const star = {} as FromStar;\n\
                 export const nested = {} as Vocabulary.Nested;\n",
            ),
        ],
        brand_rule(),
    );
    assert_eq!(
        matched_by_file(&results),
        [
            pair("src/index.ts", "forged proof FromStar (as)"),
            pair("src/index.ts", "forged proof Vocabulary.Nested (as)"),
        ]
    );
}

#[test]
fn proof_forging_finds_listed_proof_types_of_a_workspace_package() {
    let results = analyze_gdp_project(
        &[
            (
                "package.json",
                r#"{"name":"workspace-proof-policy","type":"module","workspaces":["packages/*"],"dependencies":{"@gdp-ts/core":"*","demo-proof":"*"}}"#,
            ),
            STRICT_TSCONFIG,
            (
                "packages/demo-proof/package.json",
                r#"{"name":"demo-proof","type":"module","exports":"./src/index.ts"}"#,
            ),
            (
                "packages/demo-proof/src/index.ts",
                "export interface LibraryProof { readonly library: 1 }\n",
            ),
            (
                "src/index.ts",
                "import type { LibraryProof } from 'demo-proof';\n\
                 export const forged = {} as LibraryProof;\n",
            ),
        ],
        serde_json::json!([{
            "id":"brands",
            "kind":"gdp-proof-producer",
            "allowedFiles":["src/proofs/**"],
            "proofTypes":[{"package":"demo-proof","export":"LibraryProof"}]
        }]),
    );
    assert_eq!(
        matched_by_file(&results),
        [pair("src/index.ts", "forged proof LibraryProof (as)")]
    );
}

#[test]
fn proof_forging_resolves_a_module_augmentation_through_tsconfig_paths() {
    let results = analyze_gdp_project(
        &[
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"strict":true,"baseUrl":".","paths":{"@local/*":["./src/*"]}}}"#,
            ),
            BRAND_PROOF,
            (
                "src/augment.ts",
                "export {};\n\
                 declare module '@local/proofs/brand' {\n\
                   interface Brand { extra?: number }\n\
                 }\n",
            ),
            (
                "src/index.ts",
                "import './augment';\nexport { check } from './proofs/brand';\n",
            ),
        ],
        brand_rule(),
    );
    assert_eq!(
        matched_by_file(&results),
        [pair(
            "src/augment.ts",
            "forged proof @local/proofs/brand (declare module)"
        )]
    );
}

#[test]
fn proof_forging_follows_type_aliases_and_import_types() {
    assert_eq!(
        brand_project(&[
            (
                "src/aliases.ts",
                "import type { Brand } from './proofs/brand';\nexport type Exported = Brand;\n",
            ),
            (
                "src/use.ts",
                "import type { Brand } from './proofs/brand';\n\
                 import type { Exported } from './aliases';\n\
                 type Copy = Brand;\n\
                 type Twice = Copy | null;\n\
                 type Plain = { id: string };\n\
                 export const copy = {} as Copy;\n\
                 export const twice = {} as Twice;\n\
                 export const imported = {} as import('./proofs/brand').Brand;\n\
                 export const exported = {} as Exported;\n\
                 export const plain = {} as Plain;\n",
            ),
        ]),
        [
            pair("src/use.ts", "forged proof Copy (as)"),
            pair("src/use.ts", "forged proof Exported (as)"),
            pair("src/use.ts", "forged proof Twice (as)"),
            pair(
                "src/use.ts",
                "forged proof import('./proofs/brand').Brand (as)"
            ),
        ]
    );
}

#[test]
fn proof_forging_treats_bodyless_function_declarations_as_ambient() {
    assert_eq!(
        brand_project(&[
            (
                "src/external.d.ts",
                "import type { Brand } from './proofs/brand';\n\
                 export function get(): Brand;\n\
                 export declare function other(): Brand;\n",
            ),
            (
                "src/overload.ts",
                "import type { Brand } from './proofs/brand';\n\
                 export function make(value: string): Brand;\n\
                 export function make(value: unknown): unknown { return value; }\n\
                 export abstract class Source { abstract next(): Brand; }\n",
            ),
        ]),
        [
            pair("src/external.d.ts", "forged proof Brand (declare function)"),
            pair("src/external.d.ts", "forged proof Brand (declare function)"),
            pair("src/overload.ts", "forged proof Brand (declare function)"),
        ]
    );
}

#[test]
fn proof_forging_ignores_a_value_wrapper_name_that_a_local_type_shadows() {
    assert_eq!(
        brand_project(&[(
            "src/wrapper.ts",
            "import type { Brand } from './proofs/brand';\n\
             type Promise<T> = (value: T) => void;\n\
             export const sink = (() => {}) as Promise<Brand>;\n\
             export function local(x: unknown) { type Array<T> = keyof T; return x as Array<Brand>; }\n\
             export const real = [] as unknown as ReadonlyArray<Brand>;\n",
        )]),
        [pair("src/wrapper.ts", "forged proof Brand (as)")]
    );
}

#[test]
fn proof_forging_follows_an_import_of_another_vue_script_block() {
    assert_eq!(
        brand_project(&[
            (
                "src/Cross.vue",
                "<script lang=\"ts\">\n\
                 import type { Brand } from './proofs/brand';\n\
                 </script>\n\
                 <script setup lang=\"ts\">\n\
                 const checked = {} as Brand;\n\
                 function generic<Brand>(item: unknown) { return item as Brand; }\n\
                 </script>\n\
                 <template>{{ checked }}{{ generic }}</template>\n",
            ),
            (
                "src/main.ts",
                "import Cross from './Cross.vue';\nexport { Cross };\n",
            ),
        ]),
        [pair("src/Cross.vue", "forged proof Brand (as)")]
    );
}

#[test]
fn proof_forging_protects_the_package_types_that_an_allowed_barrel_forwards() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "package.json",
                r#"{"name":"gdp-policy-fixture","type":"module","dependencies":{"@gdp-ts/core":"*","ext-types":"*"}}"#,
            ),
            (
                "node_modules/ext-types/package.json",
                r#"{"name":"ext-types","version":"1.0.0","types":"index.d.ts"}"#,
            ),
            (
                "node_modules/ext-types/index.d.ts",
                "export interface Starred { starred: 1 }\nexport interface Named { named: 1 }\nexport interface Part { part: 1 }\n",
            ),
            (
                "src/proofs/extern.ts",
                "export type * from 'ext-types';\n\
                 export type { Named } from 'ext-types';\n\
                 export type * as External from 'ext-types';\n",
            ),
            (
                "src/index.ts",
                "import type { Starred, Named, External } from './proofs/extern';\n\
                 export const a = {} as Starred;\n\
                 export const b = {} as Named;\n\
                 export const c = {} as External.Part;\n",
            ),
        ],
        brand_rule(),
    );
    assert_eq!(
        matched_by_file(&results),
        [
            pair("src/index.ts", "forged proof External.Part (as)"),
            pair("src/index.ts", "forged proof Named (as)"),
            pair("src/index.ts", "forged proof Starred (as)"),
        ]
    );
}

#[test]
fn proof_forging_follows_a_named_namespace_re_export_of_an_allowed_barrel() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            ("src/catalog.ts", "export interface Part { part: 1 }\n"),
            (
                "src/proofs/index.ts",
                "export type * as Catalog from '../catalog';\n",
            ),
            (
                "src/index.ts",
                "import type { Catalog } from './proofs';\n\
                 export const part = {} as Catalog.Part;\n",
            ),
        ],
        brand_rule(),
    );
    assert_eq!(
        matched_by_file(&results),
        [pair("src/index.ts", "forged proof Catalog.Part (as)")]
    );
}

#[test]
fn proof_forging_alias_depth_does_not_depend_on_union_order() {
    let mut source = String::from(
        "import type { Brand } from './proofs/brand';\n\
         declare const x: unknown;\n\
         type Shared = Brand;\n\
         type Shared2 = Shared;\n\
         type L1 = Shared2;\n",
    );
    source.extend((2..=14).map(|level| format!("type L{level} = L{};\n", level - 1)));
    source.push_str(
        "type LongFirst = L14 | Shared2;\n\
         type ShortFirst = Shared2 | L14;\n\
         export const long = x as LongFirst;\n\
         export const short = x as ShortFirst;\n",
    );
    assert_eq!(
        brand_project(&[("src/deep.ts", &source)]),
        [
            pair("src/deep.ts", "forged proof LongFirst (as)"),
            pair("src/deep.ts", "forged proof ShortFirst (as)"),
        ]
    );
}

#[test]
fn proof_forging_does_not_follow_a_package_that_only_tsconfig_paths_map() {
    let rule = serde_json::json!([{
        "id":"brands",
        "kind":"gdp-proof-producer",
        "allowedFiles":["src/proofs/**"],
        "proofTypes":[{"package":"demo-proof","export":"LibraryProof"}]
    }]);
    // A test tsconfig maps the package name to an application module. The
    // production code imports that module by a relative path.
    let separate = analyze_gdp_project(
        &[
            ("package.json", r#"{"name":"example","private":true}"#),
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"strict":true,"moduleResolution":"bundler"},"include":["src"]}"#,
            ),
            (
                "tests/tsconfig.json",
                r#"{"extends":"../tsconfig.json","compilerOptions":{"paths":{"demo-proof":["../src/catalog.ts"]}},"include":["."]}"#,
            ),
            (
                "tests/setup.ts",
                "import type { LibraryProof } from 'demo-proof';\n\
                 export type Caption = LibraryProof['caption'];\n",
            ),
            (
                "src/catalog.ts",
                "export interface LibraryProof { caption: string }\n",
            ),
            (
                "src/index.ts",
                "import type { LibraryProof } from './catalog';\n\
                 export const caption = {} as LibraryProof;\n",
            ),
        ],
        rule.clone(),
    );
    assert!(
        matched_by_file(&separate).is_empty(),
        "{:?}",
        matched_by_file(&separate)
    );
    // Without a package link, a workspace package that only tsconfig `paths`
    // maps to its source is a documented limit.
    let unlinked = analyze_gdp_project(
        &[
            (
                "package.json",
                r#"{"name":"workspace-proof-policy","type":"module","workspaces":["packages/*"],"dependencies":{"@gdp-ts/core":"*","demo-proof":"*"}}"#,
            ),
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"strict":true,"moduleResolution":"bundler","paths":{"demo-proof":["./packages/demo-proof/index.ts"]}}}"#,
            ),
            (
                "packages/demo-proof/package.json",
                r#"{"name":"demo-proof","exports":"./index.ts"}"#,
            ),
            (
                "packages/demo-proof/index.ts",
                "export interface LibraryProof { readonly library: 1 }\n",
            ),
            (
                "src/index.ts",
                "import type { LibraryProof } from 'demo-proof';\n\
                 export const forged = {} as LibraryProof;\n",
            ),
        ],
        rule,
    );
    assert!(
        matched_by_file(&unlinked).is_empty(),
        "{:?}",
        matched_by_file(&unlinked)
    );
}

#[test]
fn proof_forging_reports_an_augmentation_of_the_declaring_module_of_a_listed_type() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            ("src/base.ts", "export interface Base { a: 1 }\n"),
            (
                "src/proofs/aliasbarrel.ts",
                "export type { Base as Protected } from '../base';\n",
            ),
            (
                "src/aug-base.ts",
                "export {};\ndeclare module './base' { interface Base { x?: number } }\n",
            ),
            (
                "src/index.ts",
                "import './aug-base';\nexport type { Protected } from './proofs/aliasbarrel';\n",
            ),
        ],
        serde_json::json!([{
            "id":"brands",
            "kind":"gdp-proof-producer",
            "allowedFiles":["src/trusted/**"],
            "proofTypes":[{"module":"src/proofs/aliasbarrel.ts","export":"Protected"}]
        }]),
    );
    assert_eq!(
        matched_by_file(&results),
        [pair(
            "src/aug-base.ts",
            "forged proof ./base (declare module)"
        )]
    );
}

#[test]
fn proof_forging_treats_a_const_without_initializer_as_ambient() {
    assert_eq!(
        brand_project(&[(
            "src/api.d.ts",
            "import type { Brand } from './proofs/brand';\n\
             export const implicit: Brand;\n\
             export declare const explicit: Brand;\n\
             export let loose: Brand;\n",
        )]),
        [
            pair("src/api.d.ts", "forged proof Brand (declare const)"),
            pair("src/api.d.ts", "forged proof Brand (declare const)"),
            pair("src/api.d.ts", "forged proof Brand (declare const)"),
        ]
    );
}

#[test]
fn proof_forging_protects_only_the_package_names_that_an_allowed_star_forwards() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "package.json",
                r#"{"name":"gdp-policy-fixture","type":"module","dependencies":{"@gdp-ts/core":"*","ext-types":"*"}}"#,
            ),
            (
                "node_modules/ext-types/package.json",
                r#"{"name":"ext-types","version":"1.0.0","types":"index.d.ts"}"#,
            ),
            (
                "node_modules/ext-types/index.d.ts",
                "export default interface Options { color: string }\n\
                 export interface Entry { path: string }\n\
                 export interface Visible { v: number }\n",
            ),
            (
                "src/proofs/index.ts",
                "export type * from 'ext-types';\nexport interface Entry { id: string }\n",
            ),
            (
                "src/index.ts",
                "import type Options from 'ext-types';\n\
                 import type { Entry as ExternalEntry, Visible } from 'ext-types';\n\
                 import type { Entry as BarrelEntry } from './proofs';\n\
                 export const opt = {} as Options;\n\
                 export const external = {} as ExternalEntry;\n\
                 export const barrel = {} as BarrelEntry;\n\
                 export const visible = {} as Visible;\n",
            ),
        ],
        brand_rule(),
    );
    assert_eq!(
        matched_by_file(&results),
        [
            pair("src/index.ts", "forged proof BarrelEntry (as)"),
            pair("src/index.ts", "forged proof Visible (as)"),
        ]
    );
}

#[test]
fn proof_forging_reports_a_module_augmentation_only_of_a_proof_type() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "package.json",
                r#"{"name":"gdp-policy-fixture","type":"module","dependencies":{"@gdp-ts/core":"*","plain-js":"*"}}"#,
            ),
            (
                "node_modules/plain-js/package.json",
                r#"{"name":"plain-js","main":"index.js","version":"1.0.0"}"#,
            ),
            (
                "node_modules/plain-js/index.js",
                "exports.defaultColor = 'red';\n",
            ),
            (
                "src/ui.ts",
                "export function formatCaption(s: string) { return s.trim(); }\n\
                 export interface Palette { color?: string }\n",
            ),
            (
                "src/mixed.ts",
                "export interface Brand { id: string }\nexport interface Preferences { size?: number }\n",
            ),
            (
                "src/proofs/index.ts",
                "export { formatCaption } from '../ui';\n\
                 export type { Brand } from '../mixed';\n\
                 export type * from 'plain-js';\n",
            ),
            (
                "src/plain.d.ts",
                "declare module 'plain-js' {\n  export interface Swatch { color: string }\n}\n",
            ),
            (
                "src/aug-ui.ts",
                "export {};\ndeclare module './ui' { interface Palette { theme?: string } }\n",
            ),
            (
                "src/aug-prefs.ts",
                "export {};\ndeclare module './mixed' { interface Preferences { theme?: string } }\n",
            ),
            (
                "src/aug-brand.ts",
                "export {};\ndeclare module './mixed' { interface Brand { extra?: number } }\n",
            ),
            (
                "src/aug-core.ts",
                "export {};\ndeclare module '@gdp-ts/core' { interface Proof<N, A> { extra?: N } }\n",
            ),
            (
                "src/aug-other.ts",
                "export {};\ndeclare module '@gdp-ts/core' { interface Unrelated { extra?: 1 } }\n",
            ),
            (
                "src/index.ts",
                "import './aug-ui';\nimport './aug-prefs';\nimport './aug-brand';\n\
                 import './aug-core';\nimport './aug-other';\n\
                 import type { Swatch } from './proofs';\n\
                 export { formatCaption } from './proofs';\n\
                 export const swatch = {} as Swatch;\n",
            ),
        ],
        brand_rule(),
    );
    assert_eq!(
        matched_by_file(&results),
        [
            pair("src/aug-brand.ts", "forged proof ./mixed (declare module)"),
            pair(
                "src/aug-core.ts",
                "forged proof @gdp-ts/core (declare module)"
            ),
            pair("src/index.ts", "forged proof Swatch (as)"),
        ]
    );
}

#[test]
fn proof_forging_treats_a_wrapper_name_of_any_script_block_as_shadowed() {
    assert_eq!(
        brand_project(&[
            (
                "src/Wrapper.vue",
                "<script lang=\"ts\">\n\
                 import type { Brand } from './proofs/brand';\n\
                 type Promise<T> = (value: T) => void;\n\
                 </script>\n\
                 <script setup lang=\"ts\">\n\
                 const sink = (() => {}) as Promise<Brand>;\n\
                 type Wrapped = Promise<Brand> | null;\n\
                 const viaAlias = null as unknown as Wrapped;\n\
                 </script>\n\
                 <template>{{ sink }}{{ viaAlias }}</template>\n",
            ),
            (
                "src/Reverse.vue",
                "<script lang=\"ts\">\n\
                 import type { Brand } from './proofs/brand';\n\
                 export const sink = (() => {}) as Array<Brand>;\n\
                 </script>\n\
                 <script setup lang=\"ts\">\n\
                 type Array<T> = (value: T) => void;\n\
                 const local: Array<string> = () => {};\n\
                 </script>\n\
                 <template>{{ local }}</template>\n",
            ),
            (
                "src/Global.vue",
                "<script lang=\"ts\">\n\
                 import type { Brand } from './proofs/brand';\n\
                 </script>\n\
                 <script setup lang=\"ts\">\n\
                 const real = null as unknown as Promise<Brand>;\n\
                 </script>\n\
                 <template>{{ real }}</template>\n",
            ),
            (
                "src/Wrap.svelte",
                "<script context=\"module\" lang=\"ts\">\n\
                 import type { Brand } from './proofs/brand';\n\
                 type Readonly<T> = (value: T) => void;\n\
                 </script>\n\
                 <script lang=\"ts\">\n\
                 const sink = (() => {}) as Readonly<Brand>;\n\
                 </script>\n\
                 <p>{sink}</p>\n",
            ),
            (
                "src/main.ts",
                "import Wrapper from './Wrapper.vue';\n\
                 import Reverse from './Reverse.vue';\n\
                 import Global from './Global.vue';\n\
                 import Wrap from './Wrap.svelte';\n\
                 export { Wrapper, Reverse, Global, Wrap };\n",
            ),
        ]),
        [pair("src/Global.vue", "forged proof Brand (as)")]
    );
}

#[test]
fn proof_forging_follows_a_named_forward_of_a_namespace_re_export() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            ("src/catalog.ts", "export interface Part { part: 1 }\n"),
            ("src/local.ts", "export interface Item { item: 1 }\n"),
            (
                "src/middle.ts",
                "export type * as Catalog from './catalog';\n",
            ),
            (
                "src/proofs/index.ts",
                "import type * as Local from '../local';\n\
                 export type { Catalog } from '../middle';\n\
                 export type { Local };\n",
            ),
            (
                "src/index.ts",
                "import type { Catalog, Local } from './proofs';\n\
                 export const part = {} as Catalog.Part;\n\
                 export const item = {} as Local.Item;\n",
            ),
        ],
        brand_rule(),
    );
    assert_eq!(
        matched_by_file(&results),
        [
            pair("src/index.ts", "forged proof Catalog.Part (as)"),
            pair("src/index.ts", "forged proof Local.Item (as)"),
        ]
    );
}

#[test]
fn proof_forging_treats_variables_in_a_declared_namespace_as_ambient() {
    assert_eq!(
        brand_project(&[(
            "src/vars.ts",
            "import type { Brand } from './proofs/brand';\n\
             export declare namespace API {\n\
               const implicitConst: Brand;\n\
               let implicitLet: Brand;\n\
               var implicitVar: Brand;\n\
               namespace Deep { let deep: Brand }\n\
             }\n\
             declare namespace Hidden { let hidden: Brand }\n\
             export namespace Runtime { export let notAmbient: Brand; }\n\
             let assignedLater: Brand;\n\
             const initialized: Brand | null = null;\n\
             export { assignedLater, initialized };\n",
        )]),
        [
            pair("src/vars.ts", "forged proof Brand (declare const)"),
            pair("src/vars.ts", "forged proof Brand (declare const)"),
            pair("src/vars.ts", "forged proof Brand (declare const)"),
            pair("src/vars.ts", "forged proof Brand (declare const)"),
            pair("src/vars.ts", "forged proof Brand (declare const)"),
        ]
    );
}

#[test]
fn proof_forging_ignores_a_namespace_forward_that_the_barrel_shadows() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "src/catalog.ts",
                "export interface Options { label: string }\n",
            ),
            ("src/middle.ts", "export * as Internal from './catalog';\n"),
            (
                "src/bridge.ts",
                "export { Internal as Catalog } from './middle';\n",
            ),
            (
                "src/proofs/index.ts",
                "export * from '../bridge';\n\
                 export interface Catalog { icon: string }\n",
            ),
            (
                "src/index.ts",
                "import type { Options } from './catalog';\n\
                 import type { Catalog } from './proofs';\n\
                 export const options = {} as Options;\n\
                 export const proof = {} as Catalog;\n",
            ),
        ],
        brand_rule(),
    );
    assert_eq!(
        matched_by_file(&results),
        [pair("src/index.ts", "forged proof Catalog (as)")]
    );
}

#[test]
fn proof_forging_ignores_a_default_namespace_behind_a_plain_star() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "src/catalog.ts",
                "export interface Options { label: string }\n",
            ),
            (
                "src/middle.ts",
                "export * as default from './catalog';\n\
                 export interface Brand { id: number }\n",
            ),
            ("src/proofs/index.ts", "export * from '../middle';\n"),
            (
                "src/index.ts",
                "import type { Options } from './catalog';\n\
                 import type { Brand } from './proofs';\n\
                 export const options = {} as Options;\n\
                 export const proof = {} as Brand;\n",
            ),
        ],
        brand_rule(),
    );
    assert_eq!(
        matched_by_file(&results),
        [pair("src/index.ts", "forged proof Brand (as)")]
    );
}

#[test]
fn proof_forging_resolves_a_name_in_a_merged_namespace_first() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "src/proofs/index.ts",
                "export interface Brand { id: number }\n",
            ),
            (
                "src/index.ts",
                "import type { Brand } from './proofs';\n\
                 export declare namespace API {\n\
                   interface Brand { title: string }\n\
                   let sameBlock: Brand;\n\
                 }\n\
                 export declare namespace API {\n\
                   let laterBlock: Brand;\n\
                   namespace Nested { var nested: Brand; }\n\
                 }\n\
                 export declare namespace Public {\n\
                   let shouldReport: Brand;\n\
                 }\n",
            ),
        ],
        brand_rule(),
    );
    let lines: Vec<(String, u32)> = results
        .policy_violations
        .iter()
        .map(|finding| (finding.violation.matched.clone(), finding.violation.line))
        .collect();
    assert_eq!(
        lines,
        [("forged proof Brand (declare const)".to_owned(), 11)]
    );
}

#[test]
fn proof_forging_ignores_a_wrapper_name_that_a_merged_namespace_declares() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "src/proofs/index.ts",
                "export interface Brand { id: number }\n",
            ),
            (
                "src/index.ts",
                "import type { Brand } from './proofs';\n\
                 export declare namespace API {\n\
                   type Promise<T> = (value: T) => void;\n\
                 }\n\
                 export declare namespace API {\n\
                   let callback: Promise<Brand>;\n\
                 }\n\
                 export declare namespace Control {\n\
                   let genuine: Promise<Brand>;\n\
                 }\n",
            ),
        ],
        brand_rule(),
    );
    let lines: Vec<(String, u32)> = results
        .policy_violations
        .iter()
        .map(|finding| (finding.violation.matched.clone(), finding.violation.line))
        .collect();
    // The `Promise` of `API` is a callback type that the namespace declares.
    // Only the global `Promise` in `Control` makes a proof value.
    assert_eq!(
        lines,
        [("forged proof Brand (declare const)".to_owned(), 9)]
    );
}

#[test]
fn proof_forging_keeps_same_named_component_aliases_apart() {
    let ordinary = (
        "src/ordinary.ts",
        "export interface Entry { title: string }\n",
    );
    assert_eq!(
        brand_project(&[
            ordinary,
            (
                "src/Alias.vue",
                "<script lang=\"ts\">\n\
                 import type { Brand } from './proofs/brand';\n\
                 type Row = Brand;\n\
                 export const read = (input: unknown) => input as Row;\n\
                 </script>\n\
                 <script setup lang=\"ts\">\n\
                 import type { Entry } from './ordinary';\n\
                 type Row = Entry;\n\
                 const caption = {} as Row;\n\
                 const title: string = caption.title;\n\
                 </script>\n\
                 <template>{{ title }}</template>\n",
            ),
            (
                "src/Alias.svelte",
                "<script module lang=\"ts\">\n\
                 import type { Brand } from './proofs/brand';\n\
                 type Row = Brand;\n\
                 export const read = (input: unknown) => input as Row;\n\
                 </script>\n\
                 <script lang=\"ts\">\n\
                 import type { Entry } from './ordinary';\n\
                 type Row = Entry;\n\
                 const caption = {} as Row;\n\
                 const title: string = caption.title;\n\
                 </script>\n\
                 <p>{title}</p>\n",
            ),
            (
                "src/Shadow.vue",
                "<script lang=\"ts\">\n\
                 import type { Brand } from './proofs/brand';\n\
                 export const real = {} as Brand;\n\
                 </script>\n\
                 <script setup lang=\"ts\">\n\
                 interface Brand { title: string }\n\
                 const local = {} as Brand;\n\
                 </script>\n\
                 <template>{{ local.title }}</template>\n",
            ),
            (
                "src/Visible.vue",
                "<script lang=\"ts\">\n\
                 import type { Brand } from './proofs/brand';\n\
                 type Copy = Brand;\n\
                 </script>\n\
                 <script setup lang=\"ts\">\n\
                 const seen = {} as Copy;\n\
                 </script>\n\
                 <template>{{ seen }}</template>\n",
            ),
            (
                "src/main.ts",
                "import Alias from './Alias.vue';\n\
                 import AliasSvelte from './Alias.svelte';\n\
                 import Shadow from './Shadow.vue';\n\
                 import Visible from './Visible.vue';\n\
                 export { Alias, AliasSvelte, Shadow, Visible };\n",
            ),
        ]),
        [pair("src/Visible.vue", "forged proof Copy (as)")]
    );
}
