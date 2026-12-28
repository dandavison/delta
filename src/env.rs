use std::env;

const COLORTERM: &str = "COLORTERM";
const COLUMNS: &str = "COLUMNS";
const BAT_THEME: &str = "BAT_THEME";
const GIT_CONFIG_PARAMETERS: &str = "GIT_CONFIG_PARAMETERS";
const GIT_PREFIX: &str = "GIT_PREFIX";
const DELTA_FEATURES: &str = "DELTA_FEATURES";
const DELTA_NAVIGATE: &str = "DELTA_NAVIGATE";
const DELTA_EXPERIMENTAL_MAX_LINE_DISTANCE_FOR_NAIVELY_PAIRED_LINES: &str =
    "DELTA_EXPERIMENTAL_MAX_LINE_DISTANCE_FOR_NAIVELY_PAIRED_LINES";
const DELTA_PAGER: &str = "DELTA_PAGER";
pub const DELTA_TERMINAL_COLOR_MODE: &str = "DELTA_TERMINAL_COLOR_MODE";

#[derive(Default, Clone)]
pub struct DeltaEnv {
    pub bat_theme: Option<String>,
    pub colorterm: Option<String>,
    pub columns: Option<String>,
    pub current_dir: Option<std::path::PathBuf>,
    pub experimental_max_line_distance_for_naively_paired_lines: Option<String>,
    pub features: Option<String>,
    pub git_config_parameters: Option<String>,
    pub git_prefix: Option<String>,
    pub hostname: Option<String>,
    pub navigate: Option<String>,
    pub pagers: (Option<String>, Option<String>),
    /// The terminal's background, `dark` or `light`, as told by a process that could ask the
    /// terminal when this one cannot.
    pub terminal_color_mode: Option<String>,
}

impl DeltaEnv {
    /// Create a structure with current environment variable
    pub fn init() -> Self {
        let bat_theme = env::var(BAT_THEME).ok();
        let colorterm = env::var(COLORTERM).ok();
        let columns = env::var(COLUMNS).ok();
        let experimental_max_line_distance_for_naively_paired_lines =
            env::var(DELTA_EXPERIMENTAL_MAX_LINE_DISTANCE_FOR_NAIVELY_PAIRED_LINES).ok();
        let features = env::var(DELTA_FEATURES).ok();
        let git_config_parameters = env::var(GIT_CONFIG_PARAMETERS).ok();
        let git_prefix = env::var(GIT_PREFIX).ok();
        let hostname = hostname();
        let navigate = env::var(DELTA_NAVIGATE).ok();
        let terminal_color_mode = env::var(DELTA_TERMINAL_COLOR_MODE).ok();

        let current_dir = env::current_dir().ok();
        let pagers = (env::var(DELTA_PAGER).ok(), pager_from_bat_pager_or_pager());

        Self {
            bat_theme,
            colorterm,
            columns,
            current_dir,
            experimental_max_line_distance_for_naively_paired_lines,
            features,
            git_config_parameters,
            git_prefix,
            hostname,
            navigate,
            pagers,
            terminal_color_mode,
        }
    }
}

/// Return the pager command from BAT_PAGER or PAGER, including its arguments.
///
/// `bat::config::get_pager_executable` validates the command and substitutes `less` for pagers
/// such as `more` and `most` that do not support colors, but it returns the executable only. So
/// we return the full command from the environment unless bat substituted the executable.
fn pager_from_bat_pager_or_pager() -> Option<String> {
    let executable = bat::config::get_pager_executable(None)?;
    match env::var("BAT_PAGER").or_else(|_| env::var("PAGER")) {
        Ok(command) if shell_words::split(&command).ok()?.first() == Some(&executable) => {
            Some(command)
        }
        _ => Some(executable),
    }
}

fn hostname() -> Option<String> {
    grep_cli::hostname().ok()?.to_str().map(|s| s.to_string())
}

#[cfg(test)]
pub mod tests {
    use super::DeltaEnv;
    use lazy_static::lazy_static;
    use std::env;
    use std::sync::{Arc, Mutex};

    lazy_static! {
        static ref ENV_ACCESS: Arc<Mutex<()>> = Arc::new(Mutex::new(()));
    }

    #[test]
    fn test_env_parsing() {
        let _guard = ENV_ACCESS.lock().unwrap();
        let feature = "Awesome Feature";
        env::set_var("DELTA_FEATURES", feature);
        let env = DeltaEnv::init();
        assert_eq!(env.features, Some(feature.into()));
        // otherwise `current_dir` is not used in the test cfg:
        assert_eq!(env.current_dir, env::current_dir().ok());
    }

    #[test]
    fn test_env_parsing_with_pager_set_to_bat() {
        let _guard = ENV_ACCESS.lock().unwrap();
        env::set_var("PAGER", "bat");
        let env = DeltaEnv::init();
        assert_eq!(
            env.pagers.1,
            Some("bat".into()),
            "Expected env.pagers.1 == Some(bat) but was {:?}",
            env.pagers.1
        );
    }

    #[test]
    fn test_env_parsing_with_pager_set_to_more() {
        let _guard = ENV_ACCESS.lock().unwrap();
        env::set_var("PAGER", "more");
        let env = DeltaEnv::init();
        assert_eq!(env.pagers.1, Some("less".into()));
    }

    #[test]
    fn test_env_parsing_with_pager_set_to_most() {
        let _guard = ENV_ACCESS.lock().unwrap();
        env::set_var("PAGER", "most");
        let env = DeltaEnv::init();
        assert_eq!(env.pagers.1, Some("less".into()));
    }

    #[test]
    fn test_env_parsing_with_pager_with_arguments() {
        let _guard = ENV_ACCESS.lock().unwrap();
        let pager = r#"/bin/sh -c "head -10000 | cat""#;
        env::set_var("PAGER", pager);
        let env = DeltaEnv::init();
        assert_eq!(env.pagers.1, Some(pager.into()));
    }
}
