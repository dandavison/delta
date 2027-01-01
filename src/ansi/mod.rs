mod console_tests;
mod iterator;

use std::borrow::Cow;

use ansi_term::Style;
use itertools::Itertools;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(crate) use iterator::{AnsiElementIterator, Element};

pub const ANSI_CSI_CLEAR_TO_EOL: &str = "\x1b[0K";
pub const ANSI_CSI_CLEAR_TO_BOL: &str = "\x1b[1K";
pub const ANSI_SGR_BOLD: &str = "\x1b[1m";
pub const ANSI_SGR_RESET: &str = "\x1b[0m";
pub const ANSI_SGR_REVERSE: &str = "\x1b[7m";
pub const ANSI_SGR_UNDERLINE: &str = "\x1b[4m";
pub const OSC8_HYPERLINK_END: &str = "\x1b]8;;\x1b\\";

/// If `osc_sequence` is an OSC 8 hyperlink sequence (`\x1b]8;params;uri...`), return its URI
/// (empty string for a hyperlink close sequence).
pub(crate) fn osc8_hyperlink_uri(osc_sequence: &str) -> Option<&str> {
    let params_and_uri = osc_sequence
        .strip_prefix("\x1b]8;")?
        .trim_end_matches(['\x1b', '\x07']);
    let (_, uri) = params_and_uri.split_once(';')?;
    Some(uri)
}

pub fn strip_ansi_codes(s: &str) -> String {
    if !s.as_bytes().iter().any(|&b| b == 0x1b || b == 0x7f) {
        return s.to_owned();
    }
    strip_ansi_codes_from_strings_iterator(ansi_strings_iterator(s))
}

pub fn measure_text_width(s: &str) -> usize {
    if !s.as_bytes().iter().any(|&b| b == 0x1b || b == 0x7f) {
        return s.width();
    }
    ansi_strings_iterator(s).fold(0, |acc, (element, is_ansi)| {
        acc + if is_ansi { 0 } else { element.width() }
    })
}

/// Truncate string such that `tail` is present as a suffix, preceded by as much of `s` as can be
/// displayed in the requested width. Even with `tail` empty the result may not be a prefix of `s`.
// Return string constructed as follows:
// 1. `display_width` characters are available. If the string fits, return it.
//
// 2. If a double-width (fullwidth) grapheme has to be cut in the following steps, replace the first
//    half with a space (' '). If this happens the result is no longer a prefix of the input.
//
// 3. Contribute graphemes and ANSI escape sequences from `tail` until either (1) `tail` is
//    exhausted, or (2) the display width of the result would exceed `display_width`.
//
// 4. If tail was exhausted, then contribute graphemes and ANSI escape sequences from `s` until the
//    display_width of the result would exceed `display_width`.
pub fn truncate_str<'a>(s: &'a str, display_width: usize, tail: &str) -> Cow<'a, str> {
    let items = ansi_strings_iterator(s).collect::<Vec<(&str, bool)>>();
    let width = strip_ansi_codes_from_strings_iterator(items.iter().copied()).width();
    if width <= display_width {
        return Cow::from(s);
    }
    let result_tail = if !tail.is_empty() {
        truncate_str(tail, display_width, "").to_string()
    } else {
        String::new()
    };
    let mut used = measure_text_width(&result_tail);
    let mut result = String::new();
    for (t, is_ansi) in items {
        if !is_ansi {
            for g in t.graphemes(true) {
                let width_of_grapheme = g.width();
                if used + width_of_grapheme > display_width {
                    // Handle case "2." mentioned in `truncate_str` docs and fill the
                    // hole left by double-width (2w) truncation.
                    if width_of_grapheme == 2 && used < display_width {
                        result.push(' ');
                    } else if width_of_grapheme > 2 {
                        // Should not happen, this means either unicode_segmentation
                        // graphemes are too wide, or the unicode_width is calculated wrong.
                        // Fallback:
                        debug_assert!(width_of_grapheme <= 2, "strange grapheme width");
                        for _ in 0..display_width.saturating_sub(used) {
                            result.push(' ');
                        }
                    }
                    // The next item may start with a grapheme that is narrow enough to still fit,
                    // but no more text may follow the cut.
                    used = display_width;
                    break;
                }
                result.push_str(g);
                used += width_of_grapheme;
            }
        } else {
            result.push_str(t);
        }
    }

    result.push_str(&result_tail);
    Cow::from(result)
}

