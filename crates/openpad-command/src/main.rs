//! The command `openpad` in the terminals of Windows, where this is `openpad.com` beside
//! `openpad.exe`.
//!
//! A program with windows has no connection to the terminal that it is started
//! from: nobody sees what it says, and nobody waits for it. Terminals look for
//! `.com` before they look for `.exe`, so they find this one. It starts the
//! other, tells it that there is a terminal, and stays for as long as it does.

use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let ended = std::env::current_exe().and_then(|this| {
        Command::new(this.with_extension("exe"))
            .args(std::env::args_os().skip(1))
            .env("OPENPAD_IN_TERMINAL", "1")
            .status()
    });
    match ended {
        Ok(status) => {
            let code = status.code().and_then(|code| u8::try_from(code).ok());
            code.map_or(ExitCode::FAILURE, ExitCode::from)
        }
        Err(error) => {
            eprintln!("OpenPad++ could not be started: {error}");
            ExitCode::FAILURE
        }
    }
}
