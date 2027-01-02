//! The theme in use, as the toolkit wants it.

use std::{
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use gpui::{App, Global, Hsla, Rgba, SharedString};
use openpad_core::{
    marks::PENS,
    syntax::Style,
    theme::{Color, Margin, Theme},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub color: Hsla,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

/// Every colour the app paints with.
#[derive(Clone, Debug)]
pub struct Skin {
    pub name: SharedString,
    /// Another one each time a theme is put on. It may have changed meanwhile.
    pub number: u64,
    pub is_dark: bool,
    pub is_ruled: bool,
    pub margin_style: Margin,
    pub desk: Hsla,
    pub sheet: Hsla,
    pub line: Hsla,
    pub ink: Hsla,
    pub ink_soft: Hsla,
    pub ink_faint: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub margin: Hsla,
    pub rule: Hsla,
    pub current_line: Hsla,
    pub selection: Hsla,
    pub same_text: Hsla,
    pub hover: Hsla,
    pub field: Hsla,
    pub pens: [Hsla; PENS as usize],
    /// Text marked with a pen.
    pub on_pen: Hsla,
    pub added: Hsla,
    pub on_added: Hsla,
    pub removed: Hsla,
    pub on_removed: Hsla,
    pub unsaved: Hsla,
    pub saved: Hsla,
    /// What menus and dialogs float above.
    pub shadow: Hsla,
    looks: Rc<[Look]>,
    selected_looks: Rc<[Look]>,
    selected_on_pen: Hsla,
}

pub fn hsla(color: Color) -> Hsla {
    let part = |value: u8| f32::from(value) / 255.0;
    Rgba {
        r: part(color.red),
        g: part(color.green),
        b: part(color.blue),
        a: part(color.alpha),
    }
    .into()
}

impl Skin {
    /// `is_ruled` is for lines on themes that have none of their own.
    pub fn new(theme: &Theme, is_ruled: bool) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let c = &theme.colors;
        let ink = hsla(c.ink);
        let looks = |adjust: &dyn Fn(Color) -> Color| {
            Style::ALL
                .iter()
                .map(|&style| {
                    let look = theme.look(style);
                    Look {
                        color: hsla(adjust(look.color.unwrap_or(c.ink))),
                        bold: look.bold,
                        italic: look.italic,
                        underline: look.underline,
                    }
                })
                .collect()
        };
        let selected = |color: Color| color.readable_on(c.selection, c.ink);
        Self {
            name: theme.name.clone().into(),
            number: NEXT.fetch_add(1, Ordering::Relaxed),
            is_dark: theme.is_dark,
            is_ruled: theme.is_ruled || is_ruled,
            margin_style: theme.margin,
            desk: hsla(c.desk),
            sheet: hsla(c.sheet),
            line: hsla(c.line),
            ink,
            ink_soft: hsla(c.ink_soft),
            ink_faint: hsla(c.ink_faint),
            accent: hsla(c.accent),
            on_accent: hsla(c.on_accent),
            margin: hsla(c.margin),
            rule: hsla(c.rule),
            current_line: hsla(c.current_line),
            selection: hsla(c.selection),
            same_text: hsla(c.same_text),
            hover: hsla(c.hover),
            field: hsla(c.field),
            pens: c.pens.map(hsla),
            on_pen: hsla(c.on_pen),
            added: hsla(c.added),
            on_added: hsla(c.on_added),
            removed: hsla(c.removed),
            on_removed: hsla(c.on_removed),
            unsaved: hsla(c.unsaved),
            saved: hsla(c.saved),
            shadow: Hsla {
                h: 0.62,
                s: 0.2,
                l: 0.05,
                a: if theme.is_dark { 0.6 } else { 0.26 },
            },
            looks: looks(&|color| color),
            selected_looks: looks(&selected),
            selected_on_pen: hsla(selected(c.on_pen)),
        }
    }

    pub fn look(&self, style: Style) -> Look {
        self.looks[style as usize]
    }

    /// The looks and the colour of marked text, for text that is selected or
    /// not. They only differ where a colour could not be read on the selection.
    pub fn looks(&self, is_selected: bool) -> (&[Look], Hsla) {
        if is_selected {
            (&self.selected_looks, self.selected_on_pen)
        } else {
            (&self.looks, self.on_pen)
        }
    }
}

struct Current(Rc<Skin>);

impl Global for Current {}

pub fn set(skin: Skin, cx: &mut App) {
    cx.set_global(Current(Rc::new(skin)));
}

pub trait ActiveSkin {
    fn skin(&self) -> Rc<Skin>;
}

impl ActiveSkin for App {
    fn skin(&self) -> Rc<Skin> {
        self.global::<Current>().0.clone()
    }
}
