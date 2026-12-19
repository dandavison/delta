use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

pub fn is_rgi(arg: &OsStr) -> bool {
    arg == "rgi"
}

pub fn main(args: impl IntoIterator<Item = OsString>) -> i32 {
    let args: Vec<OsString> = args.into_iter().collect();
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("delta"));
    let host = rgi::Host {
        callback_argv: vec![exe.clone().into(), OsString::from("rgi")],
        delta_exe: exe,
    };

    let result = if args
        .first()
        .and_then(|s| s.to_str())
        .is_some_and(rgi::is_internal_callback)
    {
        rgi::run(args, host)
    } else {
        let env = crate::env::DeltaEnv::init();
        let opt = crate::cli::Opt::for_rgi(&env);
        // fzf runs the deltas that render results and previews with their output to pipes.
        if let Some(mode) = crate::options::theme::terminal_color_mode_for_child_deltas(&opt) {
            std::env::set_var(crate::env::DELTA_TERMINAL_COLOR_MODE, mode);
        }
        let has_rgi_section = opt
            .git_config
            .as_ref()
            .is_some_and(|gc| gc.has_feature("rgi"));
        let editor = opt
            .rgi_editor
            .filter(|s| !s.is_empty())
            .or_else(|| std::env::var("RGI_EDITOR").ok().filter(|s| !s.is_empty()))
            .or_else(|| Some("delta".to_string()));
        let options = rgi::Options {
            preview_window: opt.rgi_preview_window,
            editor,
            alt_editor: opt.rgi_alt_editor,
            fzf_opts: opt.rgi_fzf_opts,
            preview_raw: if opt.rgi_preview_raw {
                Some(true)
            } else {
                None
            },
            delta_feature: has_rgi_section.then(|| "rgi".to_string()),
        };
        rgi::run_with_options(args, host, options)
    };

    match result {
        Ok(code) => code,
        Err(err) => {
            eprintln!("delta rgi: {err}");
            2
        }
    }
}
