//! Everything the app can do, in one table. Menus, the command palette,
//! shortcuts and the shortcut settings are all made from it, so they cannot
//! disagree with each other.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    rc::Rc,
    sync::OnceLock,
    time::Duration,
};

use gpui::{
    Action, App, BorrowAppContext, KeyBinding, KeyBindingContextPredicate, Keystroke, Menu,
    MenuItem, OperatingSystem, OsAction, SystemMenuType,
};
use openpad_core::{
    command::{Arrangement, Command, LineAction, LineOperation, Motion, Sequence},
    handwritten::{Mistake, did_you_mean},
    settings::{Settings, Shortcut},
    transform::{Blanks, Case, Convert, Digest, Sort, SortKey},
};

use crate::{
    editor::Run,
    state::{AppState, State},
    system,
};

/// What the app does, as opposed to what is done to text.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AppCommand {
    NewNote,
    NewWindow,
    Open,
    OpenPath(std::path::PathBuf),
    /// The same, at a line, counted from one.
    OpenAt(std::path::PathBuf, usize),
    OpenFolder,
    CloseFolder,
    Save,
    SaveAs,
    SaveAll,
    Reload,
    Rename,
    CloseTab,
    CloseOtherTabs,
    CloseTabsToTheRight,
    CloseAllTabs,
    CloseWindow,
    ReopenClosed,
    Reveal,
    CopyPath,
    PinTab,
    Export,
    Print,
    Quit,

    Find,
    Replace,
    FindNext,
    FindPrevious,
    FindAll,
    UseSelectionForFind,
    FindInFiles,
    FilterLines,

    Palette,
    GoToFile,
    GoToLine,
    GoToSymbol,
    GoBack,
    GoForward,
    NextTab,
    PreviousTab,
    Tab(usize),
    MoveTabLeft,
    MoveTabRight,
    OtherSide,
    NextPart,
    PreviousPart,
    OpenMenu,
    MainMenu,

    ToggleSidebar,
    ShowFiles,
    ShowSymbols,
    ShowBookmarks,
    ToggleMap,
    ToggleWrap,
    ToggleInvisibles,
    ToggleLineNumbers,
    ToggleRuler,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    SplitRight,
    SplitDown,
    CloseSplit,
    ScrollTogether,
    ToggleReadOnly,
    FollowFile,
    FullScreen,

    CompareWithSaved,
    CompareWithFile,
    CompareWithClipboard,
    CompareSides,
    UseLeftSide,
    UseRightSide,
    Versions,

    Statistics,
    InspectCharacters,
    CopyDataPath,
    AlignTable,
    OpenLink,
    PasteFromHistory,
    InsertDate,
    InsertSnippet,
    Complete,

    RecordMacro,
    PlayMacro,
    PlayMacroMany,
    SaveMacro,
    RunMacro(String),
    RunScript(String),
    StopScripts,
    OpenScripts,

    ChooseLanguage,
    ChooseEncoding,
    ChooseLineEnding,
    ChooseIndent,
    ChooseTheme,
    Settings,
    Shortcuts,
    OpenSettingsFile,
    About,
    Website,
    Minimize,
    Zoom,
    Hide,
    HideOthers,
    ShowAll,
}

impl AppCommand {
    /// Whether it has nothing to do with what is in the window in front.
    pub fn is_for_the_app(&self) -> bool {
        matches!(
            self,
            Self::NewWindow
                | Self::Quit
                | Self::Settings
                | Self::Shortcuts
                | Self::OpenScripts
                | Self::About
                | Self::Website
                | Self::Minimize
                | Self::Zoom
                | Self::FullScreen
                | Self::Hide
                | Self::HideOthers
                | Self::ShowAll
        )
    }

    /// Whether it makes sense while no window with text is in front.
    pub fn works_without_window(&self) -> bool {
        matches!(
            self,
            Self::NewNote
                | Self::Open
                | Self::OpenPath(_)
                | Self::OpenAt(..)
                | Self::OpenFolder
                | Self::ReopenClosed
                | Self::FindInFiles
                | Self::Palette
                | Self::GoToFile
                | Self::ChooseTheme
                | Self::OpenSettingsFile
        )
    }
}

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = openpad, no_json)]
pub struct Do(pub AppCommand);

/// Either kind.
#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Edit(Command),
    App(AppCommand),
}

impl What {
    pub fn action(&self) -> Box<dyn Action> {
        match self {
            Self::Edit(command) => Box::new(Run(command.clone())),
            Self::App(command) => Box::new(Do(command.clone())),
        }
    }
}

pub struct Entry {
    /// For settings files. Never changes.
    pub id: &'static str,
    pub title: &'static str,
    pub group: &'static str,
    pub what: What,
    /// Where its shortcuts work.
    context: Option<&'static str>,
    mac: &'static str,
    other: &'static str,
}

impl Entry {
    /// The shortcuts it has unless others are set.
    pub fn default_keys(&self) -> Vec<String> {
        let keys = if cfg!(target_os = "macos") {
            self.mac
        } else {
            self.other
        };
        split_keys(keys, self.mac)
    }

    pub fn keys(&self, settings: &Settings) -> Vec<String> {
        match settings.shortcuts.get(self.id) {
            Some(shortcut) => shortcut.keys().into_iter().map(str::to_owned).collect(),
            None => {
                let mut keys = self.default_keys();
                keys.retain(|keys| !is_taken(keys, settings));
                keys
            }
        }
    }
}

/// Whether someone wants a usual shortcut, or the first part of it, to do
/// something else. That goes before everything that is usual.
fn is_taken(keys: &str, settings: &Settings) -> bool {
    thread_local! {
        /// The shortcuts that are set, and the same in one certain spelling.
        static OWN: RefCell<(BTreeMap<String, Shortcut>, Vec<String>)> = RefCell::default();
    }
    if settings.shortcuts.is_empty() {
        return false;
    }
    OWN.with_borrow_mut(|(known, own)| {
        if *known != settings.shortcuts {
            known.clone_from(&settings.shortcuts);
            let all = known.values().flat_map(Shortcut::keys);
            *own = all.filter_map(canonical).collect();
        }
        let keys = canonical(keys);
        keys.is_some_and(|keys| own.iter().any(|own| *own == keys || is_start(own, &keys)))
    })
}

/// Whether a shortcut of several key presses begins with another one.
fn is_start(short: &str, long: &str) -> bool {
    long.strip_prefix(short)
        .is_some_and(|rest| rest.starts_with(' '))
}

/// Several shortcuts are separated by commas. `=` stands for the same as on a
/// Mac with Ctrl instead of ⌘.
fn split_keys(keys: &str, mac: &str) -> Vec<String> {
    let keys = if keys == "=" {
        mac.replace("cmd-", "ctrl-")
    } else {
        keys.to_owned()
    };
    keys.split(", ")
        .filter(|keys| !keys.is_empty())
        .map(str::to_owned)
        .collect()
}

const TEXT: Option<&str> = Some("Editor || Field");
const PAGE: Option<&str> = Some("Editor");
/// The same while a list or a button of the window has the focus.
const PAGE_AND_LISTS: Option<&str> = Some("Editor || (Workspace && !Field && !Popup)");
const ANYWHERE: Option<&str> = None;

