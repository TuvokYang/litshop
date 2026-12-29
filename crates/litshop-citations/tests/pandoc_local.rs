//! An explicit executable path is not a substitute for MXC containment.
use anyhow::Result;
use litshop_citations::{render_with_pandoc, render_with_backend, CitationBackend, CitationRequest, CitationSource};
use litshop_core::UnitManifest;
use std::path::Path;

struct NoRead;
impl CitationSource for NoRead {
    fn load_unit(&self,_:&str)->Result<UnitManifest>{
        panic!("disabled external backend must not read library data")
    }
}
#[test]
fn configured_external_backend_is_never_invoked() -> Result<()> {
    let temp=tempfile::tempdir()?;
    let executable=temp.path().join(if cfg!(windows){"pandoc.exe"}else{"pandoc"});
    let marker=temp.path().join("executed");
    #[cfg(unix)] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(&executable,format!("#!/bin/sh\nprintf executed > '{}'\n",marker.display()))?;
        std::fs::set_permissions(&executable,std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    std::fs::write(&executable,b"configured but unavailable")?;
    let backend=CitationBackend::Pandoc(executable.clone());
    let request=CitationRequest{api_version:1,document_id:"not-read".into(),..Default::default()};
    for error in [
        backend.validate().unwrap_err(),
        render_with_pandoc(&NoRead,&request,&executable).unwrap_err(),
        render_with_backend(&NoRead,&request,&backend).unwrap_err(),
        render_with_pandoc(&NoRead,&request,Path::new("pandoc")).unwrap_err(),
    ]{
        assert!(error.to_string().contains("MXC sandbox containment"));
        assert!(!error.to_string().contains("executed"));
    }
    assert!(!marker.exists());
    assert_eq!(backend.capabilities()["available"],false);
    assert!(CitationBackend::Native.validate().is_ok());
    Ok(())
}
