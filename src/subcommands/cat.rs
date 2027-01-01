use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use clap::{ArgMatches, CommandFactory, Parser, ValueEnum};

use crate::cli::{Call, Opt, Width};
use crate::color::ColorMode;
use crate::config::Config;
use crate::delta::State;
use crate::features::diff_line_metadata::{self, DiffLineMetadata};
use crate::features::hyperlinks;
use crate::handlers::draw;
use crate::paint::{BgFillMethod, BgShouldFill, Painter, StyleSectionSpecifier};
use crate::style::Style;

/// Arguments for `delta cat`.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "delta cat",
    bin_name = "delta cat",
    about = "Syntax-highlight files or stdin"
)]
pub struct CatArgs {
    /// Line range(s) to output (1-indexed inclusive: N, M:N, M:, :N, or M:+K).
    #[arg(long = "lines", value_name = "SPEC")]
    pub lines: Vec<LineRange>,

    /// Line range(s) to highlight (same syntax as --lines).
    #[arg(short = 'H', long = "highlight-lines", value_name = "SPEC")]
    pub highlight_lines: Vec<LineRange>,

    /// Language extension or name for syntax highlighting.
    #[arg(short = 'l', long = "language", value_name = "LANG")]
    pub language: Option<String>,

    /// File name to show in headers, syntax detection, and OSC 1717 records.
    #[arg(long = "file-name", value_name = "NAME")]
    pub file_name: Option<String>,

    /// When to use color: auto (when stdout is a terminal), always, or never. Without color,
    /// file contents are output unchanged. The file header and line numbers are output unless
    /// --color-only is set or auto finds that stdout is not a terminal.
    #[arg(long = "color", value_name = "WHEN", value_enum, default_value_t = ColorWhen::Auto)]
    pub color: ColorWhen,

    /// Render a markdown file, rather than syntax-highlighting its source. On by default, unless
    /// the features contain -render-markdown. Markdown is rendered only with color, and not with
    /// --lines or --highlight-lines.
    #[arg(
        long = "render-markdown",
        action = clap::ArgAction::Set,
        num_args(0..=1),
        require_equals(true),
        default_missing_value("true"),
        value_name = "BOOL"
    )]
    pub render_markdown: Option<bool>,

    /// Files to display (reads stdin when empty or "-").
    pub files: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ColorWhen {
    Auto,
    Always,
    Never,
}

/// What `delta cat` adds to file contents.
#[derive(Debug, Clone, Copy)]
struct Output {
    color: bool,
    /// File header and line numbers.
    decorations: bool,
}

impl Output {
    fn new(color: ColorWhen, color_only: bool, stdout_is_term: bool) -> Self {
        let (color, decorations) = match color {
            ColorWhen::Always => (true, true),
            ColorWhen::Never => (false, true),
            ColorWhen::Auto => (stdout_is_term, stdout_is_term),
        };
        Self {
            color,
            decorations: decorations && !color_only,
        }
    }
}

/// An inclusive 1-based line range (`start..=end`, or `start..` when `end` is `None`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineRange {
    pub start: usize,
    pub end: Option<usize>,
}

impl LineRange {
    pub fn contains(&self, lineno: usize) -> bool {
        lineno >= self.start && self.end.is_none_or(|end| lineno <= end)
    }
}

impl FromStr for LineRange {
    type Err = String;

    fn from_str(spec: &str) -> Result<Self, Self::Err> {
        let spec = spec.trim();
        if spec.is_empty() {
            return Err("empty line range".to_owned());
        }
        if let Some((left, right)) = spec.split_once(':') {
            let start = if left.is_empty() {
                1
            } else {
                parse_positive_lineno(left, spec)?
            };
            let end = if right.is_empty() {
                None
            } else if let Some(offset_str) = right.strip_prefix('+') {
                let offset: usize = offset_str
                    .parse()
                    .map_err(|_| format!("invalid line range '{spec}'"))?;
                Some(start.saturating_add(offset))
            } else {
                let end = parse_positive_lineno(right, spec)?;
                if end < start {
                    return Err(format!("invalid line range '{spec}': end before start"));
                }
                Some(end)
            };
            Ok(LineRange { start, end })
        } else {
            let n = parse_positive_lineno(spec, spec)?;
            Ok(LineRange {
                start: n,
                end: Some(n),
            })
        }
    }
}

