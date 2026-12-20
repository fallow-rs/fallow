use fallow_output::host::HostContext;
use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--wire")])
    {
        return match fallow_coverage_runner::serve(
            std::io::stdin().lock(),
            std::io::stdout().lock(),
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                use std::io::Write as _;
                let _ = writeln!(std::io::stderr(), "{err}");
                ExitCode::FAILURE
            }
        };
    }
    let host = std::env::var("FALLOW_HOST_CONTEXT")
        .ok()
        .and_then(|raw| serde_json::from_str::<HostContext>(&raw).ok());
    let Some(host) = host.filter(|host| {
        host.protocol == fallow_process::extension::PROTOCOL_VERSION
            && host.core_version == env!("CARGO_PKG_VERSION")
            && host.core_path.is_absolute()
            && host.root.is_absolute()
    }) else {
        let _ = std::io::Write::write_all(
            &mut std::io::stderr(),
            b"Missing or incompatible FALLOW_HOST_CONTEXT. Run this command through fallow.\n",
        );
        return fallow_output::exit_code::exit_invalid_input();
    };
    let code = fallow_coverage_runner::main_from_args(std::env::args_os().skip(1).collect(), host);
    fallow_output::host::sink::finish_stdout(code)
}
