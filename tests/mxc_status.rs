//! Native CLI status is standalone diagnostics, not a program-run grant.
use std::process::Command;

#[test]
fn mxc_status_does_not_open_a_library_or_execute_path_programs() {
    let td = tempfile::tempdir().unwrap();
    let absent = td.path().join("library-must-not-be-created");
    let fake_path = td.path().join("path");
    std::fs::create_dir(&fake_path).unwrap();
    let sentinel = td.path().join("executed");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let fake = fake_path.join("bwrap");
        std::fs::write(&fake, "#!/bin/sh\n: > \"$LIT_MXC_TEST_SENTINEL\"\nexit 0\n").unwrap();
        std::fs::set_permissions(fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_litshop"))
        .arg("--library")
        .arg(&absent)
        .arg("mxc-status")
        .env("PATH", &fake_path)
        .env("LIT_MXC_TEST_SENTINEL", &sentinel)
        .output()
        .expect("native litshop mxc-status");
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(!absent.exists(), "diagnostic opened the library");
    assert!(!sentinel.exists(), "diagnostic executed PATH program");
    let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(status["program_available"], false);
    assert_eq!(status["network_available"], false);
    assert_eq!(status["native_containment_verified"], false);
    assert_eq!(status["separate_network_approval_required"], true);
    assert_eq!(status["host"]["build"]["sdk"], "1.3.0");
    assert_eq!(status["host"]["build"]["contract"], "1.0.0");
    #[cfg(windows)]
    assert_eq!(status["host"]["build"]["block"], "windows_psec_security_hold");
    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    assert_eq!(status["host"]["build"]["block"], "not_packaged");
}
