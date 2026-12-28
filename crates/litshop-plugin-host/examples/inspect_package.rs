//! Read-only package review for native callers; no installation or execution.
fn main() -> anyhow::Result<()> {
    for path in std::env::args_os().skip(1) {
        let report = litshop_plugin_host::inspect_package(std::path::Path::new(&path))?;
        println!("{}", serde_json::to_string_pretty(&report)?);
    }
    Ok(())
}
