//! Deterministic TypeScript and JavaScript monorepo corpus generator.
//!
//! Builds a 16-package pnpm workspace in a local temporary directory with zero
//! network access. The corpus exercises multi-workspace graphs, barrel
//! re-exports, `tsconfig.json` paths and project references, hoisted and nested
//! `node_modules` layouts with `.bin` shims, ignored build output directories,
//! active framework plugins (Next.js, Vite, Vitest, ESLint, Tailwind CSS, and
//! Storybook), `--production` entry filtering, and cross-package exact and
//! near-duplicate code blocks for duplication token-cache pressure.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

mod apps;
mod domain_packages;
mod packages;

use tempfile::TempDir;

/// Number of workspace packages in the generated monorepo corpus.
pub const WORKSPACE_PACKAGE_COUNT: usize = 16;

pub(super) const DOMAIN_PACKAGES: &[&str] = &[
    "auth",
    "analytics",
    "billing",
    "notifications",
    "search",
    "forms",
    "feature-flags",
];

const HOISTED_NODE_PACKAGES: &[&str] = &[
    "react",
    "react-dom",
    "next",
    "vite",
    "vitest",
    "eslint",
    "tailwindcss",
    "typescript",
    "zod",
    "lodash-es",
    "clsx",
    "date-fns",
];

const SCOPED_NODE_PACKAGES: &[&str] = &[
    "@types/react",
    "@types/node",
    "@storybook/react",
    "@vitejs/plugin-react",
    "@eslint/js",
    "@tanstack/react-query",
];

const ROOT_BINS: &[&str] = &["eslint", "next", "tsc", "vite", "vitest", "storybook"];

/// Owned temporary directory containing the deterministic monorepo corpus.
pub struct RealisticMonorepoFixture {
    _temp_dir: TempDir,
    root: PathBuf,
}

impl RealisticMonorepoFixture {
    /// Absolute root path of the generated monorepo.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }
}

/// Generate the deterministic realistic monorepo fixture in a fresh tempdir.
///
/// # Errors
///
/// Returns an I/O error if creating directories or writing fixture files fails.
pub fn create_realistic_monorepo() -> io::Result<RealisticMonorepoFixture> {
    let temp_dir = tempfile::Builder::new()
        .prefix("fallow-bench-realistic-monorepo-")
        .tempdir()?;
    let root = temp_dir.path().to_path_buf();

    write_root_files(&root)?;
    write_node_modules(&root)?;
    packages::write_base_packages(&root)?;
    domain_packages::write_domain_packages(&root)?;
    apps::write_apps(&root)?;

    Ok(RealisticMonorepoFixture {
        _temp_dir: temp_dir,
        root,
    })
}

pub(super) fn write_file(
    root: &Path,
    relative_path: &str,
    contents: impl AsRef<str>,
) -> io::Result<()> {
    let path = root.join(relative_path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, contents.as_ref())
}

pub(super) fn pascal_case(slug: &str) -> String {
    slug.split('-')
        .map(|segment| {
            let mut chars = segment.chars();
            match chars.next() {
                Some(first) => {
                    let mut part = first.to_uppercase().to_string();
                    part.push_str(chars.as_str());
                    part
                }
                None => String::new(),
            }
        })
        .collect()
}