// One command, one line: this is a table, and long tables read best that way.
#[rustfmt::skip]
fn build() -> Vec<Entry> {
    use AppCommand as A;
    use Command as C;
    use Motion as M;
    let mut list = Vec::new();
    let mut group;
    let mut add = |group: &'static str,
                   id: &'static str,
                   title: &'static str,
                   what: What,
                   context: Option<&'static str>,
                   mac: &'static str,
                   other: &'static str| {
        list.push(Entry {
            id,
            title,
            group,
            what,
            context,
            mac,
            other,
        });
    };
    macro_rules! app {
        ($id:expr, $title:literal, $what:expr, $mac:literal, $other:literal) => {
            add(group, $id, $title, What::App($what), ANYWHERE, $mac, $other)
        };
    }
    macro_rules! page {
        ($id:literal, $title:literal, $what:expr, $mac:literal, $other:literal) => {
            add(group, $id, $title, What::Edit($what), PAGE, $mac, $other)
        };
        ($id:literal, $title:literal, $what:expr) => {
            add(group, $id, $title, What::Edit($what), PAGE, "", "")
        };
    }
    macro_rules! text {
        ($id:literal, $title:literal, $what:expr, $mac:literal, $other:literal) => {
            add(group, $id, $title, What::Edit($what), TEXT, $mac, $other)
        };
    }

    group = "File";
    app!("new-note", "New Note", A::NewNote, "cmd-n, cmd-t", "=");
    app!("new-window", "New Window", A::NewWindow, "cmd-shift-n", "=");
    app!("open", "Open…", A::Open, "cmd-o", "=");
    app!("open-folder", "Open Folder…", A::OpenFolder, "cmd-alt-o", "=");
    app!("close-folder", "Close Folder", A::CloseFolder, "", "");
    app!("save", "Save", A::Save, "cmd-s", "=");
    app!("save-as", "Save As…", A::SaveAs, "cmd-shift-s", "=");
    app!("save-all", "Save All", A::SaveAll, "cmd-alt-s", "=");
    app!("reload", "Reload from Disk", A::Reload, "", "");
    app!("rename", "Rename…", A::Rename, "", "");
    app!("close-tab", "Close Tab", A::CloseTab, "cmd-w", "=");
    app!("close-other-tabs", "Close Other Tabs", A::CloseOtherTabs, "cmd-alt-w", "=");
    app!("close-tabs-right", "Close Tabs to the Right", A::CloseTabsToTheRight, "", "");
    app!("close-all-tabs", "Close All Tabs", A::CloseAllTabs, "", "");
    app!("close-window", "Close Window", A::CloseWindow, "cmd-shift-w", "=");
    app!("reopen-closed", "Reopen Closed Tab", A::ReopenClosed, "cmd-shift-t", "=");
    if cfg!(target_os = "macos") {
        app!("reveal", "Show in Finder", A::Reveal, "", "");
    } else {
        app!("reveal", "Show in File Manager", A::Reveal, "", "");
    }
    app!("copy-path", "Copy File Path", A::CopyPath, "cmd-alt-c", "=");
    app!("pin-tab", "Pin Tab", A::PinTab, "", "");
    app!("export", "Export as HTML…", A::Export, "", "");
    app!("print", "Print…", A::Print, "", "");
    app!("quit", "Quit OpenPad++", A::Quit, "cmd-q", "=");

    group = "Edit";
    text!("undo", "Undo", C::Undo, "cmd-z", "=");
    text!("redo", "Redo", C::Redo, "cmd-shift-z", "ctrl-y, ctrl-shift-z");
    text!("cut", "Cut", C::Cut, "cmd-x", "ctrl-x, shift-delete");
    text!("copy", "Copy", C::Copy, "cmd-c", "ctrl-c, ctrl-insert");
    text!("copy-append", "Copy and Append", C::CopyAppend, "cmd-shift-c", "=");
    text!("paste", "Paste", C::Paste, "cmd-v", "ctrl-v, shift-insert");
    text!("paste-plain", "Paste as Typed Text", C::PastePlain, "cmd-shift-v", "=");
    app!("paste-from-history", "Paste from History…", A::PasteFromHistory, "cmd-alt-v", "=");
    page!("new-line-below", "Insert Line Below", C::NewLineBelow, "cmd-enter", "=");
    page!("new-line-above", "Insert Line Above", C::NewLineAbove, "cmd-shift-enter", "=");
    page!("new-line-plain", "Line Break Without Indent", C::NewLinePlain, "shift-enter", "shift-enter");
    page!("indent", "Indent", C::Indent, "cmd-]", "=");
    page!("outdent", "Outdent", C::Outdent, "cmd-[, shift-tab", "=");
    text!("transpose", "Transpose Characters", C::Transpose, "ctrl-t", "");
    page!("toggle-comment", "Toggle Comment", C::ToggleLineComment, "cmd-/", "=");
    page!("toggle-block-comment", "Toggle Block Comment", C::ToggleBlockComment, "cmd-alt-/", "ctrl-shift-/");
    app!("insert-date", "Insert Date and Time", A::InsertDate, "", "f5");
    app!("insert-snippet", "Insert Snippet…", A::InsertSnippet, "", "");
    app!("complete", "Complete Word", A::Complete, "ctrl-space, alt-escape", "ctrl-space");

    group = "Lines";
    page!("duplicate-lines", "Duplicate Lines", C::DuplicateLines, "cmd-shift-d", "=");
    page!("delete-lines", "Delete Lines", C::DeleteLines, "cmd-shift-k", "ctrl-shift-k");
    page!("move-lines-up", "Move Lines Up", C::MoveLinesUp, "alt-up", "alt-up");
    page!("move-lines-down", "Move Lines Down", C::MoveLinesDown, "alt-down", "alt-down");
    page!("join-lines", "Join Lines", C::JoinLines, "ctrl-j", "ctrl-j");
    let sort = |key, descending| C::Lines(LineOperation::Sort(Sort { key, descending }));
    page!("sort-lines", "Sort Lines", sort(SortKey::Natural, false));
    page!("sort-lines-descending", "Sort Lines, Last First", sort(SortKey::Natural, true));
    page!("sort-lines-exact", "Sort Lines by Exact Characters", sort(SortKey::Exact, false));
    page!("sort-lines-number", "Sort Lines by Number", sort(SortKey::Number, false));
    page!("sort-lines-number-descending", "Sort Lines by Number, Largest First", sort(SortKey::Number, true));
    page!("sort-lines-length", "Sort Lines by Length", sort(SortKey::Length, false));
    page!("reverse-lines", "Reverse Lines", C::Lines(LineOperation::Reverse));
    page!("shuffle-lines", "Shuffle Lines", C::Lines(LineOperation::Shuffle));
    page!("unique-lines", "Remove Duplicate Lines", C::Lines(LineOperation::RemoveDuplicates));
    page!("unique-neighbors", "Remove Repeated Lines", C::Lines(LineOperation::RemoveConsecutiveDuplicates));
    page!("remove-empty-lines", "Remove Empty Lines", C::Lines(LineOperation::RemoveEmpty));
    page!("collapse-empty-lines", "Collapse Empty Lines", C::Lines(LineOperation::CollapseEmpty));
    page!("trim-trailing", "Remove Trailing Blanks", C::Lines(LineOperation::Trim(Blanks::Trailing)));
    page!("trim-leading", "Remove Leading Blanks", C::Lines(LineOperation::Trim(Blanks::Leading)));
    page!("trim-both", "Remove Leading and Trailing Blanks", C::Lines(LineOperation::Trim(Blanks::Both)));
    page!("trim-inner", "Collapse Blanks Between Words", C::Lines(LineOperation::Trim(Blanks::Inner)));
    page!("tabs-to-spaces", "Turn Tabs into Spaces", C::Lines(LineOperation::TabsToSpaces { leading_only: false }));
    page!("spaces-to-tabs", "Turn Indentation into Tabs", C::Lines(LineOperation::SpacesToTabs));
    page!("wrap-lines", "Break Long Lines", C::Lines(LineOperation::Wrap(None)));

    group = "Text";
    page!("upper-case", "UPPER CASE", C::ChangeCase(Case::Upper), "cmd-k cmd-u", "=");
    page!("lower-case", "lower case", C::ChangeCase(Case::Lower), "cmd-k cmd-l", "=");
    page!("title-case", "Title Case", C::ChangeCase(Case::Title));
    page!("sentence-case", "Sentence case", C::ChangeCase(Case::Sentence));
    page!("invert-case", "iNVERT cASE", C::ChangeCase(Case::Invert));
    page!("camel-case", "camelCase", C::ChangeCase(Case::Camel));
    page!("pascal-case", "PascalCase", C::ChangeCase(Case::Pascal));
    page!("snake-case", "snake_case", C::ChangeCase(Case::Snake));
    page!("kebab-case", "kebab-case", C::ChangeCase(Case::Kebab));
    page!("constant-case", "CONSTANT_CASE", C::ChangeCase(Case::Constant));

    group = "Convert";
    page!("format-json", "Format JSON", C::Convert(Convert::JsonFormat));
    page!("minify-json", "Minify JSON", C::Convert(Convert::JsonMinify));
    page!("format-xml", "Format XML", C::Convert(Convert::XmlFormat));
    page!("minify-xml", "Minify XML", C::Convert(Convert::XmlMinify));
    page!("base64-encode", "Base64 Encode", C::Convert(Convert::Base64Encode));
    page!("base64-decode", "Base64 Decode", C::Convert(Convert::Base64Decode));
    page!("url-encode", "URL Encode", C::Convert(Convert::UrlEncode));
    page!("url-decode", "URL Decode", C::Convert(Convert::UrlDecode));
    page!("html-encode", "Escape HTML", C::Convert(Convert::HtmlEncode));
    page!("html-decode", "Unescape HTML", C::Convert(Convert::HtmlDecode));
    page!("json-escape", "Escape as JSON String", C::Convert(Convert::JsonEscape));
    page!("json-unescape", "Unescape JSON String", C::Convert(Convert::JsonUnescape));
    page!("hex-encode", "Text to Hex", C::Convert(Convert::HexEncode));
    page!("hex-decode", "Hex to Text", C::Convert(Convert::HexDecode));
    page!("unicode-compose", "Compose Accents (NFC)", C::Convert(Convert::UnicodeCompose));
    page!("unicode-decompose", "Decompose Accents (NFD)", C::Convert(Convert::UnicodeDecompose));
    page!("hash-md5", "Replace with MD5", C::Hash(Digest::Md5));
    page!("hash-sha1", "Replace with SHA-1", C::Hash(Digest::Sha1));
    page!("hash-sha256", "Replace with SHA-256", C::Hash(Digest::Sha256));
    page!("hash-sha512", "Replace with SHA-512", C::Hash(Digest::Sha512));

    group = "Selection";
    text!("select-all", "Select All", C::SelectAll, "cmd-a", "=");
    page!("select-line", "Select Line", C::SelectLine, "cmd-l", "=");
    page!("select-word", "Select Word", C::SelectWord, "", "");
    page!("select-paragraph", "Select Paragraph", C::SelectParagraph);
    page!("select-brackets", "Select Between Brackets", C::SelectBrackets, "cmd-shift-b", "=");
    page!("expand-selection", "Expand Selection", C::Expand, "ctrl-shift-right", "alt-shift-right");
    page!("shrink-selection", "Shrink Selection", C::Shrink, "ctrl-shift-left", "alt-shift-left");
    page!("select-next", "Select Next Occurrence", C::SelectNext, "cmd-d", "=");
    page!("select-previous", "Select Previous Occurrence", C::SelectPrevious, "ctrl-cmd-d", "");
    page!("skip-next", "Skip to Next Occurrence", C::SkipNext, "cmd-k cmd-d", "=");
    page!("select-all-occurrences", "Select All Occurrences", C::SelectAllOccurrences, "cmd-shift-l", "=");
    page!("remove-last-caret", "Undo Last Cursor", C::RemoveLastCaret, "cmd-u", "=");
    page!("add-caret-above", "Add Cursor Above", C::AddCaretAbove, "cmd-alt-up", "ctrl-alt-up, alt-shift-up");
    page!("add-caret-below", "Add Cursor Below", C::AddCaretBelow, "cmd-alt-down", "ctrl-alt-down, alt-shift-down");
    page!("split-into-lines", "Split Selection into Lines", C::SplitIntoLines, "alt-shift-i", "alt-shift-i");
    page!("align-carets", "Align Cursors", C::AlignCarets);
    page!("insert-numbers", "Number the Cursors", C::InsertSequence(Sequence::default()));
    page!("rotate-selections", "Rotate Selected Texts", C::Arrange(Arrangement::RotateForward));
    page!("rotate-selections-back", "Rotate Selected Texts Backwards", C::Arrange(Arrangement::RotateBackward));
    page!("sort-selections", "Sort Selected Texts", C::Arrange(Arrangement::Sort(Sort::default())));
    page!("reverse-selections", "Reverse Selected Texts", C::Arrange(Arrangement::Reverse));
    page!("swap-ends", "Go to Other End of Selection", C::SwapEnds);
    text!("cancel", "Cancel", C::Cancel, "escape", "escape");

    group = "Find";
    app!("find", "Find…", A::Find, "cmd-f", "=");
    app!("replace", "Find and Replace…", A::Replace, "cmd-alt-f", "ctrl-h");
    app!("find-next", "Find Next", A::FindNext, "cmd-g, f3", "f3");
    app!("find-previous", "Find Previous", A::FindPrevious, "cmd-shift-g, shift-f3", "shift-f3");
    app!("find-all", "Find All in This Document", A::FindAll, "", "");
    app!("use-selection-for-find", "Use Selection for Find", A::UseSelectionForFind, "cmd-e", "=");
    app!("find-in-files", "Find in Files…", A::FindInFiles, "cmd-shift-f", "=");
    app!("filter-lines", "Filter Lines…", A::FilterLines, "cmd-alt-l", "=");

    group = "Go";
    app!("command-palette", "Command Palette…", A::Palette, "cmd-shift-p", "ctrl-shift-p, f1");
    app!("go-to-file", "Go to File…", A::GoToFile, "cmd-p", "=");
    app!("go-to-line", "Go to Line…", A::GoToLine, "ctrl-g", "ctrl-g");
    app!("go-to-symbol", "Go to Symbol…", A::GoToSymbol, "cmd-shift-o", "=");
    app!("go-back", "Back", A::GoBack, "ctrl--", "alt-left");
    app!("go-forward", "Forward", A::GoForward, "ctrl-shift--", "alt-right");
    page!("matching-bracket", "Matching Bracket", C::Move(M::MatchingBracket), "ctrl-m", "ctrl-m");
    app!("open-link", "Open Link", A::OpenLink, "", "");
    page!("next-change", "Next Change", C::Move(M::NextChange), "ctrl-alt-down", "alt-f5");
    page!("previous-change", "Previous Change", C::Move(M::PreviousChange), "ctrl-alt-up", "alt-shift-f5");
    app!("next-tab", "Next Tab", A::NextTab, "ctrl-tab, cmd-shift-]", "ctrl-tab, ctrl-pagedown");
    app!("previous-tab", "Previous Tab", A::PreviousTab, "ctrl-shift-tab, cmd-shift-[", "ctrl-shift-tab, ctrl-pageup");
    app!("move-tab-left", "Move Tab Left", A::MoveTabLeft, "ctrl-shift-pageup", "=");
    app!("move-tab-right", "Move Tab Right", A::MoveTabRight, "ctrl-shift-pagedown", "=");
    app!("other-side", "Other Side", A::OtherSide, "ctrl-`", "ctrl-`");
    app!("next-part", "Next Part of Window", A::NextPart, "f6", "f6");
    app!("previous-part", "Previous Part of Window", A::PreviousPart, "shift-f6", "shift-f6");
    app!("open-menu", "Open Context Menu", A::OpenMenu, "ctrl-enter", "menu, shift-f10");
    if !cfg!(target_os = "macos") {
        app!("main-menu", "Open Menu", A::MainMenu, "", "f10");
    }
    app!("tab-1", "Tab 1", A::Tab(1), "cmd-1", "alt-1");
    app!("tab-2", "Tab 2", A::Tab(2), "cmd-2", "alt-2");
    app!("tab-3", "Tab 3", A::Tab(3), "cmd-3", "alt-3");
    app!("tab-4", "Tab 4", A::Tab(4), "cmd-4", "alt-4");
    app!("tab-5", "Tab 5", A::Tab(5), "cmd-5", "alt-5");
    app!("tab-6", "Tab 6", A::Tab(6), "cmd-6", "alt-6");
    app!("tab-7", "Tab 7", A::Tab(7), "cmd-7", "alt-7");
    app!("tab-8", "Tab 8", A::Tab(8), "cmd-8", "alt-8");
    app!("tab-last", "Last Tab", A::Tab(0), "cmd-9", "alt-9");

    group = "Marks";
    page!("toggle-bookmark", "Toggle Bookmark", C::ToggleBookmark, "cmd-f2, cmd-shift-m", "=");
    page!("next-bookmark", "Next Bookmark", C::Move(M::NextBookmark), "f2", "f2");
    page!("previous-bookmark", "Previous Bookmark", C::Move(M::PreviousBookmark), "shift-f2", "shift-f2");
    page!("clear-bookmarks", "Remove All Bookmarks", C::ClearBookmarks);
    page!("invert-bookmarks", "Invert Bookmarks", C::InvertBookmarks);
    page!("copy-bookmarked", "Copy Bookmarked Lines", C::BookmarkedLines(LineAction::Copy));
    page!("cut-bookmarked", "Cut Bookmarked Lines", C::BookmarkedLines(LineAction::Cut));
    page!("remove-bookmarked", "Delete Bookmarked Lines", C::BookmarkedLines(LineAction::Remove));
    page!("keep-bookmarked", "Keep Only Bookmarked Lines", C::BookmarkedLines(LineAction::Keep));
    page!("mark-yellow", "Highlight in Yellow", C::ToggleMark(0), "ctrl-1", "ctrl-1");
    page!("mark-green", "Highlight in Green", C::ToggleMark(1), "ctrl-2", "ctrl-2");
    page!("mark-pink", "Highlight in Pink", C::ToggleMark(2), "ctrl-3", "ctrl-3");
    page!("mark-blue", "Highlight in Blue", C::ToggleMark(3), "ctrl-4", "ctrl-4");
    page!("mark-orange", "Highlight in Orange", C::ToggleMark(4), "ctrl-5", "ctrl-5");
    page!("clear-marks", "Remove All Highlights", C::ClearMarks(None), "ctrl-0", "ctrl-6");
    page!("next-mark", "Next Highlight", C::Move(M::NextMark(None)), "alt-f2", "alt-f2");
    page!("previous-mark", "Previous Highlight", C::Move(M::PreviousMark(None)), "alt-shift-f2", "alt-shift-f2");

    group = "View";
    app!("toggle-sidebar", "Sidebar", A::ToggleSidebar, "cmd-b", "=");
    app!("show-files", "Files", A::ShowFiles, "cmd-shift-e", "=");
    app!("show-symbols", "Symbols", A::ShowSymbols, "", "");
    app!("show-bookmarks", "Bookmarks", A::ShowBookmarks, "", "");
    app!("toggle-map", "Document Map", A::ToggleMap, "", "");
    app!("toggle-wrap", "Wrap Lines", A::ToggleWrap, "alt-z", "alt-z");
    app!("toggle-invisibles", "Invisible Characters", A::ToggleInvisibles, "cmd-alt-i", "=");
    app!("toggle-line-numbers", "Line Numbers", A::ToggleLineNumbers, "", "");
    app!("toggle-ruler", "Ruler at 80 Characters", A::ToggleRuler, "", "");
    app!("zoom-in", "Larger Text", A::ZoomIn, "cmd-=, cmd-+", "=");
    app!("zoom-out", "Smaller Text", A::ZoomOut, "cmd--", "=");
    app!("zoom-reset", "Normal Text Size", A::ZoomReset, "cmd-0", "=");
    app!("split-right", "Split Side by Side", A::SplitRight, "cmd-\\", "=");
    app!("split-down", "Split Above and Below", A::SplitDown, "cmd-shift-\\", "=");
    app!("close-split", "Close Split", A::CloseSplit, "", "");
    app!("scroll-together", "Scroll Both Sides Together", A::ScrollTogether, "", "");
    app!("full-screen", "Full Screen", A::FullScreen, "ctrl-cmd-f", "f11");
    page!("fold", "Fold", C::Fold, "cmd-alt-[", "ctrl-shift-[");
    page!("unfold", "Unfold", C::Unfold, "cmd-alt-]", "ctrl-shift-]");
    page!("fold-all", "Fold All", C::FoldAll, "cmd-k cmd-0", "=");
    page!("unfold-all", "Unfold All", C::UnfoldAll, "cmd-k cmd-j", "=");
    page!("fold-level-1", "Fold Level 1", C::FoldLevel(1), "cmd-k cmd-1", "=");
    page!("fold-level-2", "Fold Level 2", C::FoldLevel(2), "cmd-k cmd-2", "=");
    page!("fold-level-3", "Fold Level 3", C::FoldLevel(3), "cmd-k cmd-3", "=");
    app!("follow-file", "Follow New Lines", A::FollowFile, "", "");
    app!("toggle-read-only", "Read-Only", A::ToggleReadOnly, "", "");

    group = "Compare";
    app!("compare-with-saved", "Compare with Saved File", A::CompareWithSaved, "", "");
    app!("compare-with-file", "Compare with File…", A::CompareWithFile, "", "");
    app!("compare-with-clipboard", "Compare with Clipboard", A::CompareWithClipboard, "", "");
    app!("compare-sides", "Compare Both Sides", A::CompareSides, "", "");
    app!("use-left-side", "Use the Left Side", A::UseLeftSide, "", "");
    app!("use-right-side", "Use the Right Side", A::UseRightSide, "", "");
    app!("versions", "Older Versions…", A::Versions, "", "");
    page!("revert-change", "Revert This Change", C::RevertChange);

    group = "Tools";
    app!("statistics", "Statistics", A::Statistics, "", "");
    app!("inspect-characters", "Inspect Characters", A::InspectCharacters, "", "");
    app!("copy-data-path", "Copy Path of This Value", A::CopyDataPath, "", "");
    app!("align-table", "Line Up Table Columns", A::AlignTable, "", "");
    app!("choose-language", "Language…", A::ChooseLanguage, "", "");
    app!("choose-encoding", "Text Encoding…", A::ChooseEncoding, "", "");
    app!("choose-line-ending", "Line Endings…", A::ChooseLineEnding, "", "");
    app!("choose-indent", "Indentation…", A::ChooseIndent, "", "");
    app!("open-scripts", "Open Scripts Folder", A::OpenScripts, "", "");
    app!("stop-scripts", "Stop Running Scripts", A::StopScripts, "", "");

    group = "Macro";
    app!("record-macro", "Record Macro", A::RecordMacro, "ctrl-cmd-r", "ctrl-shift-r");
    app!("play-macro", "Play Macro", A::PlayMacro, "ctrl-cmd-p", "ctrl-alt-p");
    app!("play-macro-many", "Play Macro Many Times…", A::PlayMacroMany, "", "");
    app!("save-macro", "Save Macro…", A::SaveMacro, "", "");

    group = "OpenPad++";
    app!("about", "About OpenPad++", A::About, "", "");
    app!("settings", "Settings…", A::Settings, "cmd-,", "=");
    app!("choose-theme", "Theme…", A::ChooseTheme, "", "");
    app!("shortcuts", "Keyboard Shortcuts…", A::Shortcuts, "", "");
    app!("open-settings-file", "Open Settings File", A::OpenSettingsFile, "", "");
    app!("website", "OpenPad++ on GitHub", A::Website, "", "");
    if cfg!(target_os = "macos") {
        app!(NOTE_FROM_ANY_APP, "New Note from Any App", A::NewNote, "", "");
        app!("minimize", "Minimize", A::Minimize, "cmd-m", "");
        app!("zoom", "Zoom", A::Zoom, "", "");
        app!("hide", "Hide OpenPad++", A::Hide, "cmd-h", "");
        app!("hide-others", "Hide Others", A::HideOthers, "cmd-alt-h", "");
        app!("show-all", "Show All", A::ShowAll, "", "");
    }
    list
}

