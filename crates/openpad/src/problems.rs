//! What is wrong with OpenPad++'s own files, the ones people can write themselves.
//! It is said at the bottom of the window, with a way to put it right.

use std::path::{Path, PathBuf};

use gpui::{App, BorrowAppContext, Div, Role, Stateful, Styled, prelude::*};
use openpad_core::handwritten::Mistake;

use crate::{
    assets::Icon,
    commands::{AppCommand, Do},
    skin::ActiveSkin,
    state::{AppState, State},
    ui::{self, Spoken},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// What it is about. There is never more than one for each.
    pub about: String,
    /// What is wrong in there, the first thing first.
    pub what: Vec<Mistake>,
    /// Where it can be put right.
    pub file: Option<PathBuf>,
}

impl Problem {
    /// Nothing, if nothing is wrong.
    pub fn of(about: impl Into<String>, what: Vec<Mistake>, file: Option<&Path>) -> Option<Self> {
        (!what.is_empty()).then(|| Self {
            about: about.into(),
            what,
            file: file.map(Path::to_owned),
        })
    }

    fn text(&self) -> String {
        let what = self.what.first().map(ToString::to_string);
        let what = what.unwrap_or_default();
        match self.what.len() {
            0 | 1 => format!("{} {what}", self.about),
            number => format!("{} {what} (and {} more)", self.about, number - 1),
        }
    }
}

pub fn report(problem: Option<Problem>, cx: &mut App) {
    let Some(problem) = problem else { return };
    cx.update_global(|state: &mut State, _| {
        state.problems.retain(|known| known.about != problem.about);
        state.problems.push(problem);
    });
    cx.refresh_windows();
}

/// Forgets what was wrong, because it is put right or not wanted to be known.
pub fn forget(which: impl Fn(&Problem) -> bool, cx: &mut App) {
    if cx.state().problems.iter().any(&which) {
        cx.update_global(|state: &mut State, _| {
            state.problems.retain(|problem| !which(problem));
        });
        cx.refresh_windows();
    }
}

/// The first of them, for the bottom of a window.
pub fn bar(cx: &App) -> Option<Stateful<Div>> {
    let skin = cx.skin();
    let problem = cx.state().problems.first()?.clone();
    let text = problem.text();
    let line = problem.what.first().and_then(|mistake| mistake.line);
    let Problem { about, file, .. } = problem;
    let open = file.map(|file| {
        ui::button("open-problem", "Open File", false, cx).on_press(move |_, window, cx| {
            let open = AppCommand::OpenAt(file.clone(), line.unwrap_or(1));
            window.dispatch_action(Box::new(Do(open)), cx);
        })
    });
    let fine = ui::button("forget-problem", "OK", false, cx).on_press(move |_, _, cx| {
        forget(|problem| problem.about == about, cx);
    });
    Some(
        ui::notice(Icon::Alert, &text, open.into_iter().chain([fine]), &skin)
            .id("problem")
            .role(Role::Group)
            .aria_label("Problem")
            .border_t_1(),
    )
}
