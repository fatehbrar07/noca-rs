#![forbid(unsafe_code)]
use std::{
    env, io,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, ExitCode},
};

mod mcp;
mod native;
mod output;
mod registry;
mod routes;
mod vm;
fn execute() -> io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if let Some(words) = args.iter().map(|a| a.to_str()).collect::<Option<Vec<_>>>()
        && let Some(result) = native::dispatch(&words)
    {
        return result;
    }
    if let Some(path) = env::var_os("NOCA_RS_UPSTREAM") {
        let path = PathBuf::from(path);
        if !path.is_absolute() || path.canonicalize()? == env::current_exe()? {
            return Err(io::Error::other(
                "NOCA_RS_UPSTREAM must be an absolute path to a separate upstream executable",
            ));
        }
        return Err(Command::new(path)
            .args(args)
            .env_remove("NOCA_RS_UPSTREAM")
            .exec());
    }
    Err(io::Error::other(
        "command not ported. Set NOCA_RS_UPSTREAM to the absolute path of the trusted upstream noca executable for compatibility mode",
    ))
}
pub fn run() -> ExitCode {
    match execute() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}
