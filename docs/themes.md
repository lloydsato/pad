# Themes

OpenPad++ comes with six themes: Paper, Legal Pad and Steno are light, Ink, Graphite and
Blueprint are dark. A theme of your own is a file in the folder `themes` next to your
[settings](settings.md#where-openpad-keeps-things). It shows up as soon as it is saved, and
keeps changing with the file while it is in use, so you can see what you do. If there is a
mistake in it, OpenPad++ says so, and keeps the colors from before.

Anything you leave out comes from the theme it is based on:

```toml
name = "Evening"
based-on = "Ink"
ruled = true                # lines across the page, as on writing paper

[colors]
sheet = "#1B1D2A"           # the page
desk = "#12131C"            # what is around it
accent = "#FFB454"

[syntax]
keyword = "#FFB454"
comment = { color = "#7C8299", italic = true }
```

## Colors

| Key                                 | What it is for                                    |
| ----------------------------------- | ------------------------------------------------- |
| `desk`, `sheet`                     | Around the page, and the page                     |
| `line`, `rule`, `margin`            | Lines between parts, on the paper, and at its left |
| `ink`, `ink-soft`, `ink-faint`      | Text, less important text, and line numbers       |
| `accent`, `on-accent`               | The color of buttons and the caret, and text on it |
| `current-line`                      | Behind the line with the caret                    |
| `selection`, `same-text`            | Selected text, and the other places it is at      |
| `hover`, `field`                    | Under the pointer, and behind fields              |
| `pens`, `on-pen`                    | The five highlighters, and text on them           |
| `added`, `on-added`                 | New text in a comparison                          |
| `removed`, `on-removed`             | Text that is gone                                 |
| `unsaved`, `saved`                  | Marks beside lines that changed                   |

At the top of the file, `dark = true` or `false` says which kind of theme it is, so that
OpenPad++ can follow the system between light and dark. `margin` is the line at the left of the
page: `"single"`, `"double"` or `"none"`.

## Kinds of text

`comment` `doc` `keyword` `type` `function` `macro` `variable` `property` `constant`
`number` `string` `escape` `regex` `operator` `punctuation` `attribute` `preprocessor`
`tag` `label` `heading` `strong` `emphasis` `strike` `link` `code` `quote` `marker`
`inserted` `deleted` `error` `warning` `info`

Each is a color, or a table with `color`, `bold`, `italic` and `underline`.
A kind that is not mentioned looks like a more general one: `doc` like `comment`,
`constant` like `number`, `operator` like `punctuation`.

## Contrast

The themes that come with OpenPad++ reach a contrast of at least 4.5 to 1 for all text, as the
accessibility guidelines ask for, and a test makes sure that it stays like that. If you
would like to add a theme to OpenPad++, the same test will look at yours.
