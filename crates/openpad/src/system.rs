//! What the toolkit leaves out of what a system offers.

#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(not(target_os = "macos"))]
pub use others::*;

/// What is wanted from OpenPad++ while another app is in front.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum Asked {
    /// A new note with this in it.
    Note(String),
    /// The files whose paths are in a text.
    Open(String),
}

/// Connects OpenPad++ to the terminal that it was started from. Only on Windows is
/// that something an app has to ask for.
pub fn join_terminal() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn AttachConsole(process: u32) -> i32;
        }
        // Stands for whoever started this.
        const PARENT: u32 = u32::MAX;
        // SAFETY: It takes a number and nothing else, and does nothing where
        // there is no terminal.
        unsafe { AttachConsole(PARENT) };
    }
}

/// Whether the pointer is over a window. Only Windows needs to be asked.
pub fn has_pointer(window: &gpui::Window) -> bool {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        #[repr(C)]
        struct Place {
            x: i32,
            y: i32,
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetCursorPos(place: *mut Place) -> i32;
            fn WindowFromPoint(place: Place) -> isize;
        }
        let mut place = Place { x: 0, y: 0 };
        // SAFETY: The place is there to be written to.
        if unsafe { GetCursorPos(&raw mut place) } != 0
            && let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            // SAFETY: It takes two numbers, and answers with one.
            return unsafe { WindowFromPoint(place) } == handle.hwnd.get();
        }
    }
    window.is_window_hovered()
}

/// Makes a window as large as the screen, or as large as it was before.
pub fn zoom(window: &mut gpui::Window) {
    // The toolkit knows only the first half of it there.
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        #[link(name = "user32")]
        unsafe extern "system" {
            fn ShowWindowAsync(window: isize, how: i32) -> i32;
        }
        const RESTORE: i32 = 9;
        if window.is_maximized()
            && let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            // SAFETY: The handle is that of a window that is there, and the
            // system does nothing before this has returned.
            unsafe { ShowWindowAsync(handle.hwnd.get(), RESTORE) };
            return;
        }
    }
    window.zoom_window();
}

#[cfg(target_os = "macos")]
mod mac {
    use std::{
        cell::RefCell,
        ffi::{c_ulong, c_void},
        ptr::null_mut,
        sync::OnceLock,
    };

