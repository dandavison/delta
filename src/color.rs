use std::collections::HashMap;
use std::str::FromStr;

use ansi_term::Color;
use lazy_static::lazy_static;
use syntect::highlighting::Color as SyntectColor;

use crate::fatal;
use crate::git_config::GitConfig;
use crate::utils;
use ColorMode::*;

pub fn parse_color(s: &str, true_color: bool, git_config: Option<&GitConfig>) -> Option<Color> {
    if s == "normal" {
        return None;
    }
    let die = || {
        fatal(format!("Invalid color or style attribute: {s}"));
    };
    let syntect_color = if s.starts_with('#') {
        SyntectColor::from_str(s).unwrap_or_else(|_| die())
    } else {
        let syntect_color = s
            .parse::<u8>()
            .ok()
            .and_then(utils::syntect::syntect_color_from_ansi_number)
            .or_else(|| utils::syntect::syntect_color_from_ansi_name(s))
            .or_else(|| utils::syntect::syntect_color_from_name(s));
        if syntect_color.is_none() {
            if let Some(git_config) = git_config {
                if let Some(val) = git_config.get::<String>(&format!("delta.{s}")) {
                    return parse_color(&val, true_color, None);
                }
            }
            die();
        }
        syntect_color.unwrap()
    };
    utils::bat::terminal::to_ansi_color(syntect_color, true_color)
}

pub fn color_to_string(color: Color) -> String {
    match color {
        Color::Fixed(n) if n < 16 => ansi_16_color_number_to_name(n).unwrap().to_string(),
        Color::Fixed(n) => format!("{n}"),
        Color::RGB(r, g, b) => format!("\"#{r:02x?}{g:02x?}{b:02x?}\""),
        Color::Black => "black".to_string(),
        Color::Red => "red".to_string(),
        Color::Green => "green".to_string(),
        Color::Yellow => "yellow".to_string(),
        Color::Blue => "blue".to_string(),
        Color::Purple => "purple".to_string(),
        Color::Cyan => "cyan".to_string(),
        Color::White => "white".to_string(),
    }
}

// See
// https://en.wikipedia.org/wiki/ANSI_escape_code#8-bit
lazy_static! {
    static ref ANSI_16_COLORS: HashMap<&'static str, u8> = {
        vec![
            ("black", 0),
            ("red", 1),
            ("green", 2),
            ("yellow", 3),
            ("blue", 4),
            ("magenta", 5),
            ("purple", 5),
            ("cyan", 6),
            ("white", 7),
            ("bright-black", 8),
            ("brightblack", 8),
            ("bright-red", 9),
            ("brightred", 9),
            ("bright-green", 10),
            ("brightgreen", 10),
            ("bright-yellow", 11),
            ("brightyellow", 11),
            ("bright-blue", 12),
            ("brightblue", 12),
            ("bright-magenta", 13),
            ("brightmagenta", 13),
            ("bright-purple", 13),
            ("brightpurple", 13),
            ("bright-cyan", 14),
            ("brightcyan", 14),
            ("bright-white", 15),
            ("brightwhite", 15),
        ]
        .into_iter()
        .collect()
    };
}

pub fn ansi_16_color_name_to_number(name: &str) -> Option<u8> {
    ANSI_16_COLORS.get(name).copied()
}

fn ansi_16_color_number_to_name(n: u8) -> Option<&'static str> {
    // Several numbers have multiple accepted names in `ANSI_16_COLORS`
    // (e.g. "magenta"/"purple", "brightblack"/"bright-black"), so looking a
    // number up by iterating that map returned whichever synonym happened to
    // come first in hash order, varying between runs. Return the canonical
    // name documented in `--help` instead.
    Some(match n {
        0 => "black",
        1 => "red",
        2 => "green",
        3 => "yellow",
        4 => "blue",
        5 => "magenta",
        6 => "cyan",
        7 => "white",
        8 => "brightblack",
        9 => "brightred",
        10 => "brightgreen",
        11 => "brightyellow",
        12 => "brightblue",
        13 => "brightmagenta",
        14 => "brightcyan",
        15 => "brightwhite",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ansi_16_color_number_to_name_is_canonical() {
        let expected = [
            "black",
            "red",
            "green",
            "yellow",
            "blue",
            "magenta",
            "cyan",
            "white",
            "brightblack",
            "brightred",
            "brightgreen",
            "brightyellow",
            "brightblue",
            "brightmagenta",
            "brightcyan",
            "brightwhite",
        ];
        for (n, name) in expected.iter().enumerate() {
            assert_eq!(ansi_16_color_number_to_name(n as u8), Some(*name));
            // The canonical name must round-trip to the same number.
            assert_eq!(ansi_16_color_name_to_number(name), Some(n as u8));
            assert_eq!(color_to_string(Color::Fixed(n as u8)), *name);
        }
        assert_eq!(ansi_16_color_number_to_name(16), None);
    }
}

/// The color mode determines some default color choices
/// such as the diff background color or the palette used for blame.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMode {
    #[default]
    /// Dark background with light text.
    Dark,
    /// Light background with dark text.
    Light,
}

