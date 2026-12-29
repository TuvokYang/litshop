//! Explicit, offline publication of unpacked browser extension files from
//! the same compiled source as the documented distribution ZIP. No browser
//! process, policy changes, installation, network or credentials.
use anyhow::{ensure, Context, Result};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

macro_rules! asset {
    ($path:literal) => {
        ($path, include_bytes!(concat!("../../../integrations/browser/", $path)) as &'static [u8])
    };
}
const COMMON: &[(&str, &[u8])] = &[
    asset!("popup.html"),
    asset!("popup.js"),
    asset!("_locales/en/messages.json"),
    asset!("_locales/zh_CN/messages.json"),
    asset!("icons/lit-16.png"),
    asset!("icons/lit-32.png"),
    asset!("icons/lit-48.png"),
    asset!("icons/lit-128.png"),
    asset!("icons/lit-unit.svg"),
];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ExtensionBrowser {
    Chromium,
    Firefox,
}
impl ExtensionBrowser {
    fn slug(self) -> &'static str {
        match self {
            Self::Chromium => "chromium",
            Self::Firefox => "firefox",
        }
    }
    fn manifest(self) -> &'static [u8] {
        match self {
            Self::Chromium => include_bytes!("../../../integrations/browser/manifest.json"),
            Self::Firefox => include_bytes!("../../../integrations/browser/manifest-firefox.json"),
        }
    }
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
/// Export to a *new* versioned subdirectory under the owner's already
/// selected existing parent. Never truncate, replace or delete an existing
/// file/directory. Publish manifest last: a failed partial export is not an
/// installable extension, and is retained for explicit owner cleanup.
pub fn export_unpacked(parent: &Path, browser: ExtensionBrowser) -> Result<PathBuf> {
    ensure!(parent.is_absolute(), "Extension export needs an absolute folder");
    let parent = parent.canonicalize().context("Extension export folder unavailable")?;
    ensure!(parent.is_dir(), "Extension export needs an existing folder");
    let manifest = browser.manifest();
    let v: serde_json::Value = serde_json::from_slice(manifest)?;
    let version = v["version"].as_str().filter(|s| {
        !s.is_empty() && s.len() <= 31 && s.split('.').count() <= 4
            && s.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    }).context("Invalid embedded browser extension version")?;
    let dest = parent.join(format!("litshop-connector-{}-{version}", browser.slug()));
    fs::create_dir(&dest).context("Cannot create new extension folder; choose another destination if it already exists")?;
    (|| {
        for dir in ["_locales", "_locales/en", "_locales/zh_CN", "icons"] {
            fs::create_dir(dest.join(dir))?;
        }
        for (path, bytes) in COMMON {
            write_new(&dest.join(path), bytes)?;
        }
        write_new(&dest.join("manifest.json"), manifest)?;
        Ok::<_, anyhow::Error>(())
    })().context("Extension export incomplete; any new partial folder was retained and no existing files were overwritten")?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    fn inventory(root: &Path) -> BTreeMap<PathBuf,Vec<u8>> {
        fn walk(root:&Path,p:&Path,out:&mut BTreeMap<PathBuf,Vec<u8>>) {
            for entry in fs::read_dir(p).unwrap() {
                let entry=entry.unwrap();let path=entry.path();
                if entry.file_type().unwrap().is_dir(){walk(root,&path,out)}
                else{out.insert(path.strip_prefix(root).unwrap().to_owned(),fs::read(&path).unwrap());}
            }
        }
        let mut out=BTreeMap::new();walk(root,root,&mut out);out
    }
    #[test]
    fn embedded_browser_packages_are_exact_non_clobber_and_local_only() -> Result<()> {
        let parent=tempfile::tempdir()?;
        for browser in [ExtensionBrowser::Chromium,ExtensionBrowser::Firefox] {
            let out=export_unpacked(parent.path(),browser)?;
            let mut intended=COMMON.iter().map(|(p,v)|(PathBuf::from(p),v.to_vec())).collect::<BTreeMap<_,_>>();
            intended.insert(PathBuf::from("manifest.json"),browser.manifest().to_vec());
            assert_eq!(inventory(&out),intended);
            let manifest:serde_json::Value=serde_json::from_slice(browser.manifest())?;
            assert_eq!(manifest["manifest_version"],3);
            assert_eq!(manifest["permissions"],serde_json::json!(["activeTab","scripting","storage"]));
            assert_eq!(manifest["host_permissions"],serde_json::json!(["http://127.0.0.1/*"]));
            assert!(manifest.get("content_scripts").is_none());
            assert_eq!(manifest.get("browser_specific_settings").is_some(),browser==ExtensionBrowser::Firefox);
            fs::write(out.join("owner-marker.txt"),b"do not overwrite")?;
            let before=inventory(&out);
            assert!(export_unpacked(parent.path(),browser).is_err());
            assert_eq!(inventory(&out),before);
            assert!(export_unpacked(Path::new("relative"),browser).is_err());
        }
        let dir=tempfile::tempdir()?;
        let file=dir.path().join("file");
        fs::write(&file,b"owner data")?;
        assert!(export_unpacked(&file,ExtensionBrowser::Chromium).is_err());
        assert_eq!(fs::read(file)?,b"owner data");
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn existing_destination_symlink_is_not_followed() -> Result<()> {
        let parent=tempfile::tempdir()?;
        let target=tempfile::tempdir()?;
        let version:serde_json::Value=serde_json::from_slice(ExtensionBrowser::Chromium.manifest())?;
        let dest=parent.path().join(format!("litshop-connector-chromium-{}",version["version"].as_str().unwrap()));
        std::os::unix::fs::symlink(target.path(),&dest)?;
        assert!(export_unpacked(parent.path(),ExtensionBrowser::Chromium).is_err());
        assert!(fs::read_dir(target.path())?.next().is_none());
        assert!(dest.symlink_metadata()?.file_type().is_symlink());
        Ok(())
    }
}
