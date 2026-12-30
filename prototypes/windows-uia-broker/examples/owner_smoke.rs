//! Explicit manual native acceptance harness for the separately launched
//! controlled fixture; never enumerate, focus or read arbitrary windows.
#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use litshop_windows_uia_broker_prototype::{
        InstalledWorker, OwnerPicker, SensitiveSurfaceDenied,
    };
    use std::{
        io::{self, Write},
        path::PathBuf,
        sync::atomic::AtomicBool,
        time::Duration,
    };
    fn read(prompt: &str) -> anyhow::Result<String> {
        print!("{prompt}");
        io::stdout().flush()?;
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        Ok(line.trim().into())
    }
    let mut args = std::env::args_os().skip(1);
    let path = PathBuf::from(
        args.next()
            .ok_or_else(|| anyhow::anyhow!("trusted owned worker path required"))?,
    );
    let sha = args
        .next()
        .and_then(|v| v.into_string().ok())
        .ok_or_else(|| anyhow::anyhow!("trusted worker digest required"))?;
    let mode = args
        .next()
        .and_then(|v| v.into_string().ok())
        .unwrap_or_default();
    anyhow::ensure!(
        args.next().is_none() && matches!(mode.as_str(), "allow-static" | "deny-edit"),
        "expected allow-static or deny-edit"
    );
    let worker = InstalledWorker::pin_reviewed(&path, &sha)?;
    let picker = OwnerPicker::default();
    anyhow::ensure!(
        read("Type SELECT to arm owner picker for the controlled fixture: ")? == "SELECT",
        "owner denied"
    );
    let selection = picker.arm()?;
    println!("Manually focus the separate controlled fixture within 5 seconds. No automatic focus changes.");
    std::thread::sleep(Duration::from_secs(5));
    let reviewed = selection.select_foreground()?;
    let expected = if mode == "allow-static" {
        "Litshop CUA owned fixture"
    } else {
        "Litshop CUA denied fixture"
    };
    anyhow::ensure!(
        reviewed.title() == expected && reviewed.class() == "LitshopOwnedCuaFixture",
        "not the explicitly selected controlled fixture"
    );
    println!("Reviewed fixture: {}", reviewed.title());
    anyhow::ensure!(
        read("Type CAPTURE to approve this exact foreground selection: ")? == "CAPTURE",
        "owner denied"
    );
    println!("Return focus manually to the same fixture in 5 seconds.");
    std::thread::sleep(Duration::from_secs(5));
    let result = reviewed.collect(true, &worker, &AtomicBool::new(false));
    if mode == "deny-edit" {
        let error = result
            .err()
            .ok_or_else(|| anyhow::anyhow!("password/edit fixture was not refused"))?;
        anyhow::ensure!(
            error.downcast_ref::<SensitiveSurfaceDenied>().is_some(),
            "negative fixture did not prove sensitive-control refusal"
        );
        println!("PASS controlled password/edit fixture specifically refused (positive fixture test required separately)");
        return Ok(());
    }
    let review = result?;
    println!("Owner immutable label review:");
    for label in review.labels()? {
        println!("{label}");
    }
    println!("Exact SHA-256: {}", review.sha256());
    let exact = read("Type the exact review SHA-256 to approve disclosure of these labels: ")?;
    let approved = review.approve_exact(&exact)?;
    let labels = approved.reviewed_text()?;
    anyhow::ensure!(
        labels.iter().any(|s| s == "Owned evidence label")
            && labels.iter().any(|s| s == "Measured fixture 3.14"),
        "expected static labels absent"
    );
    picker.revoke();
    anyhow::ensure!(
        approved.reviewed_text().is_err(),
        "revoked result remained accessible"
    );
    println!("PASS exact owned static fixture and generation revocation");
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows native owner smoke only");
    std::process::exit(1);
}
