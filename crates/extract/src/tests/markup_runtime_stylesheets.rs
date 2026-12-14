//! Root-absolute stylesheet links in `` html`...` `` templates of script
//! blocks that a host file merges: Vue and Svelte `<script>` blocks, inline
//! scripts of an HTML page, and inline scripts of an Astro template.

use std::path::Path;

use fallow_types::discover::FileId;
use fallow_types::extract::ModuleInfo;

use crate::parse_source_to_module;

fn parse(filename: &str, source: &str) -> ModuleInfo {
    parse_source_to_module(FileId(0), Path::new(filename), source, 0, false)
}

fn urls(filename: &str, source: &str) -> Vec<String> {
    parse(filename, source).runtime_stylesheet_urls().to_vec()
}

const VUE_LINK: &str = r#"<script setup lang="ts">
import { html } from "lit";
const head = html`<link rel="stylesheet" href="/custom.css" />`;
</script>
"#;

#[test]
fn vue_script_template_link_is_a_runtime_url() {
    assert_eq!(urls("App.vue", VUE_LINK), ["/custom.css"]);
}

#[test]
fn svelte_script_template_link_is_a_runtime_url() {
    let source = r#"<script lang="ts">
import { html } from "lit";
const head = html`<link rel="stylesheet" href="/custom.css" />`;
</script>
"#;
    assert_eq!(urls("App.svelte", source), ["/custom.css"]);
}

#[test]
fn template_links_of_two_script_blocks_are_runtime_urls() {
    let source = r#"<script lang="ts">
import { html } from "lit";
export const a = html`<link rel="stylesheet" href="/b.css" />`;
</script>
<script setup lang="ts">
import { html } from "lit";
const head = html`<link rel="stylesheet" href="/a.css" /><link rel="stylesheet" href="/b.css" />`;
</script>
"#;
    assert_eq!(urls("App.vue", source), ["/a.css", "/b.css"]);
}

#[test]
fn sfc_import_in_another_script_block_keeps_the_report() {
    let source = r#"<script lang="ts">
import "/custom.css";
</script>
<script setup lang="ts">
import { html } from "lit";
const head = html`<link rel="stylesheet" href="/custom.css" />`;
</script>
"#;
    assert!(urls("App.vue", source).is_empty());
}

#[test]
fn sfc_import_in_a_later_script_block_keeps_the_report() {
    let source = r#"<script lang="ts">
import { html } from "lit";
export const head = html`<link rel="stylesheet" href="/custom.css" />`;
</script>
<script setup lang="ts">
import "/custom.css";
</script>
"#;
    assert!(urls("App.vue", source).is_empty());
}

#[test]
fn sfc_template_relative_link_script_src_and_modulepreload_keep_the_report() {
    let source = r#"<script setup lang="ts">
import { html } from "lit";
const head = html`
  <link rel="stylesheet" href="./local.css" />
  <link rel="stylesheet" href="/app.js" />
  <script type="module" src="/app.js"></script>
  <link rel="modulepreload" href="/chunk.js" />
  <link rel="stylesheet" href="/chunk.js" />
`;
</script>
"#;
    assert!(urls("App.vue", source).is_empty());
}

#[test]
fn html_inline_script_template_link_is_a_runtime_url() {
    let source = r#"<!doctype html>
<html>
  <body>
    <script type="module">
      import { html } from "lit";
      const head = html`<link rel="stylesheet" href="/custom.css" />`;
    </script>
  </body>
</html>
"#;
    assert_eq!(urls("index.html", source), ["/custom.css"]);
}

#[test]
fn html_page_and_inline_template_link_the_same_url() {
    let source = r#"<!doctype html>
<html>
  <head><link rel="stylesheet" href="/custom.css" /></head>
  <body>
    <script type="module">
      import { html } from "lit";
      const head = html`<link rel="stylesheet" href="/custom.css" />`;
    </script>
  </body>
</html>
"#;
    assert_eq!(urls("index.html", source), ["/custom.css"]);
}

#[test]
fn html_page_script_src_keeps_the_report_of_an_inline_template_link() {
    let source = r#"<!doctype html>
<html>
  <head><script type="module" src="/custom.css"></script></head>
  <body>
    <script type="module">
      import { html } from "lit";
      const head = html`<link rel="stylesheet" href="/custom.css" />`;
    </script>
  </body>
</html>
"#;
    assert!(urls("index.html", source).is_empty());
}

#[test]
fn html_inline_import_keeps_the_report_of_an_inline_template_link() {
    let source = r#"<!doctype html>
<html>
  <body>
    <script type="module">
      import "/custom.css";
    </script>
    <script type="module">
      import { html } from "lit";
      const head = html`<link rel="stylesheet" href="/custom.css" />`;
    </script>
  </body>
</html>
"#;
    assert!(urls("index.html", source).is_empty());
}

#[test]
fn astro_inline_script_template_link_is_a_runtime_url() {
    let source = r#"---
const title = "Home";
---
<h1>{title}</h1>
<script>
  import { html } from "lit";
  const head = html`<link rel="stylesheet" href="/custom.css" />`;
</script>
"#;
    assert_eq!(urls("Page.astro", source), ["/custom.css"]);
}

#[test]
fn astro_frontmatter_import_keeps_the_report_of_an_inline_template_link() {
    let source = r#"---
import "/custom.css";
---
<script>
  import { html } from "lit";
  const head = html`<link rel="stylesheet" href="/custom.css" />`;
</script>
"#;
    assert!(urls("Page.astro", source).is_empty());
}

#[test]
fn vue_markup_expression_template_link_is_a_runtime_url() {
    let source = r#"<script setup lang="ts">
import { html } from "lit";
</script>
<template><div>{{ html`<link rel="stylesheet" href="/expr.css" />` }}</div></template>
"#;
    assert_eq!(urls("App.vue", source), ["/expr.css"]);
}

#[test]
fn astro_markup_expression_template_link_is_a_runtime_url() {
    let source = r#"---
import { html } from "lit";
---
<div>{html`<link rel="stylesheet" href="/expr.css" />`}</div>
"#;
    assert_eq!(urls("Page.astro", source), ["/expr.css"]);
}

#[test]
fn astro_frontmatter_and_markup_expression_link_the_same_url() {
    let source = r#"---
import { html } from "lit";
const head = html`<link rel="stylesheet" href="/custom.css" />`;
---
<div>{html`<link rel="stylesheet" href="/custom.css" />`}</div>
"#;
    assert_eq!(urls("Page.astro", source), ["/custom.css"]);
}

#[test]
fn sfc_style_import_of_the_same_url_keeps_the_report() {
    let source = r#"<script setup lang="ts">
import { html } from "lit";
const head = html`<link rel="stylesheet" href="/custom.css" />`;
</script>
<style>
@import "/custom.css";
</style>
"#;
    assert!(urls("App.vue", source).is_empty());
}

#[test]
fn sfc_same_template_link_twice_is_a_runtime_url() {
    let source = r#"<script setup lang="ts">
import { html } from "lit";
const head = html`<link rel="stylesheet" href="/a.css" /><link rel="stylesheet" href="/a.css" />`;
</script>
"#;
    assert_eq!(urls("App.vue", source), ["/a.css"]);
}
