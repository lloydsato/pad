//! Colours, as data. The app turns them into what its toolkit wants.

use std::{collections::BTreeMap, fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    handwritten::{self, Mistake, did_you_mean, line_of},
    marks::PENS,
    syntax::Style,
};

/// The contrast that the accessibility guidelines (WCAG 2.2, level AA) ask for
/// between text and what is behind it.
pub const READABLE: f32 = 4.5;
/// The same for lines and signs that say something.
#[cfg(test)]
const VISIBLE: f32 = 3.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
    pub alpha: u8,
}

impl Color {
    pub const fn rgb(value: u32) -> Self {
        Self {
            red: (value >> 16) as u8,
            green: (value >> 8) as u8,
            blue: value as u8,
            alpha: 255,
        }
    }

    /// How bright it looks, from 0 to 1, as WCAG defines it.
    pub fn luminance(self) -> f32 {
        let linear = |channel: u8| {
            let value = f32::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(self.red) + 0.7152 * linear(self.green) + 0.0722 * linear(self.blue)
    }

    /// The contrast with another colour, from 1 to 21.
    pub fn contrast(self, other: Self) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// This colour, moved towards `ink` as far as it takes to be read on a
    /// background.
    pub fn readable_on(self, background: Self, ink: Self) -> Self {
        (0..10)
            .map(|step| self.mixed(ink, step as f32 / 10.0))
            .find(|color| color.contrast(background) >= READABLE)
            .unwrap_or(ink)
    }

    /// This colour with some of another mixed in.
    pub fn mixed(self, other: Self, amount: f32) -> Self {
        let mix = |a: u8, b: u8| {
            (f32::from(a) + (f32::from(b) - f32::from(a)) * amount.clamp(0.0, 1.0)).round() as u8
        };
        Self {
            red: mix(self.red, other.red),
            green: mix(self.green, other.green),
            blue: mix(self.blue, other.blue),
            alpha: mix(self.alpha, other.alpha),
        }
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.red, self.green, self.blue)?;
        if self.alpha != 255 {
            write!(f, "{:02X}", self.alpha)?;
        }
        Ok(())
    }
}

impl fmt::Debug for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for Color {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let error = || format!("“{text}” is not a color. Write it like #1F4FD8");
        let digits = text.strip_prefix('#').ok_or_else(error)?;
        if !digits.is_ascii() {
            return Err(error());
        }
        let long: String = match digits.len() {
            3 | 4 => digits.chars().flat_map(|c| [c, c]).collect(),
            6 | 8 => digits.to_owned(),
            _ => return Err(error()),
        };
        let channel = |at: usize| match long.get(at..at + 2) {
            Some(pair) => u8::from_str_radix(pair, 16).map_err(|_| error()),
            None => Ok(255),
        };
        Ok(Self {
            red: channel(0)?,
            green: channel(2)?,
            blue: channel(4)?,
            alpha: channel(6)?,
        })
    }
}

impl Serialize for Color {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

/// The line down the left side of the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Margin {
    #[default]
    Single,
    Double,
    None,
}

/// How one kind of text looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub color: Option<Color>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "expected a color like \"#1F4FD8\", or { color = \"#1F4FD8\", bold = true }"
)]
enum LookFile {
    Color(Color),
    Full {
        color: Option<Color>,
        #[serde(default)]
        bold: bool,
        #[serde(default)]
        italic: bool,
        #[serde(default)]
        underline: bool,
    },
}

