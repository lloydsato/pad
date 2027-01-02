# Settings

Everything can be set in the settings window (<kbd>⌘ ,</kbd> or <kbd>Ctrl ,</kbd>). It
writes a plain text file, `settings.toml`, which you can also edit yourself: choose
**Open Settings File** in the command palette. Changes work as soon as the file is
saved, and your comments stay where they are.

## Where OpenPad++ keeps things

| System  | Folder                                  |
| ------- | --------------------------------------- |
| macOS   | `~/Library/Application Support/OpenPad`    |
| Linux   | `~/.config/openpad`                        |
| Windows | `%APPDATA%\OpenPad`                        |

Set the variable `OPENPAD_HOME` to use another folder, for example one on a USB stick.

| In it           | What it is                                                     |
| --------------- | -------------------------------------------------------------- |
| `settings.toml` | The settings                                                   |
| `themes/`       | [Themes](themes.md) of your own                                |
| `languages/`    | [Languages](languages.md) of your own                          |
| `snippets/`     | [Snippets](automation.md#snippets) of your own                 |
| `macros/`       | [Macros](automation.md#macros) that you saved                  |
| `scripts/`      | [Scripts](automation.md#scripts) of your own                   |
| `session.json`  | What is open, so that it comes back the next time              |
| `backups/`      | Text that is in no file yet                                    |
| `versions/`     | Older versions of the files that you saved                     |

## The file

Only what differs from the usual has to be in it.

```toml
# Windows
restore-windows = true        # open what was open the last time
open-in-tabs = true           # files from other apps open in the same window
confirm-close = true          # ask before text that is in no file is closed
check-for-changes = true      # notice when another program changes a file

# Looks
appearance = "system"         # or "light", "dark"
light-theme = "Paper"
dark-theme = "Ink"
font = "JetBrains Mono"
font-size = 13.5
line-height = 1.63            # times the font size
ligatures = true
line-numbers = "on"           # or "relative", "off"
page-margin = true            # the red line of a writing pad
ruled-paper = false           # lines under the text, in every theme
document-map = true
highlight-current-line = true
highlight-same-text = true    # the other places of what is selected
indent-guides = true
invisibles = "selected"       # or "always", "never"
rulers = [80, 100]            # columns with a line
scroll-past-end = true
scroll-bars = "system"        # or "always", "scrolling"
blink-caret = true

# Writing
wrap = "off"                  # or "window", "column"
wrap-column = 80
tab-width = 4
indent-with-tabs = false
detect-indent = true          # do what a file already does
auto-indent = true
auto-close = true             # brackets and quotes
continue-lists = true
copy-whole-line = true        # copying without a selection takes the line
suggest-words = true

# Files
keep-versions = true          # a version each time a file is saved
trim-trailing-blanks = false
final-newline = false
editor-config = true          # follow .editorconfig files
encoding = "UTF-8"            # for new files
line-ending = "LF"            # or "CRLF", "CR"
search-hidden-files = false
search-ignored-files = false  # those in .gitignore

# Which language a file is in
[file-types]
"*.conf" = "nginx"
"Jenkinsfile" = "groovy"

# What is different for one language
[languages.python]
tab-width = 4
indent-with-tabs = false
trim-trailing-blanks = true

[languages.markdown]
wrap = "window"

# Shortcuts. An empty one takes the usual one away.
[shortcuts]
sort-lines = "cmd-alt-s"
duplicate-lines = ["cmd-shift-d", "ctrl-d"]
print = ""
"macro:Tidy up" = "ctrl-alt-t"
"script:Count Words.sh" = "ctrl-alt-w"
```

Shortcuts are made of `cmd`, `ctrl`, `alt`, `shift` and a key, with a minus between
them. Two with a space between them are pressed one after the other: `cmd-k cmd-u`.
What a command has here takes the place of its usual shortcuts, and `""` takes them
away. If another command usually has the same one, yours goes first.
The easiest way to find the name of a command is to change its shortcut in the
settings window, and to look into the file.

If there is a mistake in the file, OpenPad++ says so, leaves out that line and uses the rest.

## EditorConfig

A [`.editorconfig`](https://editorconfig.org) file goes before your own settings, and
before what OpenPad++ finds out by looking at a file. OpenPad++ follows `indent_style`,
`indent_size`, `tab_width`, `end_of_line`, `charset`, `trim_trailing_whitespace`,
`insert_final_newline` and `max_line_length`.
