# Coming from Notepad++

Most of what you know is here, and much of it in the same place. What is different is
mostly that there is less to set up: unsaved notes, open files and cursors come back by
themselves, and what needed a plugin is built in.

## Where things are

| In Notepad++                          | In OpenPad++                                                    |
| ------------------------------------- | ---------------------------------------------------------- |
| Looking for a command in the menus    | <kbd>F1</kbd> (<kbd>⇧⌘P</kbd> on a Mac) finds each one by its name |
| Column mode with <kbd>Alt</kbd> and the mouse | The same, <kbd>⌥</kbd> on a Mac                    |
| Column mode with <kbd>Alt Shift ↓</kbd> | The same, then <kbd>Shift →</kbd>. On a Mac <kbd>⌥⌘↓</kbd> |
| Column Editor                         | Type with a cursor in every line; *Selection → Number the Cursors* |
| Smart Highlighting                    | Select something, and the other places light up            |
| Mark All, Style Tokens                | *Find → Highlighters*, or <kbd>Ctrl 1</kbd> to <kbd>Ctrl 5</kbd> (<kbd>⌃1</kbd> …) |
| Bookmarks                             | <kbd>Ctrl F2</kbd> and <kbd>F2</kbd> (<kbd>⌘F2</kbd> and <kbd>F2</kbd>) |
| Find All, Find in Files               | <kbd>Ctrl Shift F</kbd> (<kbd>⇧⌘F</kbd>)                   |
| Hide Lines                            | *Find → Filter Lines*, which shows only what you look for  |
| Function List                         | Symbols in the sidebar, or <kbd>Ctrl Shift O</kbd> (<kbd>⇧⌘O</kbd>) |
| Document Map                          | *View → Document Map*                                      |
| Folder as Workspace                   | *File → Open Folder*                                       |
| Move or clone to other view           | *View → Split Side by Side*                                |
| Monitoring (tail -f)                  | *View → Follow New Lines*                                  |
| Change History                        | The colors beside the line numbers; *Edit → Revert This Change* |
| Sessions and backups                  | By themselves. *File → Older Versions* has what you saved before |
| Macros                                | *Tools → Record Macro*. A saved one is a file you can read |
| Run                                   | [Scripts](automation.md#scripts): any program can work on the text |
| User Defined Languages                | [A short file](languages.md) for each language             |
| Style Configurator                    | Six themes, or [your own](themes.md)                       |
| Shortcut Mapper                       | *Settings → Shortcuts*                                     |

And for the plugins that most people add first:

| Plugin                   | In OpenPad++                                                                 |
| ------------------------ | ----------------------------------------------------------------------- |
| Compare                  | *File → Compare*, with the clipboard too                                |
| JSON Viewer, XML Tools   | *Edit → Convert → Format JSON*; the path of a value is in the status bar |
| MIME Tools, Converter    | *Edit → Convert*: Base64, URL, HTML, hex                                |
| NppExport                | *File → Export as HTML*                                                 |
| Customize Toolbar        | There is no toolbar                                                     |

OpenPad++ has no plugins. For what is missing there are [scripts](automation.md#scripts).

## The same keys

Some shortcuts do something else here: <kbd>Ctrl D</kbd> selects the next place with the
same text, as in most newer editors. If you would rather keep the ones you know, put this
into your [settings file](settings.md). What is in there goes before what is usual.

```toml
[shortcuts]
duplicate-lines = "ctrl-d"
delete-lines = "ctrl-shift-l"
move-lines-up = "ctrl-shift-up"
move-lines-down = "ctrl-shift-down"
toggle-comment = "ctrl-q"
toggle-block-comment = "ctrl-shift-q"
upper-case = "ctrl-shift-u"
lower-case = "ctrl-u"
matching-bracket = "ctrl-b"
select-brackets = "ctrl-alt-b"
play-macro = "ctrl-shift-p"
reload = "ctrl-r"
print = "ctrl-p"
save-as = "ctrl-alt-s"
save-all = "ctrl-shift-s"
close-all-tabs = "ctrl-shift-w"
```
