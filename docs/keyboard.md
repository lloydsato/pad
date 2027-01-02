# Keyboard and accessibility

## Shortcuts to begin with

|                                            | Mac                                | Windows, Linux                        |
| ------------------------------------------ | ---------------------------------- | ------------------------------------- |
| Any command, by its name                   | <kbd>⇧⌘P</kbd>                     | <kbd>Ctrl Shift P</kbd>, <kbd>F1</kbd> |
| A file, a symbol (`@`) or a line (`:`)     | <kbd>⌘P</kbd>                      | <kbd>Ctrl P</kbd>                     |
| Find, find and replace                     | <kbd>⌘F</kbd>, <kbd>⌥⌘F</kbd>      | <kbd>Ctrl F</kbd>, <kbd>Ctrl H</kbd>  |
| Find in files                              | <kbd>⇧⌘F</kbd>                     | <kbd>Ctrl Shift F</kbd>               |
| Only the lines with something in them      | <kbd>⌥⌘L</kbd>                     | <kbd>Ctrl Alt L</kbd>                 |
| Select the next place with the same text   | <kbd>⌘D</kbd>                      | <kbd>Ctrl D</kbd>                     |
| Select all of them                         | <kbd>⇧⌘L</kbd>                     | <kbd>Ctrl Shift L</kbd>               |
| A cursor in the next line as well          | <kbd>⌥⌘↓</kbd>                     | <kbd>Ctrl Alt ↓</kbd>, <kbd>Alt Shift ↓</kbd> |
| Select a rectangle                         | <kbd>⌥</kbd> and the mouse         | <kbd>Alt</kbd> and the mouse          |
| Move lines                                 | <kbd>⌥↑</kbd> <kbd>⌥↓</kbd>        | <kbd>Alt ↑</kbd> <kbd>Alt ↓</kbd>     |
| Turn lines into comments and back          | <kbd>⌘/</kbd>                      | <kbd>Ctrl /</kbd>                     |
| Mark the selected text with a highlighter  | <kbd>⌃1</kbd> to <kbd>⌃5</kbd>     | <kbd>Ctrl 1</kbd> to <kbd>Ctrl 5</kbd> |
| Paste something that was copied before     | <kbd>⌥⌘V</kbd>                     | <kbd>Ctrl Alt V</kbd>                 |
| Go back to where the cursor was            | <kbd>⌃-</kbd>                      | <kbd>Alt ←</kbd>                      |

All of them are in *Settings → Shortcuts*, where each can be changed. Those who come from
Notepad++ can [have its keys](notepad-plus-plus.md#the-same-keys).

On Linux, some desktops move windows with <kbd>Alt</kbd> and the mouse. Hold
<kbd>Shift</kbd> as well to select a rectangle there.

## Without a mouse

Everything can be done with the keyboard alone.

|                                            | Mac                                | Windows, Linux                        |
| ------------------------------------------ | ---------------------------------- | ------------------------------------- |
| Go to the next part of the window: text, status bar, tabs, sidebar … | <kbd>F6</kbd> | <kbd>F6</kbd>        |
| Go to the one before                       | <kbd>⇧F6</kbd>                     | <kbd>Shift F6</kbd>                   |
| Go to the next button or field             | <kbd>⇥</kbd>                       | <kbd>Tab</kbd>                        |
| Go through lists, tabs, menus and choices  | <kbd>↑</kbd> <kbd>↓</kbd> <kbd>←</kbd> <kbd>→</kbd> | <kbd>↑</kbd> <kbd>↓</kbd> <kbd>←</kbd> <kbd>→</kbd> |
| Open what a right click opens              | <kbd>⌃⏎</kbd>                      | <kbd>Menu</kbd>, <kbd>Shift F10</kbd> |
| Open the main menu                         | <kbd>⌃F2</kbd>                     | <kbd>F10</kbd>                        |
| Go back to the text                        | <kbd>⎋</kbd>                       | <kbd>Esc</kbd>                        |

In menus and in the sidebar, type the beginning of a name to go to it.

The borders of the sidebar, of the list of results and between two texts come after
everything else with <kbd>Tab</kbd>, and the arrow keys move them.

In the text, <kbd>Tab</kbd> is a tab. <kbd>F6</kbd> gets you out of it.

To select a rectangle, select something in one line and add a cursor in the next one as
often as you need it. The selection is repeated there.

## With a screen reader

OpenPad++ tells VoiceOver, Narrator, NVDA and Orca what is in its windows. There is nothing to
switch on.

- The text is read by letter, word and line, with what is selected and what you type.
- Everything has a name, and says whether it is on, chosen, open, or of no use at the
  moment. Lists say how long they are and where in them you are.
- What appears by itself is read out, such as what a search found.
- Of a text with more than 2000 lines, the part around the cursor is told. The rest comes
  as you go there.

## Easier to see

- <kbd>⌘+</kbd> and <kbd>⌘-</kbd> (<kbd>Ctrl</kbd> on Windows and Linux) make the text
  larger and smaller. On Linux with Wayland it also follows the text size of the desktop.
- In every theme, text stands out from what is behind it by at least 4.5 to 1, and signs
  by 3 to 1, as the [guidelines for accessibility](https://www.w3.org/TR/WCAG22/) ask for.
- Nothing is told by color alone.
- The cursor need not blink (*Settings → Appearance*). It stands still, and nothing fades, if
  the system is set to show less movement.

If something cannot be reached, heard or seen, that is a mistake in OpenPad++. Please
[tell us](https://github.com/lloydsato/pad/issues).
