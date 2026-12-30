use litshop_rpc::{serve, ReadScope};
use std::{ffi::OsStr, io, path::PathBuf};
fn run() -> anyhow::Result<()> {
    let mut library = None;
    let mut research = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .ok_or_else(|| anyhow::anyhow!("Missing startup path"))?;
        let field = match flag.as_os_str() {
            v if v == OsStr::new("--library") => &mut library,
            v if v == OsStr::new("--research-base") => &mut research,
            _ => anyhow::bail!("Unknown startup argument"),
        };
        anyhow::ensure!(field.is_none(), "Duplicate startup path");
        *field = Some(PathBuf::from(value));
    }
    let library = library.ok_or_else(|| anyhow::anyhow!("Explicit --library is required"))?;
    let scope = ReadScope::open(&library, research.as_deref())?;
    serve(scope, io::stdin().lock(), io::stdout().lock())
}
fn main() {
    if run().is_err() {
        // Never emit library paths, raw backend errors or credentials on
        // stdout/stderr. Stdout is the RPC wire only.
        eprintln!("litshopd: startup scope or RPC transport unavailable");
        std::process::exit(1);
    }
}
