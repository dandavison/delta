//! `delta filter`: print the lines of stdin that a delta tui pipeline app's filter keeps, in the
//! order the pipeline app lists them. A pipeline app's line ends with this command.

use std::ffi::OsString;
use std::io;

use clap::ArgMatches;

use crate::cli::Call;

/// Check if `args` invokes `delta [DELTA_OPTIONS] filter [FILTER_OPTIONS] [TERM]...`, as
/// [`super::cat::extract`] does for `delta cat`.
pub fn extract(args: &[OsString]) -> Option<Call<ArgMatches>> {
    super::cat::extract_subcommand(args, "filter", Call::Filter)
}

/// Filter stdin to stdout as `args` say; the exit code: 0 if a line is kept, 1 if none is, as for
/// grep and `fzf --filter`, else `error_exit_code`.
pub fn run(args: &::delta_tui::filter::Args, error_exit_code: i32) -> i32 {
    let dir = match std::env::current_dir() {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("{error}");
            return error_exit_code;
        }
    };
    match ::delta_tui::filter::run(args, io::stdin().lock(), io::stdout().lock(), &dir) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(error) => {
            eprintln!("{error}");
            error_exit_code
        }
    }
}
