//! Harmless separate native fixture. No global focus/input calls. The owner
//! manually focuses this window for the isolated Windows acceptance harness.
#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use windows::{
        core::{w, PCWSTR},
        Win32::{
            Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
            Graphics::Gdi::{GetSysColorBrush, COLOR_WINDOW},
            System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::*,
        },
    };
    unsafe extern "system" fn procedure(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_DESTROY {
            unsafe {
                PostQuitMessage(0);
            }
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    anyhow::ensure!(
        args.is_empty() || args == ["--deny-edit"],
        "use no arguments or --deny-edit"
    );
    let edit = !args.is_empty();
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(PCWSTR::null())?.0);
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszClassName: w!("LitshopOwnedCuaFixture"),
            ..Default::default()
        };
        anyhow::ensure!(
            RegisterClassW(&class) != 0,
            "owned fixture registration failed"
        );
        let title = if edit {
            w!("Litshop CUA denied fixture")
        } else {
            w!("Litshop CUA owned fixture")
        };
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            title,
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            560,
            260,
            None,
            None,
            Some(instance),
            None,
        )?;
        let _label = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Owned evidence label"),
            WS_CHILD | WS_VISIBLE,
            24,
            28,
            450,
            36,
            Some(window),
            None,
            Some(instance),
            None,
        )?;
        let _other = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Measured fixture 3.14"),
            WS_CHILD | WS_VISIBLE,
            24,
            78,
            450,
            36,
            Some(window),
            None,
            Some(instance),
            None,
        )?;
        if edit {
            let _denied = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!("dummy fixture only"),
                WS_CHILD | WS_VISIBLE | WS_BORDER | WINDOW_STYLE(ES_PASSWORD as u32),
                24,
                126,
                450,
                30,
                Some(window),
                None,
                Some(instance),
                None,
            )?;
        }
        let mut msg = MSG::default();
        loop {
            let result = GetMessageW(&mut msg, None, 0, 0).0;
            anyhow::ensure!(result >= 0, "fixture message loop failed");
            if result == 0 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows native fixture only");
    std::process::exit(1);
}
