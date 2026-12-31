//! Native diagnostic entry for the dedicated MXC component. Not an arbitrary
//! command runner or a network service. Workload invocation requires the
//! opaque native owner-reviewed RunReview/ApprovedRun API from the library,
//! which remains admission-held in this checkpoint.
#[cfg(feature = "runtime")]
fn main() -> std::process::ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args
        .first()
        .is_some_and(|s| matches!(s.as_str(), "--internal-litshop-mxc-probe-v1"
            | "--internal-litshop-mxc-ipc-v1"
            | "--internal-litshop-mxc-teardown-v1"))
    {
        return match litshop_mxc::selftest_child(&args) {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e:#}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if args.as_slice() != ["--probe"] {
        eprintln!("Usage: litshop-mxc --probe");
        return std::process::ExitCode::FAILURE;
    }
    let (report, runtime) = litshop_mxc::capability_probe();
    println!(
        "{}",
        serde_json::to_string_pretty(&report).expect("probe report")
    );
    if runtime.is_some() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::from(2)
    }
}
#[cfg(not(feature = "runtime"))]
fn main() -> std::process::ExitCode {
    if std::env::args().skip(1).ne(["--probe".to_owned()]) {
        eprintln!("Usage: litshop-mxc --probe");
        return std::process::ExitCode::FAILURE;
    }
    let (report, _) = litshop_mxc::capability_probe();
    println!(
        "{}",
        serde_json::to_string_pretty(&report).expect("probe report")
    );
    std::process::ExitCode::from(2)
}
