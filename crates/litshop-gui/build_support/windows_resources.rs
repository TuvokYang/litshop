//! Generate an ordinary .res consumed by link.exe (or converted by GNU windres).
//! No host SDK lookup, resource compiler, image conversion or network at build time.
use std::convert::TryInto;

fn dword(out: &mut Vec<u8>, value: u32) { out.extend(value.to_le_bytes()); }
fn word(out: &mut Vec<u8>, value: u16) { out.extend(value.to_le_bytes()); }
fn align(out: &mut Vec<u8>) { out.resize(out.len().next_multiple_of(4), 0); }
fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect()
}
fn entry(out: &mut Vec<u8>, ty: u16, id: u16, data: &[u8]) {
    dword(out, data.len().try_into().expect("resource length")); dword(out, 32);
    for key in [ty, id] { word(out, 0xffff); word(out, key); }
    dword(out, 0); word(out, if ty == 0 { 0 } else { 0x1030 }); word(out, 0);
    dword(out, 0); dword(out, 0); out.extend(data); align(out);
}
fn block(name: &str, text: bool, value: &[u8], children: Vec<Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    word(&mut out, 0);
    word(&mut out, (value.len() / if text { 2 } else { 1 }).try_into().expect("version value"));
    word(&mut out, u16::from(text)); out.extend(wide(name)); align(&mut out);
    out.extend(value);
    for child in children { align(&mut out); out.extend(child); }
    let len: u16 = out.len().try_into().expect("version block");
    out[..2].copy_from_slice(&len.to_le_bytes()); out
}
fn version_info(version: &str) -> Vec<u8> {
    let core = version.split(['-', '+']).next().unwrap();
    let mut numbers = core.split('.').map(|n| n.parse::<u16>().expect("Windows version component"));
    let major = numbers.next().unwrap(); let minor = numbers.next().unwrap(); let patch = numbers.next().unwrap();
    let ms = (u32::from(major) << 16) | u32::from(minor);
    let ls = u32::from(patch) << 16;
    let flags = if version.contains('-') { 2 } else { 0 };
    let fixed: Vec<u8> = [0xfeef04bd, 0x10000, ms, ls, ms, ls, 0x3f, flags, 0x40004, 1, 0, 0, 0]
        .into_iter().flat_map(u32::to_le_bytes).collect();
    let strings = [
        ("FileDescription", "litshop"), ("ProductName", "litshop"),
        ("InternalName", "litshop-gui"), ("OriginalFilename", "litshop-gui.exe"),
        ("FileVersion", version), ("ProductVersion", version),
    ].iter().map(|(k,v)| block(k, true, &wide(v), vec![])).collect();
    block("VS_VERSION_INFO", false, &fixed, vec![
        block("StringFileInfo", true, &[], vec![block("040904B0", true, &[], strings)]),
        block("VarFileInfo", true, &[], vec![block("Translation", false, &[9,4,0xb0,4], vec![])]),
    ])
}
pub fn build(version: &str, include_manifest: bool) -> Vec<u8> {
    let ico = include_bytes!("../src/design/windows-app.ico");
    assert_eq!(&ico[..4], &[0,0,1,0]);
    let count = u16::from_le_bytes(ico[4..6].try_into().unwrap());
    let mut out = Vec::new();
    entry(&mut out, 0, 0, &[]); // required null resource
    let mut group = ico[..6].to_vec();
    for (i, e) in ico[6..6+16*usize::from(count)].chunks_exact(16).enumerate() {
        let id = u16::try_from(i + 1).unwrap();
        let len = u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize;
        entry(&mut out, 3, id, &ico[offset..offset+len]); // RT_ICON
        group.extend(&e[..12]); word(&mut group, id);
    }
    entry(&mut out, 14, 1, &group); // GPUI's Win32 load_icon() requests group 1
    entry(&mut out, 16, 1, &version_info(version)); // RT_VERSION
    if include_manifest { entry(&mut out, 24, 1, include_bytes!("../src/design/windows-app.manifest")); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resource_directory_and_versions() {
        for gnu in [false,true] {
            let bytes = build("1.2.3-alpha.33", gnu);
            let mut entries = Vec::new(); let mut at = 0;
            while at < bytes.len() {
                let d = &bytes[at..];
                let n = u32::from_le_bytes(d[..4].try_into().unwrap()) as usize;
                assert_eq!(&d[4..8], &32u32.to_le_bytes());
                let ty = u16::from_le_bytes(d[10..12].try_into().unwrap());
                let id = u16::from_le_bytes(d[14..16].try_into().unwrap());
                entries.push((ty,id));
                if ty == 16 {
                    let info = &d[32..32+n];
                    assert_eq!(usize::from(u16::from_le_bytes(info[..2].try_into().unwrap())), n);
                    for s in ["litshop", "litshop-gui.exe", "1.2.3-alpha.33"] {
                        assert!(info.windows(wide(s).len()).any(|w| w == wide(s)));
                    }
                }
                at += 32 + n.next_multiple_of(4);
            }
            assert_eq!(at, bytes.len());
            assert_eq!(entries.iter().filter(|(t,_)| *t==3).count(), 8);
            assert!(entries.contains(&(14,1)) && entries.contains(&(16,1)));
            assert_eq!(entries.contains(&(24,1)), gnu);
        }
    }
}
