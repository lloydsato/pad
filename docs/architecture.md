# How OpenPad++ is made

There are two crates, and a tiny third one for terminals on Windows:

- **`openpad-core`** is everything about text. It knows nothing about windows, has no threads
  and no clock, and its tests run in seconds. It could be the engine of another editor.
- **`openpad`** is the app: windows, drawing, keys, files. It is drawn with
  [GPUI](https://www.gpui.rs), which uses the graphics card and what each system offers:
  Metal on a Mac, Direct3D on Windows, and Vulkan on Linux, with Wayland or X11.

What is different between systems is in a few places: `frame.rs` (the title bar),
`system.rs` (what only a Mac has), `instance.rs` (one app for everything) and the two
columns of shortcuts in `commands.rs`.

## Text

- Positions are bytes of UTF-8. Line endings stay exactly as they are in the file.
- Text is a rope, so a copy of it costs nothing. Whatever takes long, such as searching,
  coloring or comparing, gets a copy, works in the background, and its result is refused
  if the text has changed since.
- Very long lines are looked at only where they can be seen. A file with everything in one
  line has to feel like any other.

## The app

- **One table of commands.** Menus, the command palette, shortcuts and their settings are
  all made from `commands::catalog()`, so they cannot disagree. Commands that change text
  are a `Command` of the engine; the others are an `AppCommand`.
- **One document for each file.** Two tabs or windows with the same file show the same
  document. It is open exactly as long as something shows it.
- **Nothing that was written is lost.** Text that is in no file is written to a backup soon
  after it was typed. Files are saved to a new file that then takes the place of the old one,
  and never over what another program wrote in the meantime without asking.
- **Settings are text files.** Languages, themes, snippets and macros too. Each can be
  changed while OpenPad++ is running. A mistake in one is told in plain words, with its line, and
  costs as little as possible.

## Where to find things

| In `crates/openpad-core/src`       |                                                      |
| ------------------------------- | ---------------------------------------------------- |
| `text.rs`, `change.rs`, `history.rs` | The text, changes to it, and undoing them       |
| `editor/`                       | What commands do with the text and the cursors       |
| `display.rs`                    | Wrapped lines, folded lines, and filtered ones       |
| `syntax/`                       | Languages, colors, folding, symbols                  |
| `search.rs`, `files.rs`         | Finding things, in a text and in folders             |
| `storage.rs`, `session.rs`      | Files, backups, older versions, and what was open    |
| `transform/`, `table.rs`, `outline.rs` | Sorting, converting, columns, paths in data   |
| `settings.rs`, `theme.rs`, `snippets.rs`, `handwritten.rs` | Files that people write themselves, and what is wrong in them |

| In `crates/openpad/src`            |                                                      |
| ------------------------------- | ---------------------------------------------------- |
| `workspace/`                    | A window: tabs, splits, sidebar, search, files       |
| `editor/`                       | The view of a text: drawing, typing, the mouse       |
| `palette.rs`, `picker.rs`, `menu.rs` | The command palette, lists and menus            |
| `preferences/`                  | The settings window                                  |
| `buffer.rs`                     | A document with its file: loading, saving, backups   |
| `own.rs`, `scripts.rs`, `macros.rs` | What people add: themes, languages, snippets, scripts, macros |
| `programs.rs`                   | How each system starts and stops a script            |
| `ui.rs`, `skin.rs`              | The parts that everything is made of, and their look |
