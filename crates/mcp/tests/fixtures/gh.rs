//! The Windows stub reads the issue body from stdin before it prints the URL.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};

fn main() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(exe.with_file_name("gh-invocations.log"))?;
    writeln!(
        log,
        "{}",
        std::env::args().skip(1).collect::<Vec<_>>().join(" ")
    )?;
    let mut body = File::create(exe.with_file_name("gh-body.md"))?;
    io::copy(&mut io::stdin().lock(), &mut body)?;
    writeln!(
        io::stdout(),
        "https://github.com/fallow-rs/fallow/issues/4242"
    )
}
