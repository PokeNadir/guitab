//! The application window: a native window hosting the system webview (WebView2 on
//! Windows, WKWebView on macOS) pointed at the local server. Elsewhere, and when the
//! webview cannot be created, the caller falls back to the browser.

use std::path::PathBuf;

/// Folder for the webview's own data (local storage, cache): stable across launches and
/// outside the application folder.
#[cfg(any(windows, target_os = "macos"))]
fn data_dir() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"))
    };
    let dir = base?.join("Guitab").join("webview");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// A path next to `wanted` that does not exist yet: "name (2).ext", "name (3).ext"...
fn unused(wanted: PathBuf) -> PathBuf {
    if !wanted.exists() {
        return wanted;
    }
    let stem = wanted
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let extension = wanted
        .extension()
        .map(|x| format!(".{}", x.to_string_lossy()))
        .unwrap_or_default();
    (2..)
        .map(|n| wanted.with_file_name(format!("{stem} ({n}){extension}")))
        .find(|candidate| !candidate.exists())
        .unwrap_or(wanted)
}

/// Shows a saved file in the file manager.
fn reveal(path: &std::path::Path) {
    use std::process::Command;
    let _ = if cfg!(windows) {
        let mut select = std::ffi::OsString::from("/select,");
        select.push(path);
        Command::new("explorer").arg(select).spawn()
    } else {
        Command::new("open").arg("-R").arg(path).spawn()
    };
}

/// Opens the window and runs until it is closed; `on_close` then runs and the process
/// exits. Only returns when the window or its webview could not be created.
#[cfg(any(windows, target_os = "macos"))]
pub fn run(address: &str, open_elsewhere: fn(&str), on_close: impl FnOnce() + 'static) -> String {
    use tao::dpi::LogicalSize;
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoop};
    use tao::window::WindowBuilder;
    use wry::{NewWindowResponse, WebContext, WebViewBuilder};

    let event_loop = EventLoop::new();
    // the icon embedded in the executable (resource 1), when there is one
    #[cfg(windows)]
    let icon = {
        use tao::platform::windows::IconExtWindows;
        tao::window::Icon::from_resource(1, None).ok()
    };
    #[cfg(not(windows))]
    let icon: Option<tao::window::Icon> = None;
    let builder = WindowBuilder::new()
        .with_title("Guitab")
        .with_inner_size(LogicalSize::new(1280.0, 860.0))
        .with_min_inner_size(LogicalSize::new(380.0, 560.0))
        .with_window_icon(icon.clone());
    #[cfg(windows)]
    let builder = {
        use tao::platform::windows::WindowBuilderExtWindows;
        builder.with_taskbar_icon(icon)
    };
    let window = match builder.build(&event_loop) {
        Ok(window) => window,
        Err(error) => return error.to_string(),
    };
    let is_local = {
        let origin = address.to_string();
        move |url: &str| {
            url.starts_with(&origin)
                || ["about:", "blob:", "data:"]
                    .iter()
                    .any(|scheme| url.starts_with(scheme))
        }
    };
    let (local_page, local_popup) = (is_local.clone(), is_local);
    // The context only needs to outlive the webview, which lives as long as the process.
    let context = Box::leak(Box::new(WebContext::new(data_dir())));
    // No drag-and-drop handler on purpose: with one, the webview would swallow file drops
    // instead of handing them to the page.
    let webview = WebViewBuilder::new_with_web_context(context)
        .with_url(address)
        // playback is started by the page's own controls: never block it
        .with_autoplay(true)
        .with_devtools(false)
        // links to other sites belong in the browser
        .with_navigation_handler(move |url| {
            let local = local_page(&url);
            if !local {
                open_elsewhere(&url);
            }
            local
        })
        // the page's own pop-ups (the print preview) open as plain webview windows
        .with_new_window_req_handler(move |url, _| {
            if local_popup(&url) || url.is_empty() {
                NewWindowResponse::Allow
            } else {
                open_elsewhere(&url);
                NewWindowResponse::Deny
            }
        })
        // downloads go to the Downloads folder, never over an existing file, and are
        // shown in the file manager once written
        .with_download_started_handler(|_, path| {
            *path = unused(std::mem::take(path));
            true
        })
        .with_download_completed_handler(|_, path, success| {
            if let (Some(path), true) = (path, success) {
                reveal(&path);
            }
        })
        .build(&window);
    let webview = match webview {
        Ok(webview) => webview,
        Err(error) => return error.to_string(),
    };

    let mut on_close = Some(on_close);
    event_loop.run(move |event, _, control_flow| {
        let _keep = (&window, &webview);
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            window.set_visible(false);
            if let Some(on_close) = on_close.take() {
                on_close();
            }
            *control_flow = ControlFlow::Exit;
        }
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn run(_address: &str, _open_elsewhere: fn(&str), _on_close: impl FnOnce() + 'static) -> String {
    let _ = (unused as fn(PathBuf) -> PathBuf, reveal as fn(&std::path::Path));
    "no native window on this platform".into()
}

#[cfg(windows)]
mod native {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process: u32) -> i32;
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn SetStdHandle(which: u32, handle: *mut c_void) -> i32;
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *mut c_void,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
    }

    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
        fn IsIconic(window: *mut c_void) -> i32;
        fn ShowWindow(window: *mut c_void, command: i32) -> i32;
        fn SetForegroundWindow(window: *mut c_void) -> i32;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn missing(handle: *mut c_void) -> bool {
        handle.is_null() || handle as isize == -1
    }

    /// A release build has no console of its own. When started from a terminal without
    /// redirection, borrow the terminal's so that command-line output is visible;
    /// redirected or piped streams are left alone.
    pub fn attach_console() {
        const STD_OUTPUT: u32 = -11i32 as u32;
        const STD_ERROR: u32 = -12i32 as u32;
        const PARENT_PROCESS: u32 = u32::MAX;
        // SAFETY: plain Win32 calls with valid arguments; `name` is NUL-terminated.
        unsafe {
            let streams: Vec<u32> = [STD_OUTPUT, STD_ERROR]
                .into_iter()
                .filter(|s| missing(GetStdHandle(*s)))
                .collect();
            if streams.is_empty() || AttachConsole(PARENT_PROCESS) == 0 {
                return;
            }
            let name = wide("CONOUT$");
            for stream in streams {
                let console = CreateFileW(
                    name.as_ptr(),
                    0xC000_0000,
                    3,
                    std::ptr::null_mut(),
                    3,
                    0,
                    std::ptr::null_mut(),
                );
                if !missing(console) {
                    SetStdHandle(stream, console);
                }
            }
        }
    }

    /// Brings the window of the running instance to the front.
    pub fn focus_existing() -> bool {
        let title = wide("Guitab");
        // SAFETY: plain Win32 calls; `title` is NUL-terminated and the handle is checked.
        unsafe {
            let window = FindWindowW(std::ptr::null(), title.as_ptr());
            if window.is_null() {
                return false;
            }
            if IsIconic(window) != 0 {
                ShowWindow(window, 9); // SW_RESTORE
            }
            SetForegroundWindow(window) != 0
        }
    }
}

#[cfg(windows)]
pub use native::{attach_console, focus_existing};

#[cfg(not(windows))]
pub fn attach_console() {}

#[cfg(not(windows))]
pub fn focus_existing() -> bool {
    false
}
