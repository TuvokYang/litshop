//! Experimental one-shot worker process. No agent or main workspace entry.
#[cfg(windows)]
fn main() {
    // Generic errors only: never emit partially captured labels or secrets.
    if litshop_windows_uia_broker_prototype::run_worker().is_err() {
        eprintln!("selected-window static label capture refused");
        std::process::exit(1);
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows-only experimental helper");
    std::process::exit(1);
}
