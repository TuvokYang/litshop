//! Standalone physical Windows diagnostic; no web, ACP launch or user library.
//! This is an example executable, not a production launch capability.
#[cfg(windows)]
fn run() -> anyhow::Result<()> {
    use anyhow::{bail, ensure, Context};
    use litshop_plugins::managed_workspace_windows::{ManagedDiagnosticPreview, run_owned_diagnostic_child};
    use std::{io::{self, Write}, path::Path};
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|v| v == "--owned-child-probe") {
        ensure!(args.len() == 5, "invalid diagnostic child request");
        return run_owned_diagnostic_child(Path::new(&args[1]),
            args[2].to_str().context("invalid diagnostic ID")?,
            args[3].to_str().context("invalid diagnostic profile ID")?,
            args[4].to_str().context("invalid diagnostic mode")?);
    }
    if args.len() != 2 || args[0] != "--parent" {
        bail!("Usage: windows_managed_workspace_diagnostic.exe --parent <existing local NTFS directory>");
    }
    let preview = ManagedDiagnosticPreview::new(Path::new(&args[1]))?;
    println!("Windows managed workspace diagnostic (no network; no ACP agent launch).");
    println!("Proposed NEW synthetic fixture: {}", preview.proposed_path().display());
    println!("This creates only that dedicated private directory and retains it, even on failure.");
    println!("Do NOT select a real literature library or synchronized storage.");
    println!("This test does not enable managed workspace launches.");
    print!("Type YES to create this exact directory and run tests: ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if answer.trim_end_matches(['\r', '\n']) != "YES" {
        println!("Declined; no diagnostic files created.");
        return Ok(());
    }
    let report = preview.run_with_progress(true, |check| println!("PASS {check}"))?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
#[cfg(windows)]
fn main() {
    if let Err(error) = run() {
        eprintln!("Diagnostic stopped: {error:#}. No automatic cleanup or launch enablement.");
        std::process::exit(1);
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("This diagnostic requires physical Windows NTFS; no files created.");
    std::process::exit(2);
}
