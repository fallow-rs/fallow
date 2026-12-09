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
