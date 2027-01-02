# Building Jotnib

Jotnib is written in [Rust](https://rustup.rs). With a recent version of it:

```bash
git clone https://github.com/lloydsato/jotnib
cd jotnib
cargo run --release -p jotnib -- --foreground
```

`--foreground` keeps the app connected to the terminal, so that you see what it says.
`JOTNIB_HOME=/tmp/jotnib-test` in front of it keeps your own settings and notes out of it.

## What else it needs

- **macOS 12 or newer**: the Command Line Tools (`xcode-select --install`). Without the
  full Xcode, add `--features jotnib/runtime-shaders`.
- **Linux**: a C compiler, and the headers of the window system. On Debian and Ubuntu:

  ```bash
  sudo apt install build-essential clang cmake pkg-config libfontconfig-dev libfreetype-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev
  ```

  To run, it needs a driver for Vulkan, such as `mesa-vulkan-drivers`.
- **Windows 10 or newer**: the C++ tools of Visual Studio with a Windows SDK.

## Tests

```bash
cargo test --workspace
```

Most tests of the app open real windows, without a screen: they type, click, drag and
resize, and look at what comes out. Some of them wander about at random like someone who
does not know what they are doing. When one of these fails it names its seed, and
`SEED=17 cargo test wandering_about` does the same again. With another seed, the tests of
the engine take other ways through odd texts too: `SEED=17 cargo test -p jotnib-core`.

After every step a check goes over the whole window: nothing may be cut off, lie on top of
something else, be squeezed, or be out of reach. `EVERY_WIDTH=1 cargo test sizes` does that
with every window at every single width.

On GitHub, every change is also tried on real systems. The scripts `try` in
`packaging/macos`, `packaging/linux` and `packaging/windows` install what people would
download, and use it with a mouse, a keyboard and a screen reader. They keep pictures of
what they see. They are made for computers that are thrown away afterwards, so do not run
them on your own. In *Actions*, **Try** does it again with the packages of an earlier run,
and **Pictures** takes the pictures for the README.

## What people download

| System  | Command                       | What comes out in `dist/`                        |
| ------- | ----------------------------- | ------------------------------------------------ |
| macOS   | `packaging/macos/build.sh`    | `Jotnib.app` for both kinds of Macs, and a disk image |
| Linux   | `packaging/linux/build.sh`    | An archive with an install script, and packages for Debian, Ubuntu, Fedora and openSUSE |
| Windows | `packaging\windows\build.ps1` | An archive, and an installer if [Inno Setup](https://jrsoftware.org/isinfo.php) is there |

On a Mac, `packaging/macos/build.sh --here` is the quick way to an app for yourself.

## A release

1. Set the version in `Cargo.toml`, and add it to
   `packaging/linux/io.github.lloydsato.jotnib.metainfo.xml` and `CHANGELOG.md`.
2. Push a tag such as `v0.2.0`. GitHub builds everything and makes a draft of a release.
3. Look at the draft, try what is in it, and publish it.

Apps for the Mac that do not come from a developer that Apple knows are stopped when they
are opened for the first time. Someone with an Apple Developer account can sign and
notarize them:

```bash
JOTNIB_SIGN_IDENTITY="Developer ID Application: …" packaging/macos/build.sh
```

```bash
xcrun notarytool submit dist/Jotnib-*.dmg --keychain-profile jotnib --wait
```

```bash
xcrun stapler staple dist/Jotnib-*.dmg
```

## The icon

`packaging/icon/build.py` draws it and makes the files for every system. They are kept in
the repository, so that only those who change it need the tools for it.
