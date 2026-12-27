//! CC Logins, the separately installed app this one was forked from.
//!
//! Both apps can hold the same logins, and a login can be renewed only once:
//! whichever app renews it first signs the other one out. So the two never run
//! together, in either order: this app refuses to start while CC Logins runs
//! (see [`crate::migrate::prepare`]), and holds that app's single-instance
//! place while open, so CC Logins finds it taken and exits. It never closes,
//! changes or uninstalls that app.

/// CC Logins' bundle identifier, which also names its data directory.
pub const ID: &str = "cc-logins";

/// CC Logins' product name, which also names its "start with Windows" entry.
#[cfg(windows)]
const NAME: &str = "CC Logins";

/// Whether CC Logins runs in this Windows session. When it doesn't, this also
/// keeps it from starting for as long as this process lives.
#[cfg(windows)]
pub fn is_running() -> bool {
    match place::take(&format!("{}-guard", crate::APP_ID), ID) {
        Some(held) => {
            // Held until the process ends, when Windows closes it.
            std::mem::forget(held);
            false
        }
        None => true,
    }
}

/// Releases are Windows only; CC Logins is not looked for elsewhere.
#[cfg(not(windows))]
pub fn is_running() -> bool {
    false
}

/// The place `tauri-plugin-single-instance` gives the first copy of an app: a
/// mutex `<identifier>-sim` and a hidden window `<identifier>-siw`.
///
/// A later copy exits only when it finds *both*. With the mutex alone it keeps
/// running, so holding the place means having the window too. The window is
/// made first: the mutex is what a later copy looks at first, and there must be
/// no moment when it finds that one without the other.
#[cfg(windows)]
mod place {
    use std::sync::mpsc;

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, WPARAM,
    };
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, PostMessageW,
        PostQuitMessage, RegisterClassExW, WM_CLOSE, WM_COPYDATA, WM_DESTROY, WNDCLASSEXW,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    };

    use super::wide;

    /// The place, held until this is dropped.
    pub struct Held {
        _guard: Mutex,
        _place: Mutex,
        _window: Option<Window>,
    }

    /// Take the place of the app `id`. `None` when that app has it.
    ///
    /// `guard` tells a hold of this app's own apart from that app's. Another
    /// process of this app may already hold the place, and may be about to
    /// close; this one then holds it as well, so it is never left free while
    /// either of them runs.
    pub fn take(guard: &str, id: &str) -> Option<Held> {
        let window = Window::open(&format!("{id}-sic"), &format!("{id}-siw"));
        if window.is_none() {
            log::error!("could not open the window that keeps CC Logins closed");
        }
        // Always in this order, so whoever finds the place held by this app
        // also finds the guard, give or take the instant between the two.
        let place = Mutex::open(&format!("{id}-sim"))?;
        let guard = Mutex::open(guard)?;
        (place.is_new || !guard.is_new).then_some(Held {
            _guard: guard,
            _place: place,
            _window: window,
        })
    }

    /// A named mutex. Only its existence matters, never who owns it.
    struct Mutex {
        handle: HANDLE,
        /// Nobody else had one by this name.
        is_new: bool,
    }

    impl Mutex {
        /// `None` when Windows refuses, such as when its owner runs as
        /// administrator.
        fn open(name: &str) -> Option<Self> {
            let name = wide(name);
            // SAFETY: `name` is NUL-terminated and outlives the call, and null
            // security attributes are allowed. The error is read before
            // anything else can replace it.
            let (handle, error) = unsafe {
                let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
                (handle, GetLastError())
            };
            (!handle.is_null()).then_some(Self {
                handle,
                is_new: error != ERROR_ALREADY_EXISTS,
            })
        }
    }

    impl Drop for Mutex {
        fn drop(&mut self) {
            // SAFETY: the handle came from `CreateMutexW` and is closed only here.
            unsafe { CloseHandle(self.handle) };
        }
    }

    /// A window nobody sees, on a thread of its own that answers for it.
    struct Window {
        /// An `HWND`, as a number because a pointer can't change threads.
        handle: isize,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Window {
        fn open(class: &str, title: &str) -> Option<Self> {
            let (class, title) = (wide(class), wide(title));
            let (opened, wait) = mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("cc-logins-place".into())
                .spawn(move || {
                    let window = create(&class, &title);
                    let _ = opened.send(window as isize);
                    if !window.is_null() {
                        answer_until_closed();
                    }
                })
                .ok()?;
            let handle = wait.recv().ok().filter(|handle| *handle != 0)?;
            Some(Self {
                handle,
                thread: Some(thread),
            })
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            // SAFETY: posting to a window that is gone only fails. Its thread
            // destroys it, which ends that thread's loop.
            let posted = unsafe { PostMessageW(self.handle as HWND, WM_CLOSE, 0, 0) };
            if let (true, Some(thread)) = (posted != 0, self.thread.take()) {
                let _ = thread.join();
            }
        }
    }

    fn create(class: &[u16], title: &[u16]) -> HWND {
        let description = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(answer),
            lpszClassName: class.as_ptr(),
            // SAFETY: a plain C struct in which zero means "none" everywhere.
            ..unsafe { std::mem::zeroed() }
        };
        // SAFETY: both names are NUL-terminated and outlive the calls, and the
        // null handles are all allowed. A class registered before is reused.
        unsafe {
            RegisterClassExW(&description);
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        }
    }

    fn answer_until_closed() {
        // SAFETY: `message` is a plain C struct that `GetMessageW` fills in; it
        // returns 0 on quit and -1 on error, and both end the loop.
        unsafe {
            let mut message = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                DispatchMessageW(&message);
            }
        }
    }

    unsafe extern "system" fn answer(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            // The later copy hands over its arguments, and waits for the reply
            // before it exits. There is nothing to do with them.
            WM_COPYDATA => 1,
            WM_DESTROY => {
                // SAFETY: ends the loop of the thread this runs on.
                unsafe { PostQuitMessage(0) };
                0
            }
            // SAFETY: passes on exactly what Windows handed over.
            _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
        }
    }

    #[cfg(test)]
    mod tests {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            FindWindowW, SendMessageTimeoutW, SMTO_NORMAL,
        };

        use super::*;

        /// Windows' `COPYDATASTRUCT`.
        #[repr(C)]
        struct CopyData {
            kind: usize,
            len: u32,
            data: *const u8,
        }

        fn window_of(id: &str) -> HWND {
            let (class, title) = (wide(&format!("{id}-sic")), wide(&format!("{id}-siw")));
            // SAFETY: both strings are NUL-terminated and outlive the call.
            unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) }
        }

        // Only ever names of the test's own: CC Logins may really be running
        // on the computer the tests run on.
        fn names(test: &str) -> (String, String) {
            let id = format!("code-logins-test-{}-{test}", std::process::id());
            (format!("{id}-guard"), id)
        }

        #[test]
        fn an_app_that_already_runs_keeps_its_place() {
            let (guard, id) = names("occupied");
            let old_app = Mutex::open(&format!("{id}-sim")).unwrap();
            assert!(take(&guard, &id).is_none());
            assert!(window_of(&id).is_null(), "nothing of ours is left behind");
            drop(old_app);
            assert!(take(&guard, &id).is_some());
        }

        #[test]
        fn a_later_copy_finds_all_it_needs_to_exit() {
            let (guard, id) = names("held");
            let held = take(&guard, &id).expect("a free place is taken");

            // What the plugin asks, in its order.
            let theirs = Mutex::open(&format!("{id}-sim")).unwrap();
            assert!(!theirs.is_new);
            let window = window_of(&id);
            assert!(!window.is_null(), "without a window it would keep running");
            let arguments = b"C:\\folder|cc-logins.exe\0";
            let message = CopyData {
                kind: 1542,
                len: arguments.len() as u32,
                data: arguments.as_ptr(),
            };
            // SAFETY: the window is alive, and the message and what it points
            // to outlive the call.
            let answered = unsafe {
                SendMessageTimeoutW(
                    window,
                    WM_COPYDATA,
                    0,
                    std::ptr::from_ref(&message) as LPARAM,
                    SMTO_NORMAL,
                    5_000,
                    std::ptr::null_mut(),
                )
            };
            assert_ne!(answered, 0, "it would wait ten seconds before it exits");

            drop((theirs, held));
            assert!(window_of(&id).is_null());
            assert!(Mutex::open(&format!("{id}-sim")).unwrap().is_new);
        }

        #[test]
        fn the_place_stays_held_when_the_first_of_two_closes() {
            let (guard, id) = names("two");
            let first = take(&guard, &id).unwrap();
            let second = take(&guard, &id).expect("this app's own hold is no obstacle");
            drop(first);
            assert!(!Mutex::open(&format!("{id}-sim")).unwrap().is_new);
            assert!(!window_of(&id).is_null());
            drop(second);
            assert!(window_of(&id).is_null());
        }
    }
}