/// The table.
pub fn catalog() -> &'static [Entry] {
    static CATALOG: OnceLock<Vec<Entry>> = OnceLock::new();
    CATALOG.get_or_init(build)
}

pub fn find(id: &str) -> Option<&'static Entry> {
    static INDEX: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    let index = INDEX.get_or_init(|| {
        let ids = catalog().iter().enumerate();
        ids.map(|(index, entry)| (entry.id, index)).collect()
    });
    index.get(id).map(|&index| &catalog()[index])
}

/// Keys for moving around and typing. They are what people expect everywhere,
/// so they are not offered for changing. Someone who wants one of them for
/// something else can have it.
fn fixed_bindings() -> Vec<(&'static str, Command, Option<&'static str>)> {
    use Command as C;
    use Motion as M;
    let mut list = vec![
        ("enter", C::NewLine, PAGE),
        ("tab", C::Tab, PAGE),
        ("backspace", C::Delete(M::Left), TEXT),
        ("shift-backspace", C::Delete(M::Left), TEXT),
        ("delete", C::Delete(M::Right), TEXT),
    ];
    // Moving, and the same with Shift for selecting.
    let mac: &[(&str, M)] = &[
        ("left", M::Left),
        ("right", M::Right),
        ("up", M::Up),
        ("down", M::Down),
        ("alt-left", M::WordLeft),
        ("alt-right", M::WordRight),
        ("ctrl-alt-left", M::SubwordLeft),
        ("ctrl-alt-right", M::SubwordRight),
        ("cmd-left", M::RowStart),
        ("cmd-right", M::RowEnd),
        ("cmd-up", M::DocumentStart),
        ("cmd-down", M::DocumentEnd),
        ("home", M::DocumentStart),
        ("end", M::DocumentEnd),
        ("pageup", M::PageUp),
        ("pagedown", M::PageDown),
        ("ctrl-a", M::LineStart),
        ("ctrl-e", M::LineEnd),
        ("ctrl-f", M::Right),
        ("ctrl-b", M::Left),
        ("ctrl-p", M::Up),
        ("ctrl-n", M::Down),
    ];
    let other: &[(&str, M)] = &[
        ("left", M::Left),
        ("right", M::Right),
        ("up", M::Up),
        ("down", M::Down),
        ("ctrl-left", M::WordLeft),
        ("ctrl-right", M::WordRight),
        ("home", M::RowStart),
        ("end", M::RowEnd),
        ("ctrl-home", M::DocumentStart),
        ("ctrl-end", M::DocumentEnd),
        ("ctrl-up", M::ParagraphUp),
        ("ctrl-down", M::ParagraphDown),
        ("pageup", M::PageUp),
        ("pagedown", M::PageDown),
    ];
    let is_mac = cfg!(target_os = "macos");
    for &(keys, motion) in if is_mac { mac } else { other } {
        let leaves_field = matches!(
            motion,
            M::Up | M::Down | M::PageUp | M::PageDown | M::ParagraphUp | M::ParagraphDown
        );
        let context = if leaves_field { PAGE } else { TEXT };
        list.push((keys, C::Move(motion), context));
        let (modifiers, key) = keys.rsplit_once('-').unwrap_or(("", keys));
        let extended = if modifiers.is_empty() {
            format!("shift-{key}")
        } else {
            format!("{modifiers}-shift-{key}")
        };
        list.push((extended.leak(), C::Extend(motion), context));
    }
    if is_mac {
        list.extend([
            ("alt-backspace", C::Delete(M::WordLeft), TEXT),
            ("alt-delete", C::Delete(M::WordRight), TEXT),
            ("ctrl-alt-backspace", C::Delete(M::SubwordLeft), TEXT),
            ("ctrl-alt-delete", C::Delete(M::SubwordRight), TEXT),
            ("cmd-backspace", C::Delete(M::RowStart), TEXT),
            ("cmd-delete", C::Delete(M::RowEnd), TEXT),
            ("ctrl-k", C::Delete(M::LineEnd), TEXT),
            ("ctrl-h", C::Delete(M::Left), TEXT),
            ("ctrl-d", C::Delete(M::Right), TEXT),
        ]);
    } else {
        list.extend([
            ("ctrl-backspace", C::Delete(M::WordLeft), TEXT),
            ("ctrl-delete", C::Delete(M::WordRight), TEXT),
            ("ctrl-shift-backspace", C::Delete(M::LineStart), TEXT),
            ("ctrl-shift-delete", C::Delete(M::LineEnd), TEXT),
        ]);
    }
    list
}

