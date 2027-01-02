//! How files and folders are written.

use std::path::{Path, is_separator};

use gpui::{
    App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    Pixels, ShapedLine, SharedString, Style, TextAlign, TextRun, Window, px, size,
};
use unicode_segmentation::UnicodeSegmentation;

/// A path with the home folder written as `~`.
pub fn readable_path(path: &Path) -> String {
    let home = dirs::home_dir();
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if cfg!(unix) => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// A path in as much room as there is. Its end says more than its beginning, so
/// whole folders give way there.
pub fn path_text(path: impl Into<SharedString>) -> PathText {
    let path = path.into();
    // There can be a line break in a name.
    match path.contains(['\n', '\r']) {
        true => PathText(path.replace(['\n', '\r'], " ").into()),
        false => PathText(path),
    }
}

pub struct PathText(SharedString);

/// What `path` is if there is no room for all of it.
fn shortened(path: &str, fits: impl Fn(&str) -> bool) -> String {
    let from = |at: &usize| format!("…{}", &path[*at..]);
    let first = |places: &[usize]| places.partition_point(|at| !fits(&from(at)));
    let folders: Vec<usize> = path.match_indices(is_separator).map(|(at, _)| at).collect();
    // One at the very beginning stands for no folder.
    let folders = folders.strip_prefix(&[0]).unwrap_or(&folders);
    if let Some(at) = folders.get(first(folders)) {
        return from(at);
    }
    // Not even the last name fits.
    let name = folders.last().map_or(0, |at| at + 1);
    let letters = path[name..].grapheme_indices(true).skip(1);
    let letters: Vec<usize> = letters.map(|(at, _)| name + at).collect();
    (letters.get(first(&letters))).map_or_else(|| "…".to_owned(), from)
}

/// What a text is written in.
pub struct Writing {
    run: TextRun,
    size: Pixels,
    line_height: Pixels,
    align: TextAlign,
}

impl Writing {
    fn line(&self, text: SharedString, window: &Window) -> ShapedLine {
        let run = TextRun {
            len: text.len(),
            ..self.run.clone()
        };
        let system = window.text_system();
        system.shape_line(text, self.size, &[run], None)
    }
}

impl Element for PathText {
    type RequestLayoutState = Writing;
    type PrepaintState = ShapedLine;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, Writing) {
        let style = window.text_style();
        let writing = Writing {
            run: style.to_run(0),
            size: style.font_size.to_pixels(window.rem_size()),
            line_height: window.line_height(),
            align: style.text_align,
        };
        let whole = writing.line(self.0.clone(), window).width().ceil();
        let height = writing.line_height;
        let layout = window.request_measured_layout(Style::default(), move |known, room, _, _| {
            let width = match room.width {
                AvailableSpace::Definite(room) => whole.min(room),
                AvailableSpace::MinContent | AvailableSpace::MaxContent => whole,
            };
            size(known.width.unwrap_or(width), height)
        });
        (layout, writing)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        writing: &mut Writing,
        window: &mut Window,
        _: &mut App,
    ) -> ShapedLine {
        let line = writing.line(self.0.clone(), window);
        // Less than that is a matter of rounding.
        let room = bounds.size.width + px(0.5);
        if line.width() <= room {
            return line;
        }
        let fits = |text: &str| writing.line(text.to_owned().into(), window).width() <= room;
        writing.line(shortened(&self.0, fits).into(), window)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        writing: &mut Writing,
        line: &mut ShapedLine,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (height, width) = (writing.line_height, Some(bounds.size.width));
        let result = line.paint(bounds.origin, height, writing.align, width, window, cx);
        debug_assert!(result.is_ok(), "{result:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_give_way_from_the_beginning() {
        let short = |path: &str, room: usize| shortened(path, |text| text.chars().count() <= room);
        let path = "/home/work/tideline/src/tide.rs";
        assert_eq!(short(path, 30), "…/work/tideline/src/tide.rs");
        assert_eq!(short(path, 22), "…/tideline/src/tide.rs");
        assert_eq!(short(path, 21), "…/src/tide.rs");
        assert_eq!(short(path, 9), "…/tide.rs");
        assert_eq!(short(path, 8), "…ide.rs");
        assert_eq!(short(path, 4), "….rs");
        assert_eq!(short(path, 0), "…");
        // The first sign of a whole path stands for no folder.
        assert_eq!(short("/usr/share", 9), "…/share");
        assert_eq!(short("/usr", 4), "…usr");
        // What looks like one letter stays one.
        assert_eq!(short("a/e\u{301}te\u{301}", 5), "…te\u{301}");
        assert_eq!(short("", 0), "…");
    }
}
