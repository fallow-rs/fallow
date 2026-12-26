//! `unused-component-prop` for a React prop that the props type declares and
//! the component never destructures or reads (issue #7194).

use super::common::{create_config, fixture_path};

fn findings(config: &fallow_config::ResolvedConfig) -> Vec<(String, u32, String, String)> {
    crate::run(config)
        .expect("analysis should succeed")
        .unused_component_props
        .iter()
        .map(|finding| {
            let prop = &finding.prop;
            let file = prop.path.file_name().expect("file name");
            (
                file.to_string_lossy().into_owned(),
                prop.line,
                prop.component_name.clone(),
                prop.prop_name.clone(),
            )
        })
        .collect()
}

/// `Quiet.tsx` holds the shapes that must stay quiet. `Exported.tsx` is an
/// internal exported component (not exposed by `main.tsx`), so it is reported.
/// `ExportedCard` in `ExportedFirst.tsx` and `LocalFirst.tsx` is re-exported by
/// `main.tsx`, so it keeps its public contract in both source orders.
#[test]
fn reports_each_declared_prop_without_a_read() {
    let config = create_config(fixture_path("unused-react-prop-declared"));
    let expected = [
        ("Exported.tsx", 2, "Exported"),
        ("Local.tsx", 2, "Taken"),
        ("Local.tsx", 4, "NeverRead"),
        ("Local.tsx", 7, "NeverTaken"),
        ("Local.tsx", 10, "Inline"),
    ]
    .map(|(file, line, component)| {
        (
            file.to_string(),
            line,
            component.to_string(),
            "isLast".to_string(),
        )
    });
    assert_eq!(findings(&config), expected);
}

/// The pattern matches the props parameter of `NeverRead` and `Inline`, and the
/// prop name of the components that destructure.
#[test]
fn ignore_pattern_matches_the_local_name() {
    let mut config = create_config(fixture_path("unused-react-prop-declared"));
    config.unused_component_props_ignore = Some(regex::Regex::new("^(_|props$)").expect("regex"));
    let components: Vec<String> = findings(&config)
        .into_iter()
        .map(|(_, _, component, _)| component)
        .collect();
    assert_eq!(components, ["Exported", "Taken", "NeverTaken"]);
}

fn write_project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    for (rel, content) in files {
        let path = dir.path().join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dirs");
        }
        std::fs::write(path, content).expect("write file");
    }
    dir
}

