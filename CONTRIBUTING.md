# Helping with OpenPad++

Thank you for wanting to! Everything helps: telling about a mistake, a language that is
missing, a theme, a better word somewhere, or code.

## Mistakes and ideas

Open an [issue](https://github.com/lloydsato/pad/issues). For a mistake, say what you did,
what happened and what you expected. *Settings → About OpenPad++* has the version, and
`openpad --foreground` in a terminal shows what OpenPad++ says while it runs. A small picture of an
ugly corner is worth a lot: nothing is too small to be fixed.

## Code

[Building OpenPad++](docs/building.md) and [How OpenPad++ is made](docs/architecture.md) tell where to
start. Before you send something:

```bash
cargo fmt --all && cargo clippy --workspace --all-targets && cargo test --workspace
```

- **Keep it light.** OpenPad++ starts in a moment, and a file of 100 MB has to feel like a small
  one. Whatever could take long goes into the background.
- **Keep it calm.** One more button makes all others harder to find. New commands go into
  the table in `commands.rs`, which puts them into the palette and the settings; a place in
  a menu is for those that many people need.
- **Use the words of people who write,** not of people who write programs: “lines”, not
  “rows in the buffer”. Messages say what happened and what to do now.
- **Everything works with the keyboard,** has a name for screen readers, and can be read in
  all six themes.
- **A mistake gets a test** that fails without the fix.

New languages and themes are only a file: see [Languages](docs/languages.md) and
[Themes](docs/themes.md).

## License

OpenPad++ is free software under the [GNU General Public License 3 or later](LICENSE), and so is
everything you add to it.
