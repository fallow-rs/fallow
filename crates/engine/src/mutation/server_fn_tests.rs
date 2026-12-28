//! Cross-file TanStack Start server-function builder preservation (#7854).

use super::*;

fn plan_files(files: &[(&str, &str)], target: &str, operators: Vec<Operator>) -> MutationPlan {
    let dir = tempfile::tempdir().expect("temp dir");
    let package_json = r#"{"name":"start-fixture","private":true,"type":"module","dependencies":{"@tanstack/react-start":"^1.0.0","zod":"^3.0.0"},"devDependencies":{"vitest":"^4.1.0"}}"#;
    for (path, text) in std::iter::once(("package.json", package_json)).chain(files.iter().copied())
    {
        let dest = dir.path().join(path);
        std::fs::create_dir_all(dest.parent().expect("parent")).expect("create dir");
        std::fs::write(dest, text).expect("write");
    }
    let root = dunce::canonicalize(dir.path()).expect("root");
    let mut request = MutationPlanRequest::new(MutationScope::Paths(vec![PathBuf::from(target)]));
    request.operators = Some(operators);
    plans(&root, None, &[request]).remove(0)
}

fn originals(plan: &MutationPlan, operator: Operator) -> Vec<String> {
    plan.mutants
        .iter()
        .filter(|entry| entry.mutant.operator == operator)
        .map(|entry| entry.mutant.original.clone())
        .collect()
}

#[test]
fn imported_chained_builder_preserves_chain_and_mutates_schema() {
    let chain = r#"base({ method: "POST" }).validator(schema).handler(({ data }) => data)"#;
    let echo = format!(
        r#"
import {{ z }} from "zod";
import {{ base }} from "./base";

const schema = z.string().trim().min(1);
export const echo = {chain};
export const after = echo().then((x) => x);
"#
    );
    let plan = plan_files(
        &[
            (
                "src/base.ts",
                r#"
import { createServerFn } from "@tanstack/react-start";
export const base = createServerFn().middleware([]);
"#,
            ),
            ("src/echo.functions.ts", echo.as_str()),
            (
                "src/echo.functions.test.ts",
                r#"
import { expect, it } from "vitest";
import { echo } from "./echo.functions";

it("echoes", () => {
  expect(echo).toBeDefined();
});
"#,
            ),
        ],
        "src/echo.functions.ts",
        vec![Operator::RemovedChainLink, Operator::CallExpression],
    );

    assert_eq!(
        originals(&plan, Operator::RemovedChainLink),
        vec![".trim()", ".min(1)", ".then((x) => x)"]
    );
    assert!(
        plan.mutants
            .iter()
            .any(|m| m.mutant.operator == Operator::CallExpression && m.mutant.original == "echo()")
    );
    assert!(
        !plan.mutants.iter().any(|m| {
            m.mutant.operator == Operator::CallExpression
                && (m.mutant.original.starts_with("base(")
                    || m.mutant.original.contains(".validator(")
                    || m.mutant.original.contains(".handler("))
        }),
        "builder chain calls must not get call-expression switches"
    );
    let file = plan
        .files
        .iter()
        .find(|f| f.path == "src/echo.functions.ts")
        .expect("planned file");
    assert!(
        file.instrumented_code.contains(chain),
        "chain must stay static in instrumented output:\n{}",
        file.instrumented_code
    );
}