const INTERNAL_EXPORTED_PROJECT: &[(&str, &str)] = &[
    (
        "package.json",
        r#"{
  "name": "app-repro",
  "private": true,
  "type": "module",
  "main": "src/main.tsx",
  "dependencies": { "react": "^19.0.0", "react-dom": "^19.0.0" }
}"#,
    ),
    (
        "src/Exported.tsx",
        r"type P1 = { label: string; isLast: boolean };
export const ExportedDestructured = ({ label, isLast }: P1) => <span>{label}</span>;

type P2 = { label: string; isLast: boolean };
export const ExportedOmitted = ({ label }: P2) => <span>{label}</span>;

type P3 = { label: string; isLast: boolean };
export const ExportedWhole = (props: P3) => <span>{props.label}</span>;

export const ExportedInline = (props: { label: string; isLast: boolean }) => (
  <span>{props.label}</span>
);

type P4 = { label: string; isLast: boolean };
const ExportedBelow = ({ label }: P4) => <span>{label}</span>;
export { ExportedBelow };

type P5 = { label: string; isLast: boolean };
export function ExportedFn({ label }: P5) {
  return <span>{label}</span>;
}

type P6 = { label: string; isLast: boolean };
export default function ExportedDefault({ label }: P6) {
  return <span>{label}</span>;
}
",
    ),
    (
        "src/components/BarrelCard.tsx",
        r"type BarrelProps = { label: string; isLast: boolean };
export const BarrelCard = ({ label }: BarrelProps) => <span>{label}</span>;
",
    ),
    (
        "src/components/index.ts",
        r#"export { BarrelCard } from "./BarrelCard";
"#,
    ),
    (
        "src/QuietExported.tsx",
        r#"import { memo } from "react";

type RestProps = { label: string; isLast: boolean };
export const WithRest = ({ label, ...rest }: RestProps) => <span {...rest}>{label}</span>;

type SpreadProps = { label: string; isLast: boolean };
export const WithSpread = (props: SpreadProps) => <div {...props}>{props.label}</div>;

type ComputedProps = { label: string; isLast: boolean };
export const WithComputed = (props: ComputedProps) => <span>{props["label" as keyof ComputedProps]}</span>;

type UnderscoreProps = { label: string; isLast: boolean };
export const WithUnderscore = (_props: UnderscoreProps) => <span />;

type MarkerProps = { label: string; paged?: false; onExport?: never };
export const WithMarker = ({ label }: MarkerProps) => <span>{label}</span>;

type MemoProps = { label: string; isLast: boolean };
export const WithComparator = memo(
  ({ label }: MemoProps) => <span>{label}</span>,
  (prev, next) => prev.isLast === next.isLast,
);

/** @public */
export const PublicTagged = ({ label, isLast }: { label: string; isLast: boolean }) => (
  <span>{label}</span>
);
"#,
    ),
    (
        "src/main.tsx",
        r#"import { createRoot } from "react-dom/client";
import ExportedDefault, {
  ExportedBelow,
  ExportedDestructured,
  ExportedFn,
  ExportedInline,
  ExportedOmitted,
  ExportedWhole,
} from "./Exported";
import { BarrelCard } from "./components";
import {
  PublicTagged,
  WithComparator,
  WithComputed,
  WithMarker,
  WithRest,
  WithSpread,
  WithUnderscore,
} from "./QuietExported";

type LocalInEntryProps = { label: string; isLast: boolean };
const LocalInEntry = ({ label }: LocalInEntryProps) => <span>{label}</span>;

export const EntryExported = ({ label, isLast }: { label: string; isLast: boolean }) => (
  <span>{label}</span>
);

createRoot(document.getElementById("root")!).render(
  <>
    <ExportedDestructured label="a" isLast />
    <ExportedOmitted label="b" isLast />
    <ExportedWhole label="c" isLast />
    <ExportedInline label="d" isLast />
    <ExportedBelow label="e" isLast />
    <ExportedFn label="f" isLast />
    <ExportedDefault label="g" isLast />
    <BarrelCard label="h" isLast />
    <LocalInEntry label="i" isLast />
    <WithRest label="j" isLast />
    <WithSpread label="k" isLast />
    <WithComputed label="l" isLast />
    <WithUnderscore label="m" isLast />
    <WithMarker label="n" />
    <WithComparator label="o" isLast />
    <PublicTagged label="p" isLast />
  </>,
);
"#,
    ),
];

/// Components exported from internal modules (never exposed by an entry point)
/// are judged regardless of export syntax (`export const`, `export { ... }`,
/// `export function`, `export default`, or internal barrel re-exports).
#[test]
fn reports_internal_exported_react_components_not_exposed_by_entry_point() {
    let dir = write_project(INTERNAL_EXPORTED_PROJECT);

    let config = create_config(dir.path().to_path_buf());
    let mut reported: Vec<(String, String)> = findings(&config)
        .into_iter()
        .map(|(_, _, component, prop)| (component, prop))
        .collect();
    reported.sort();

    let mut expected: Vec<(String, String)> = [
        ("BarrelCard", "isLast"),
        ("ExportedBelow", "isLast"),
        ("ExportedDefault", "isLast"),
        ("ExportedDestructured", "isLast"),
        ("ExportedFn", "isLast"),
        ("ExportedInline", "isLast"),
        ("ExportedOmitted", "isLast"),
        ("ExportedWhole", "isLast"),
        ("LocalInEntry", "isLast"),
    ]
    .into_iter()
    .map(|(c, p)| (c.to_string(), p.to_string()))
    .collect();
    expected.sort();

    assert_eq!(reported, expected);
}

