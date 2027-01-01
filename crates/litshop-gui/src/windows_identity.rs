//! Process-level shell identity is separate from GPUI's per-window app_id.
#[link(name = "shell32")]
unsafe extern "system" {
    fn SetCurrentProcessExplicitAppUserModelID(app_id: *const u16) -> i32;
}

pub(crate) fn establish() -> Result<(), i32> {
    let id: Vec<u16> = "org.litshop.desktop".encode_utf16().chain(Some(0)).collect();
    // SAFETY: valid, NUL-terminated UTF-16 string for the duration of the call.
    let hr = unsafe { SetCurrentProcessExplicitAppUserModelID(id.as_ptr()) };
    if hr >= 0 { Ok(()) } else { Err(hr) }
}
