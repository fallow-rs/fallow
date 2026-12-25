//! Writes to stderr that ignore a failure.
//!
//! `eprintln!` and `eprint!` panic when stderr is a closed pipe or a full disk.
//! A message that nobody can read must not change the exit code of a run or
//! stop the report on stdout.

use std::fmt::Arguments;
use std::io::Write as _;

/// Write `args` to stderr and ignore a failed write.
pub fn write_stderr(args: Arguments<'_>) {
    let _ = std::io::stderr().lock().write_fmt(args);
}

/// Write `args` and a newline to stderr and ignore a failed write.
pub fn write_stderr_line(args: Arguments<'_>) {
    write_stderr(format_args!("{args}\n"));
}

/// Drop-in replacement for `eprint!` that ignores a failed write.
#[macro_export]
macro_rules! errprint {
    ($($arg:tt)*) => {
        $crate::stderr::write_stderr(::std::format_args!($($arg)*))
    };
}

/// Drop-in replacement for `eprintln!` that ignores a failed write.
#[macro_export]
macro_rules! errln {
    () => {
        $crate::stderr::write_stderr_line(::std::format_args!(""))
    };
    ($($arg:tt)*) => {
        $crate::stderr::write_stderr_line(::std::format_args!($($arg)*))
    };
}