#[test]
fn reexported_start_factories_and_multi_hop_builders_stay_static() {
    let plan = plan_files(
        &[
            (
                "src/reexport-pkg.ts",
                r#"
export { createServerFn } from "@tanstack/react-start";
export { createServerFn as makeServerFn } from "@tanstack/react-start";
"#,
            ),
            (
                "src/star-pkg.ts",
                r#"export * from "@tanstack/react-start";"#,
            ),
            (
                "src/ns-pkg.ts",
                r#"export * as startNs from "@tanstack/react-start";"#,
            ),
            (
                "src/default-base.ts",
                r#"
import { createServerFn } from "@tanstack/react-start";
export default createServerFn().middleware([]);
"#,
            ),
            (
                "src/foo.ts",
                r#"
import { createServerFn } from "@tanstack/react-start";
import { z } from "zod";
export const createFooServerFn = createServerFn().middleware([]);
export const helper = z.string().trim();
export const finished = createFooServerFn().handler(() => "done");
"#,
            ),
            (
                "src/bar.ts",
                r#"
import { createFooServerFn } from "./foo";
export const createBarServerFn = createFooServerFn().middleware([]);
"#,
            ),
            (
                "src/reexport-index.ts",
                r#"export { createFooServerFn as aliasedFoo } from "./foo";"#,
            ),
            (
                "src/nested-c.ts",
                r#"
import { createServerFn } from "@tanstack/react-start";
export const nestedFactory = createServerFn({ method: "GET" }).middleware([]);
"#,
            ),
            ("src/nested-b.ts", r#"export * from "./nested-c";"#),
            ("src/nested-a.ts", r#"export * from "./nested-b";"#),
            (
                "src/fake.ts",
                r"
export function createFakeFn() {
  return { handler: (cb: () => void) => cb };
}
",
            ),
            (
                "src/functions.ts",
                r#"
import { createServerFn, makeServerFn } from "./reexport-pkg";
import { createServerFn as starServerFn } from "./star-pkg";
import { startNs } from "./ns-pkg";
import defaultBase from "./default-base";
import * as fooMod from "./foo";
import { finished } from "./foo";
import { createBarServerFn } from "./bar";
import { aliasedFoo } from "./reexport-index";
import { nestedFactory } from "./nested-a";
import { createFakeFn } from "./fake";

export const a = createServerFn().validator(s).handler(h);
export const b = makeServerFn().handler(h);
export const c = starServerFn().handler(h);
export const d = startNs.createServerFn().handler(h);
export const e = defaultBase({ method: "POST" }).handler(h);
export const f = fooMod.createFooServerFn().handler(h);
export const g = createBarServerFn({ method: "POST" }).handler(h);
const localFnFactory = createBarServerFn.middleware([]);
export const localFn = localFnFactory().middleware([]).handler(h);
export const reexported = aliasedFoo().handler(h);
export const nested = nestedFactory().handler(h);

export const fake = createFakeFn().handler(h);
export const q = fooMod.helper.trim().min(1);
export const afterFinished = finished().then(h);
"#,
            ),
        ],
        "src/functions.ts",
        vec![Operator::RemovedChainLink],
    );

    assert_eq!(
        originals(&plan, Operator::RemovedChainLink),
        vec![".handler(h)", ".min(1)", ".then(h)"]
    );
}

#[test]
fn shadowed_reexports_and_type_only_imports_stay_mutable() {
    let plan = plan_files(
        &[
            (
                "src/foo.ts",
                r#"
import { createServerFn } from "@tanstack/react-start";
export const createFooServerFn = createServerFn().middleware([]);
export default createServerFn().middleware([]);
"#,
            ),
            (
                "src/shadow.ts",
                r#"
export * from "./foo";
export function createFooServerFn() {
  return { handler: (cb: () => void) => cb };
}
"#,
            ),
            (
                "src/type-reexport.ts",
                r#"export type { createFooServerFn } from "./foo";"#,
            ),
            (
                "src/consumer.ts",
                r#"
import { createFooServerFn } from "./shadow";
import shadowedDefault from "./shadow";
import { createFooServerFn as typeReexported } from "./type-reexport";

async function loadDynamically() {
  const { createFooServerFn: dynBase } = await import("./foo");
  const { createFooServerFn: reqBase } = require("./foo");
  return [dynBase, reqBase];
}

const dynBase = () => ({ handler: (cb: () => void) => cb });
const reqBase = () => ({ handler: (cb: () => void) => cb });

export const shadowed = createFooServerFn().handler(h1);
export const missingDefault = shadowedDefault().handler(h2);
export const fromTypeReexport = (typeReexported as any)().handler(h3);
export const fromDyn = dynBase().handler(h4);
export const fromReq = reqBase().handler(h5);
export const loader = loadDynamically;
"#,
            ),
        ],
        "src/consumer.ts",
        vec![Operator::RemovedChainLink],
    );

    assert_eq!(
        originals(&plan, Operator::RemovedChainLink),
        vec![
            ".handler(h1)",
            ".handler(h2)",
            ".handler(h3)",
            ".handler(h4)",
            ".handler(h5)"
        ]
    );
}

#[test]
fn circular_reexports_and_mutual_imports_terminate_and_preserve_valid_builders() {
    let plan = plan_files(
        &[
            (
                "src/cycle-a.ts",
                r#"
import { createServerFn } from "@tanstack/react-start";
export const base = createServerFn().middleware([]);
export * from "./cycle-b";
export * as nsB1 from "./cycle-b";
export * as nsB2 from "./cycle-b";
export * as nsB3 from "./cycle-b";
export * as nsB4 from "./cycle-b";
"#,
            ),
            (
                "src/cycle-b.ts",
                r#"
export * from "./cycle-a";
export * as nsA1 from "./cycle-a";
export * as nsA2 from "./cycle-a";
export * as nsA3 from "./cycle-a";
export * as nsA4 from "./cycle-a";
"#,
            ),
            (
                "src/empty-cycle-a.ts",
                r#"
import { createServerFn } from "@tanstack/react-start";
export const done = createServerFn().handler(() => "ok");
export * from "./empty-cycle-b";
"#,
            ),
            (
                "src/empty-cycle-b.ts",
                r#"export * from "./empty-cycle-a";"#,
            ),
            (
                "src/mutual-base.ts",
                r#"
import { createServerFn } from "@tanstack/react-start";
import { tag } from "./consumer";
export const mutualBase = createServerFn().middleware([]);
export const usedTag = tag;
"#,
            ),
            (
                "src/consumer.ts",
                r#"
import { base, nsA1 } from "./cycle-b";
import { done } from "./empty-cycle-b";
import { mutualBase } from "./mutual-base";
import { z } from "zod";

export const tag = "v1";
export const fromCycle = base().handler(h1);
export const fromCycleNs = nsA1.base().handler(h2);
export const fromEmptyCycle = done().then(h4);
export const fromMutual = mutualBase({ method: "POST" }).validator(z.string().trim()).handler(h3);
"#,
            ),
        ],
        "src/consumer.ts",
        vec![Operator::RemovedChainLink],
    );

    assert_eq!(
        originals(&plan, Operator::RemovedChainLink),
        vec![".then(h4)", ".trim()"]
    );
}

#[test]
fn deep_reexport_chain_respects_traversal_depth_limit() {
    let mut files: Vec<(String, String)> = Vec::new();
    files.push((
        "src/m0.ts".to_owned(),
        r#"
import { createServerFn } from "@tanstack/react-start";
export const base = createServerFn().middleware([]);
"#
        .to_owned(),
    ));
    for i in 1..=35 {
        files.push((
            format!("src/m{i}.ts"),
            format!(r#"export {{ base }} from "./m{}";"#, i - 1),
        ));
    }
    files.push((
        "src/consumer.ts".to_owned(),
        r#"
import { base } from "./m35";
export const echo = base().handler(h);
"#
        .to_owned(),
    ));
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let plan = plan_files(&refs, "src/consumer.ts", vec![Operator::RemovedChainLink]);
    assert_eq!(
        originals(&plan, Operator::RemovedChainLink),
        vec![".handler(h)"],
        "chains deeper than MAX_TRAVERSAL_DEPTH stop cleanly without hanging"
    );
}
