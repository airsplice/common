//! Covering a whole screen with a window, for an output.
//!
//! Elsewhere the system's own full screen does it. macOS's makes a Space
//! of its own, which shows the menu bar and Dock when the pointer reaches
//! a screen's edge, and macOS keeps a titled window's frame below the menu
//! bar whatever its level. So there an output opens as a plain window on
//! its screen and [`cover_when_open`] then makes it borderless (keeping
//! the full-size content GPUI expects), puts it above the menu bar's level
//! and on every Space, and gives it the screen's whole frame. A borderless
//! window cannot take the keyboard, which the app's main window keeps
//! anyway.

use gpui::{App, Window};

/// Call it from the closure given to `open_window` for an output's
/// window. On macOS the window is made to cover its screen once it has
/// opened; elsewhere it does nothing. Leave the call out of an app's own
/// tests (`#[cfg(not(test))]`): GPUI's test windows have no native window
/// and panic when asked for one.
///
/// Not at once: AppKit answers a change of frame or style by calling back
/// into GPUI there and then, which cannot be let in while a window is
/// being opened ("RefCell already borrowed"). So after this turn, and
/// only if the window is still there.
pub fn cover_when_open(window: &mut Window, cx: &mut App) {
    #[cfg(target_os = "macos")]
    if let Some(view) = native_view(window) {
        let handle = window.window_handle();
        cx.spawn(async move |cx| {
            if handle.update(cx, |_, _, _| ()).is_ok() {
                cover_screen(view);
            }
        })
        .detach();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (window, cx);
}

#[cfg(target_os = "macos")]
fn cover_screen(view: usize) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_core_foundation::CGRect;
    // NSMainMenuWindowLevel + 1, and the Space behaviours: on every Space,
    // staying put, out of Cmd-` cycling, beside full-screen apps.
    const ABOVE_MENU_BAR: isize = 24 + 1;
    const BEHAVIOUR: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
    // NSWindowStyleMaskBorderless (0) with NSWindowStyleMaskFullSizeContentView.
    const BORDERLESS: usize = 1 << 15;
    unsafe {
        let view = view as *mut AnyObject;
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() {
            return;
        }
        let screen: *mut AnyObject = msg_send![ns_window, screen];
        if screen.is_null() {
            return;
        }
        let frame: CGRect = msg_send![screen, frame];
        let _: () = msg_send![ns_window, setStyleMask: BORDERLESS];
        let _: () = msg_send![ns_window, setLevel: ABOVE_MENU_BAR];
        let _: () = msg_send![ns_window, setCollectionBehavior: BEHAVIOUR];
        let _: () = msg_send![ns_window, setFrame: frame, display: true];
    }
}

/// The window's native view, as a number so it can be kept for later. It
/// is only good on the main thread, and while the window is open.
#[cfg(target_os = "macos")]
fn native_view(window: &Window) -> Option<usize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(h) = handle.as_raw() else { return None };
    Some(h.ns_view.as_ptr() as usize)
}
