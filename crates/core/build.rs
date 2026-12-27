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
        let source = format!("{DIRECTORY}/{name}");
        println!("cargo:rerun-if-changed={source}");
        // Relative includes keep checkout paths out of the generated source.
        fs::copy(source, out.join(&name))?;
        writeln!(file, "({name:?}, include_str!({name:?})),")?;
    }
    writeln!(file, "]")?;
    Ok(())
}