fn parse_positive_lineno(s: &str, full: &str) -> Result<usize, String> {
    let n: usize = s
        .parse()
        .map_err(|_| format!("invalid line range '{full}'"))?;
    if n == 0 {
        return Err(format!(
            "invalid line range '{full}': line numbers start at 1"
        ));
    }
    Ok(n)
}

fn max_end(ranges: &[LineRange]) -> Option<usize> {
    if ranges.is_empty() {
        return None;
    }
    let mut max = 0usize;
    for r in ranges {
        max = max.max(r.end?);
    }
    Some(max)
}

/// Check if `args` invokes `delta [DELTA_OPTIONS] cat [CAT_OPTIONS] [FILE]...`.
///
/// Stops scanning at `--`, so `delta -- cat other` diffs files named `cat` and `other`.
/// Also verifies that `args[..cat_pos]` is valid delta options with no positional file,
/// so `delta --syntax-theme cat a b` and `delta a cat` are not mistaken for `delta cat`.
pub fn extract(args: &[OsString]) -> Option<Call<ArgMatches>> {
    extract_subcommand(args, "cat", Call::Cat)
}

/// Check if `args` invokes `delta [DELTA_OPTIONS] <name> [ARGS]...`, as [`extract`] does for
/// `cat`, giving `make` delta's options and the subcommand's arguments, parsed as `T`.
pub(crate) fn extract_subcommand<T: Parser>(
    args: &[OsString],
    name: &str,
    make: impl FnOnce(ArgMatches, T) -> Call<ArgMatches>,
) -> Option<Call<ArgMatches>> {
    for (pos, arg) in args.iter().enumerate().skip(1) {
        if arg == "--" {
            return None;
        }
        if arg != name {
            continue;
        }
        let matches = match Opt::command().try_get_matches_from(&args[..pos]) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if matches.get_one::<PathBuf>("minus_file").is_some() {
            return None;
        }
        let argv = std::iter::once(OsString::from(format!("delta {name}")))
            .chain(args[pos + 1..].iter().cloned());
        match T::try_parse_from(argv) {
            Ok(parsed) => return Some(make(matches, parsed)),
            Err(e) if e.kind() == clap::error::ErrorKind::DisplayHelp => {
                return Some(Call::Help(e.to_string()));
            }
            Err(e) if e.kind() == clap::error::ErrorKind::DisplayVersion => {
                return Some(Call::Version(e.to_string()));
            }
            Err(e) => {
                #[cfg(not(test))]
                e.exit();
                #[cfg(test)]
                panic!("delta {name} argument error: {}", e);
            }
        }
    }
    None
}