fn write_root_files(root: &Path) -> io::Result<()> {
    write_file(
        root,
        "package.json",
        r#"{
  "name": "@mono/root",
  "private": true,
  "type": "module",
  "packageManager": "pnpm@10.0.0",
  "workspaces": ["apps/*", "packages/*"],
  "scripts": {
    "build": "tsc -b",
    "lint": "eslint .",
    "test": "vitest run"
  },
  "devDependencies": {
    "@eslint/js": "9.20.0",
    "@storybook/react": "8.6.0",
    "@types/node": "22.10.0",
    "@types/react": "19.0.0",
    "eslint": "9.20.0",
    "tailwindcss": "4.0.0",
    "typescript": "5.8.0",
    "vitest": "3.0.0"
  }
}
"#,
    )?;
    write_file(
        root,
        "pnpm-workspace.yaml",
        "packages:\n  - \"apps/*\"\n  - \"packages/*\"\n",
    )?;
    write_file(
        root,
        ".fallowrc.json",
        r#"{
  "ignorePatterns": ["**/dist/**", "**/.next/**", "**/coverage/**"],
  "duplication": {
    "mode": "exact",
    "minTokens": 35,
    "minLines": 5,
    "minOccurrences": 2,
    "minCorpusSizeForTokenCache": 1
  }
}
"#,
    )?;
    write_file(
        root,
        "eslint.config.mjs",
        "import js from '@eslint/js';\n\nexport default [js.configs.recommended];\n",
    )?;
    write_file(
        root,
        "vitest.config.ts",
        r#"import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    include: ["apps/**/*.test.{ts,tsx}", "packages/**/*.test.{ts,tsx}"],
  },
});
"#,
    )?;

    let mut references = String::from("{\n  \"files\": [],\n  \"references\": [\n");
    let workspace_paths = [
        "packages/tsconfig",
        "packages/eslint-config",
        "packages/tokens",
        "packages/shared-utils",
        "packages/ui",
        "packages/api-client",
        "packages/auth",
        "packages/analytics",
        "packages/billing",
        "packages/notifications",
        "packages/search",
        "packages/forms",
        "packages/feature-flags",
        "apps/web",
        "apps/admin",
        "apps/docs",
    ];
    for (index, path) in workspace_paths.iter().enumerate() {
        let comma = if index + 1 == workspace_paths.len() {
            ""
        } else {
            ","
        };
        let _ = writeln!(&mut references, r#"    {{ "path": "./{path}" }}{comma}"#);
    }
    references.push_str("  ]\n}\n");
    write_file(root, "tsconfig.json", references)
}

fn write_node_modules(root: &Path) -> io::Result<()> {
    for pkg in HOISTED_NODE_PACKAGES {
        write_stub_node_package(root, &format!("node_modules/{pkg}"), pkg)?;
    }
    for pkg in SCOPED_NODE_PACKAGES {
        write_stub_node_package(root, &format!("node_modules/{pkg}"), pkg)?;
    }
    for bin in ROOT_BINS {
        write_file(
            root,
            &format!("node_modules/.bin/{bin}"),
            format!("#!/usr/bin/env node\nconsole.log('{bin}');\n"),
        )?;
    }

    // Nested pnpm store packages exercise node_modules walk pruning.
    for (store_dir, pkg_name) in [
        ("react@19.0.0", "react"),
        ("next@15.0.0", "next"),
        ("vite@6.0.0", "vite"),
        ("vitest@3.0.0", "vitest"),
    ] {
        write_stub_node_package(
            root,
            &format!("node_modules/.pnpm/{store_dir}/node_modules/{pkg_name}"),
            pkg_name,
        )?;
        write_file(
            root,
            &format!("node_modules/.pnpm/{store_dir}/node_modules/{pkg_name}/internal/chunk.js"),
            "export const internalChunk = 1;\n",
        )?;
    }

    // Workspace-local node_modules and .bin shims exercise workspace bin-map scoping.
    write_stub_node_package(root, "apps/web/node_modules/next", "next")?;
    write_file(
        root,
        "apps/web/node_modules/.bin/next",
        "#!/usr/bin/env node\nconsole.log('next');\n",
    )?;
    write_stub_node_package(
        root,
        "packages/ui/node_modules/@storybook/react",
        "@storybook/react",
    )?;
    write_file(
        root,
        "packages/ui/node_modules/.bin/storybook",
        "#!/usr/bin/env node\nconsole.log('storybook');\n",
    )?;

    Ok(())
}

fn write_stub_node_package(root: &Path, dir: &str, name: &str) -> io::Result<()> {
    write_file(
        root,
        &format!("{dir}/package.json"),
        format!(
            r#"{{"name":"{name}","version":"1.0.0","type":"module","main":"index.js","types":"index.d.ts"}}"#
        ),
    )?;
    write_file(
        root,
        &format!("{dir}/index.js"),
        format!("export const pkgName = '{name}';\n"),
    )?;
    write_file(
        root,
        &format!("{dir}/index.d.ts"),
        "export declare const pkgName: string;\n",
    )
}
