<p align="center">
  <img src="packaging/icon/256.png" width="104" height="104" alt="">
</p>

<h1 align="center">Jotnib</h1>

<p align="center">
  A fast, friendly text editor that looks like a real writing pad.<br>
  For notes, code and very large logs. On macOS, Linux and Windows.
</p>

<p align="center">
  <a href="#get-it">Get it</a> ·
  <a href="#what-it-does-for-you">What it does</a> ·
  <a href="docs/keyboard.md">Shortcuts</a> ·
  <a href="docs/notepad-plus-plus.md">Coming from Notepad++</a> ·
  <a href="CONTRIBUTING.md">Help with it</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/pictures/ink.webp">
    <img src="docs/pictures/paper.webp" width="860" alt="Jotnib with a small project: files in the sidebar, three tabs, and a program in which all places with the selected word are highlighted.">
  </picture>
</p>

Jotnib is for everything that is only text. It opens at once, keeps what you write without
being told to, and stays out of the way until you need it. Then it can do a lot.

## What it does for you

**It never loses a note.** Write something and close the window. It is there again the next
time, in a file or not. Every time you save, the version before is kept as well.

**It finds everything by its name.** Press <kbd>⇧⌘P</kbd> (<kbd>Ctrl Shift P</kbd>), and type
a few letters of what you want to do. Files, lines and symbols are in the same place, and
you see where you would go before you choose it.

<p align="center">
  <img src="docs/pictures/palette.webp" width="860" alt="The command palette over the text, with all commands that sort lines.">
</p>

**It makes sense of logs.** Show only the lines with what you are looking for, mark things
with five highlighters, and follow a file while it grows. A log of 100 MB feels like a small
one.

<p align="center">
  <img src="docs/pictures/filter.webp" width="860" alt="A log of which only the lines with warnings and errors are shown, with a few words marked by highlighters.">
</p>

**It shows what has changed.** Compare a text with its saved file, with another one, with
the clipboard or with an older version, and take over one change after the other.

<p align="center">
  <img src="docs/pictures/compare.webp" width="860" alt="Two versions of a file side by side. Changed lines are colored, and arrows between them take a change over.">
</p>

And what you would expect of a good editor, without setting up anything:

- **Cursors** in as many places as you like, rectangles with the mouse, and all other places
  of what is selected light up.
- **Find and replace** with regular expressions: in a text, in all open ones, or in a folder.
- **Lines** can be sorted, numbered, turned around, joined, and freed of duplicates. **Text**
  can be turned into upper or lower case, tidy JSON or XML, Base64, a hash, and back where
  there is a way back.
- **Tables** in CSV files whose columns line up, and the sum of the numbers you select.
- **Data**: the path of every value in JSON, YAML and XML, to copy.
- **Colors** for 125 languages, folding, symbols, and the folders of a project.
- **Every kind of text file**: 55 encodings, all line endings, and warnings about characters
  that cannot be seen or only look like others.
- **Your own** [snippets, macros and scripts](docs/automation.md), [themes](docs/themes.md),
  [languages](docs/languages.md) and [shortcuts](docs/settings.md). All of them are text files.
