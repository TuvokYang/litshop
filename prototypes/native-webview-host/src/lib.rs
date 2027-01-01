//! Isolated source POC. No default application integration, no HTTP listener.
//! The read facade is an owner-side seam, not an observation or permission.
pub mod protocol;
#[cfg(all(windows, feature = "windows-host"))]
pub mod windows_host;
