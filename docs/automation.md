# Snippets, macros, scripts and the command line

## Snippets

A snippet is text that is inserted after a few letters and <kbd>Tab</kbd>. Type `uuid` and
press <kbd>Tab</kbd> to see one, or choose **Insert Snippet…**. Your own are in files such
as `snippets/mine.toml` next to your [settings](settings.md#where-openpad-keeps-things), and can
be used as soon as the file is saved:

```toml
["For loop"]
trigger = "for"
languages = ["rust"]         # everywhere if left out
text = """
for ${1:item} in ${2:items} {
	$0
}"""

[Signature]
trigger = "sig"
text = "Written on $DATE at $TIME"
```

`$1`, `$2` and so on are the places that <kbd>Tab</kbd> goes to, `${1:item}` comes with a
suggestion, and a number that is there twice is typed in both places at once. `$0` is where
the cursor ends up. Filled in for you: `$DATE` `$TIME` `$YEAR` `$MONTH` `$DAY` `$UUID`
`$FILE` `$CLIPBOARD` `$SELECTION`. A dollar sign is `$$`.

## Macros

**Record Macro** watches what you do, and **Play Macro** does it again: once, a number of
times, or until the end of the text. It is one step to undo. **Save Macro…** keeps it as a
file in the folder `macros`, where it can be read and changed:

```json
{
  "steps": [
    { "edit": "select-all" },
    { "edit": { "type": "x" } },
    { "app": "save" }
  ]
}
```

## Scripts

Any program can be a command of OpenPad++. Put it into the folder `scripts` (**Open Scripts
Folder** makes it), and it is in the menu *Tools → Scripts* and in the command palette. Its
first line or the end of its name says what it is for: a shell, Python, Node, Ruby, Perl,
PowerShell and others that are installed. On Windows that can be the command line too, and
scripts for `sh` work there with [Git](https://git-scm.com). On a Mac, programs from
[Homebrew](https://brew.sh) are found.

It gets the selected text on its standard input, or all of it if nothing is selected. What
it writes to its standard output takes the place of that text, as one step to undo. What it
writes to its error output is shown if it fails. Text is UTF-8 both ways, and lines end with
`\n`, whatever the file has.

```python
#!/usr/bin/env python3
# Sorts the lines by their last word.
import sys

lines = sys.stdin.read().splitlines()
print("\n".join(sorted(lines, key=lambda line: line.split()[-1:])))
```

The first comment is shown next to the name. `OPENPAD_FILE` is the path of the file, if there is
one, and `OPENPAD_LINE` the number of the line with the cursor.

## The command line

```
openpad notes.txt                  opens a file, or starts one
openpad main.rs:120:8              goes to line 120, column 8
openpad folder                     opens a folder in the sidebar
git diff | openpad -               makes a note of what is piped in
openpad --note                     starts a new note
openpad --new-window notes.txt     opens it in a window of its own
openpad --wait message.txt         waits until the file is closed again
openpad --help                     tells all of this
```

On Linux the command is there when OpenPad++ is installed. On Windows the installer offers it, and
next to an unpacked `openpad.exe` there is an `openpad.com` for terminals. On a Mac, *Settings →
General* installs it. OpenPad++ is then an editor for Git, and for everything else that uses
`$EDITOR`:

```
git config --global core.editor "openpad --wait"
```

## Notes from any other app

On a Mac, give **New Note from Any App** a shortcut in *Settings → Shortcuts*, and it
brings up an empty note whatever app is in front. Select text in another app and choose
*Services → New OpenPad++ Note with Selection* to keep it.

On Linux, let a shortcut of your desktop run `openpad --note`.