/// Truncate string `s` so it fits into `display_width`, ignoring any ANSI escape sequences when
/// calculating the width. If a double-width ("fullwidth") grapheme has to be cut, it is omitted and
/// the resulting string is *shorter* than `display_width`. But this way the result is always a
/// prefix of the input `s`.
pub fn truncate_str_short(s: &str, display_width: usize) -> &str {
    let mut used = 0;
    for element in AnsiElementIterator::new(s) {
        if let Element::Text(i, j) = element {
            for (offset, g) in s[i..j].grapheme_indices(true) {
                let width_of_grapheme = g.width();
                if used + width_of_grapheme > display_width {
                    return &s[..i + offset];
                }
                used += width_of_grapheme;
            }
        }
    }
    s
}

/// Split `s` into lines that are at most `display_width` wide, ignoring any ANSI escape sequences
/// when calculating the width. If a single grapheme is wider than `display_width`, it gets a line
/// of its own.
///
/// Each line can be printed on its own. If a style or an OSC 8 hyperlink is active where a line
/// ends, that line ends it, and the next line starts it again.
///
/// This does not use `wrapping::wrap_line` because that takes unpainted `(Style, &str)` sections
/// and applies the `--wrap-*` options, whereas `s` is already painted and may contain OSC 8
/// hyperlinks, which `parse_style_sections` would drop.
pub fn wrap_str(s: &str, display_width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    // The SGR sequences since the last reset, and the OSC 8 sequence of the open hyperlink.
    let mut active_sgr = String::new();
    let mut active_hyperlink = String::new();
    for element in AnsiElementIterator::new(s) {
        match element {
            Element::Text(i, j) => {
                for g in s[i..j].graphemes(true) {
                    let width_of_grapheme = g.width();
                    if used > 0 && used + width_of_grapheme > display_width {
                        if !active_hyperlink.is_empty() {
                            line.push_str(OSC8_HYPERLINK_END);
                        }
                        if !active_sgr.is_empty() {
                            line.push_str(ANSI_SGR_RESET);
                        }
                        lines.push(std::mem::take(&mut line));
                        line.push_str(&active_sgr);
                        line.push_str(&active_hyperlink);
                        used = 0;
                    }
                    line.push_str(g);
                    used += width_of_grapheme;
                }
            }
            Element::Sgr(_, i, j) => {
                let sequence = &s[i..j];
                if sequence == ANSI_SGR_RESET || sequence == "\x1b[m" {
                    active_sgr.clear();
                } else {
                    active_sgr.push_str(sequence);
                }
                line.push_str(sequence);
            }
            Element::Osc(i, j) => {
                let sequence = &s[i..j];
                if let Some(uri) = osc8_hyperlink_uri(sequence) {
                    if !uri.is_empty() {
                        let params_and_uri = sequence
                            .strip_prefix("\x1b]8;")
                            .unwrap()
                            .trim_end_matches(['\x1b', '\x07']);
                        active_hyperlink = format!("\x1b]8;{params_and_uri}\x1b\\");
                    } else {
                        active_hyperlink.clear();
                    }
                }
                line.push_str(sequence);
            }
            Element::Csi(i, j) | Element::Esc(i, j) => line.push_str(&s[i..j]),
        }
    }
    lines.push(line);
    lines
}

pub fn parse_style_sections(s: &str) -> Vec<(ansi_term::Style, &str)> {
    let mut sections = Vec::new();
    let mut curr_style = Style::default();
    for element in AnsiElementIterator::new(s) {
        match element {
            Element::Text(start, end) => sections.push((curr_style, &s[start..end])),
            Element::Sgr(style, _, _) => curr_style = style,
            _ => {}
        }
    }
    sections
}

// Return the first CSI element, if any, as an `ansi_term::Style`.
pub fn parse_first_style(s: &str) -> Option<ansi_term::Style> {
    if !s.as_bytes().contains(&0x1b) {
        return None;
    }
    AnsiElementIterator::new(s).find_map(|el| match el {
        Element::Sgr(style, _, _) => Some(style),
        _ => None,
    })
}