/// Components exposed by a package entry point (directly, via named/aliased/star/
/// namespace/default re-exports, or sharing a props type with an entry-exposed
/// component in either source order) abstain as public API, while internal
/// exported helpers in the same package are still reported.
#[test]
fn abstains_on_entry_exposed_library_components_and_reports_internal_helpers() {
    let dir = write_project(&[
        (
            "package.json",
            r#"{
  "name": "ui-lib",
  "type": "module",
  "exports": "./src/index.ts",
  "dependencies": { "react": "^19.0.0" }
}"#,
        ),
        (
            "src/index.ts",
            r#"export { PublicButton, PublicSpec, PublicAliased } from "./PublicButton";
export * from "./StarExported";
export * as UI from "./NsExported";
export { default as DefaultExported } from "./DefaultExported";
export { default as MemoExported } from "./MemoExported";
export { ExportedCard as FirstCard } from "./ExportedFirst";
export { ExportedCard as SecondCard } from "./LocalFirst";
"#,
        ),
        (
            "src/InternalHelper.tsx",
            r"type HelperProps = { label: string; isLast: boolean };
export const InternalHelper = ({ label }: HelperProps) => <span>{label}</span>;
",
        ),
        (
            "src/PublicButton.tsx",
            r#"import { InternalHelper } from "./InternalHelper";

type ButtonProps = { label: string; isLast: boolean };
export const PublicButton = ({ label, isLast }: ButtonProps) => (
  <InternalHelper label={label} isLast />
);

type SpecProps = { label: string; isLast: boolean };
const PublicSpec = ({ label }: SpecProps) => <span>{label}</span>;
export { PublicSpec };

type AliasProps = { label: string; isLast: boolean };
const InternalAliased = ({ label }: AliasProps) => <span>{label}</span>;
export { InternalAliased as PublicAliased };
"#,
        ),
        (
            "src/StarExported.tsx",
            r"type StarProps = { label: string; isLast: boolean };
export const StarExported = ({ label }: StarProps) => <span>{label}</span>;
",
        ),
        (
            "src/NsExported.tsx",
            r"type NsProps = { label: string; isLast: boolean };
export const NsExported = ({ label }: NsProps) => <span>{label}</span>;
",
        ),
        (
            "src/DefaultExported.tsx",
            r"type DefaultProps = { label: string; isLast: boolean };
export default function DefaultExported({ label }: DefaultProps) {
  return <span>{label}</span>;
}
",
        ),
        (
            "src/MemoExported.tsx",
            r#"import { memo } from "react";

type MemoProps = { label: string; isLast: boolean };
const InnerMemo = ({ label }: MemoProps) => <span>{label}</span>;
export default memo(InnerMemo);
"#,
        ),
        (
            "src/ExportedFirst.tsx",
            r#"type SharedProps = { label: string; isLast: boolean };
export const ExportedCard = ({ label }: SharedProps) => <i>{label}</i>;
const LocalCard = ({ label }: SharedProps) => <b>{label}</b>;
export const UseLocalFirst = () => <LocalCard label="a" isLast />;
"#,
        ),
        (
            "src/LocalFirst.tsx",
            r#"type SharedProps = { label: string; isLast: boolean };
const LocalCard = ({ label }: SharedProps) => <b>{label}</b>;
export const ExportedCard = ({ label }: SharedProps) => <i>{label}</i>;
export const UseExportedFirst = () => <LocalCard label="a" isLast />;
"#,
        ),
    ]);

    let config = create_config(dir.path().to_path_buf());
    let reported: Vec<(String, String)> = findings(&config)
        .into_iter()
        .map(|(_, _, component, prop)| (component, prop))
        .collect();

    assert_eq!(
        reported,
        vec![("InternalHelper".to_string(), "isLast".to_string())]
    );
}

