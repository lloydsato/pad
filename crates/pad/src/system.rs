//! What the toolkit leaves out of what a system offers.

#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(not(target_os = "macos"))]
pub use others::*;

#[cfg(target_os = "macos")]
mod mac {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSMenu};

    fn menu_bar() -> Option<(
        objc2::rc::Retained<NSApplication>,
        objc2::rc::Retained<NSMenu>,
    )> {
        let app = NSApplication::sharedApplication(MainThreadMarker::new()?);
        let menu = app.mainMenu()?;
        Some((app, menu))
    }

    /// Sets the check marks of entries in the menu bar, by their titles. The
    /// toolkit can only do that by making all menus anew, and never lets go of
    /// the old ones.
    pub fn mark_menu_items(marks: &[(&str, bool)]) {
        if let Some((_, menu)) = menu_bar() {
            mark(&menu, marks);
        }
    }

    fn mark(menu: &NSMenu, marks: &[(&str, bool)]) {
        for item in menu.itemArray() {
            if let Some(submenu) = item.submenu() {
                mark(&submenu, marks);
                continue;
            }
            let title = item.title().to_string();
            if let Some((_, is_on)) = marks.iter().find(|(known, _)| *known == title) {
                item.setState(if *is_on {
                    NSControlStateValueOn
                } else {
                    NSControlStateValueOff
                });
            }
        }
    }

    /// Lets the system put the field for finding menu entries into the help
    /// menu.
    pub fn finish_menu_bar() {
        let Some((app, menu)) = menu_bar() else {
            return;
        };
        let help = menu.itemArray().iter().find_map(|item| {
            let submenu = item.submenu()?;
            (submenu.title().to_string() == "Help").then_some(submenu)
        });
        app.setHelpMenu(help.as_deref());
    }
}

#[cfg(not(target_os = "macos"))]
mod others {
    pub fn mark_menu_items(_: &[(&str, bool)]) {}

    pub fn finish_menu_bar() {}
}
