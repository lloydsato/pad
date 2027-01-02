//! Playing commands back: once, several times, or as long as there is text left
//! to do it to.

use super::{Context, Editor, Outcome};
use crate::{
    command::{Command, Motion},
    document::Document,
    selection::{Selection, Selections},
};

/// How often a macro is played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Times {
    Once,
    /// As often as this, unless there is nothing left to do before.
    Many(usize),
    /// To the end of the text, or to the start if that is where it goes.
    ToTheEnd,
}

/// What came of playing a macro.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Played {
    pub times: usize,
    /// Of the last command.
    pub outcome: Outcome,
}

/// Where a macro is headed that is played again and again.
pub struct Course {
    is_back: bool,
    /// It goes from line to line, and not from word to word or match to match.
    is_by_line: bool,
}

/// How far a macro had come before it was played once more.
pub struct Place {
    /// How many lines it has left behind, and how many are ahead.
    behind: usize,
    ahead: usize,
    /// How much of the text is ahead.
    rest: usize,
}

/// Which way a command goes, if that is the point of it: back is `true`.
fn heading(command: &Command) -> Option<bool> {
    use Motion as M;
    match command {
        Command::FindNext(_) => Some(false),
        Command::FindPrevious(_) => Some(true),
        Command::Move(motion) | Command::Extend(motion) => match motion {
            M::Down | M::PageDown | M::ParagraphDown => Some(false),
            M::NextBookmark | M::NextMark(_) | M::NextChange => Some(false),
            M::Up | M::PageUp | M::ParagraphUp => Some(true),
            M::PreviousBookmark | M::PreviousMark(_) | M::PreviousChange => Some(true),
            _ => None,
        },
        _ => None,
    }
}

/// Whether a command goes up or down by rows or paragraphs.
fn is_vertical(command: &Command) -> bool {
    use Motion as M;
    let (Command::Move(motion) | Command::Extend(motion)) = command else {
        return false;
    };
    matches!(
        motion,
        M::Up | M::Down | M::PageUp | M::PageDown | M::ParagraphUp | M::ParagraphDown
    )
}

/// Whether a command that goes to the next of something began again at the other
/// end of the text.
fn has_started_over(command: &Command, before: &Selections, after: &Selections) -> bool {
    if is_vertical(command) {
        return false;
    }
    let (before, after) = (before.primary(), after.primary());
    match heading(command) {
        Some(false) => after.start() < before.start() || after.range() == before.range(),
        Some(true) => after.end() > before.end() || after.range() == before.range(),
        None => false,
    }
}

impl Course {
    pub fn of<'a>(commands: impl IntoIterator<Item = &'a Command>) -> Self {
        let (mut back, mut forth, mut is_by_line) = (false, false, false);
        for command in commands {
            match heading(command) {
                Some(true) => back = true,
                Some(false) => forth = true,
                None => {}
            }
            is_by_line |= is_vertical(command)
                || matches!(
                    command,
                    Command::SelectLine | Command::DeleteLines | Command::JoinLines
                );
        }
        Self {
            is_back: back && !forth,
            is_by_line,
        }
    }

    /// Of several carets, the one that gets to the end first.
    fn foremost(&self, editor: &Editor) -> Selection {
        let selections = editor.selections.as_slice();
        let index = if self.is_back {
            0
        } else {
            selections.len() - 1
        };
        selections[index]
    }

    pub fn place(&self, editor: &Editor, document: &Document) -> Place {
        let (text, head) = (document.text(), self.foremost(editor).head);
        let above = text.line_of(head);
        let below = text.last_line() - above;
        if self.is_back {
            Place {
                behind: below,
                ahead: above,
                rest: head,
            }
        } else {
            Place {
                behind: above,
                ahead: below,
                rest: text.len() - head,
            }
        }
    }

    /// Whether playing it once more makes sense after it was played.
    pub fn goes_on(&self, before: &Place, editor: &Editor, document: &Document) -> bool {
        let now = self.place(editor, document);
        // Nothing may bring it back to where it has been.
        let has_less = now.rest < before.rest;
        let has_fewer_lines = now.rest == before.rest && now.ahead < before.ahead;
        if !(has_less || has_fewer_lines) || now.behind < before.behind {
            return false;
        }
        let text = document.text();
        if now.rest > 0 {
            return true;
        }
        // At the very end. The last line still has its turn, unless it is just
        // what follows the last line break.
        self.is_by_line && (self.is_back || !text.line_range(text.last_line()).is_empty())
    }
}

impl Editor {
    /// Plays commands one after the other, which is undone in one step. Stops
    /// where one of them cannot be done.
    pub fn play(
        &mut self,
        document: &mut Document,
        commands: &[Command],
        times: Times,
        cx: &mut Context,
    ) -> Played {
        if commands.is_empty() {
            return Played::default();
        }
        self.sync(document);
        let course = Course::of(commands);
        let most = match times {
            Times::Once => 1,
            Times::Many(most) => most,
            Times::ToTheEnd => usize::MAX,
        };
        let history = document.history_mut();
        history.seal();
        history.begin_group_from(self.selections.clone());
        document.begin_batch();
        let mut played = Played::default();
        while played.times < most {
            let place = course.place(self, document);
            let revision = document.revision();
            let pass = self.pass(document, commands, &course, times, cx);
            let is_complete = pass.is_ok();
            played.outcome = pass.unwrap_or_else(|outcome| outcome);
            if !is_complete {
                // Often the last thing it does is to go on to a next line.
                played.times += usize::from(document.revision() != revision);
                break;
            }
            played.times += 1;
            if times == Times::ToTheEnd && !course.goes_on(&place, self, document) {
                break;
            }
        }
        document.end_batch();
        document.history_mut().end_group();
        played
    }

    /// Plays every command once. Gives an error if one cannot be done, and, if
    /// it is played more than once, if one finds no further line or match.
    pub fn pass(
        &mut self,
        document: &mut Document,
        commands: &[Command],
        course: &Course,
        times: Times,
        cx: &mut Context,
    ) -> Result<Outcome, Outcome> {
        let mut whole = Outcome::default();
        for command in commands {
            // Macros leave out what was undone while they were recorded.
            if matches!(command, Command::Undo | Command::Redo) {
                continue;
            }
            let before = self.selections.clone();
            let head = course.foremost(self).head;
            let row = self.display.row_of(document.text(), head);
            let outcome = self.run(document, command, cx);
            if outcome.failed {
                return Err(outcome);
            }
            whole.scroll = whole.scroll.max(outcome.scroll);
            whole.message = outcome.message.or(whole.message);
            if times == Times::Once {
                continue;
            }
            if has_started_over(command, &before, &self.selections) {
                self.selections = before;
                return Err(Outcome::failed("There is nothing further on"));
            }
            if is_vertical(command) {
                let (text, now) = (document.text(), course.foremost(self).head);
                let is_stuck = now == head || self.display.row_of(text, now) == row;
                // The empty line after the last line break is none to work on.
                let is_past = times == Times::ToTheEnd
                    && !course.is_back
                    && now == text.len()
                    && text.line_range(text.last_line()).is_empty();
                if is_stuck || is_past {
                    return Err(whole);
                }
            }
        }
        Ok(whole)
    }
}