/// Whether CC Logins is set to start with Windows. It would then open first
/// and keep this app from starting; the entry is the user's to remove.
#[cfg(windows)]
pub fn starts_with_system() -> bool {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let value = wide(NAME);
    // SAFETY: both strings are NUL-terminated and outlive the call; the null
    // out-pointers ask only whether the value exists.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    result == ERROR_SUCCESS
}

#[cfg(not(windows))]
pub fn starts_with_system() -> bool {
    false
}

/// Why the app is closing again before it has shown a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    QuitOldApp,
    CopyFailed,
}

fn notice_text(notice: Notice, portuguese: bool) -> &'static str {
    match (notice, portuguese) {
        (Notice::QuitOldApp, true) => {
            "O CC Logins está aberto. Os dois aplicativos não podem usar os mesmos logins ao mesmo \
             tempo: um desconectaria o outro.\n\n\
             Clique com o botão direito no ícone do CC Logins, perto do relógio, ou no painel dele \
             na borda da tela, e escolha Quit. Depois abra o Code Logins de novo.\n\n\
             Nada foi alterado."
        }
        (Notice::QuitOldApp, false) => {
            "CC Logins is open. The two apps can't use the same logins at the same time: one would \
             sign the other out.\n\n\
             Right-click the CC Logins icon near the clock, or its panel on the screen edge, and \
             choose Quit. Then open Code Logins again.\n\n\
             Nothing was changed."
        }
        (Notice::CopyFailed, true) => {
            "Não foi possível copiar os seus logins do aplicativo antigo. Eles continuam lá, \
             intactos, e nada foi alterado.\n\n\
             Abra o Code Logins de novo para tentar outra vez. O motivo está em:\n"
        }
        (Notice::CopyFailed, false) => {
            "Your logins could not be copied from the old app. They are still there, untouched, \
             and nothing was changed.\n\n\
             Open Code Logins again to retry. The reason is in:\n"
        }
    }
}

