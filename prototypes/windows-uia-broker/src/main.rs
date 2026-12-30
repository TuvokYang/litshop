//! Experimental one-shot worker process. No agent or main workspace entry.
#[cfg(windows)]
fn main() {
    // Generic errors only: never emit partially captured labels or secrets.
    use litshop_windows_uia_broker_prototype::{
        run_worker, SensitiveSurfaceDenied, SENSITIVE_SURFACE_EXIT,
    };
    if let Err(error) = run_worker() {
        // No raw provider diagnostic or captured data. Distinguish a fixed
        // sensitive-control refusal for the owned negative acceptance fixture.
        let code = if error.downcast_ref::<SensitiveSurfaceDenied>().is_some() {
            SENSITIVE_SURFACE_EXIT
        } else {
            1
        };
        eprintln!("selected-window static label capture refused");
        std::process::exit(code);
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows-only experimental helper");
    std::process::exit(1);
}