pub fn string_starts_with_ansi_style_sequence(s: &str) -> bool {
    if !matches!(s.as_bytes().first(), Some(0x1b | 0x7f)) {
        return false;
    }
    AnsiElementIterator::new(s)
        .next()
        .map(|el| matches!(el, Element::Sgr(_, _, _)))
        .unwrap_or(false)
}

/// Return string formed from a byte slice starting at byte position `start`, where the index
/// counts bytes in non-ANSI-escape-sequence content only. All ANSI escape sequences in the
/// original string are preserved.
pub fn ansi_preserving_slice(s: &str, start: usize) -> String {
    if !s.as_bytes().contains(&0x1b) {
        return s[start.min(s.len())..].to_owned();
    }
    AnsiElementIterator::new(s)
        .scan(0, |index, element| {
            // `index` is the index in non-ANSI-escape-sequence content.
            Some(match element {
                Element::Sgr(_, a, b) => &s[a..b],
                Element::Csi(a, b) => &s[a..b],
                Element::Esc(a, b) => &s[a..b],
                Element::Osc(a, b) => &s[a..b],
                Element::Text(a, b) => {
                    let i = *index;
                    *index += b - a;
                    if *index <= start {
                        // This text segment ends before start, so contributes no bytes.
                        ""
                    } else if i > start {
                        // This section starts after `start`, so contributes all its bytes.
                        &s[a..b]
                    } else {
                        // This section contributes those bytes that are >= start
                        &s[(a + start - i)..b]
                    }
                }
            })
        })
        .join("")
}

/// Return the byte index in `s` of the i-th text byte in `s`. I.e. `i` counts
/// bytes in non-ANSI-escape-sequence content only.
pub fn ansi_preserving_index(s: &str, i: usize) -> Option<usize> {
    let mut index = 0;
    for element in AnsiElementIterator::new(s) {
        if let Element::Text(a, b) = element {
            index += b - a;
            if index > i {
                return Some(b - (index - i));
            }
        }
    }
    None
}

fn ansi_strings_iterator(s: &str) -> impl Iterator<Item = (&str, bool)> {
    AnsiElementIterator::new(s).map(move |el| match el {
        Element::Sgr(_, i, j) => (&s[i..j], true),
        Element::Csi(i, j) => (&s[i..j], true),
        Element::Esc(i, j) => (&s[i..j], true),
        Element::Osc(i, j) => (&s[i..j], true),
        Element::Text(i, j) => (&s[i..j], false),
    })
}

fn strip_ansi_codes_from_strings_iterator<'a>(
    strings: impl Iterator<Item = (&'a str, bool)>,
) -> String {
    strings
        .filter_map(|(el, is_ansi)| if !is_ansi { Some(el) } else { None })
        .join("")
}