/// Show `notice` in a system message box, in Portuguese when Windows is, and
/// wait for it to be closed. There is no window of ours to show it in yet.
#[cfg(windows)]
pub fn show(notice: Notice) {
    use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND,
    };

    const PRIMARY_LANGUAGE: u16 = 0x3ff;
    const PORTUGUESE: u16 = 0x16;
    // SAFETY: takes nothing and only reads a setting.
    let language = unsafe { GetUserDefaultUILanguage() };
    let mut text = notice_text(notice, language & PRIMARY_LANGUAGE == PORTUGUESE).to_string();
    if notice == Notice::CopyFailed {
        text.push_str(&crate::log_path().display().to_string());
    }
    let (text, title) = (wide(&text), wide(crate::APP_NAME));
    // SAFETY: both strings are NUL-terminated and outlive the call, and a null
    // owner is allowed.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONWARNING | MB_SETFOREGROUND,
        );
    }
}

#[cfg(not(windows))]
pub fn show(notice: Notice) {
    eprintln!("{}: {}", crate::APP_NAME, notice_text(notice, false));
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_notice_names_the_app_in_both_languages() {
        for notice in [Notice::QuitOldApp, Notice::CopyFailed] {
            for portuguese in [true, false] {
                assert!(notice_text(notice, portuguese).contains(crate::APP_NAME));
            }
        }
    }
}
