use std::path::PathBuf;

#[path = "build/embed_skills.rs"]
mod embed_skills;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?);
    embed_skills::generate(&output)
}
