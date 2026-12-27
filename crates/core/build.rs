use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

const DIRECTORY: &str = "src/plugins/bundled";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed={DIRECTORY}");
    let mut names = Vec::new();
    for entry in fs::read_dir(DIRECTORY)? {
        let entry = entry?;
        if entry.path().extension().is_some_and(|ext| ext == "json") && entry.metadata()?.is_file()
        {
            names.push(
                entry
                    .file_name()
                    .into_string()
                    .map_err(|_| "plugin file name must be UTF-8")?,
            );
        }
    }
    names.sort_unstable();

    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?);
    let mut file = fs::File::create(out.join("bundled_plugins.rs"))?;
    writeln!(file, "&[")?;
    for name in names {
        println!("cargo:rerun-if-changed={DIRECTORY}/{name}");
        writeln!(
            file,
            r#"({name:?}, include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/{DIRECTORY}/", {name:?}))),"#
        )?;
    }
    writeln!(file, "]")?;
    Ok(())
}