pub fn get_minus_background_color_default(mode: ColorMode, is_true_color: bool) -> Color {
    match (mode, is_true_color) {
        (Light, true) => LIGHT_THEME_MINUS_COLOR,
        (Light, false) => LIGHT_THEME_MINUS_COLOR_256,
        (Dark, true) => DARK_THEME_MINUS_COLOR,
        (Dark, false) => DARK_THEME_MINUS_COLOR_256,
    }
}

pub fn get_minus_emph_background_color_default(mode: ColorMode, is_true_color: bool) -> Color {
    match (mode, is_true_color) {
        (Light, true) => LIGHT_THEME_MINUS_EMPH_COLOR,
        (Light, false) => LIGHT_THEME_MINUS_EMPH_COLOR_256,
        (Dark, true) => DARK_THEME_MINUS_EMPH_COLOR,
        (Dark, false) => DARK_THEME_MINUS_EMPH_COLOR_256,
    }
}

pub fn get_plus_background_color_default(mode: ColorMode, is_true_color: bool) -> Color {
    match (mode, is_true_color) {
        (Light, true) => LIGHT_THEME_PLUS_COLOR,
        (Light, false) => LIGHT_THEME_PLUS_COLOR_256,
        (Dark, true) => DARK_THEME_PLUS_COLOR,
        (Dark, false) => DARK_THEME_PLUS_COLOR_256,
    }
}

pub fn get_plus_emph_background_color_default(mode: ColorMode, is_true_color: bool) -> Color {
    match (mode, is_true_color) {
        (Light, true) => LIGHT_THEME_PLUS_EMPH_COLOR,
        (Light, false) => LIGHT_THEME_PLUS_EMPH_COLOR_256,
        (Dark, true) => DARK_THEME_PLUS_EMPH_COLOR,
        (Dark, false) => DARK_THEME_PLUS_EMPH_COLOR_256,
    }
}

const LIGHT_THEME_MINUS_COLOR: Color = Color::RGB(0xff, 0xe0, 0xe0);

const LIGHT_THEME_MINUS_COLOR_256: Color = Color::Fixed(224);

const LIGHT_THEME_MINUS_EMPH_COLOR: Color = Color::RGB(0xff, 0xc0, 0xc0);

const LIGHT_THEME_MINUS_EMPH_COLOR_256: Color = Color::Fixed(217);

const LIGHT_THEME_PLUS_COLOR: Color = Color::RGB(0xd0, 0xff, 0xd0);

const LIGHT_THEME_PLUS_COLOR_256: Color = Color::Fixed(194);

const LIGHT_THEME_PLUS_EMPH_COLOR: Color = Color::RGB(0xa0, 0xef, 0xa0);

const LIGHT_THEME_PLUS_EMPH_COLOR_256: Color = Color::Fixed(157);

const DARK_THEME_MINUS_COLOR: Color = Color::RGB(0x3f, 0x00, 0x01);

const DARK_THEME_MINUS_COLOR_256: Color = Color::Fixed(52);

const DARK_THEME_MINUS_EMPH_COLOR: Color = Color::RGB(0x90, 0x10, 0x11);

const DARK_THEME_MINUS_EMPH_COLOR_256: Color = Color::Fixed(124);

const DARK_THEME_PLUS_COLOR: Color = Color::RGB(0x00, 0x28, 0x00);

const DARK_THEME_PLUS_COLOR_256: Color = Color::Fixed(22);

const DARK_THEME_PLUS_EMPH_COLOR: Color = Color::RGB(0x00, 0x60, 0x00);

const DARK_THEME_PLUS_EMPH_COLOR_256: Color = Color::Fixed(28);

// blame

pub const LIGHT_THEME_BLAME_PALETTE: &[&str] = &["#FFFFFF", "#DDDDDD", "#BBBBBB"];

pub const DARK_THEME_BLAME_PALETTE: &[&str] = &["#000000", "#222222", "#444444"];
