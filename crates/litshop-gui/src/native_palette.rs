//! Neutral desktop chrome. Only colors used by UI controls belong here;
//! PDF pixels, imported artwork, and user annotation colors are never palette inputs.
pub const PAPER: u32 = 0xffffff;
pub const fn pdf_surround(dark: bool) -> u32 {
    if dark { 0x141619 } else { 0xd6d8db }
}
/// Existing light-theme tokens are the wire-free keys for native UI colors.
/// Unrecognised colors are not inverted or interpolated. In particular, do not
/// apply this function to assets, canvases containing document data, or pixels.
pub const fn chrome(key: u32, dark: bool) -> u32 {
    if !dark { return key; }
    match key {
        // Shared semantic keys: exact confirmed WebView dark variables in
        // ui/webview/static/gallery.css. Keep local native-only variants
        // separate; neither this mapping nor its tests touch PDF pixels,
        // annotation colors or the existing native glass surfaces.
        0xffffff => 0x27282c, // surface
        0xf5f5f5 => 0x202125, // workbench
        0xf0f0f0 => 0x212227, // navigation
        0xd9d9d9 => 0x42444b, // border
        0x303038 => 0xe7e7ed, // ink
        0x707070 => 0xb2b3bc, // muted ink
        0x327bd0 => 0x77b6ff, // focus/status
        0xe8f0fa => 0x303f55, // accent hover
        0xd8d8d8 => 0x3b424c, // selection
        0xe5e5e5 => 0x393b42, // hover
        0xb03a3a => 0xf18b8b, // failure text
        0x905a14 => 0xeac482, // warning text
        // Native-specific legacy chrome aliases are unchanged.
        0x202124 | 0x27272a => 0xf0f1f2,
        0x777777 | 0x475569 => 0xb6bbc3,
        0x3176c9 => 0x97bdef,
        0xe3ecfc | 0xe4edfa | 0xe9f0fc | 0xddeef8 => 0x324358,
        0xefefef | 0xf1f1f1 => 0x383c41,
        0xb42318 | 0xb83f36 => 0xff9d95,
        0xb45309 => 0xf0c987,
        0xfff6d9 | 0xfff7e3 | 0xfff0d9 | 0xfff5e7 | 0xfffdf8 => 0x423827,
        0x177245 | 0x47805a => 0x8ad1aa, // success text
        // Subtle surfaces in older native panes use local light chrome variants.
        0xf7f7f7 | 0xf7f7f8 | 0xf8f9fa | 0xf6f7f9 | 0xf5f6f7 |
        0xf5f5f6 | 0xf4f5f7 | 0xf4f5f6 | 0xf2f3f5 | 0xf2f6f8 | 0xf5fafe => 0x282a2e,
        0xe9e9e9 | 0xe9edf3 | 0xe9edf1 | 0xeeeeef | 0xeeeef0 | 0xeaeaea |
        0xe7e8eb | 0xe6e7e9 | 0xebecee => 0x303338,
        0xf0f1f2 | 0xeff4fa | 0xedf0f5 | 0xedf0f4 | 0xeaf0f8 => 0x31363b,
        0xe8e8e8 | 0xe6e6e6 | 0xe5e7eb | 0xe4e4e7 | 0xe3e3e3 | 0xe2e6ea => 0x393d43,
        0xb6b6b6 | 0x999999 => 0x9398a0,
        0xbbbbbb | 0xdfdfdf => 0x51555c,
        0x242424 => 0xdae0e6, // primary button, paired with surface ink
        0x444444 => 0xc7ced5,
        _ => key,
    }
}
/// Exact existing workbench chrome, not a global remapping of legacy
/// colors also used by native-only controls. Light values are unchanged.
/// The canonical WebView's dark header and selected destination use its
/// sidebar/selected semantic tokens, while selected glyphs must remain ink.
pub const fn workbench_header(dark:bool)->u32{
    if dark{chrome(0xf0f0f0,true)}else{0xe9e9e9}
}
pub const fn workbench_nav_active(dark:bool)->u32{
    if dark{chrome(0xd8d8d8,true)}else{0xe3e3e3}
}
/// Return a chrome *key* for the existing SVG/text color mapping. Preserve
/// already-approved light selected ink; dark selected ink uses the same
/// semantic key as ordinary readable text, never near-black literal ink.
pub const fn workbench_nav_ink_key(selected:bool,dark:bool)->u32{
    if selected{if dark{0x303038}else{0x202020}}else{0x707070}
}
pub const fn workbench_nav_hover(selected:bool,dark:bool)->u32{
    if selected&&dark{workbench_nav_active(true)}else{chrome(0xe9e9e9,dark)}
}