    use futures::channel::mpsc::UnboundedSender;
    use objc2::{
        AnyThread, MainThreadMarker, define_class, ffi, msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, Imp, NSObject, Sel},
        sel,
    };
    use objc2_app_kit::{
        NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSMenu,
        NSPasteboard, NSPasteboardTypeString, NSView,
    };
    use objc2_foundation::{NSDictionary, NSNumber, NSString, NSUserDefaults};

    use super::Asked;

    static ASKED: OnceLock<UnboundedSender<Asked>> = OnceLock::new();

    fn ask(asked: Asked) {
        if let Some(sender) = ASKED.get() {
            let _ = sender.unbounded_send(asked);
        }
    }

    // ----- the menu “Services” of other apps ---------------------------------------

    define_class!(
        // SAFETY: Anything may be made out of NSObject, and nothing is dropped.
        #[unsafe(super(NSObject))]
        #[name = "OpenPadServices"]
        struct Services;

        // The names are those in Info.plist.
        impl Services {
            #[unsafe(method(newNote:userData:error:))]
            fn new_note(&self, board: &NSPasteboard, _: *mut AnyObject, _: *mut *mut AnyObject) {
                ask(Asked::Note(text_on(board)));
            }

            #[unsafe(method(openSelection:userData:error:))]
            fn open_selection(
                &self,
                board: &NSPasteboard,
                _: *mut AnyObject,
                _: *mut *mut AnyObject,
            ) {
                ask(Asked::Open(text_on(board)));
            }
        }
    );

    fn text_on(board: &NSPasteboard) -> String {
        // SAFETY: It is a constant of the system.
        let kind = unsafe { NSPasteboardTypeString };
        let text = board.stringForType(kind);
        text.map(|text| text.to_string()).unwrap_or_default()
    }

    /// Hears from now on what other apps want.
    pub fn listen(sender: UnboundedSender<Asked>) {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        if ASKED.set(sender).is_err() {
            return;
        }
        let services = Services::alloc().set_ivars(());
        // SAFETY: This is how every NSObject begins.
        let services: Retained<Services> = unsafe { msg_send![super(services), init] };
        let app = NSApplication::sharedApplication(main);
        // SAFETY: It has the methods that Info.plist names.
        unsafe { app.setServicesProvider(Some(&services)) };
        // The system does not keep it, so nobody may ever let go of it.
        std::mem::forget(services);
    }

    // ----- shortcuts that work in every app ----------------------------------------

    #[repr(C)]
    struct EventKind {
        class: u32,
        kind: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct HotKeyId {
        signature: u32,
        id: u32,
    }

    type Handler = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        static kTISPropertyUnicodeKeyLayoutData: *const c_void;

        fn GetApplicationEventTarget() -> *mut c_void;
        fn InstallEventHandler(
            target: *mut c_void,
            handler: Handler,
            count: c_ulong,
            kinds: *const EventKind,
            data: *mut c_void,
            installed: *mut *mut c_void,
        ) -> i32;
        fn RegisterEventHotKey(
            code: u32,
            modifiers: u32,
            id: HotKeyId,
            target: *mut c_void,
            options: u32,
            key: *mut *mut c_void,
        ) -> i32;
        fn UnregisterEventHotKey(key: *mut c_void) -> i32;

        fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> *mut c_void;
        fn TISGetInputSourceProperty(source: *mut c_void, key: *const c_void) -> *const c_void;
        fn LMGetKbdType() -> u8;
        fn UCKeyTranslate(
            layout: *const c_void,
            code: u16,
            action: u16,
            modifiers: u32,
            keyboard: u32,
            options: u32,
            dead_keys: *mut u32,
            most: c_ulong,
            length: *mut c_ulong,
            text: *mut u16,
        ) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
        fn CFRelease(what: *const c_void);
    }

    const fn four(letters: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*letters)
    }

    const COMMAND: u32 = 1 << 8;
    const SHIFT: u32 = 1 << 9;
    const OPTION: u32 = 1 << 11;
    const CONTROL: u32 = 1 << 12;

    thread_local! {
        /// What is registered, so that it can be taken back.
        static KEYS: RefCell<Vec<*mut c_void>> = const { RefCell::new(Vec::new()) };
    }

    extern "C" fn pressed(_: *mut c_void, _: *mut c_void, _: *mut c_void) -> i32 {
        ask(Asked::Note(String::new()));
        0
    }

    /// Makes these the shortcuts for a new note, whatever app is in front.
    /// Returns those that are none.
    pub fn listen_for_keys(keys: &[String]) -> Vec<String> {
        static HANDLER: OnceLock<()> = OnceLock::new();
        // SAFETY: These are called the way that Apple describes, on the main
        // thread, and only what was registered is taken back.
        KEYS.with_borrow_mut(|registered| unsafe {
            for key in registered.drain(..) {
                UnregisterEventHotKey(key);
            }
            let target = GetApplicationEventTarget();
            let mut refused = Vec::new();
            for (id, keys) in (0..).zip(keys) {
                HANDLER.get_or_init(|| {
                    let pressing = EventKind {
                        class: four(b"keyb"),
                        kind: 5,
                    };
                    InstallEventHandler(target, pressed, 1, &pressing, null_mut(), null_mut());
                });
                let signature = four(b"OPad");
                let mut key = null_mut();
                let status = match key_of(keys) {
                    Some((code, modifiers)) => {
                        let id = HotKeyId { signature, id };
                        RegisterEventHotKey(code, modifiers, id, target, 0, &mut key)
                    }
                    None => -1,
                };
                if status == 0 && !key.is_null() {
                    registered.push(key);
                } else {
                    refused.push(keys.clone());
                }
            }
            refused
        })
    }

    /// The key and the modifiers that the system knows a shortcut by. Only one
    /// key at once is possible, and it has to come with a modifier unless it is
    /// one of those at the top.
    fn key_of(keys: &str) -> Option<(u32, u32)> {
        let stroke = crate::commands::as_typed(keys)?;
        let held = stroke.modifiers;
        let mut modifiers = 0;
        for (is_held, modifier) in [
            (held.platform, COMMAND),
            (held.shift, SHIFT),
            (held.alt, OPTION),
            (held.control, CONTROL),
        ] {
            if is_held {
                modifiers |= modifier;
            }
        }
        const AT_THE_TOP: [u32; 20] = [
            122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80,
            90,
        ];
        if let Some(number) = stroke.key.strip_prefix('f')
            && let Ok(number) = number.parse::<usize>()
        {
            return Some((*AT_THE_TOP.get(number.checked_sub(1)?)?, modifiers));
        }
        if modifiers & !SHIFT == 0 {
            return None;
        }
        if stroke.key == "space" {
            return Some((49, modifiers));
        }
        let find = |with: u32| (0..=50).find(|code| typed_by(*code, with) == stroke.key);
        match find(0) {
            Some(code) => Some((code, modifiers)),
            None => find(SHIFT).map(|code| (code, modifiers | SHIFT)),
        }
    }

    /// What a key types on the keyboard that is in use.
    fn typed_by(code: u32, modifiers: u32) -> String {
        // SAFETY: What was copied is released, and the layout is not used after.
        unsafe {
            let source = TISCopyCurrentASCIICapableKeyboardLayoutInputSource();
            if source.is_null() {
                return String::new();
            }
            let layout = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
            let (mut text, mut length, mut dead_keys) = ([0u16; 4], 0, 0);
            if !layout.is_null() {
                UCKeyTranslate(
                    CFDataGetBytePtr(layout).cast(),
                    code as u16,
                    0,
                    (modifiers >> 8) & 0xff,
                    u32::from(LMGetKbdType()),
                    // What waits for a second key types nothing by itself.
                    1,
                    &mut dead_keys,
                    text.len() as c_ulong,
                    &mut length,
                    text.as_mut_ptr(),
                );
            }
            CFRelease(source);
            String::from_utf16_lossy(&text[..length as usize])
        }
    }

    // ----- where the keyboard is ---------------------------------------------------

    type Asking = extern "C-unwind" fn(&NSView, Sel) -> *mut AnyObject;

    extern "C-unwind" fn focused_in(view: &NSView, _: Sel) -> *mut AnyObject {
        // SAFETY: Every view can be asked this, and the system looks after the
        // answer.
        unsafe {
            let around = view.superview();
            around.map_or(null_mut(), |around| {
                msg_send![&*around, accessibilityFocusedUIElement]
            })
        }
    }

    /// Lets VoiceOver follow the keyboard. The toolkit has two views in each
    /// window: what is told about the window belongs to the outer one, but the
    /// system asks the one that gets the keys, and that is the inner one.
    pub fn tell_where_the_keyboard_is() {
        let Some(class) = AnyClass::get(c"GPUIView") else {
            return;
        };
        let class = std::ptr::from_ref(class).cast_mut();
        let asked = sel!(accessibilityFocusedUIElement);
        // SAFETY: The function is what the description says: it gets an object
        // and a selector, and returns an object. Nothing is replaced, as the
        // class has no such method itself.
        unsafe {
            let focused_in = std::mem::transmute::<Asking, Imp>(focused_in);
            ffi::class_addMethod(class, asked, focused_in, c"@@:".as_ptr());
        }
    }

    // ----- moving a window -----------------------------------------------------------

    thread_local! {
        static PRESS: RefCell<Option<Retained<NSEvent>>> = const { RefCell::new(None) };
    }

    /// To be called when a title bar is pressed, because it may be dragged.
    pub fn hold_window() {
        let main = MainThreadMarker::new();
        PRESS.set(main.and_then(|main| NSApplication::sharedApplication(main).currentEvent()));
    }

    /// Lets the system move the window, from where it was pressed. The toolkit
    /// begins with where the mouse is by then, and the window stays behind by
    /// that much.
    pub fn move_window(window: &gpui::Window) {
        let pressed = PRESS.take().zip(MainThreadMarker::new());
        let held = pressed.and_then(|(press, main)| Some((press.window(main)?, press)));
        match held {
            Some((held, press)) => held.performWindowDragWithEvent(&press),
            None => window.start_window_move(),
        }
    }

    // ----- the menu bar ------------------------------------------------------------

    fn menu_bar() -> Option<(
        objc2::rc::Retained<NSApplication>,
        objc2::rc::Retained<NSMenu>,
    )> {
        let app = NSApplication::sharedApplication(MainThreadMarker::new()?);
        let menu = app.mainMenu()?;
        Some((app, menu))
    }

    /// From version 26 on, the system puts pictures in front of the entries that
    /// it knows, such as Copy, which leaves half of a menu with pictures and
    /// half without. Version 27 is without them again. To be called first.
    pub fn leave_menus_alone() {
        let name = NSString::from_str("NSMenuEnableActionImages");
        let no = NSNumber::new_bool(false);
        let values = NSDictionary::from_slices(&[&*name], &[&**no as &AnyObject]);
        // SAFETY: The system looks at this value as one that is true or not.
        unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&values) };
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

    /// Gives these two keys the names that the system has for them. The toolkit
    /// does not know them, and what is shown then is T and E.
    fn name_keys(menu: &NSMenu) {
        for item in menu.itemArray() {
            if let Some(submenu) = item.submenu() {
                name_keys(&submenu);
            }
            let name = match &*item.keyEquivalent().to_string() {
                "tab" => "\t",
                "enter" => "\r",
                _ => continue,
            };
            item.setKeyEquivalent(&NSString::from_str(name));
        }
    }

    /// Lets the system put the field for finding menu entries into the help
    /// menu.
    pub fn finish_menu_bar() {
        let Some((app, menu)) = menu_bar() else {
            return;
        };
        name_keys(&menu);
        let help = menu.itemArray().iter().find_map(|item| {
            let submenu = item.submenu()?;
            (submenu.title().to_string() == "Help").then_some(submenu)
        });
        app.setHelpMenu(help.as_deref());
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn shortcuts_for_every_app() {
            // On an American keyboard, as the machines for tests have it.
            if typed_by(12, 0) != "q" || typed_by(18, SHIFT) != "!" {
                return;
            }
            assert_eq!(key_of("ctrl-alt-n"), Some((45, CONTROL | OPTION)));
            assert_eq!(key_of("cmd-shift-space"), Some((49, COMMAND | SHIFT)));
            assert_eq!(key_of("ctrl-!"), Some((18, CONTROL | SHIFT)));
            assert_eq!(key_of("f5"), Some((96, 0)));
            assert_eq!(key_of("shift-f12"), Some((111, SHIFT)));
            // Nobody could type any more.
            assert_eq!(key_of("n"), None);
            assert_eq!(key_of("shift-n"), None);
            assert_eq!(key_of("cmd-k cmd-n"), None);
            assert_eq!(key_of("cmd-ß"), None);
            assert_eq!(key_of("f0"), None);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod others {
    use futures::channel::mpsc::UnboundedSender;

    use super::Asked;

    pub fn listen(_: UnboundedSender<Asked>) {}

    pub fn mark_menu_items(_: &[(&str, bool)]) {}

    pub fn leave_menus_alone() {}

    pub fn finish_menu_bar() {}

    pub fn tell_where_the_keyboard_is() {}

    pub fn hold_window() {}

    pub fn move_window(window: &gpui::Window) {
        window.start_window_move();
    }
}