const CROSS_FILE_VALUE_USE_PROJECT: &[(&str, &str)] = &[
    (
        "package.json",
        r#"{
  "name": "cross-file-value-use",
  "private": true,
  "type": "module",
  "main": "src/main.tsx",
  "dependencies": { "react": "^19.0.0", "react-dom": "^19.0.0" }
}"#,
    ),
    (
        "src/Cards.tsx",
        r"type P1 = { label: string; isLast: boolean };
export const CrossMemo = ({ label }: P1) => <span>{label}</span>;

type P2 = { label: string; isLast: boolean };
export const CrossStyled = ({ label }: P2) => <span>{label}</span>;

type P3 = { label: string; isLast: boolean };
export const CrossRoute = ({ label }: P3) => <span>{label}</span>;

type P4 = { label: string; isLast: boolean };
export const CrossSlot = ({ label }: P4) => <span>{label}</span>;

type P5 = { label: string; isLast: boolean };
export const CrossLookup = ({ label }: P5) => <span>{label}</span>;

type P6 = { label: string; isLast: boolean };
export const CrossCompoundRoot = ({ label }: P6) => <span>{label}</span>;

type P7 = { label: string; isLast: boolean };
export const CrossCompoundItem = ({ label }: P7) => <span>{label}</span>;

type P8 = { label: string; isLast: boolean };
export const CrossAssignRoot = ({ label }: P8) => <span>{label}</span>;

type P9 = { label: string; isLast: boolean };
export const CrossAssignItem = ({ label }: P9) => <span>{label}</span>;

type P10 = { label: string; isLast: boolean };
export const CrossPublicObject = ({ label }: P10) => <span>{label}</span>;

type P11 = { label: string; isLast: boolean };
export const CrossJsxOnly = ({ label }: P11) => <span>{label}</span>;
",
    ),
    (
        "src/BarrelStyled.tsx",
        r"type P = { label: string; isLast: boolean };
export const CrossBarrelStyled = ({ label }: P) => <span>{label}</span>;
",
    ),
    (
        "src/barrel.ts",
        r#"export { CrossBarrelStyled } from "./BarrelStyled";
"#,
    ),
    (
        "src/NsValue.tsx",
        r"type P = { label: string; isLast: boolean };
export const CrossNsValue = ({ label }: P) => <span>{label}</span>;
",
    ),
    (
        "src/NsJsx.tsx",
        r"type P = { label: string; isLast: boolean };
export const CrossNsJsxOnly = ({ label }: P) => <span>{label}</span>;
",
    ),
    (
        "src/consumers.tsx",
        r#"import { memo } from "react";
import {
  CrossAssignItem,
  CrossAssignRoot,
  CrossCompoundItem,
  CrossCompoundRoot,
  CrossLookup,
  CrossMemo,
  CrossPublicObject,
  CrossRoute,
  CrossSlot,
  CrossStyled,
} from "./Cards";
import { CrossBarrelStyled } from "./barrel";
import * as NsVal from "./NsValue";

declare function styled<T>(c: T): T;
declare const Route: (props: { component: unknown }) => JSX.Element;
declare const Grid: (props: { components: Record<string, unknown> }) => JSX.Element;

const MemoCard = memo(CrossMemo, (a, b) => a.isLast === b.isLast);
const StyledCard = styled(CrossStyled);
const StyledBarrel = styled(CrossBarrelStyled);
const StyledNs = styled(NsVal.CrossNsValue);
const lookup = { a: CrossLookup };
const Dynamic = lookup["a"];

(CrossCompoundRoot as unknown as { Item: unknown }).Item = CrossCompoundItem;
const Assigned = Object.assign(CrossAssignRoot, { Item: CrossAssignItem });
export const UI = { CrossPublicObject };

export const Consumers = () => (
  <div>
    <MemoCard label="a" isLast />
    <StyledCard label="b" isLast />
    <StyledBarrel label="c" isLast />
    <StyledNs label="d" isLast />
    <Route component={CrossRoute} />
    <Grid components={{ Toolbar: CrossSlot }} />
    <Dynamic label="e" isLast />
    <Assigned label="f" isLast />
  </div>
);
"#,
    ),
    (
        "src/main.tsx",
        r#"import { createRoot } from "react-dom/client";
import { CrossJsxOnly } from "./Cards";
import { Consumers, UI } from "./consumers";
import * as NsJsx from "./NsJsx";

createRoot(document.getElementById("root")!).render(
  <>
    <Consumers />
    <CrossJsxOnly label="x" isLast />
    <NsJsx.CrossNsJsxOnly label="y" isLast />
    <UI.CrossPublicObject label="z" isLast />
  </>,
);
"#,
    ),
];

/// An exported component used as a value outside JSX tags in another file
/// (memo comparator, HOC/styled, component prop, compound assignment,
/// Object.assign, object export, namespace value use) abstains, while
/// components only rendered as JSX tags (direct or via namespace) are reported.
#[test]
fn abstains_when_exported_component_is_used_as_value_in_another_file() {
    let dir = write_project(CROSS_FILE_VALUE_USE_PROJECT);
    let config = create_config(dir.path().to_path_buf());
    let mut reported: Vec<(String, String)> = findings(&config)
        .into_iter()
        .map(|(_, _, component, prop)| (component, prop))
        .collect();
    reported.sort();

    assert_eq!(
        reported,
        vec![
            ("CrossJsxOnly".to_string(), "isLast".to_string()),
            ("CrossNsJsxOnly".to_string(), "isLast".to_string()),
        ]
    );
}