macro_rules! colors {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {
        /// What each part of the window is painted with.
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub struct Colors {
            $($(#[$doc])* pub $name: Color,)*
            /// The highlighter pens.
            pub pens: [Color; PENS as usize],
        }

        #[derive(Clone, Debug, Default, Deserialize)]
        #[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
        struct ColorsFile {
            $($name: Option<Color>,)*
            pens: Option<[Color; PENS as usize]>,
        }

        impl ColorsFile {
            fn over(self, base: &Self) -> Self {
                Self {
                    $($name: self.$name.or(base.$name),)*
                    pens: self.pens.or(base.pens),
                }
            }

            fn finish(self) -> Result<Colors, String> {
                let missing = |name: &str| {
                    let name = name.replace('_', "-");
                    format!(
                        "The color “{name}” is missing. \
                         With “based-on”, a theme needs only what is different"
                    )
                };
                Ok(Colors {
                    $($name: self.$name.ok_or_else(|| missing(stringify!($name)))?,)*
                    pens: self.pens.ok_or_else(|| missing("pens"))?,
                })
            }
        }
    };
}

colors! {
    /// What the page lies on: title bar, sidebar, status bar.
    desk,
    /// The page.
    sheet,
    /// Thin lines between things.
    line,
    ink,
    /// Less important text.
    ink_soft,
    /// Hints and line numbers.
    ink_faint,
    accent,
    /// Text on the accent colour.
    on_accent,
    /// The line down the left of the page.
    margin,
    /// Ruled lines across the page.
    rule,
    current_line,
    /// Behind selected text. Strong: colours that could not be read on it are
    /// adjusted while they are selected.
    selection,
    /// Behind the other places where the selected text is. Light.
    same_text,
    hover,
    /// The inside of text fields.
    field,
    /// Text marked with a pen.
    on_pen,
    added,
    on_added,
    removed,
    on_removed,
    /// Bars beside lines that changed and were not saved, and that were.
    unsaved,
    saved,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub name: String,
    pub is_dark: bool,
    /// Draws lines across the page like writing paper.
    pub is_ruled: bool,
    pub margin: Margin,
    pub colors: Colors,
    looks: Vec<Look>,
}

impl Theme {
    /// How a kind of text looks, filled in from more general kinds.
    pub fn look(&self, style: Style) -> Look {
        self.looks[style as usize]
    }
}

/// A theme as written in a file. Anything left out comes from the theme it is
/// based on.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct ThemeFile {
    name: String,
    /// The theme to start from: `Paper` or `Ink`, or one of the others.
    based_on: Option<String>,
    dark: Option<bool>,
    ruled: Option<bool>,
    margin: Option<Margin>,
    #[serde(default)]
    colors: ColorsFile,
    #[serde(default)]
    syntax: BTreeMap<String, LookFile>,
}

impl ThemeFile {
    fn over(self, base: &Self) -> Self {
        let mut syntax = base.syntax.clone();
        syntax.extend(self.syntax);
        Self {
            name: self.name,
            based_on: None,
            dark: self.dark.or(base.dark),
            ruled: self.ruled.or(base.ruled),
            margin: self.margin.or(base.margin),
            colors: self.colors.over(&base.colors),
            syntax,
        }
    }

    /// Makes the theme that is described in a file.
    fn finish(self, source: &str) -> Result<Theme, Mistake> {
        let mut looks = vec![None; Style::ALL.len()];
        for (name, look) in &self.syntax {
            let style = Style::parse(name).ok_or_else(|| Mistake {
                line: line_of(source, &["syntax", name]),
                what: Style::unknown(name),
            })?;
            looks[style as usize] = Some(match *look {
                LookFile::Color(color) => Look {
                    color: Some(color),
                    ..Look::default()
                },
                LookFile::Full {
                    color,
                    bold,
                    italic,
                    underline,
                } => Look {
                    color,
                    bold,
                    italic,
                    underline,
                },
            });
        }
        let filled = Style::ALL
            .iter()
            .map(|&style| {
                let mut from = style;
                while looks[from as usize].is_none() && from != Style::Text {
                    from = from.fallback();
                }
                looks[from as usize].unwrap_or_default()
            })
            .collect();
        Ok(Theme {
            name: self.name,
            is_dark: self.dark.unwrap_or_default(),
            is_ruled: self.ruled.unwrap_or_default(),
            margin: self.margin.unwrap_or_default(),
            colors: self.colors.finish()?,
            looks: filled,
        })
    }
}

const BUILT_IN: [&str; 6] = [
    include_str!("../themes/paper.toml"),
    include_str!("../themes/ink.toml"),
    include_str!("../themes/legal-pad.toml"),
    include_str!("../themes/graphite.toml"),
    include_str!("../themes/steno.toml"),
    include_str!("../themes/blueprint.toml"),
];

/// All the themes there are, in the order to offer them.
#[derive(Clone, Debug)]
pub struct Themes {
    files: Vec<ThemeFile>,
    themes: Vec<Theme>,
}

impl Default for Themes {
    fn default() -> Self {
        let mut themes = Self {
            files: Vec::new(),
            themes: Vec::new(),
        };
        for source in BUILT_IN {
            themes.add(source).expect("built-in themes are complete");
        }
        themes
    }
}

impl Themes {
    /// Adds a theme, or replaces the one with its name.
    pub fn add(&mut self, source: &str) -> Result<(), Mistake> {
        let file: ThemeFile = handwritten::read(source)?;
        let file = match &file.based_on {
            Some(name) => {
                let base = self
                    .files
                    .iter()
                    .find(|base| base.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| {
                        let names = self.files.iter().map(|base| base.name.as_str());
                        let guess = did_you_mean(name, names);
                        Mistake {
                            line: line_of(source, &["based-on"]),
                            what: format!("There is no theme “{name}” to start from{guess}"),
                        }
                    })?
                    .clone();
                file.over(&base)
            }
            None => file,
        };
        let theme = file.clone().finish(source)?;
        let is_same = |old: &Theme| old.name.eq_ignore_ascii_case(&theme.name);
        match self.themes.iter().position(is_same) {
            Some(index) => {
                self.files[index] = file;
                self.themes[index] = theme;
            }
            None => {
                self.files.push(file);
                self.themes.push(theme);
            }
        }
        Ok(())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Theme> {
        self.themes.iter()
    }

    /// Finds a theme by name, or the standard one for light or dark.
    pub fn get(&self, name: &str, dark: bool) -> &Theme {
        self.themes
            .iter()
            .find(|theme| theme.name.eq_ignore_ascii_case(name))
            .unwrap_or(&self.themes[usize::from(dark)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mistakes_are_told_in_plain_words() {
        for (source, expected) in [
            ("", "“name” is missing"),
            (
                "name = 'A'",
                "The color “desk” is missing. With “based-on”, a theme needs only what is different",
            ),
            (
                "name = 'A'\nbased-on = 'Papre'",
                "Line 2: There is no theme “Papre” to start from. Did you mean “Paper”?",
            ),
            (
                "name = 'A'\n[colors]\nsheet = 'red'",
                "Line 3: “red” is not a color. Write it like #1F4FD8",
            ),
            (
                "name = 'A'\n[colors]\nink_soft = '#123'",
                "Line 3: There is nothing called “ink_soft”. Did you mean “ink-soft”?",
            ),
            (
                "name = 'A'\nbased-on = 'Ink'\n[syntax]\nkeywodr = '#123'",
                "Line 4: There is no kind of text called “keywodr”. Did you mean “keyword”?",
            ),
            (
                "name = 'A'\n[syntax]\nkeyword = 3",
                "Line 3: “keyword” has to be a color like \"#1F4FD8\", or { color = \"#1F4FD8\", bold = true }",
            ),
            (
                "name = 'A'\ndark = 'yes'",
                "Line 2: “dark” has to be true or false",
            ),
        ] {
            assert_eq!(
                Themes::default().add(source).unwrap_err().to_string(),
                expected,
                "{source}"
            );
        }
    }

    #[test]
    fn colours_are_read_and_written() {
        let blue: Color = "#1f4fd8".parse().unwrap();
        assert_eq!(blue, Color::rgb(0x1F4FD8));
        assert_eq!(blue.to_string(), "#1F4FD8");
        assert_eq!("#fff".parse(), Ok(Color::rgb(0xFFFFFF)));
        assert_eq!("#00000080".parse::<Color>().unwrap().alpha, 128);
        assert!("red".parse::<Color>().is_err());
        assert!("#12345".parse::<Color>().is_err());
        assert!((Color::rgb(0).contrast(Color::rgb(0xFFFFFF)) - 21.0).abs() < 0.01);
    }

    /// Everything that can be read, in every theme, has the contrast that the
    /// accessibility guidelines (WCAG 2.2, level AA) ask for.
    #[test]
    fn everything_can_be_read_in_every_theme() {
        let mut problems = Vec::new();
        for theme in Themes::default().iter() {
            let c = &theme.colors;
            let mut check = |what: String, text: Color, on: Color, needed: f32| {
                let contrast = text.contrast(on);
                if contrast < needed {
                    problems.push(format!(
                        "{}: {what} {text} on {on} is {contrast:.2}, not {needed}",
                        theme.name
                    ));
                }
            };
            let surfaces = [
                ("desk", c.desk),
                ("sheet", c.sheet),
                ("field", c.field),
                ("hover", c.hover),
                ("current line", c.current_line),
            ];
            for (name, surface) in surfaces {
                check(format!("ink on {name}"), c.ink, surface, 7.0);
                check(format!("soft ink on {name}"), c.ink_soft, surface, READABLE);
                check(
                    format!("faint ink on {name}"),
                    c.ink_faint,
                    surface,
                    READABLE,
                );
                check(format!("accent on {name}"), c.accent, surface, READABLE);
                // What went wrong is said anywhere.
                let problem = format!("problem on {name}");
                check(problem, c.on_removed, surface, READABLE);
            }
            check("text on accent".into(), c.on_accent, c.accent, READABLE);
            check("ink on selection".into(), c.ink, c.selection, READABLE);
            // Enough to see what is selected, and less for what is only the
            // same.
            check("selection".into(), c.selection, c.sheet, 1.6);
            check("same text".into(), c.same_text, c.sheet, 1.15);
            check(
                "selection beside same text".into(),
                c.selection,
                c.same_text,
                1.35,
            );
            check("added".into(), c.on_added, c.added, READABLE);
            check("removed".into(), c.on_removed, c.removed, READABLE);
            for (name, surface) in [("sheet", c.sheet), ("current line", c.current_line)] {
                check(
                    format!("unsaved bar on {name}"),
                    c.unsaved,
                    surface,
                    VISIBLE,
                );
                check(format!("saved bar on {name}"), c.saved, surface, VISIBLE);
            }
            for (index, pen) in c.pens.iter().enumerate() {
                check(format!("pen {}", index + 1), c.on_pen, *pen, READABLE);
            }
            for &style in Style::ALL {
                let color = theme.look(style).color.unwrap_or(c.ink);
                for (name, surface) in [
                    ("sheet", c.sheet),
                    ("current line", c.current_line),
                    ("same text", c.same_text),
                    ("added", c.added),
                    ("removed", c.removed),
                ] {
                    check(
                        format!("{} on {name}", style.name()),
                        color,
                        surface,
                        READABLE,
                    );
                }
                let selected = color.readable_on(c.selection, c.ink);
                check(
                    format!("selected {}", style.name()),
                    selected,
                    c.selection,
                    READABLE,
                );
            }
        }
        assert!(problems.is_empty(), "\n{}", problems.join("\n"));
    }

    #[test]
    fn colours_change_only_as_far_as_needed() {
        let (white, black) = (Color::rgb(0xFFFFFF), Color::rgb(0));
        let blue = Color::rgb(0x1F4FD8);
        assert_eq!(blue.readable_on(white, black), blue);
        let background = Color::rgb(0x8FCEFF);
        let darker = blue.readable_on(background, black);
        assert!(darker != blue && darker != black);
        assert!(darker.contrast(background) >= READABLE);
        // Still blue.
        assert!(darker.blue > darker.red && darker.blue > darker.green);
    }

    #[test]
    fn a_theme_can_build_on_another() {
        let mut themes = Themes::default();
        themes
            .add("name = 'Mine'\nbased-on = 'Ink'\nmargin = 'none'\n[colors]\naccent = '#ABCDEF'\n[syntax]\nstring = { color = '#123456', italic = true }")
            .unwrap();
        let mine = themes.get("mine", false);
        assert!(mine.is_dark);
        assert_eq!(mine.margin, Margin::None);
        assert_eq!(mine.colors.accent.to_string(), "#ABCDEF");
        assert!(mine.look(Style::String).italic);
        // Kinds that are not mentioned follow the more general one.
        assert_eq!(mine.look(Style::Regex), mine.look(Style::String));
        assert_eq!(themes.get("Gone", true).name, "Ink");
        assert!(
            themes
                .add("name = 'X'\n[colors]\n")
                .unwrap_err()
                .what
                .contains("desk")
        );
        assert!(
            themes
                .add("name = 'X'\nbased-on = 'Y'")
                .unwrap_err()
                .what
                .contains("Y")
        );
        assert!(
            themes
                .add("name = 'X'\nbased-on = 'Ink'\n[syntax]\nfoo = '#fff'")
                .unwrap_err()
                .what
                .contains("foo")
        );
    }
}
