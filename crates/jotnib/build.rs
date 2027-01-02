//! Gives the program for Windows its icon, and what its properties tell.

use std::{env, io};

fn main() -> io::Result<()> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../../packaging/icon/jotnib.ico");
    // The tools for it are only there on Windows itself.
    if env::var_os("CARGO_CFG_WINDOWS").is_none() || !cfg!(windows) {
        return Ok(());
    }
    winresource::WindowsResource::new()
        // Windows show the icon with the lowest number, and the toolkit asks
        // for the one that is called 1.
        .set_icon_with_id("../../packaging/icon/jotnib.ico", "1")
        .set("ProductName", "Jotnib")
        // What the task manager and the list of apps call it.
        .set("FileDescription", "Jotnib")
        .set(
            "LegalCopyright",
            "The Jotnib contributors, GPL-3.0-or-later",
        )
        .compile()
}
