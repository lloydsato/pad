# Languages

Pad knows more than 120 languages. Each is one file in
[`crates/pad-core/languages`](../crates/pad-core/languages), and one of your own works the
same way: put it into the folder `languages` next to your
[settings](settings.md#where-pad-keeps-things). Its name without `.toml` is its id. A file
with the id of a language that Pad comes with takes its place.

## The short way

Most languages need little more than their words:

```toml
name = "Recipe"
extensions = ["recipe"]
line_comment = "#"
block_comment = ["/*", "*/"]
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
| `extensions`, `filenames`, `first_line` | How files are recognized; `first_line` is a pattern            |
| `aliases`                               | Other names after ```` ``` ```` in Markdown                    |
| `line_comment`, `block_comment`         | Comments, also for commands that add and remove them           |
| `nested_comments`, `spaced_comments`    | Block comments within others; comments only after a space      |
| `strings`, `multiline_strings`          | Quotes around strings that end on their line, or need not      |
| `string_escape`                         | `"backslash"`, `"double"` or `"none"`                          |
| `standard_rules`                        | `false` leaves out the usual rules for numbers and names       |
| `ignore_case`                           | `IF` is the same as `if`                                       |
| `word_chars`                            | Signs besides letters, digits and `_` that are part of names   |
| `calls`, `members`                      | Looks of names before `(`, and after a dot                     |
| `capitalized`, `uppercase`              | Looks of `Names` and `NAMES`                                   |
| `words`                                 | Words by their look                                            |
| `declares`                              | What a name after a word is: `fn = "function"`                 |
| `auto_close`                            | Pairs that are typed together, such as `"()"`                  |
| `indent_after`, `outdent`               | Patterns for lines that start and end a level                  |
| `folding`                               | `"brackets"`, `"indent"` or `"headings"`                       |
| `tab_size`, `insert_tabs`               | How the language is usually indented                           |
| `symbols`, `embedded_symbols`           | What is in the list of symbols                                 |
| `rules`, `states`, `everywhere`         | See below                                                      |

Looks are the [kinds of text](themes.md#kinds-of-text) that themes have colours for. The
kinds of symbols are `heading` `module` `class` `interface` `enum` `type` `function`
`method` `property` `constant` `variable` `macro` `test` `section` `tag`.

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
| `style`, `styles`       | The look of the match, or of its groups                              |
| `words`                 | Looks the match up in the words                                      |
| `push`, `set`, `pop`    | Starts a state, changes it for another, or ends it                   |
| `stop_after`            | Takes only what this group ends with; the rest was to look ahead     |
| `remember`              | Keeps this group for `end_literal` of the state, as in `<<END`       |
| `embed`, `embed_group`  | Another language, by its id or by what a group says                  |
| `until`, `until_style`  | Where that ends                                                      |
| `when`                  | `"value-start"` or `"after-value"`: tells `/` apart as a division    |

| In a state                | What it does                                                       |
| ------------------------- | ------------------------------------------------------------------ |
| `style`                   | The look of what no rule matches                                   |
| `end`, `end_style`        | A pattern that ends it, and its look                               |
| `end_literal`, `end_line` | Text that ends it, or that has to be alone on its line; `{}` is what was remembered |
| `line`, `continued`       | Ends with the line, unless the line matches this                   |
| `rules`, `include`        | Its rules, and the states whose rules it has too                   |

Pad says at the bottom of the window if it cannot read a file, and why.

## Adding one to Pad

Put the file into `crates/pad-core/languages`, its id into the list in
`crates/pad-core/src/syntax/languages.rs`, and run `cargo test -p pad-core`. The tests
compile every language, and run it over text that is not written in it.