pub fn explain_ansi(line: &str, colorful: bool) -> String {
    use crate::style::Style;

    parse_style_sections(line)
        .into_iter()
        .map(|(ansi_term_style, s)| {
            let style = Style {
                ansi_term_style,
                ..Style::default()
            };
            if colorful {
                format!("({}){}", style.to_painted_string(), style.paint(s))
            } else {
                format!("({style}){s}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use unicode_width::UnicodeWidthStr;

    // Note that src/ansi/console_tests.rs contains additional test coverage for this module.
    use super::{
        ansi_preserving_index, ansi_preserving_slice, measure_text_width, parse_first_style,
        string_starts_with_ansi_style_sequence, strip_ansi_codes, truncate_str, truncate_str_short,
        wrap_str,
    };

    #[test]
    fn test_strip_ansi_codes() {
        for s in &["src/ansi/mod.rs", "バー", "src/ansi/modバー.rs"] {
            assert_eq!(strip_ansi_codes(s), *s);
        }
        assert_eq!(strip_ansi_codes("\x1b[31mバー\x1b[0m"), "バー");
        assert_eq!(strip_ansi_codes("a\x7fb"), "a\x7fb");
        assert_eq!(strip_ansi_codes("a\x00b\tc\nd"), "a\x00b\tc\nd");
    }

    #[test]
    fn test_measure_text_width() {
        assert_eq!(measure_text_width("src/ansi/mod.rs"), 15);
        assert_eq!(measure_text_width("バー"), 4);
        assert_eq!(measure_text_width("src/ansi/modバー.rs"), 19);
        assert_eq!(measure_text_width("\x1b[31mバー\x1b[0m"), 4);
        assert_eq!(measure_text_width("a\nb\n"), 2);
    }

    #[test]
    fn test_strip_ansi_codes_osc_hyperlink() {
        assert_eq!(strip_ansi_codes("\x1b[38;5;4m\x1b]8;;file:///Users/dan/src/delta/src/ansi/mod.rs\x1b\\src/ansi/mod.rs\x1b]8;;\x1b\\\x1b[0m\n"),
                   "src/ansi/mod.rs\n");
    }

    #[test]
    fn test_measure_text_width_osc_hyperlink() {
        assert_eq!(measure_text_width("\x1b[38;5;4m\x1b]8;;file:///Users/dan/src/delta/src/ansi/mod.rs\x1b\\src/ansi/mod.rs\x1b]8;;\x1b\\\x1b[0m"),
                   measure_text_width("src/ansi/mod.rs"));
    }

    #[test]
    fn test_measure_text_width_osc_hyperlink_non_ascii() {
        assert_eq!(measure_text_width("\x1b[38;5;4m\x1b]8;;file:///Users/dan/src/delta/src/ansi/mod.rs\x1b\\src/ansi/modバー.rs\x1b]8;;\x1b\\\x1b[0m"),
                   measure_text_width("src/ansi/modバー.rs"));
    }

    #[test]
    fn test_parse_first_style() {
        let minus_line_from_unconfigured_git = "\x1b[31m-____\x1b[m\n";
        let style = parse_first_style(minus_line_from_unconfigured_git);
        let expected_style = ansi_term::Style {
            foreground: Some(ansi_term::Color::Red),
            ..ansi_term::Style::default()
        };
        assert_eq!(Some(expected_style), style);
    }

    #[test]
    fn test_string_starts_with_ansi_escape_sequence() {
        assert!(!string_starts_with_ansi_style_sequence(""));
        assert!(!string_starts_with_ansi_style_sequence("-"));
        assert!(string_starts_with_ansi_style_sequence(
            "\x1b[31m-XXX\x1b[m\n"
        ));
        assert!(string_starts_with_ansi_style_sequence("\x1b[32m+XXX"));
    }

    #[test]
    fn test_ansi_preserving_slice_and_index() {
        assert_eq!(ansi_preserving_slice("", 0), "");
        assert_eq!(ansi_preserving_index("", 0), None);

        assert_eq!(ansi_preserving_slice("0", 0), "0");
        assert_eq!(ansi_preserving_index("0", 0), Some(0));

        assert_eq!(ansi_preserving_slice("0", 1), "");
        assert_eq!(ansi_preserving_index("0", 1), None);

        let raw_string = "\x1b[1;35m0123456789\x1b[0m";
        assert_eq!(
            ansi_preserving_slice(raw_string, 1),
            "\x1b[1;35m123456789\x1b[0m"
        );
        assert_eq!(ansi_preserving_slice(raw_string, 7), "\x1b[1;35m789\x1b[0m");
        assert_eq!(ansi_preserving_index(raw_string, 0), Some(7));
        assert_eq!(ansi_preserving_index(raw_string, 1), Some(8));
        assert_eq!(ansi_preserving_index(raw_string, 7), Some(14));

        let raw_string = "\x1b[1;36m0\x1b[m\x1b[1;36m123456789\x1b[m\n";
        assert_eq!(
            ansi_preserving_slice(raw_string, 1),
            "\x1b[1;36m\x1b[m\x1b[1;36m123456789\x1b[m\n"
        );
        assert_eq!(ansi_preserving_index(raw_string, 0), Some(7));
        assert_eq!(ansi_preserving_index(raw_string, 1), Some(18));
        assert_eq!(ansi_preserving_index(raw_string, 7), Some(24));

        let raw_string = "\x1b[1;36m012345\x1b[m\x1b[1;36m6789\x1b[m\n";
        assert_eq!(
            ansi_preserving_slice(raw_string, 3),
            "\x1b[1;36m345\x1b[m\x1b[1;36m6789\x1b[m\n"
        );
        assert_eq!(ansi_preserving_index(raw_string, 0), Some(7));
        assert_eq!(ansi_preserving_index(raw_string, 1), Some(8));
        assert_eq!(ansi_preserving_index(raw_string, 7), Some(24));
    }

    #[test]
    fn test_truncate_str() {
        assert_eq!(truncate_str("1", 1, ""), "1");
        assert_eq!(truncate_str("12", 1, ""), "1");
        assert_eq!(truncate_str("123", 2, "s"), "1s");
        assert_eq!(truncate_str("123", 2, "→"), "1→");
        assert_eq!(truncate_str("12ݶ", 1, "ݶ"), "ݶ");
    }

    #[test]
    fn test_truncate_str_at_double_width_grapheme() {
        let one_double_four = "1＃4";
        let double = "／";
        assert_eq!(one_double_four.width(), 4);
        assert_eq!(double.width(), 2);

        assert_eq!(truncate_str(one_double_four, 1, ""), "1");
        assert_eq!(truncate_str(one_double_four, 2, ""), "1 ");
        assert_eq!(truncate_str(one_double_four, 3, ""), "1＃");
        assert_eq!(truncate_str(one_double_four, 4, ""), "1＃4");

        assert_eq!(truncate_str_short(one_double_four, 1), "1");
        assert_eq!(truncate_str_short(one_double_four, 2), "1"); // !!
        assert_eq!(truncate_str_short(one_double_four, 3), "1＃");
        assert_eq!(truncate_str_short(one_double_four, 4), "1＃4");

        assert_eq!(truncate_str(one_double_four, 1, double), " ");
        assert_eq!(truncate_str(one_double_four, 2, double), "／");
        assert_eq!(truncate_str(one_double_four, 3, double), "1／");
        assert_eq!(truncate_str(one_double_four, 4, double), "1＃4");

        assert_eq!(truncate_str(one_double_four, 0, ""), "");
        assert_eq!(truncate_str(one_double_four, 0, double), "");
        assert_eq!(truncate_str_short(one_double_four, 0), "");

        assert_eq!(truncate_str(double, 0, double), "");
        assert_eq!(truncate_str(double, 1, double), " ");
        assert_eq!(truncate_str(double, 2, double), double);

        assert_eq!(truncate_str_short(double, 0), "");
        assert_eq!(truncate_str_short(double, 1), "");
        assert_eq!(truncate_str_short(double, 2), double);
    }

    #[test]
    fn test_truncate_str_at_double_width_grapheme_when_ansi_sequence_follows_cut() {
        assert_eq!(truncate_str("1＃\x1b[31m4", 2, ""), "1 \x1b[31m");
        assert_eq!(
            truncate_str("12＃\x1b[31m＃\x1b[0m45", 4, "→"),
            "12 \x1b[31m\x1b[0m→"
        );
    }

    #[test]
    fn test_truncate_str_short_returns_prefix_when_ansi_sequence_follows_cut() {
        assert_eq!(truncate_str_short("ab\x1b[K", 1), "a");
        assert_eq!(truncate_str_short("a\x1b[31mbc\x1b[0m", 2), "a\x1b[31mb");
        let s = format!("{}\x1b[K", "\u{FFFD}".repeat(3));
        assert_eq!(truncate_str_short(&s, 2), "\u{FFFD}".repeat(2));
    }

    #[test]
    fn test_wrap_str() {
        assert_eq!(wrap_str("", 3), vec![""]);
        assert_eq!(wrap_str("abc", 3), vec!["abc"]);
        assert_eq!(wrap_str("abcdefg", 3), vec!["abc", "def", "g"]);
        assert_eq!(wrap_str("abc", 0), vec!["a", "b", "c"]);
    }

    #[test]
    fn test_wrap_str_at_double_width_grapheme() {
        assert_eq!(wrap_str("1＃4", 2), vec!["1", "＃", "4"]);
        assert_eq!(wrap_str("1＃4", 3), vec!["1＃", "4"]);
        assert_eq!(wrap_str("＃", 1), vec!["＃"]);
    }

    #[test]
    fn test_wrap_str_restarts_style_on_each_line() {
        assert_eq!(
            wrap_str("\x1b[34mabc\x1b[1mdef\x1b[0mgh", 2),
            vec![
                "\x1b[34mab\x1b[0m",
                "\x1b[34mc\x1b[1md\x1b[0m",
                "\x1b[34m\x1b[1mef\x1b[0m",
                "gh",
            ]
        );
    }

    #[test]
    fn test_wrap_str_restarts_hyperlink_on_each_line() {
        assert_eq!(
            wrap_str("a \x1b]8;;file:///a/b.rs\x1b\\a/b.rs\x1b]8;;\x1b\\ c", 4),
            vec![
                "a \x1b]8;;file:///a/b.rs\x1b\\a/\x1b]8;;\x1b\\",
                "\x1b]8;;file:///a/b.rs\x1b\\b.rs\x1b]8;;\x1b\\",
                " c",
            ]
        );
    }

    #[test]
    fn test_fast_paths_match_ansi_element_iterator() {
        use super::{
            ansi_strings_iterator, strip_ansi_codes_from_strings_iterator, AnsiElementIterator,
            Element,
        };
        use itertools::Itertools;
        use unicode_width::UnicodeWidthStr;

        let mut samples: Vec<String> = (0u8..=0x7f).map(|b| (b as char).to_string()).collect();
        samples.extend(
            [
                "",
                "plain ascii",
                "バー",
                "a\x7fb",
                "\x7f\x7f",
                "\x7fa",
                "a\x7f",
                "\x7f\x1b[31mred\x1b[0m",
                "a\x18b\x1ac",
                "\u{0080}\u{009b}[31mfoo",
                "\x1b[31mバー\x1b[0m",
                "prefix\x1b[32mgreen\x1b[0msuffix",
                "\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\",
                "\x1b[Khello",
            ]
            .iter()
            .map(|s| (*s).to_string()),
        );

        for s in &samples {
            let ref_strip = strip_ansi_codes_from_strings_iterator(ansi_strings_iterator(s));
            assert_eq!(strip_ansi_codes(s), ref_strip, "strip_ansi_codes({s:?})");

            let ref_width = ansi_strings_iterator(s).fold(0, |acc, (element, is_ansi)| {
                acc + if is_ansi { 0 } else { element.width() }
            });
            assert_eq!(
                measure_text_width(s),
                ref_width,
                "measure_text_width({s:?})"
            );

            let ref_first = AnsiElementIterator::new(s).find_map(|el| match el {
                Element::Sgr(style, _, _) => Some(style),
                _ => None,
            });
            assert_eq!(parse_first_style(s), ref_first, "parse_first_style({s:?})");

            let ref_starts = AnsiElementIterator::new(s)
                .next()
                .map(|el| matches!(el, Element::Sgr(_, _, _)))
                .unwrap_or(false);
            assert_eq!(
                string_starts_with_ansi_style_sequence(s),
                ref_starts,
                "string_starts_with_ansi_style_sequence({s:?})"
            );

            // Check ansi_preserving_slice at every valid char boundary plus past-end.
            let mut offsets: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
            offsets.push(s.len());
            offsets.push(s.len() + 2);
            for start in offsets {
                // Reference implementation only slices valid char boundaries in non-ANSI text;
                // only compare when s has no ANSI sequences or start == 0 / past-end.
                if !s.contains('\x1b') || start == 0 || start >= s.len() {
                    let ref_slice = AnsiElementIterator::new(s)
                        .scan(0, |index, element| {
                            Some(match element {
                                Element::Sgr(_, a, b)
                                | Element::Csi(a, b)
                                | Element::Esc(a, b)
                                | Element::Osc(a, b) => &s[a..b],
                                Element::Text(a, b) => {
                                    let i = *index;
                                    *index += b - a;
                                    if *index <= start {
                                        ""
                                    } else if i > start {
                                        &s[a..b]
                                    } else {
                                        &s[(a + start - i)..b]
                                    }
                                }
                            })
                        })
                        .join("");
                    assert_eq!(
                        ansi_preserving_slice(s, start),
                        ref_slice,
                        "ansi_preserving_slice({s:?}, {start})"
                    );
                }
            }
        }
    }
}