// ----- shortcuts ---------------------------------------------------------------

/// What a keyboard reports for a key press. Shift with a sign on the key is the
/// sign above it and nothing else: `cmd-shift-[` arrives as `cmd-{`.
pub fn as_typed(stroke: &str) -> Option<Keystroke> {
    const PLAIN: &str = "`1234567890-=[]\\;',./";
    const SHIFTED: &str = "~!@#$%^&*()_+{}|:\"<>?";
    let mut stroke = Keystroke::parse_with_os(stroke, OperatingSystem::Unknown).ok()?;
    if stroke.modifiers.shift
        && stroke.key.len() == 1
        && let Some(at) = PLAIN.find(&stroke.key)
    {
        stroke.key = SHIFTED[at..=at].to_owned();
        stroke.modifiers.shift = false;
    }
    Some(stroke)
}

/// A shortcut in one certain spelling, so that two can be compared. Nothing if
/// it is not one.
pub fn canonical(keys: &str) -> Option<String> {
    let strokes: Option<Vec<String>> = keys
        .split_whitespace()
        .map(|stroke| Some(spelled(&as_typed(stroke)?)))
        .collect();
    strokes
        .filter(|strokes| !strokes.is_empty())
        .map(|strokes| strokes.join(" "))
}

/// The name of a key press, as it is in settings files.
pub fn spelled(stroke: &Keystroke) -> String {
    stroke.unparse(OperatingSystem::Mac)
}

