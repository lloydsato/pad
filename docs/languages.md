# Languages

OpenPad++ knows more than 120 languages. Each is one file in
[`crates/openpad-core/languages`](../crates/openpad-core/languages), and one of your own works the
same way: put it into the folder `languages` next to your
[settings](settings.md#where-openpad-keeps-things). Its name without `.toml` is its id. It is
used as soon as it is saved, for files that are open too. A file with the id of a language
that OpenPad++ comes with takes its place, and if both claim the same extension, yours goes first.

## The short way

Most languages need little more than their words:

```toml
name = "Recipe"
extensions = ["recipe"]
line-comment = "#"
block-comment = ["/*", "*/"]
strings = ['"', "'"]

[words]
keyword = "take mix bake cool serve"
type = "gram litre spoon minute"
constant = "salt pepper"

[[symbols]]
kind = "section"
match = '^(?P<name>\w[\w ]*):$'
```

Numbers, operators, strings, comments, folding and suggestions while typing come by
themselves. To change a language only a little, start from it:

```toml
name = "My Python"
extends = "python"
extensions = ["pyx"]

[words]
keyword = "cdef cpdef cimport"
```

## All keys

| Key                                     | What it does                                                   |
| --------------------------------------- | -------------------------------------------------------------- |
| `name`, `extends`, `hidden`             | Its name, what it starts from, and whether menus leave it out  |
| `extensions`, `filenames`, `first-line` | How files are recognized; `first-line` is a pattern            |
| `aliases`                               | Other names after ```` ``` ```` in Markdown                    |
| `line-comment`, `block-comment`         | Comments, also for commands that add and remove them           |
| `nested-comments`, `spaced-comments`    | Block comments within others; comments only after a space      |
| `strings`, `multiline-strings`          | Quotes around strings that end on their line, or need not      |
| `string-escape`                         | `"backslash"`, `"double"` or `"none"`                          |
| `standard-rules`                        | `false` leaves out the usual rules for numbers and names       |
| `ignore-case`                           | `IF` is the same as `if`                                       |
| `word-chars`                            | Signs besides letters, digits and `_` that are part of names   |
| `calls`, `members`                      | Looks of names before `(`, and after a dot                     |
| `capitalized`, `uppercase`              | Looks of `Names` and `NAMES`                                   |
| `words`                                 | Words by their look                                            |
| `declares`                              | What a name after a word is: `fn = "function"`                 |
| `auto-close`                            | Pairs that are typed together, such as `"()"`                  |
| `indent-after`, `outdent`               | Patterns for lines that start and end a level                  |
| `folding`                               | `"brackets"`, `"indent"` or `"headings"`                       |
| `tab-size`, `insert-tabs`               | How the language is usually indented                           |
| `symbols`, `embedded-symbols`           | What is in the list of symbols                                 |
| `rules`, `states`, `everywhere`         | See below                                                      |

Looks are the [kinds of text](themes.md#kinds-of-text) that themes have colors for. The
kinds of symbols are `heading` `module` `class` `interface` `enum` `type` `function`
`method` `property` `constant` `variable` `macro` `test` `section` `tag`.

In a symbol, `kind` is one of these, and `match` a pattern for a line. What its group `name`
finds is in the list. The length of the group with the number `level-group`, such as the
`#`s of a heading, says how deep it is.

## Rules

Where words are not enough, rules find what comes next in a line. The first one that fits
wins. Patterns are [regular expressions](https://docs.rs/regex/latest/regex/#syntax);
`{id}` stands for a name, and `{w}` for a letter of one.

```toml
# A look for everything, or one for each group.
[[rules]]
match = '^(#+)(\s.*)'
styles = ["marker", "heading"]

# A state has rules of its own, until `end`.
[[rules]]
match = '"'
style = "string"
push = "text"

[states.text]
style = "string"
end = '"'
line = true                  # ends with the line at the latest
rules = [{ match = '\\.', style = "escape" }]
```

| In a rule               | What it does                                                         |
| ----------------------- | -------------------------------------------------------------------- |
| `match`                 | The pattern                                                          |
| `style`, `styles`       | The look of the match, or of its groups                              |
| `words`                 | Looks the match up in the words                                      |
| `push`, `set`, `pop`    | Starts a state, changes it for another, or ends it                   |
| `stop-after`            | Takes only what this group ends with; the rest was to look ahead     |
| `remember`              | Keeps this group for `end-literal` of the state, as in `<<END`       |
| `embed`, `embed-group`  | Another language, by its id or by what a group says                  |
| `until`                 | Where that ends                                                      |
| `until-style`, `until-styles` | The look of its end, or of the groups in it                    |
| `when`                  | `"value-start"` or `"after-value"`: tells `/` apart as a division    |

| In a state                | What it does                                                       |
| ------------------------- | ------------------------------------------------------------------ |
| `style`                   | The look of what no rule matches                                   |
| `end`, `end-style`        | A pattern that ends it, and its look                               |
| `end-literal`, `end-line` | Text that ends it, or that has to be alone on its line; `{}` is what was remembered |
| `line`, `continued`       | Ends with the line, unless the line matches this                   |
| `rules`, `include`        | Its rules, and the states whose rules it has too                   |

If there is a mistake in a file, OpenPad++ says at the bottom of the window what it is and which
line it is in. Until it is put right, the file counts as it was before.

## Adding one to OpenPad++

Put the file into `crates/openpad-core/languages`, its id into the list in
`crates/openpad-core/src/syntax/languages.rs`, and run `cargo test -p openpad-core`. The tests
compile every language, and run it over text that is not written in it.
