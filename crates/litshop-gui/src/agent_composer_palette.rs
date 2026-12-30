//! Neutral layered composer colors, independent of provider or permission state.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) struct ComposerPalette{
    pub frame:u32,pub input:u32,pub border:u32,pub ink:u32,pub muted:u32,
    pub hover:u32,pub active:u32,pub focus:u32,pub drop:u32,
    pub track:u32,pub unknown:u32,pub warning:u32,
}
impl ComposerPalette{
    pub const fn for_dark(dark:bool)->Self{
        if dark{
            Self{frame:0x2B2D31,input:0x212327,border:0x41454B,ink:0xE6E6E8,muted:0xA5AAB3,
                hover:0x3B3F45,active:0x474B52,focus:0x82AFE6,drop:0x303A48,
                track:0x535963,unknown:0x89909B,warning:0xE6A15B}
        }else{
            Self{frame:0xF1F2F4,input:0xFAFAFB,border:0xD9D9D9,ink:0x303038,muted:0x707070,
                hover:0xE2E6EA,active:0xD7DCE2,focus:0x327BD0,drop:0xE8F0FA,
                track:0xD5D9E0,unknown:0xA3A3A3,warning:0xB45309}
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn brightness(rgb:u32)->f32{
        let channel=|shift|((rgb>>shift)&255u32) as f32/255.;
        0.2126*channel(16)+0.7152*channel(8)+0.0722*channel(0)
    }
    #[test]
    fn semantic_layers_and_hover_contrast_in_both_themes(){
        for dark in [false,true]{
            let p=ComposerPalette::for_dark(dark);
            assert_ne!(p.frame,p.input);assert_ne!(p.frame,p.hover);assert_ne!(p.hover,p.active);
            assert!((brightness(p.ink)-brightness(p.frame)).abs()>0.55);
            if dark {assert!(brightness(p.input)<brightness(p.frame));assert!(brightness(p.hover)>brightness(p.frame));}
            else {assert!(brightness(p.input)>brightness(p.frame));assert!(brightness(p.hover)<brightness(p.frame));}
        }
    }
}