/// Visibility tags (`@beta`, `@alpha`, `@internal`, `@public`), `keepExportTags`,
/// and `@public` on barrel re-exports control public-API abstention.
#[test]
fn honors_visibility_tags_keep_export_tags_and_barrel_public_tag() {
    let dir = write_project(&[
        (
            "package.json",
            r#"{
  "name": "visibility-tags",
  "private": true,
  "type": "module",
  "main": "src/main.tsx",
  "dependencies": { "react": "^19.0.0", "react-dom": "^19.0.0" }
}"#,
        ),
        (
            "src/Tagged.tsx",
            r"/** @beta */
export const BetaComp = ({ label, isLast }: { label: string; isLast: boolean }) => (
  <span>{label}</span>
);

/** @alpha */
export const AlphaComp = ({ label, isLast }: { label: string; isLast: boolean }) => (
  <span>{label}</span>
);

/** @internal */
export const InternalTaggedComp = ({ label, isLast }: { label: string; isLast: boolean }) => (
  <span>{label}</span>
);
",
        ),
        (
            "src/BarrelTagged.tsx",
            r"type P = { label: string; isLast: boolean };
export const BarrelTaggedComp = ({ label }: P) => <span>{label}</span>;
",
        ),
        (
            "src/barrel.ts",
            r#"/** @public */
export { BarrelTaggedComp } from "./BarrelTagged";
"#,
        ),
        (
            "src/main.tsx",
            r#"import { createRoot } from "react-dom/client";
import { AlphaComp, BetaComp, InternalTaggedComp } from "./Tagged";
import { BarrelTaggedComp } from "./barrel";

createRoot(document.getElementById("root")!).render(
  <>
    <BetaComp label="a" isLast />
    <AlphaComp label="b" isLast />
    <InternalTaggedComp label="c" isLast />
    <BarrelTaggedComp label="d" isLast />
  </>,
);
"#,
        ),
    ]);

    let default_config = create_config(dir.path().to_path_buf());
    assert!(
        findings(&default_config).is_empty(),
        "default keepExportTags should keep @beta/@alpha/@internal and barrel @public quiet: {:?}",
        findings(&default_config)
    );

    let mut narrow_config = create_config(dir.path().to_path_buf());
    narrow_config.keep_export_tags = fallow_config::KeepExportTags::from(vec![
        fallow_config::KeepExportTag::Public,
        fallow_config::KeepExportTag::Beta,
        fallow_config::KeepExportTag::Alpha,
    ]);
    let reported: Vec<(String, String)> = findings(&narrow_config)
        .into_iter()
        .map(|(_, _, component, prop)| (component, prop))
        .collect();
    assert_eq!(
        reported,
        vec![("InternalTaggedComp".to_string(), "isLast".to_string())]
    );
}

/// `includeEntryExports: true` must not expose framework/entry components to
/// false `unused-component-prop` warnings.
#[test]
fn include_entry_exports_keeps_entry_point_components_protected() {
    let dir = write_project(&[
        (
            "package.json",
            r#"{
  "name": "entry-exports-app",
  "private": true,
  "type": "module",
  "main": "src/main.tsx",
  "dependencies": { "react": "^19.0.0", "react-dom": "^19.0.0" }
}"#,
        ),
        (
            "src/main.tsx",
            r"type PageProps = { params: string; searchParams: string };
export default function Page({ params }: PageProps) {
  return <div>{params}</div>;
}
",
        ),
    ]);

    let mut config = create_config(dir.path().to_path_buf());
    config.force_include_entry_exports();
    assert!(
        findings(&config).is_empty(),
        "entry point component should still abstain under includeEntryExports: {:?}",
        findings(&config)
    );
}

