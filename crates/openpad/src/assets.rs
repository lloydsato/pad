//! Icons and fonts, built into the program.

use std::borrow::Cow;

use gpui::{
    App, AssetSource, Bounds, Div, Hsla, Img, IntoElement, ParentElement, Pixels, SharedString,
    Styled, TransformationMatrix, Window, canvas, div, img, px,
};

macro_rules! icons {
    ($($name:ident = $file:literal),* $(,)?) => {
        /// The icons, by what they show. From Lucide, ISC licence.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Icon {
            $($name),*
        }

        impl Icon {
            fn path(self) -> &'static str {
                match self {
                    $(Self::$name => concat!("icons/", $file, ".svg")),*
                }
            }
        }

        const ICONS: &[(&str, &[u8])] = &[
            $((
                concat!("icons/", $file, ".svg"),
                include_bytes!(concat!("../assets/icons/", $file, ".svg")),
            )),*
        ];
    };
}

icons! {
    ArrowDown = "arrow-down",
    ArrowLeft = "arrow-left",
    ArrowRight = "arrow-right",
    ArrowUp = "arrow-up",
    Bookmark = "bookmark",
    CaseSensitive = "case-sensitive",
    Check = "check",
    ChevronDown = "chevron-down",
    ChevronLeft = "chevron-left",
    ChevronRight = "chevron-right",
    Alert = "circle-alert",
    Copy = "copy",
    File = "file",
    FileCode = "file-code",
    FileDiff = "file-diff",
    FileLock = "file-lock",
    FilePlus = "file-plus",
    FileText = "file-text",
    Filter = "list-filter",
    Folder = "folder",
    FolderOpen = "folder-open",
    History = "history",
    Info = "info",
    Keyboard = "keyboard",
    Languages = "languages",
    ListTree = "list-tree",
    Lock = "lock",
    Map = "map",
    Menu = "menu",
    Minus = "minus",
    Highlighter = "highlighter",
    More = "ellipsis",
    Notebook = "notebook-pen",
    Palette = "palette",
    PanelLeft = "panel-left",
    Pencil = "pencil",
    Pin = "pin",
    Play = "play",
    Plus = "plus",
    Regex = "regex",
    Replace = "replace",
    Restore = "rotate-ccw",
    Search = "search",
    Selection = "text-select",
    Settings = "settings",
    Space = "space",
    Split = "columns-2",
    Square = "square",
    Terminal = "square-terminal",
    Type = "type",
    WholeWord = "whole-word",
    Close = "x",
}

impl Icon {
    /// An icon of 16 points in the colour of the text around it.
    pub fn show(self) -> Div {
        self.sized(16.0)
    }

    pub fn sized(self, size: f32) -> Div {
        // The element for SVGs has a colour of its own only. This one goes with
        // the text around it, also while the pointer is over a button.
        let picture = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                let color = window.text_style().color;
                self.paint(bounds, color, window, cx);
            },
        );
        div().flex_none().size(px(size)).child(picture.size_full())
    }

    /// Paints it without going through layout.
    pub fn paint(self, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window, cx: &App) {
        let _ = window.paint_svg(
            bounds,
            self.path().into(),
            None,
            TransformationMatrix::unit(),
            color,
            cx,
        );
    }
}

impl IntoElement for Icon {
    type Element = Div;

    fn into_element(self) -> Div {
        self.show()
    }
}

const LOGO: &str = "logo.svg";

/// The icon of the app itself.
pub fn logo(size: f32) -> Img {
    img(LOGO).flex_none().size(px(size))
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if path == LOGO {
            return Ok(Some(Cow::Borrowed(include_bytes!("../assets/logo.svg"))));
        }
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

/// The font code is shown in unless another one is chosen.
pub const CODE_FONT: &str = "JetBrains Mono";

pub fn load_fonts(cx: &App) -> gpui::Result<()> {
    cx.text_system().add_fonts(vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Italic.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-BoldItalic.ttf").as_slice()),
    ])
}