/// The shortcuts of a command, or of a macro or script such as `macro:Tidy`.
pub fn keys_of(id: &str, settings: &Settings) -> Vec<String> {
    match (find(id), settings.shortcuts.get(id)) {
        (Some(entry), _) => entry.keys(settings),
        (None, Some(shortcut)) => shortcut.keys().into_iter().map(str::to_owned).collect(),
        (None, None) => Vec::new(),
    }
}

/// What to call a command, macro or script.
pub fn title_of(id: &str) -> String {
    match (find(id), id.split_once(':')) {
        (Some(entry), _) => entry.title.trim_end_matches('…').to_owned(),
        (None, Some(("script", name))) => crate::scripts::title(name),
        (None, Some((_, name))) => name.to_owned(),
        (None, None) => id.to_owned(),
    }
}

/// Gives a command other shortcuts. The usual ones need no entry of their own.
pub fn set_keys(id: &str, keys: Vec<String>, settings: &mut Settings) {
    let usual = find(id).map(Entry::default_keys).unwrap_or_default();
    let same = |one: &[String], other: &[String]| {
        let canonical =
            |keys: &[String]| -> Vec<_> { keys.iter().map(|keys| canonical(keys)).collect() };
        canonical(one) == canonical(other)
    };
    if same(&keys, &usual) {
        settings.shortcuts.remove(id);
        return;
    }
    let shortcut = match <[String; 1]>::try_from(keys) {
        Ok([only]) => Shortcut::One(only),
        Err(keys) if keys.is_empty() => Shortcut::One(String::new()),
        Err(keys) => Shortcut::Several(keys),
    };
    settings.shortcuts.insert(id.to_owned(), shortcut);
}

/// Why a shortcut cannot simply be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clash {
    /// Nobody could write without it.
    Fixed,
    /// What it does everywhere, in words. It is no command of its own.
    Usual(&'static str),
    /// A command has exactly this one.
    Same(String),
    /// Longer ones start with it, such as those that begin with ⌘K.
    StartOf(String),
    /// A command has the first part of it for itself.
    StartsWith(String),
}

pub fn clash(keys: &str, id: &str, settings: &Settings) -> Option<Clash> {
    let keys = canonical(keys)?;
    let has_modifier = ["ctrl-", "alt-", "cmd-"]
        .iter()
        .any(|modifier| keys.contains(modifier));
    for (fixed, command, _) in fixed_bindings() {
        if is_taken(fixed, settings) {
            continue;
        }
        let fixed = canonical(fixed)?;
        if fixed == keys && has_modifier {
            return Some(Clash::Usual(match command {
                Command::Extend(_) => "selects text",
                Command::Delete(_) => "deletes text",
                _ => "moves the cursor",
            }));
        }
        if fixed == keys || is_start(&fixed, &keys) {
            return Some(Clash::Fixed);
        }
    }
    let known = catalog().iter().map(|entry| entry.id);
    let others = settings.shortcuts.keys().map(String::as_str);
    let others = others.filter(|id| find(id).is_none());
    let mut found = None;
    for other in known.chain(others).filter(|other| *other != id) {
        for taken in keys_of(other, settings) {
            let Some(taken) = canonical(&taken) else {
                continue;
            };
            if taken == keys {
                return Some(Clash::Same(other.to_owned()));
            }
            if is_start(&keys, &taken) {
                found.get_or_insert(Clash::StartOf(other.to_owned()));
            } else if is_start(&taken, &keys) {
                found.get_or_insert(Clash::StartsWith(other.to_owned()));
            }
        }
    }
    found
}

/// Its shortcuts work whatever app is in front.
const NOTE_FROM_ANY_APP: &str = "note-from-any-app";

