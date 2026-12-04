use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::PathBuf;

pub fn should_handle_rg(args: &[OsString]) -> bool {
    if args.get(1).and_then(|s| s.to_str()) != Some("rg") {
        return false;
    }
    if args
        .get(2)
        .and_then(|s| s.to_str())
        .is_some_and(rgi::is_internal_callback)
    {
        return true;
    }
    std::io::stdout().is_terminal()
}

pub fn main(args: impl IntoIterator<Item = OsString>) -> i32 {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("delta"));
    let host = rgi::Host {
        callback_argv: vec![exe.clone().into(), OsString::from("rg")],
        delta_exe: exe,
    };
    match rgi::run(args, host) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("delta rg: {err}");
            2
        }
    }
}
