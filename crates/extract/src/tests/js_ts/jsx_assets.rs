//! JSX resource attribute ignore tests.
//!
//! Generic JSX and TSX `<script src>` and `<link href>` literals are runtime
//! HTML attributes, not JavaScript module specifiers. They should not create
//! `ImportInfo` records by default. HTML files and the bare `html` tagged
//! template scanner keep their own asset extraction paths.

use fallow_types::extract::ImportedName;

use crate::tests::parse_tsx;

fn import_sources(source: &str) -> Vec<String> {
    parse_tsx(source)
        .imports
        .into_iter()
        .map(|import| import.source)
        .collect()
}

#[test]
fn jsx_script_src_string_literal_ignored() {
    let sources = import_sources(
        r#"export const Layout = () => (
          <html>
            <head>
              <script src="./app.js"></script>
            </head>
          </html>
        );"#,
    );

    assert!(!sources.contains(&"./app.js".to_string()));
}

#[test]
fn jsx_multiple_resource_attributes_ignored() {
    let sources = import_sources(
        r#"export const Layout = () => (
          <html>
            <head>
              <link rel="stylesheet" href="/static/global.css" />
              <link rel="modulepreload" href="/static/vendor.js" />
              <script src="/static/app.js"></script>
            </head>
          </html>
        );"#,
    );

    assert!(!sources.contains(&"/static/global.css".to_string()));
    assert!(!sources.contains(&"/static/vendor.js".to_string()));
    assert!(!sources.contains(&"/static/app.js".to_string()));
}

#[test]
fn tsx_static_imports_still_extracted() {
    let info = parse_tsx(
        r#"import "./real.css";
        import { helper } from "./real";

        export const Layout = () => (
          <head>
            <link rel="stylesheet" href="./global.css" />
            <script src="./app.js"></script>
            <span>{helper()}</span>
          </head>
        );"#,
    );

    assert!(
        info.imports
            .iter()
            .any(|import| import.source == "./real.css"
                && matches!(import.imported_name(), ImportedName::SideEffect))
    );
    assert!(info.imports.iter().any(|import| import.source == "./real"
        && matches!(import.imported_name(), ImportedName::Named(name) if name == "helper")));
    assert!(
        info.imports
            .iter()
            .all(|import| import.source != "./global.css")
    );
    assert!(
        info.imports
            .iter()
            .all(|import| import.source != "./app.js")
    );
}

#[test]
fn jsx_script_src_expression_container_ignored() {
    let sources = import_sources(
        r#"const src = "./dynamic.js";
        export const Layout = () => (
          <head>
            <script src={src}></script>
          </head>
        );"#,
    );

    assert!(!sources.contains(&"./dynamic.js".to_string()));
}

#[test]
fn jsx_capitalized_component_props_ignored() {
    let sources = import_sources(
        r#"import { Script, Link } from 'some-lib';
        export const Layout = () => (
          <>
            <Script src="./should-not-be-tracked.js" />
            <Link rel="stylesheet" href="./should-not-be-tracked.css" />
          </>
        );"#,
    );

    assert!(!sources.contains(&"./should-not-be-tracked.js".to_string()));
    assert!(!sources.contains(&"./should-not-be-tracked.css".to_string()));
    assert!(sources.contains(&"some-lib".to_string()));
}