/// Binds every shortcut anew. Returns what is wrong with the ones that are set.
pub fn bind_keys(cx: &mut App) -> Vec<Mistake> {
    let settings = cx.settings();
    let source = cx.state().settings_source.clone();
    let mut problems = Vec::new();
    let mut tell = |id: &str, what: String| {
        let line = Settings::line_of(&source, &["shortcuts", id]);
        problems.push(Mistake { line, what });
    };
    let mut bindings = Vec::new();
    let mut bind = |keys: &str, action: Box<dyn Action>, context: Option<&str>, is_own: bool| {
        let Some(keys) = canonical(keys) else {
            return false;
        };
        let context = context.and_then(|context| KeyBindingContextPredicate::parse(context).ok());
        // The usual shortcuts are written for an American keyboard. On others
        // the key in the same place is meant. What someone typed is meant as it
        // is.
        let binding = KeyBinding::load(&keys, action, context.map(Rc::new), !is_own, None, cx);
        bindings.extend(binding.ok());
        true
    };
    for (keys, command, context) in fixed_bindings() {
        if !is_taken(keys, &settings) {
            bind(keys, Box::new(Run(command)), context, false);
        }
    }
    for entry in catalog() {
        let is_own = settings.shortcuts.contains_key(entry.id);
        for keys in entry.keys(&settings) {
            // Lists need the plain keys for themselves.
            let is_plain = !keys.contains("cmd-") && !keys.contains("ctrl-");
            let context = match entry.context {
                PAGE if !is_plain => PAGE_AND_LISTS,
                context => context,
            };
            if !bind(&keys, entry.what.action(), context, is_own) {
                let title = entry.title;
                let what = format!("“{keys}” is not a shortcut, so “{title}” has none");
                tell(entry.id, what);
            }
        }
    }
    for (id, shortcut) in &settings.shortcuts {
        let what = match id.split_once(':') {
            Some(("macro", name)) => AppCommand::RunMacro(name.to_owned()),
            Some(("script", name)) => AppCommand::RunScript(name.to_owned()),
            _ if find(id).is_some() => continue,
            _ => {
                let guess = did_you_mean(id, catalog().iter().map(|entry| entry.id));
                tell(id, format!("There is no command called “{id}”{guess}"));
                continue;
            }
        };
        for keys in shortcut.keys() {
            bind(keys, Box::new(Do(what.clone())), ANYWHERE, true);
        }
    }
    let mut taken: HashMap<String, &str> = HashMap::new();
    for (id, shortcut) in &settings.shortcuts {
        for keys in shortcut.keys() {
            let other = canonical(keys).and_then(|keys| taken.insert(keys, id));
            if let Some(other) = other.filter(|other| other != id) {
                let (one, other) = (title_of(other), title_of(id));
                let what = format!("“{keys}” is there twice, for “{one}” and “{other}”");
                tell(id, what);
            }
        }
    }
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
    #[cfg(target_os = "macos")]
    for keys in system::listen_for_keys(&keys_of(NOTE_FROM_ANY_APP, &settings)) {
        let keys = crate::ui::readable_keys(&keys).join(" ");
        let what = format!("“{keys}” cannot be used in every app");
        tell(NOTE_FROM_ANY_APP, what);
    }
    problems.sort_by_key(|mistake| mistake.line.unwrap_or(usize::MAX));
    problems
}

/// A menu, as the ids of its entries. `-` is a line between groups, and a name
/// with a colon starts a submenu that goes on until the matching `.`.
pub type Layout = (&'static str, &'static [&'static str]);

#[rustfmt::skip]
pub const MENUS: &[Layout] = &[
    (
        "File",
        &[
            "new-note", "new-window", "open", "open-folder", "Open Recent:", "recent", ".",
            "-", "close-tab", "reopen-closed", "Close:", "close-other-tabs", "close-tabs-right",
            "close-all-tabs", ".", "close-folder", "-", "save", "save-as", "save-all", "rename",
            "reload", "-", "versions", "Compare:", "compare-with-saved", "compare-with-file",
            "compare-with-clipboard", "compare-sides", "-", "use-left-side", "use-right-side", ".",
            "-", "reveal", "copy-path", "export", "print",
        ],
    ),
    (
        "Edit",
        &[
            "undo", "redo", "-", "cut", "copy", "copy-append", "paste", "paste-plain",
            "paste-from-history", "-",
            "indent", "outdent", "toggle-comment", "toggle-block-comment", "-",
            "Lines:", "duplicate-lines", "delete-lines", "move-lines-up", "move-lines-down",
            "join-lines", "new-line-below", "new-line-above", "-", "reverse-lines",
            "shuffle-lines", "unique-lines", "unique-neighbors", "remove-empty-lines",
            "collapse-empty-lines", "wrap-lines", ".",
            "Sort:", "sort-lines", "sort-lines-descending", "sort-lines-number",
            "sort-lines-number-descending", "sort-lines-length", "sort-lines-exact", ".",
            "Blanks:", "trim-trailing", "trim-leading", "trim-both", "trim-inner", "-",
            "tabs-to-spaces", "spaces-to-tabs", ".",
            "Case:", "upper-case", "lower-case", "title-case", "sentence-case", "invert-case",
            "-", "camel-case", "pascal-case", "snake-case", "kebab-case", "constant-case", ".",
            "Convert:", "format-json", "minify-json", "format-xml", "minify-xml", "-",
            "base64-encode", "base64-decode", "url-encode", "url-decode", "html-encode",
            "html-decode", "json-escape", "json-unescape", "hex-encode", "hex-decode", "-",
            "unicode-compose", "unicode-decompose", "-", "hash-md5", "hash-sha1", "hash-sha256",
            "hash-sha512", ".",
            "-", "insert-date", "insert-snippet", "complete", "revert-change",
        ],
    ),
    (
        "Selection",
        &[
            "select-all", "select-line", "select-word", "select-paragraph", "select-brackets",
            "expand-selection", "shrink-selection", "-", "select-next", "select-previous",
            "skip-next", "select-all-occurrences", "remove-last-caret", "-", "add-caret-above",
            "add-caret-below", "split-into-lines", "align-carets", "insert-numbers", "-",
            "rotate-selections", "rotate-selections-back", "sort-selections",
            "reverse-selections",
        ],
    ),
    (
        "Find",
        &[
            "find", "replace", "find-next", "find-previous", "find-all",
            "use-selection-for-find", "-",
            "find-in-files", "filter-lines", "-",
            "Bookmarks:", "toggle-bookmark", "next-bookmark", "previous-bookmark", "-",
            "copy-bookmarked", "cut-bookmarked", "remove-bookmarked", "keep-bookmarked",
            "invert-bookmarks", "-", "clear-bookmarks", ".",
            "Highlighters:", "mark-yellow", "mark-green", "mark-pink", "mark-blue",
            "mark-orange", "-", "next-mark", "previous-mark", "-", "clear-marks", ".",
        ],
    ),
    (
        "View",
        &[
            "toggle-sidebar", "show-files", "show-symbols", "show-bookmarks", "-", "toggle-map",
            "toggle-wrap", "toggle-line-numbers", "toggle-invisibles", "toggle-ruler", "-",
            "zoom-in", "zoom-out", "zoom-reset", "choose-theme", "-", "split-right",
            "split-down", "close-split", "scroll-together", "-",
            "Folding:", "fold", "unfold", "fold-all", "unfold-all", "-", "fold-level-1",
            "fold-level-2", "fold-level-3", ".",
            "follow-file", "toggle-read-only", "-", "full-screen",
        ],
    ),
    (
        "Go",
        &[
            "command-palette", "go-to-file", "go-to-symbol", "go-to-line", "-", "go-back",
            "go-forward", "-", "matching-bracket", "open-link", "next-change",
            "previous-change", "-", "next-tab", "previous-tab", "move-tab-left",
            "move-tab-right", "-", "other-side", "next-part", "previous-part",
        ],
    ),
    (
        "Tools",
        &[
            "choose-language", "choose-encoding", "choose-line-ending", "choose-indent", "-",
            "statistics", "inspect-characters", "copy-data-path", "align-table", "-",
            "record-macro", "play-macro", "play-macro-many", "save-macro", "Saved Macros:",
            "macros", ".", "-", "Scripts:", "scripts", "stop-scripts", ".",
        ],
    ),
];

/// What can be switched on and off. These have a check mark in the menus while
/// they are on.
pub const SWITCHES: &[&str] = &[
    "toggle-sidebar",
    "toggle-map",
    "toggle-wrap",
    "toggle-line-numbers",
    "toggle-invisibles",
    "toggle-ruler",
    "scroll-together",
    "follow-file",
    "toggle-read-only",
    "full-screen",
    "record-macro",
];

/// Changes the check marks in the menus to what is on in the window in front.
pub fn show_switches(on: Vec<&'static str>, cx: &mut App) {
    cx.update_global(|state: &mut State, _| state.switched_on = on);
    mark_menu_bar(cx);
}

/// The menus that the system shows have to be told.
fn mark_menu_bar(cx: &App) {
    if cfg!(target_os = "macos") {
        let on = &cx.state().switched_on;
        let marks: Vec<(&str, bool)> = SWITCHES
            .iter()
            .filter_map(|id| Some((find(id)?.title, on.contains(id))))
            .collect();
        system::mark_menu_items(&marks);
    }
}

/// A line of a menu, for drawing menus where the system does not.
#[derive(Clone)]
pub enum MenuLine {
    Separator,
    Item {
        title: String,
        what: What,
        keys: Option<String>,
        is_on: bool,
    },
    Submenu {
        title: &'static str,
        lines: Vec<MenuLine>,
    },
}

impl MenuLine {
    /// Something that is not in the table.
    pub fn new(title: String, command: AppCommand) -> Self {
        Self::Item {
            title,
            what: What::App(command),
            keys: None,
            is_on: false,
        }
    }
}

/// The menus with everything in them that depends on the moment: recent files,
/// macros and scripts.
pub fn menus(cx: &App) -> Vec<(&'static str, Vec<MenuLine>)> {
    MENUS
        .iter()
        .map(|(title, ids)| (*title, lines(&mut ids.iter().copied(), cx)))
        .collect()
}

fn lines(ids: &mut dyn Iterator<Item = &'static str>, cx: &App) -> Vec<MenuLine> {
    let settings = cx.settings();
    let mut result = Vec::new();
    while let Some(id) = ids.next() {
        match id {
            "." => break,
            "-" => result.push(MenuLine::Separator),
            "recent" => result.extend(crate::workspace::recent_lines(cx)),
            "macros" => result.extend(crate::macros::macro_lines(cx)),
            "scripts" => result.extend(crate::scripts::menu_lines(cx)),
            // A Mac adds an entry of its own for this at the end. It has an
            // icon, and would move everything that is not apart from it.
            "full-screen" if cfg!(target_os = "macos") => {}
            _ => match id.strip_suffix(':') {
                Some(title) => result.push(MenuLine::Submenu {
                    title,
                    lines: lines(ids, cx),
                }),
                None => {
                    if let Some(entry) = find(id) {
                        result.push(MenuLine::Item {
                            title: entry.title.to_owned(),
                            what: entry.what.clone(),
                            keys: entry.keys(&settings).into_iter().next(),
                            is_on: cx.state().switched_on.contains(&entry.id),
                        });
                    }
                }
            },
        }
    }
    result
}

/// Makes the menu bar anew soon, because recent files are in it. Each time
/// costs a little memory for good, so it waits until no more files are opened.
pub fn refresh_menus(cx: &mut App) {
    let making = cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_secs(1)).await;
        cx.update(set_menus);
    });
    cx.update_global(|state: &mut State, _| state.making_menus = Some(making));
}

