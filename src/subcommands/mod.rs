// internal subcommands:
pub mod cat;
#[cfg(feature = "tui")]
pub mod filter;
pub mod generate_completion;
#[cfg(feature = "tui")]
pub mod gitu;
pub mod list_syntax_themes;
pub mod parse_ansi;
#[cfg(feature = "rgi")]
pub mod rgi;
mod sample_diff;
pub mod show_colors;
pub mod show_config;
pub mod show_syntax_themes;
pub mod show_themes;

// start external processes, e.g. `git diff` or `rg`, output is read by delta
pub mod diff;
mod external;
pub(crate) use external::extract;
pub(crate) use external::SubCmdKind;
pub(crate) use external::SubCommand;
pub(crate) use external::SUBCOMMANDS;
