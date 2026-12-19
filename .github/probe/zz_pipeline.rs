//! Runs the routine of `full_pipeline_10_files` or `full_pipeline_100_files` under callgrind.
#![allow(warnings, clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
use tempfile::TempDir;
#[path = "../benches/helpers.rs"]
mod helpers;
mod cg { include!("zz_cg.inc"); }
struct ConfigInput {
    _temp_dir: TempDir,
    config: fallow_config::ResolvedConfig,
}

fn create_full_pipeline_input() -> ConfigInput {
    let temp_dir = tempfile::Builder::new()
        .prefix("fallow-bench-project-")
        .tempdir()
        .unwrap();
    let root = temp_dir.path().to_path_buf();
    std::fs::create_dir_all(root.join("src")).unwrap();

    std::fs::write(
        root.join("package.json"),
        r#"{"name": "bench-project", "main": "src/index.ts", "dependencies": {"react": "^18"}}"#,
    )
    .unwrap();

    for i in 0..10 {
        let content = format!(
            r"
export const value{i} = {i};
export function fn{i}() {{ return {i}; }}
export type Type{i} = {{ value: number }};
"
        );
        std::fs::write(root.join(format!("src/module{i}.ts")), content).unwrap();
    }

    let imports: Vec<String> = (0..5)
        .map(|i| format!("import {{ value{i} }} from './module{i}';"))
        .collect();
    let uses: Vec<String> = (0..5).map(|i| format!("console.log(value{i});")).collect();
    std::fs::write(
        root.join("src/index.ts"),
        format!("{}\n{}\n", imports.join("\n"), uses.join("\n")),
    )
    .unwrap();

    let config = helpers::create_test_config(root);

    ConfigInput {
        _temp_dir: temp_dir,
        config,
    }
}
fn main() {
    let files: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    let n: usize = std::env::args().nth(2).unwrap().parse().unwrap();
    for i in 0..n + 5 {
        let input = if files == 10 {
            create_full_pipeline_input()
        } else {
            let (temp_dir, config) = helpers::create_synthetic_project("100", files);
            ConfigInput { _temp_dir: temp_dir, config }
        };
        cg::measured(&format!("run{i}"), || helpers::analyze(&input.config));
    }
}