/// Gives the system the menus for its menu bar.
pub fn set_menus(cx: &mut App) {
    fn items(lines: Vec<MenuLine>) -> Vec<MenuItem> {
        lines
            .into_iter()
            .map(|line| match line {
                MenuLine::Separator => MenuItem::separator(),
                MenuLine::Submenu { title, lines } => {
                    MenuItem::submenu(Menu::new(title).items(items(lines)))
                }
                MenuLine::Item { title, what, .. } => MenuItem::Action {
                    name: title.into(),
                    os_action: match &what {
                        What::Edit(Command::Cut) => Some(OsAction::Cut),
                        What::Edit(Command::Copy) => Some(OsAction::Copy),
                        What::Edit(Command::Paste) => Some(OsAction::Paste),
                        What::Edit(Command::SelectAll) => Some(OsAction::SelectAll),
                        What::Edit(Command::Undo) => Some(OsAction::Undo),
                        What::Edit(Command::Redo) => Some(OsAction::Redo),
                        _ => None,
                    },
                    action: what.action(),
                    checked: false,
                    disabled: false,
                },
            })
            .collect()
    }
    let single = |id: &str| -> Vec<MenuItem> {
        let entry = find(id);
        entry
            .map(|entry| MenuItem::Action {
                name: entry.title.into(),
                action: entry.what.action(),
                os_action: None,
                checked: false,
                disabled: false,
            })
            .into_iter()
            .collect()
    };
    let mut app_menu = single("about");
    app_menu.push(MenuItem::separator());
    app_menu.extend(["settings", "shortcuts"].into_iter().flat_map(single));
    app_menu.push(MenuItem::separator());
    app_menu.push(MenuItem::os_submenu("Services", SystemMenuType::Services));
    app_menu.push(MenuItem::separator());
    app_menu.extend(
        ["hide", "hide-others", "show-all"]
            .into_iter()
            .flat_map(single),
    );
    app_menu.push(MenuItem::separator());
    app_menu.extend(single("quit"));

    let mut all = vec![Menu::new("OpenPad++").items(app_menu)];
    all.extend(
        menus(cx)
            .into_iter()
            .map(|(title, lines)| Menu::new(title).items(items(lines))),
    );
    all.push(Menu::new("Window").items(["minimize", "zoom"].into_iter().flat_map(single)));
    all.push(
        Menu::new("Help").items(
            ["command-palette", "shortcuts", "website"]
                .into_iter()
                .flat_map(single),
        ),
    );
    cx.set_menus(all);
    // What is always the same there. The system adds recent files and the open
    // windows.
    cx.set_dock_menu(
        ["new-note", "new-window"]
            .into_iter()
            .flat_map(single)
            .collect(),
    );
    system::finish_menu_bar();
    mark_menu_bar(cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_has_a_place_and_a_name_of_its_own() {
        let mut ids: Vec<&str> = catalog().iter().map(|entry| entry.id).collect();
        ids.sort_unstable();
        let count = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), count);
        for (menu, ids) in MENUS {
            let mut depth = 0;
            for id in *ids {
                match *id {
                    "." => depth -= 1,
                    "-" | "recent" | "macros" | "scripts" => {}
                    id if id.ends_with(':') => depth += 1,
                    id => assert!(find(id).is_some(), "{menu} has no {id}"),
                }
                assert!((0..2).contains(&depth), "{menu}: {id}");
            }
            assert_eq!(depth, 0, "{menu}");
        }
    }

    #[test]
    fn the_documentation_names_real_commands() {
        let page = include_str!("../../../docs/settings.md").replace("\r\n", "\n");
        let example = page.split("```toml\n").nth(1).unwrap();
        let (settings, _) = Settings::parse(example.split("\n```").next().unwrap());
        assert!(!settings.shortcuts.is_empty());
        for (id, shortcut) in &settings.shortcuts {
            assert!(id.contains(':') || find(id).is_some(), "{id}");
            for keys in shortcut.keys() {
                assert!(canonical(keys).is_some(), "{keys}");
            }
        }
    }

    #[test]
    fn people_from_elsewhere_get_their_keys() {
        let page = include_str!("../../../docs/notepad-plus-plus.md").replace("\r\n", "\n");
        let example = page.split("```toml\n").nth(1).unwrap();
        let (settings, problems) = Settings::parse(example.split("\n```").next().unwrap());
        assert_eq!(problems, []);
        assert!(settings.shortcuts.len() > 10);
        for id in settings.shortcuts.keys() {
            let entry = find(id).unwrap_or_else(|| panic!("there is no {id}"));
            let keys = entry.keys(&settings);
            // They are not what it has anyway, and nothing else has them.
            assert_ne!(keys, entry.default_keys(), "{id}");
            for keys in keys {
                let others = catalog().iter().filter(|other| other.id != entry.id);
                for other in others {
                    assert!(
                        !other.keys(&settings).contains(&keys),
                        "{keys}: {}",
                        other.id
                    );
                }
            }
        }
    }

    /// The pages for people who use OpenPad++.
    const PAGES: [(&str, &str); 7] = [
        ("settings", include_str!("../../../docs/settings.md")),
        ("themes", include_str!("../../../docs/themes.md")),
        ("languages", include_str!("../../../docs/languages.md")),
        ("automation", include_str!("../../../docs/automation.md")),
        ("keyboard", include_str!("../../../docs/keyboard.md")),
        (
            "notepad",
            include_str!("../../../docs/notepad-plus-plus.md"),
        ),
        ("contributing", include_str!("../../../CONTRIBUTING.md")),
    ];

    /// What has a mark before and after it, wherever a page is text.
    fn between(page: &str, mark: &str) -> Vec<String> {
        let mut is_text = true;
        let mut found = Vec::new();
        // A paragraph may break a line in the middle of it.
        for part in page.split("\n\n") {
            let marks = part.matches("```").count();
            if is_text && marks == 0 {
                let pieces = part.split(mark).skip(1).step_by(2);
                found.extend(pieces.map(|piece| piece.replace('\n', " ")));
            }
            is_text ^= marks % 2 == 1;
        }
        found
    }

    /// Whether the menus have something, called `path` from the outside in.
    fn is_in_menus(path: &[String]) -> bool {
        let [menu, path @ ..] = path else {
            return false;
        };
        let Some((_, ids)) = MENUS.iter().find(|(title, _)| title == menu) else {
            return false;
        };
        let mut inside = Vec::new();
        let paths = ids.iter().filter_map(|id| match id.strip_suffix(':') {
            _ if *id == "." => {
                inside.pop();
                None
            }
            Some(title) => {
                inside.push(title.to_owned());
                Some(inside.clone())
            }
            None => {
                let title = find(id)?.title.trim_end_matches('…');
                Some([inside.clone(), vec![title.to_owned()]].concat())
            }
        });
        let paths: Vec<Vec<String>> = paths.collect();
        paths.iter().any(|known| known == path)
    }

    #[test]
    fn the_documentation_names_real_menus() {
        let mut number = 0;
        for (page, text) in PAGES {
            let text = text.replace("\r\n", "\n").replace("**", "");
            for path in between(&text, "*") {
                if !path.contains('→') {
                    continue;
                }
                let parts = path
                    .split(" → ")
                    .map(|part| part.trim_end_matches('…').to_owned());
                let parts: Vec<String> = parts.collect();
                let is_right = match &parts[..] {
                    [first, section] if first == "Settings" => {
                        let mut all = crate::preferences::Section::ALL.iter();
                        all.any(|known| known.title() == section)
                    }
                    // The menu that other apps on a Mac have.
                    [first, name] if first == "Services" => {
                        include_str!("../../../packaging/macos/Info.plist").contains(name)
                    }
                    parts => is_in_menus(parts),
                };
                assert!(is_right, "{page}: {path}");
                number += 1;
            }
        }
        assert!(number > 20, "{number}");
    }

    /// The commands that have a shortcut, as it is written for people: `⇧⌘P` for
    /// those with a Mac, and `Ctrl Shift P` for the others.
    fn owners(written: &str) -> Vec<&'static str> {
        let signs = [('⌃', "ctrl"), ('⌥', "alt"), ('⇧', "shift"), ('⌘', "cmd")];
        let is_mac = written.contains(['⌃', '⌥', '⇧', '⌘']);
        let mut parts: Vec<String> = match is_mac {
            true => signs
                .iter()
                .filter(|(sign, _)| written.contains(*sign))
                .map(|(_, name)| (*name).to_owned())
                .collect(),
            false => Vec::new(),
        };
        let rest = written.trim_start_matches(['⌃', '⌥', '⇧', '⌘']);
        parts.extend(rest.split_whitespace().map(|key| match key {
            "↑" => "up".to_owned(),
            "↓" => "down".to_owned(),
            "←" => "left".to_owned(),
            "→" => "right".to_owned(),
            _ => key.to_lowercase(),
        }));
        let keys = canonical(&parts.join("-")).expect(written);
        let has = |entry: &&Entry| {
            let (mac, other) = (
                split_keys(entry.mac, ""),
                split_keys(entry.other, entry.mac),
            );
            let all = match is_mac {
                true => mac,
                false if written.contains(' ') => other,
                // Function keys may be meant for both.
                false => [other, mac].concat(),
            };
            all.iter().any(|own| canonical(own).as_ref() == Some(&keys))
        };
        let found = catalog().iter().filter(has);
        found.map(|entry| entry.id).collect()
    }

    #[test]
    fn the_documentation_names_real_shortcuts() {
        // What is no command, or is the system's.
        let others = [
            "⌥",
            "Alt",
            "Shift",
            "Ctrl",
            "⇥",
            "Tab",
            "⎋",
            "Esc",
            "↑",
            "↓",
            "←",
            "→",
            "Shift →",
            "⌃⏎",
            "Menu",
            "Shift F10",
            "⌃F2",
            "F10",
        ];
        let keys = |text: &str| -> Vec<String> {
            let keys = text.split("<kbd>").skip(1);
            let keys = keys.map(|rest| rest.split("</kbd>").next().unwrap().to_owned());
            keys.filter(|keys| !others.contains(&&**keys)).collect()
        };
        let mut number = 0;
        for (page, text) in PAGES {
            for line in text.lines() {
                for written in keys(line) {
                    assert!(!owners(&written).is_empty(), "{page}: {written}");
                    number += 1;
                }
                // The same in both columns of a table.
                let cells: Vec<&str> = line.split('|').collect();
                let [_, about, mac, other, _] = &cells[..] else {
                    continue;
                };
                let owners_of = |cell: &str| {
                    let all = keys(cell);
                    let all = all.iter().flat_map(|keys| owners(keys));
                    all.collect::<std::collections::BTreeSet<_>>()
                };
                assert_eq!(owners_of(mac), owners_of(other), "{page}: {about}");
            }
        }
        assert!(number > 50, "{number}");
    }

    #[test]
    fn the_documentation_names_commands_by_their_titles() {
        let titles: Vec<&str> = catalog().iter().map(|entry| entry.title).collect();
        let mut number = 0;
        for (page, text) in &PAGES[..6] {
            let text = text.replace("\r\n", "\n");
            for name in between(&text, "**") {
                let is_for_macs = name == "New Note from Any App";
                let is_there = titles.contains(&&*name);
                assert!(is_there || is_for_macs, "{page}: {name}");
                number += 1;
            }
        }
        assert!(number > 5, "{number}");
    }

    #[test]
    fn what_people_set_goes_first() {
        let mut settings = Settings::default();
        let sorts = |settings: &Settings| keys_of("sort-lines", settings);
        let all = keys_of("new-note", &settings);
        assert_eq!(all.len(), 2);
        // One of several.
        set_keys("sort-lines", vec![all[1].clone()], &mut settings);
        assert_eq!(keys_of("new-note", &settings), all[..1]);
        assert_eq!(sorts(&settings), all[1..]);
        // The first part of longer ones.
        let first = if cfg!(target_os = "macos") {
            "cmd-k"
        } else {
            "ctrl-k"
        };
        assert!(!keys_of("upper-case", &settings).is_empty());
        set_keys("sort-lines", vec![first.into()], &mut settings);
        assert!(keys_of("upper-case", &settings).is_empty());
        assert_eq!(keys_of("new-note", &settings), all);
        set_keys("sort-lines", Vec::new(), &mut settings);
        assert!(!keys_of("upper-case", &settings).is_empty());
    }

    #[test]
    fn shortcuts_are_valid_and_do_not_collide() {
        for is_mac in [true, false] {
            let mut taken: HashMap<String, &str> = HashMap::new();
            for entry in catalog() {
                let keys = if is_mac { entry.mac } else { entry.other };
                for keys in split_keys(keys, entry.mac) {
                    assert!(is_mac || !keys.contains("cmd"), "{}: {keys}", entry.id);
                    let Some(keys) = canonical(&keys) else {
                        panic!("{}: {keys}", entry.id);
                    };
                    if let Some(other) = taken.insert(keys.clone(), entry.id) {
                        panic!("{keys} is both {other} and {} (Mac: {is_mac})", entry.id);
                    }
                }
            }
            // No shortcut may hide the start of a longer one.
            for keys in taken.keys() {
                if let Some((first, _)) = keys.split_once(' ') {
                    assert!(!taken.contains_key(first), "{first} starts {keys}");
                }
            }
        }
    }

    #[test]
    fn shift_with_a_sign_is_the_sign_above_it() {
        let canonical = |keys| canonical(keys).unwrap();
        assert_eq!(canonical("cmd-shift-["), "cmd-{");
        assert_eq!(canonical("ctrl-shift--"), "ctrl-_");
        assert_eq!(canonical("shift-cmd-K"), canonical("cmd-shift-k"));
        assert_eq!(canonical("cmd-shift-up"), canonical("shift-cmd-up"));
        assert_eq!(canonical("cmd-k  cmd-shift-1"), "cmd-k cmd-!");
        assert_eq!(super::canonical(""), None);
        assert_eq!(super::canonical("cmd-nonsense-k"), None);
    }

    #[test]
    fn changing_shortcuts() {
        let mut settings = Settings::default();
        let usual = keys_of("duplicate-lines", &settings);
        set_keys("duplicate-lines", vec!["ctrl-alt-9".into()], &mut settings);
        assert_eq!(keys_of("duplicate-lines", &settings), ["ctrl-alt-9"]);
        set_keys("duplicate-lines", Vec::new(), &mut settings);
        assert!(keys_of("duplicate-lines", &settings).is_empty());
        set_keys("duplicate-lines", usual, &mut settings);
        assert!(settings.shortcuts.is_empty());

        set_keys("macro:Tidy", vec!["ctrl-alt-9".into()], &mut settings);
        let clash = |keys| clash(keys, "fold", &settings);
        assert_eq!(clash("alt-ctrl-9"), Some(Clash::Same("macro:Tidy".into())));
        assert_eq!(clash("ctrl-alt-shift-9"), None);
        assert_eq!(clash("shift-left"), Some(Clash::Fixed));
        let selects = if cfg!(target_os = "macos") {
            "cmd-shift-left"
        } else {
            "ctrl-shift-left"
        };
        assert_eq!(clash(selects), Some(Clash::Usual("selects text")));
        let chord = if cfg!(target_os = "macos") {
            "cmd-k"
        } else {
            "ctrl-k"
        };
        assert!(matches!(clash(chord), Some(Clash::StartOf(_))));
        assert_eq!(
            clash("ctrl-alt-9 a"),
            Some(Clash::StartsWith("macro:Tidy".into()))
        );
    }
}
