use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use clap::{ArgMatches, CommandFactory, Parser};

use crate::cli::{Call, Opt, Width};
use crate::color::ColorMode;
use crate::config::Config;
use crate::delta::State;
use crate::features::diff_line_metadata::{self, DiffLineMetadata};
use crate::features::hyperlinks;
use crate::handlers::draw;
use crate::paint::{BgFillMethod, BgShouldFill, Painter, StyleSectionSpecifier};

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

    /// Files to display (reads stdin when empty or "-").
    pub files: Vec<PathBuf>,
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
    for (pos, arg) in args.iter().enumerate().skip(1) {
        if arg == "--" {
            return None;
        }
        if arg != "cat" {
            continue;
        }
        let matches = match Opt::command().try_get_matches_from(&args[..pos]) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if matches.get_one::<PathBuf>("minus_file").is_some() {
            return None;
        }
        let cat_argv =
            std::iter::once(OsString::from("delta cat")).chain(args[pos + 1..].iter().cloned());
        match CatArgs::try_parse_from(cat_argv) {
            Ok(cat_args) => return Some(Call::Cat(matches, cat_args)),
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
                panic!("delta cat argument error: {}", e);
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
    let md = DiffLineMetadata::from_env();
    if md.is_some() {
        let handshake = diff_line_metadata::handshake();
        if !handshake.is_empty() {
            writeln!(writer, "{handshake}")?;
        }
    }

    if args.files.is_empty() {
        let mut content = String::new();
        io::stdin().read_to_string(&mut content)?;
        render_source(
            &content,
            args.file_name.as_deref(),
            None,
            args,
            config,
            color_mode,
            md.as_ref(),
            render_markdown_enabled,
            writer,
        )?;
        return Ok(0);
    }

    let mut exit_code = 0;
    for (idx, path) in args.files.iter().enumerate() {
        if idx > 0 {
            writeln!(writer)?;
        }
        if path.as_os_str() == "-" {
            let mut content = String::new();
            io::stdin().read_to_string(&mut content)?;
            render_source(
                &content,
                args.file_name.as_deref(),
                None,
                args,
                config,
                color_mode,
                md.as_ref(),
                render_markdown_enabled,
                writer,
            )?;
            continue;
        }
        let display_name = args
            .file_name
            .as_deref()
            .map(str::to_owned)
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let abs_path = fs::canonicalize(path).ok();
        let can_use_markdown = render_markdown_enabled
            && args.lines.is_empty()
            && args.highlight_lines.is_empty()
            && is_markdown(args.language.as_deref(), Some(&display_name));

        if can_use_markdown {
            match fs::read_to_string(path) {
                Ok(content) => {
                    render_source(
                        &content,
                        Some(&display_name),
                        abs_path.as_deref(),
                        args,
                        config,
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
                Ok(file) => {
                    render_code_reader(
                        BufReader::new(file),
                        Some(&display_name),
                        abs_path.as_deref(),
                        args,
                        config,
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

#[allow(clippy::too_many_arguments)]
fn render_source(
    content: &str,
    display_name: Option<&str>,
    abs_path: Option<&Path>,
    args: &CatArgs,
    config: &Config,
    color_mode: ColorMode,
    md: Option<&DiffLineMetadata>,
    render_markdown_enabled: bool,
    writer: &mut dyn Write,
) -> io::Result<()> {
    #[cfg(feature = "gitu")]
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
            color_mode,
            md,
            writer,
        );
    }
    #[cfg(not(feature = "gitu"))]
    let _ = (color_mode, render_markdown_enabled);

    render_code_reader(
        io::Cursor::new(content.as_bytes()),
        display_name,
        abs_path,
        args,
        config,
        md,
        writer,
    )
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
    let (mut draw_fn, pad, decoration_ansi_term_style) =
        draw::get_draw_function(config.file_style.decoration_style);
    let osc = md.map_or(String::new(), |m| m.osc_for_file_header(display_name));
    diff_line_metadata::write_with_header_osc(writer, &osc, |w| {
        draw_fn(
            w,
            &format!("{}{}", formatted_name, if pad { " " } else { "" }),
            &format!("{}{}", display_name, if pad { " " } else { "" }),
            "",
            &config.decorations_width,
            config.file_style,
            decoration_ansi_term_style,
        )
    })
}

fn render_code_reader<R: BufRead>(
    mut reader: R,
    display_name: Option<&str>,
    abs_path: Option<&Path>,
    args: &CatArgs,
    config: &Config,
    md: Option<&DiffLineMetadata>,
    writer: &mut dyn Write,
) -> io::Result<()> {
    if let Some(name) = display_name {
        write_file_header(name, abs_path, config, md, writer)?;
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

    loop {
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
        if let Some(end) = stop_after {
            if lineno > end {
                break;
            }
        }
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

        if config.line_numbers {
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
            let sep = config
                .line_numbers_style_leftright
                .plus
                .paint("│")
                .to_string();
            painter.output_buffer.push_str(&linked_num);
            painter.output_buffer.push(' ');
            painter.output_buffer.push_str(&sep);
            painter.output_buffer.push(' ');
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

#[cfg(feature = "gitu")]
fn render_markdown_output(
    content: &str,
    display_name: Option<&str>,
    abs_path: Option<&Path>,
    config: &Config,
    color_mode: ColorMode,
    md: Option<&DiffLineMetadata>,
    writer: &mut dyn Write,
) -> io::Result<()> {
    use std::convert::TryFrom;

    use pulldown_cmark::{Options, Parser};
    use pulldown_cmark_mdcat::resources::NoopResourceHandler;
    use pulldown_cmark_mdcat::terminal::{TerminalProgram, TerminalSize};
    use pulldown_cmark_mdcat::{CodeBlockWidth, Environment, HeadingRules, Settings, Theme};

    if let Some(name) = display_name {
        write_file_header(name, abs_path, config, md, writer)?;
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
#[cfg(feature = "gitu")]
fn strip_osc8_hyperlinks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find("\x1b]8;") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + 4..];
        let end_st = after.find("\x1b\\").map(|i| i + 2);
        let end_bel = after.find('\x07').map(|i| i + 1);
        match (end_st, end_bel) {
            (Some(a), Some(b)) => rest = &after[a.min(b)..],
            (Some(a), None) => rest = &after[a..],
            (None, Some(b)) => rest = &after[b..],
            (None, None) => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}