/// `export const PublicMemo = memo(Inner)` protects `Inner`, and
/// `export default memo(InnerDefault)` protects `InnerDefault` without
/// silencing an unrelated local component in the same file.
#[test]
fn same_file_memo_wrapper_and_unrelated_local_beside_default_memo() {
    let dir = write_project(&[
        (
            "package.json",
            r#"{
  "name": "memo-lib",
  "type": "module",
  "exports": "./src/index.ts",
  "dependencies": { "react": "^19.0.0" }
}"#,
        ),
        (
            "src/index.ts",
            r#"export { PublicMemo } from "./NamedMemo";
export { default as DefaultMemo } from "./DefaultMemo";
"#,
        ),
        (
            "src/NamedMemo.tsx",
            r#"import { memo } from "react";

type NamedProps = { label: string; isLast: boolean };
const InnerNamed = ({ label }: NamedProps) => <span>{label}</span>;
export const PublicMemo = memo(InnerNamed);
"#,
        ),
        (
            "src/DefaultMemo.tsx",
            r#"import { memo } from "react";

type LocalProps = { label: string; isLast: boolean };
const UnrelatedLocal = ({ label }: LocalProps) => <span>{label}</span>;

type DefaultProps = { label: string; isLast: boolean };
const InnerDefault = ({ label }: DefaultProps) => <UnrelatedLocal label={label} isLast />;
export default memo(InnerDefault);
"#,
        ),
    ]);

    let config = create_config(dir.path().to_path_buf());
    let reported: Vec<(String, String)> = findings(&config)
        .into_iter()
        .map(|(_, _, component, prop)| (component, prop))
        .collect();
    assert_eq!(
        reported,
        vec![("UnrelatedLocal".to_string(), "isLast".to_string())]
    );
}

/// An exported component with zero importers and no local render is already
/// reported by `unused-export`, so `unused-component-prop` abstains to avoid
/// double-reporting. An exported component rendered locally is still checked.
#[test]
fn unused_exported_component_is_not_double_reported_unless_used_locally() {
    let dir = write_project(&[
        (
            "package.json",
            r#"{
  "name": "dead-export-app",
  "private": true,
  "type": "module",
  "main": "src/main.tsx",
  "dependencies": { "react": "^19.0.0", "react-dom": "^19.0.0" }
}"#,
        ),
        (
            "src/Components.tsx",
            r#"type DeadProps = { label: string; isLast: boolean };
export const DeadExported = ({ label }: DeadProps) => <span>{label}</span>;

type LocalUsedProps = { label: string; isLast: boolean };
export const LocallyRenderedExport = ({ label }: LocalUsedProps) => <span>{label}</span>;

export const LiveParent = () => <LocallyRenderedExport label="a" isLast />;
"#,
        ),
        (
            "src/main.tsx",
            r#"import { createRoot } from "react-dom/client";
import { LiveParent } from "./Components";

createRoot(document.getElementById("root")!).render(<LiveParent />);
"#,
        ),
    ]);

    let config = create_config(dir.path().to_path_buf());
    let reported: Vec<(String, String)> = findings(&config)
        .into_iter()
        .map(|(_, _, component, prop)| (component, prop))
        .collect();
    assert_eq!(
        reported,
        vec![("LocallyRenderedExport".to_string(), "isLast".to_string())]
    );
}

/// A component that is still live through one export (or wrapper export) must
/// not be silenced just because another export of the same component or wrapper
/// has zero importers. An unused `export default memo(Inner)` still abstains.
#[test]
fn live_component_with_one_unused_export_is_still_checked() {
    let dir = write_project(&[
        (
            "package.json",
            r#"{
  "name": "mixed-dead-live-exports",
  "private": true,
  "type": "module",
  "main": "src/main.tsx",
  "dependencies": { "react": "^19.0.0", "react-dom": "^19.0.0" }
}"#,
        ),
        (
            "src/CardA.tsx",
            r"type P = { label: string; isLast: boolean };
const CardA = ({ label, isLast }: P) => <span>{label}</span>;
export { CardA };
export default CardA;
",
        ),
        (
            "src/CardB.tsx",
            r#"import { memo } from "react";

type P = { label: string; isLast: boolean };
export const CardB = ({ label, isLast }: P) => <span>{label}</span>;
export default memo(CardB);
"#,
        ),
        (
            "src/CardC.tsx",
            r#"import { memo } from "react";

type P = { label: string; isLast: boolean };
export const CardC = ({ label, isLast }: P) => <span>{label}</span>;
export const MemoCardC = memo(CardC);
"#,
        ),
        (
            "src/DeadMemo.tsx",
            r#"import { memo } from "react";

type P = { label: string; isLast: boolean };
const DeadMemoInner = ({ label, isLast }: P) => <span>{label}</span>;
export default memo(DeadMemoInner);
export const DeadMemoHelper = () => <div />;
"#,
        ),
        (
            "src/main.tsx",
            r#"import { createRoot } from "react-dom/client";
import CardA from "./CardA";
import CardB from "./CardB";
import { CardC } from "./CardC";
import { DeadMemoHelper } from "./DeadMemo";

createRoot(document.getElementById("root")!).render(
  <>
    <CardA label="a" isLast />
    <CardB label="b" isLast />
    <CardC label="c" isLast />
    <DeadMemoHelper />
  </>,
);
"#,
        ),
    ]);

    let config = create_config(dir.path().to_path_buf());
    let mut reported: Vec<(String, String)> = findings(&config)
        .into_iter()
        .map(|(_, _, component, prop)| (component, prop))
        .collect();
    reported.sort();

    assert_eq!(
        reported,
        vec![
            ("CardA".to_string(), "isLast".to_string()),
            ("CardB".to_string(), "isLast".to_string()),
            ("CardC".to_string(), "isLast".to_string()),
        ]
    );
}

