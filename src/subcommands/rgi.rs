use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

pub fn is_rgi(arg: &OsStr) -> bool {
    arg == "rgi"
}

pub fn main(args: impl IntoIterator<Item = OsString>) -> i32 {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("delta"));
    let host = rgi::Host {
        callback_argv: vec![exe.clone().into(), OsString::from("rgi")],
        delta_exe: exe,
    };
    match rgi::run(args, host) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("delta rgi: {err}");
            2
        }
    }
}