#[cfg(test)]
mod tests {
    use super::*;
    fn luminance(rgb: u32) -> f64 {
        let channel = |shift: u32| {
            let v = ((rgb >> shift) & 255) as f64 / 255.;
            if v <= 0.04045 { v/12.92 } else { ((v + 0.055)/1.055).powf(2.4) }
        };
        0.2126*channel(16) + 0.7152*channel(8) + 0.0722*channel(0)
    }
    fn css_rgb(block:&str,name:&str)->u32{
        let key=format!("--{name}:#");
        let raw=block.split_once(&key).expect("canonical WebView color token").1
            .split([';','}']).next().unwrap();
        let n=u32::from_str_radix(raw,16).unwrap();
        match raw.len(){
            3=>((n>>8)&15)*0x110000+((n>>4)&15)*0x001100+(n&15)*0x000011,
            6=>n,
            _=>panic!("unexpected WebView token format"),
        }
    }
    #[test]
    fn shared_native_chrome_tokens_match_exact_webview_light_and_dark(){
        use crate::design_system as ds;
        let css=include_str!("../../../ui/webview/static/gallery.css");
        let light=css.split_once(":root{").unwrap().1.split_once('}').unwrap().0;
        let dark=css.split_once(":root[data-theme=dark]{").unwrap().1.split_once('}').unwrap().0;
        for (name,key) in [
            ("app",ds::APP_BG),("surface",ds::SURFACE),("sidebar",ds::SIDEBAR),
            ("line",ds::LINE),("ink",ds::INK),("muted",ds::MUTED),
            ("accent",ds::ACCENT),("accent-hover",ds::ACCENT_HOVER),
            ("selected",ds::SELECTED),("danger",ds::DANGER),("warn",ds::WARN),("hover",ds::HOVER),
        ]{
            assert_eq!(chrome(key,false),css_rgb(light,name),"light {name}");
            assert_eq!(chrome(key,true),css_rgb(dark,name),"dark {name}");
        }
    }
    #[test]
    fn native_takeover_header_and_selected_nav_match_canonical_dark_tokens(){
        let browser=include_str!("../../../ui/webview/static/browser.css");
        let gallery=include_str!("../../../ui/webview/static/gallery.css");
        let dark=gallery.split_once(":root[data-theme=dark]{").unwrap().1.split_once('}').unwrap().0;
        // Canonical approved light geometry/colors stay exactly as before.
        assert!(browser.contains(".browser-header{height:34px;flex:none;background:#E9E9E9"));
        assert!(browser.contains(".browser-nav .browser-nav-item.active{background:#E3E3E3}"));
        assert_eq!(workbench_header(false),0xe9e9e9);
        assert_eq!(workbench_nav_active(false),0xe3e3e3);
        assert_eq!(workbench_nav_ink_key(true,false),0x202020);
        assert_eq!(workbench_nav_hover(true,false),0xe9e9e9);
        assert!(browser.contains(":root[data-theme=dark] .browser-header,:root[data-theme=dark] .browser-shell[data-mode=research] .browser-sidebar{background:var(--sidebar)"));
        assert!(browser.contains(":root[data-theme=dark] .browser-nav .browser-nav-item.active,:root[data-theme=dark] .browser-project-row.selected,:root[data-theme=dark] .browser-tree-row.selected{background:var(--selected)}"));
        assert_eq!(workbench_header(true),css_rgb(dark,"sidebar"));
        assert_eq!(workbench_nav_active(true),css_rgb(dark,"selected"));
        assert_eq!(workbench_nav_hover(true,true),css_rgb(dark,"selected"));
        let old_ink=luminance(chrome(0x202020,true));
        let new_ink=luminance(chrome(workbench_nav_ink_key(true,true),true));
        let active=luminance(workbench_nav_active(true));
        assert_eq!(chrome(workbench_nav_ink_key(true,true),true),css_rgb(dark,"ink"));
        assert!((old_ink.max(active)+0.05)/(old_ink.min(active)+0.05)<2.0);
        assert!((new_ink.max(active)+0.05)/(new_ink.min(active)+0.05)>=4.5);
        // No new colors are assigned to native document pixels or old
        // unrelated controls; existing palette alias remains intact.
        assert_eq!(chrome(0xe9e9e9,true),0x303338);
        assert_eq!(PAPER,0xffffff);
    }
    #[test]
    fn shell_and_statuses_remain_readable() {
        for dark in [false,true] {
            let bg = luminance(chrome(0xffffff,dark));
            for token in [0x303038,0x707070,0xb03a3a,0x905a14,0x177245] {
                let ink = luminance(chrome(token,dark));
                assert!((ink.max(bg)+0.05)/(ink.min(bg)+0.05) >= 4.5, "{token:x}");
            }
            assert_ne!(chrome(0xe5e5e5,dark),chrome(0xffffff,dark));
        }
    }
    #[test]
    fn document_paper_is_constant_but_surround_deepens() {
        assert_eq!(PAPER,0xffffff);
        assert!(luminance(pdf_surround(false)) < luminance(PAPER));
        assert!(luminance(pdf_surround(true)) < luminance(chrome(0xffffff,true)));
        assert!(luminance(pdf_surround(true)) < luminance(pdf_surround(false)));
    }
}
