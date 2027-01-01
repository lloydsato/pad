//! The settings window.

use gpui::App;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    General,
    Shortcuts,
    About,
}

pub fn open(_: Section, _: &mut App) {}
