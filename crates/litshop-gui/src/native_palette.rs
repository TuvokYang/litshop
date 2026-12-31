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
        0xffffff => 0x242629, // surface
        0xf5f5f5 => 0x1c1e21, // workbench
        0xf0f0f0 => 0x202225, // navigation
        0xd9d9d9 => 0x46494e, // border
        0x303038 | 0x202124 | 0x27272a => 0xf0f1f2, // ink
        0x707070 | 0x777777 | 0x475569 => 0xb6bbc3, // muted ink
        0x327bd0 | 0x3176c9 => 0x97bdef, // focus/status
        0xe8f0fa | 0xe3ecfc | 0xe4edfa | 0xe9f0fc | 0xddeef8 => 0x324358,
        0xd8d8d8 => 0x464b52, // selection
        0xe5e5e5 | 0xefefef | 0xf1f1f1 => 0x383c41, // hover
        0xb03a3a | 0xb42318 | 0xb83f36 => 0xff9d95, // failure text
        0x905a14 | 0xb45309 => 0xf0c987, // warning text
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