- **Git and the terminal**: `jotnib --wait` for messages of commits, and `… | jotnib -` for what is
  piped in. Jotnib follows [EditorConfig](https://editorconfig.org).

## Six themes

<p align="center">
  <img src="docs/pictures/themes.webp" width="860" alt="The same window in the six themes: Paper, Legal Pad, Steno, Ink, Graphite and Blueprint.">
</p>

Paper, Legal Pad and Steno are light. Ink, Graphite and Blueprint are dark. Jotnib follows the
system from one to the other, and everything can be read well in all of them.

## For everyone

Everything works [without a mouse](docs/keyboard.md#without-a-mouse) and
[with a screen reader](docs/keyboard.md#with-a-screen-reader): VoiceOver, Narrator, NVDA
and Orca.

Jotnib has no accounts and no advertising, and it sends nothing to anyone. It never connects to
the internet, not even to look for a new version.

## Get it

Jotnib is a young app, and this is its first version. What is ready to use is on the page of
[releases](https://github.com/lloydsato/jotnib/releases). If there is nothing there yet, or you
want the very latest: everyone with an account at GitHub can download what was built last.
Choose the newest run with a green check mark in
[Actions](https://github.com/lloydsato/jotnib/actions/workflows/ci.yml), and look for
*Artifacts* at the bottom of its page.

### macOS 12 or newer

Open the disk image, and pull Jotnib into the folder with your applications. It runs on Macs
with Apple silicon and with Intel processors.

Jotnib is not registered with Apple, which costs money every year, so a Mac stops it the first
time. In that message choose **Done**, not *Move to Trash*. Then open *System Settings →
Privacy & Security*, scroll down and choose **Open Anyway**. Once is enough. In a terminal,
this does the same:

```bash
xattr -dr com.apple.quarantine /Applications/Jotnib.app
```

### Linux

For Debian, Ubuntu and what is made of them there is a package:

```bash
sudo apt install ./jotnib_*.deb
```

For Fedora and its relatives there is one too:

```bash
sudo dnf install ./jotnib-*.rpm
```

And for openSUSE, the same package:

```bash
sudo zypper install --allow-unsigned-rpm ./jotnib-*.rpm
```

For everything else there is an archive. Its script installs Jotnib for you alone, and with
`--remove` takes it away again:

```bash
tar xf jotnib-*-linux-*.tar.gz && ./jotnib-*-linux-*/install.sh
```

Jotnib works with Wayland and with X11, on x86-64 and ARM. It draws with Vulkan, for which
almost every computer has a driver. If yours has none, install `mesa-vulkan-drivers`.

### Windows 10 or newer

Run the installer, which needs no administrator, or unpack the archive wherever you like.

Jotnib is not signed by a company that Windows knows, so Windows may say that it has protected
your PC. Choose **More info**, then **Run anyway**. Where *Smart App Control* is switched on,
Windows may refuse to run it at all.

### New versions

Jotnib does not look for them, as it never connects to the internet. To hear of
them, choose *Watch → Custom → Releases* at the top of this page. Then install the
new version over the old one, the same way as the first time. Your settings and
notes stay. A Mac may ask you once more whether to open it.

## More about it

|                                                        |                                                 |
| ------------------------------------------------------ | ----------------------------------------------- |
| [Keyboard and accessibility](docs/keyboard.md)         | Shortcuts to begin with, and Jotnib without a mouse |
| [Coming from Notepad++](docs/notepad-plus-plus.md)     | Where everything is, and how to keep your keys  |
| [Settings](docs/settings.md)                           | What can be set, and where Jotnib keeps things    |
| [Snippets, macros, scripts](docs/automation.md)        | Less typing, and the command line               |
| [Themes](docs/themes.md), [languages](docs/languages.md) | How to make your own                          |
| [Building Jotnib](docs/building.md), [how it is made](docs/architecture.md) | For those who want to change it |

Jotnib is not a development environment. It has no plugins, no terminal and nothing that
explains your code to you. There are better apps for that, and Jotnib gets along with them.

Something is wrong, ugly or missing? Please
[tell us](https://github.com/lloydsato/jotnib/issues). [Everyone can help](CONTRIBUTING.md),
also without writing code.

## Thanks

To [Notepad++](https://notepad-plus-plus.org), which showed how much a small editor can do,
to [CotEditor](https://coteditor.com), which showed how well one can fit in on a Mac, and to
[Zed](https://zed.dev), whose [GPUI](https://www.gpui.rs) draws every window of Jotnib. Texts
are set in [JetBrains Mono](https://www.jetbrains.com/lp/mono/). Jotnib is not connected to any
of them, and contains no code of the first two.

Jotnib is made by [lloydsato](https://github.com/lloydsato). It is free software under the [GNU General Public License](LICENSE), version 3 or later. The
licenses of everything in it come with the app, in *Settings → About*.