pub fn run(
    args: &CatArgs,
    config: &Config,
    render_markdown_enabled: bool,
    color_mode: ColorMode,
    writer: &mut dyn Write,
) -> io::Result<i32> {
    let output = Output::new(args.color, config.color_only, io::stdout().is_terminal());
    let md = DiffLineMetadata::from_env();
    if md.is_some() {
        let handshake = diff_line_metadata::handshake();
        if !handshake.is_empty() {
            writeln!(writer, "{handshake}")?;
        }
    }

    let stdin_path = PathBuf::from("-");
    let paths = if args.files.is_empty() {
        std::slice::from_ref(&stdin_path)
    } else {
        &args.files[..]
    };

    let mut exit_code = 0;
    for (idx, path) in paths.iter().enumerate() {
        if idx > 0 && output.decorations {
            writeln!(writer)?;
        }
        if path.as_os_str() == "-" {
            let display_name = args.file_name.as_deref();
            if can_render_markdown(output, render_markdown_enabled, args, display_name) {
                let mut content = String::new();
                io::stdin().read_to_string(&mut content)?;
                render_source(
                    &content,
                    display_name,
                    None,
                    args,
                    config,
                    output,
                    color_mode,
                    md.as_ref(),
                    true,
                    writer,
                )?;
            } else if output.color {
                render_code_reader(
                    io::stdin().lock(),
                    display_name,
                    None,
                    args,
                    config,
                    output,
                    md.as_ref(),
                    writer,
                )?;
            } else {
                render_plain(
                    io::stdin().lock(),
                    display_name,
                    args,
                    config,
                    output,
                    md.as_ref(),
                    writer,
                )?;
            }
            continue;
        }
        let display_name = args
            .file_name
            .as_deref()
            .map(str::to_owned)
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let abs_path = fs::canonicalize(path).ok();
        let can_use_markdown =
            can_render_markdown(output, render_markdown_enabled, args, Some(&display_name));

        if can_use_markdown {
            match fs::read_to_string(path) {
                Ok(content) => {
                    render_source(
                        &content,
                        Some(&display_name),
                        abs_path.as_deref(),
                        args,
                        config,
                        output,
                        color_mode,
                        md.as_ref(),
                        true,
                        writer,
                    )?;
                }
                Err(err) => {
                    eprintln!("delta cat: {}: {}", path.display(), err);
                    exit_code = 2;
                }
            }
        } else {
            match fs::File::open(path) {
                Ok(file) if file.metadata().is_ok_and(|m| m.is_dir()) => {
                    eprintln!("delta cat: {}: Is a directory", path.display());
                    exit_code = 2;
                }
                Ok(file) if output.color => {
                    render_code_reader(
                        BufReader::new(file),
                        Some(&display_name),
                        abs_path.as_deref(),
                        args,
                        config,
                        output,
                        md.as_ref(),
                        writer,
                    )?;
                }
                Ok(file) => {
                    render_plain(
                        BufReader::new(file),
                        Some(&display_name),
                        args,
                        config,
                        output,
                        md.as_ref(),
                        writer,
                    )?;
                }
                Err(err) => {
                    eprintln!("delta cat: {}: {}", path.display(), err);
                    exit_code = 2;
                }
            }
        }
    }
    Ok(exit_code)
}