/// A non-JSX `.ts` importer using a component as a value and a dynamic
/// `import("./DynamicCard")` consumer both make the component abstain.
#[test]
fn abstains_for_non_jsx_ts_importer_and_dynamic_import() {
    let dir = write_project(&[
        (
            "package.json",
            r#"{
  "name": "ts-and-dynamic-importers",
  "private": true,
  "type": "module",
  "main": "src/main.tsx",
  "dependencies": { "react": "^19.0.0", "react-dom": "^19.0.0" }
}"#,
        ),
        (
            "src/TsValueCard.tsx",
            r"type P = { label: string; isLast: boolean };
export const TsValueCard = ({ label }: P) => <span>{label}</span>;
",
        ),
        (
            "src/registry.ts",
            r#"import { TsValueCard } from "./TsValueCard";

export const registry = { card: TsValueCard };
"#,
        ),
        (
            "src/DynamicCard.tsx",
            r"type P = { label: string; isLast: boolean };
export const DynamicCard = ({ label }: P) => <span>{label}</span>;
",
        ),
        (
            "src/DirectJsxCard.tsx",
            r"type P = { label: string; isLast: boolean };
export const DirectJsxCard = ({ label }: P) => <span>{label}</span>;
",
        ),
        (
            "src/main.tsx",
            r#"import { createRoot } from "react-dom/client";
import { DirectJsxCard } from "./DirectJsxCard";
import { DynamicCard } from "./DynamicCard";
import { registry } from "./registry";

void import("./DynamicCard");
const CardFromTs = registry.card;

createRoot(document.getElementById("root")!).render(
  <>
    <CardFromTs label="a" isLast />
    <DynamicCard label="b" isLast />
    <DirectJsxCard label="c" isLast />
  </>,
);
"#,
        ),
    ]);

    let config = create_config(dir.path().to_path_buf());
    let reported: Vec<(String, String)> = findings(&config)
        .into_iter()
        .map(|(_, _, component, prop)| (component, prop))
        .collect();
    assert_eq!(
        reported,
        vec![("DirectJsxCard".to_string(), "isLast".to_string())]
    );
}

/// A Next.js `app/page.tsx` route component stays quiet even when
/// `includeEntryExports: true` is enabled.
#[test]
fn nextjs_app_page_stays_quiet_under_include_entry_exports() {
    let dir = write_project(&[
        (
            "package.json",
            r#"{
  "name": "next-app-repro",
  "private": true,
  "type": "module",
  "dependencies": { "next": "^15.0.0", "react": "^19.0.0", "react-dom": "^19.0.0" }
}"#,
        ),
        (
            "app/page.tsx",
            r"type PageProps = {
  params: Promise<{ id: string }>;
  searchParams: Promise<Record<string, string>>;
};

export default function Page({ params }: PageProps) {
  return <div>{String(params)}</div>;
}
",
        ),
        (
            "app/layout.tsx",
            r#"import Page from "./page";

export default function RootLayout() {
  return (
    <Page
      params={Promise.resolve({ id: "1" })}
      searchParams={Promise.resolve({})}
    />
  );
}
"#,
        ),
    ]);

    let mut config = create_config(dir.path().to_path_buf());
    config.force_include_entry_exports();
    assert!(
        findings(&config).is_empty(),
        "Next.js app/page.tsx component must abstain under includeEntryExports: {:?}",
        findings(&config)
    );
}