/// Write the selected lines' bytes unchanged, preceded by an uncolored header and line numbers
/// when `output.decorations` is set.
fn render_plain<R: BufRead>(
    mut reader: R,
    display_name: Option<&str>,
    args: &CatArgs,
    config: &Config,
    output: Output,
    md: Option<&DiffLineMetadata>,
    writer: &mut dyn Write,
) -> io::Result<()> {
    if output.decorations {
        if let Some(name) = display_name {
            write_file_header(name, None, config, false, md, writer)?;
        }
    }
    let osc_file = display_name.unwrap_or("");
    let stop_after = max_end(&args.lines);
    let mut line = Vec::new();
    let mut lineno = 0usize;
    while stop_after.is_none_or(|end| lineno < end) {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        lineno += 1;
        if !(args.lines.is_empty() || args.lines.iter().any(|r| r.contains(lineno))) {
            continue;
        }
        if let Some(m) = md {
            writer.write_all(m.osc_for_cat_line(lineno, osc_file).as_bytes())?;
        }
        if output.decorations && config.line_numbers {
            write!(writer, "{lineno:>4} │ ")?;
        }
        writer.write_all(&line)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render_source(
    content: &str,
    display_name: Option<&str>,
    abs_path: Option<&Path>,
    args: &CatArgs,
    config: &Config,
    output: Output,
    color_mode: ColorMode,
    md: Option<&DiffLineMetadata>,
    render_markdown_enabled: bool,
    writer: &mut dyn Write,
) -> io::Result<()> {
    #[cfg(feature = "tui")]
    if render_markdown_enabled
        && args.lines.is_empty()
        && args.highlight_lines.is_empty()
        && is_markdown(args.language.as_deref(), display_name)
    {
        return render_markdown_output(
            content,
            display_name,
            abs_path,
            config,
            output,
            color_mode,
            md,
            writer,
        );
    }
    #[cfg(not(feature = "tui"))]
    let _ = (color_mode, render_markdown_enabled);

    render_code_reader(
        io::Cursor::new(content.as_bytes()),
        display_name,
        abs_path,
        args,
        config,
        output,
        md,
        writer,
    )
}

fn can_render_markdown(
    output: Output,
    render_markdown_enabled: bool,
    args: &CatArgs,
    display_name: Option<&str>,
) -> bool {
    cfg!(feature = "tui")
        && output.color
        && render_markdown_enabled
        && args.lines.is_empty()
        && args.highlight_lines.is_empty()
        && is_markdown(args.language.as_deref(), display_name)
}

fn is_markdown(language: Option<&str>, display_name: Option<&str>) -> bool {
    if let Some(lang) = language {
        return matches!(lang.to_ascii_lowercase().as_str(), "md" | "markdown");
    }
    let Some(name) = display_name else {
        return false;
    };
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown"))
}

fn write_file_header(
    display_name: &str,
    abs_path: Option<&Path>,
    config: &Config,
    color: bool,
    md: Option<&DiffLineMetadata>,
    writer: &mut dyn Write,
) -> io::Result<()> {
    if config.file_style.is_omitted {
        return Ok(());
    }
    let formatted_name = if config.hyperlinks {
        if let Some(abs) = abs_path {
            hyperlinks::format_osc8_file_hyperlink(abs, None, display_name, config).into_owned()
        } else {
            display_name.to_owned()
        }
    } else {
        display_name.to_owned()
    };
    write_styled_file_header(
        display_name,
        &formatted_name,
        config.file_style,
        &config.decorations_width,
        color,
        md,
        writer,
    )
}

/// The file header of `display_name`, shown as `formatted_name`, in `file_style`, as wide as
/// `decorations_width` makes its decoration.
pub(crate) fn write_styled_file_header(
    display_name: &str,
    formatted_name: &str,
    file_style: Style,
    decorations_width: &Width,
    color: bool,
    md: Option<&DiffLineMetadata>,
    writer: &mut dyn Write,
) -> io::Result<()> {
    let (mut draw_fn, pad, decoration_ansi_term_style) =
        draw::get_draw_function(file_style.decoration_style);
    let (text_style, decoration_ansi_term_style) = if color {
        (file_style, decoration_ansi_term_style)
    } else {
        (Style::new(), ansi_term::Style::new())
    };
    let osc = md.map_or(String::new(), |m| m.osc_for_file_header(display_name));
    diff_line_metadata::write_with_header_osc(writer, &osc, |w| {
        draw_fn(
            w,
            &format!("{}{}", formatted_name, if pad { " " } else { "" }),
            &format!("{}{}", display_name, if pad { " " } else { "" }),
            "",
            decorations_width,
            text_style,
            decoration_ansi_term_style,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn render_code_reader<R: BufRead>(
    mut reader: R,
    display_name: Option<&str>,
    abs_path: Option<&Path>,
    args: &CatArgs,
    config: &Config,
    output: Output,
    md: Option<&DiffLineMetadata>,
    writer: &mut dyn Write,
) -> io::Result<()> {
    if output.decorations {
        if let Some(name) = display_name {
            write_file_header(name, abs_path, config, true, md, writer)?;
        }
    }

    let mut first_line = String::new();
    let has_first_line = reader.read_line(&mut first_line)? > 0;

    let mut painter = Painter::new(writer, config);
    if let Some(lang) = args.language.as_deref() {
        if let Some(syntax) = config.syntax_set.find_syntax_by_token(lang) {
            painter.syntax = syntax;
        } else {
            painter.set_syntax(Some(&format!("file.{lang}")));
        }
    } else {
        painter.set_syntax_with_first_line(
            display_name,
            has_first_line.then_some(first_line.as_str()),
        );
    }
    painter.set_highlighter();

    if !has_first_line {
        return Ok(());
    }

    let osc_file = display_name.unwrap_or("");
    let stop_after = max_end(&args.lines);
    let mut lineno = 0usize;
    let mut raw_line = first_line;
    let mut have_line = true;

    while stop_after.is_none_or(|end| lineno < end) {
        if have_line {
            have_line = false;
        } else {
            raw_line.clear();
            let n = reader.read_line(&mut raw_line)?;
            if n == 0 {
                break;
            }
        }
        lineno += 1;
        // Normalize CRLF -> LF and ensure trailing newline for Painter.
        if raw_line.ends_with("\r\n") {
            raw_line.truncate(raw_line.len() - 2);
            raw_line.push('\n');
        } else if !raw_line.ends_with('\n') {
            raw_line.push('\n');
        }

        let selected = args.lines.is_empty() || args.lines.iter().any(|r| r.contains(lineno));
        if !selected {
            if let Some(highlighter) = painter.highlighter.as_mut() {
                let _ = highlighter.highlight_line(&raw_line, &config.syntax_set);
            }
            continue;
        }

        let highlighted = args.highlight_lines.iter().any(|r| r.contains(lineno));
        let (style, bg_fill) = if highlighted {
            (
                config.cat_highlight_line_style,
                BgShouldFill::With(BgFillMethod::TryAnsiSequence),
            )
        } else {
            (config.zero_style, BgShouldFill::No)
        };

        if let Some(m) = md {
            painter
                .output_buffer
                .push_str(&m.osc_for_cat_line(lineno, osc_file));
        }

        if output.decorations && config.line_numbers {
            let num_text = format!("{lineno:>4}");
            let painted_num = config.line_numbers_zero_style.paint(&num_text).to_string();
            let linked_num = if config.hyperlinks {
                if let Some(abs) = abs_path {
                    hyperlinks::format_osc8_file_hyperlink(abs, Some(lineno), &painted_num, config)
                        .into_owned()
                } else {
                    painted_num
                }
            } else {
                painted_num
            };
            painter.output_buffer.push_str(&line_number_gutter(
                &linked_num,
                config.line_numbers_style_leftright.plus,
            ));
        }

        painter.syntax_highlight_and_paint_line(
            &raw_line,
            StyleSectionSpecifier::Style(style),
            State::Cat,
            bg_fill,
        );
        painter.emit()?;
    }

    Ok(())
}

/// The columns of the line-number gutter [`line_number_gutter`] draws, for a line number of at
/// most four digits.
pub(crate) const LINE_NUMBER_GUTTER_WIDTH: usize = 7;

/// The gutter drawn before a line when line numbers are on: `number`, the line's number as drawn,
/// four columns wide, and a separator in `separator_style`, delta's `line-numbers-right-style`.
pub(crate) fn line_number_gutter(number: &str, separator_style: Style) -> String {
    let separator = separator_style.paint("│");
    format!("{number} {separator} ")
}

#[cfg(feature = "tui")]
#[allow(clippy::too_many_arguments)]
fn render_markdown_output(
    content: &str,
    display_name: Option<&str>,
    abs_path: Option<&Path>,
    config: &Config,
    output: Output,
    color_mode: ColorMode,
    md: Option<&DiffLineMetadata>,
    writer: &mut dyn Write,
) -> io::Result<()> {
    use std::convert::TryFrom;

    use pulldown_cmark::{Options, Parser};
    use pulldown_cmark_mdcat::resources::NoopResourceHandler;
    use pulldown_cmark_mdcat::terminal::{TerminalProgram, TerminalSize};
    use pulldown_cmark_mdcat::{CodeBlockWidth, Environment, HeadingRules, Settings, Theme};

    if output.decorations {
        if let Some(name) = display_name {
            write_file_header(name, abs_path, config, true, md, writer)?;
        }
    }

    let width = match config.decorations_width {
        Width::Fixed(w) => w,
        Width::Variable => config.available_terminal_width,
    };
    let options = Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let parser = Parser::new_ext(content, options);
    let settings = Settings {
        terminal_capabilities: TerminalProgram::Ansi.capabilities(),
        terminal_size: TerminalSize {
            columns: u16::try_from(width).unwrap_or(u16::MAX),
            ..TerminalSize::default()
        },
        syntax_set: &config.syntax_set,
        syntax_theme: config.syntax_theme.clone().unwrap_or_default(),
        theme: if matches!(color_mode, ColorMode::Light) {
            Theme::light()
        } else {
            Theme::dark()
        },
        heading_rules: HeadingRules::default(),
        code_block_width: CodeBlockWidth::Variable,
        tab_width: u8::try_from(config.tab_cfg.width()).unwrap_or(8),
        hard_breaks: true,
    };
    let base_dir = abs_path
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let md_env = Environment::for_local_directory(&base_dir)
        .map_err(|e| io::Error::other(format!("markdown environment: {e}")))?;

    let mut out = Vec::new();
    if md.is_some() {
        let file_path = display_name.unwrap_or("");
        pulldown_cmark_mdcat::push_tty_with_line_metadata(
            &settings,
            &md_env,
            &NoopResourceHandler,
            &mut out,
            content,
            file_path,
            parser.into_offset_iter(),
        )
        .map_err(|e| io::Error::other(format!("markdown renderer: {e}")))?;
    } else {
        pulldown_cmark_mdcat::push_tty(&settings, &md_env, &NoopResourceHandler, &mut out, parser)
            .map_err(|e| io::Error::other(format!("markdown renderer: {e}")))?;
    }

    let rendered = String::from_utf8(out)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("markdown UTF-8: {e}")))?;
    // Strip mdcat's own handshake line since `run` already emitted the handshake once.
    let rendered = if md.is_some() {
        rendered
            .strip_prefix("\x1b]1717;1\x1b\\\n")
            .unwrap_or(&rendered)
    } else {
        &rendered
    };
    if config.hyperlinks {
        writer.write_all(rendered.as_bytes())
    } else {
        let stripped = strip_osc8_hyperlinks(rendered);
        writer.write_all(stripped.as_bytes())
    }
}

/// Remove OSC 8 hyperlink open/close sequences (`\x1b]8;...;...\x1b\\` or `\x07`) while keeping
/// the visible link text intact.
#[cfg(feature = "tui")]
fn strip_osc8_hyperlinks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find("\x1b]8;") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + 4..];
        // Look for BEL only as far as ST: rendered markdown rarely has a BEL, so looking for one
        // to the end of `s` at every link would take time quadratic in the length of a file.
        let st = after.find("\x1b\\");
        let bel = after[..st.unwrap_or(after.len())].find('\x07');
        rest = match (bel, st) {
            (Some(i), _) => &after[i + 1..],
            (None, Some(i)) => &after[i + 2..],
            (None, None) => "",
        };
    }
    out.push_str(rest);
    out
}

#[cfg(all(test, feature = "tui"))]
mod tests {
    use super::*;

    #[test]
    fn test_strip_osc8_hyperlinks() {
        for (input, expected) in [
            ("", ""),
            ("no links \x1b[1mbold\x1b[0m", "no links \x1b[1mbold\x1b[0m"),
            // Terminated by ST
            ("a \x1b]8;;http://x\x1b\\b\x1b]8;;\x1b\\ c", "a b c"),
            // Terminated by BEL
            ("a \x1b]8;;http://x\x07b\x1b]8;;\x07 c", "a b c"),
            // Each link ends at whichever terminator comes first
            ("\x1b]8;;x\x07b\x1b]8;;\x1b\\ c", "b c"),
            ("\x1b]8;;x\x1b\\b\x1b]8;;\x07 c", "b c"),
            // A BEL in the text after a link stays
            ("\x1b]8;;x\x1b\\b\x07\x1b]8;;\x1b\\ \x07c", "b\x07 \x07c"),
            // Not terminated
            ("a \x1b]8;;http://x", "a "),
        ] {
            assert_eq!(strip_osc8_hyperlinks(input), expected, "{input:?}");
        }
    }
}
