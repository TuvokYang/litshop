//! Shared, fixed Windows shader catalog for native build and runtime paths.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum ShaderModule {
    Quad,
    Shadow,
    Underline,
    PathRasterization,
    PathSprite,
    MonochromeSprite,
    PolychromeSprite,
    EmojiRasterization,
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum ShaderTarget {
    Vertex,
    Fragment,
}
pub(crate) const MODULES: [ShaderModule; 8] = [
    ShaderModule::Quad,
    ShaderModule::Shadow,
    ShaderModule::Underline,
    ShaderModule::PathRasterization,
    ShaderModule::PathSprite,
    ShaderModule::MonochromeSprite,
    ShaderModule::PolychromeSprite,
    ShaderModule::EmojiRasterization,
];
pub(crate) const TARGETS: [ShaderTarget; 2] = [ShaderTarget::Vertex, ShaderTarget::Fragment];

impl ShaderModule {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Quad => "quad",
            Self::Shadow => "shadow",
            Self::Underline => "underline",
            Self::PathRasterization => "path_rasterization",
            Self::PathSprite => "path_sprite",
            Self::MonochromeSprite => "monochrome_sprite",
            Self::PolychromeSprite => "polychrome_sprite",
            Self::EmojiRasterization => "emoji_rasterization",
        }
    }
    pub(crate) fn source(self) -> Result<(&'static str, String), String> {
        let (name, body) = if self == Self::EmojiRasterization {
            (
                "color_text_raster.hlsl",
                include_str!("color_text_raster.hlsl"),
            )
        } else {
            ("shaders.hlsl", include_str!("shaders.hlsl"))
        };
        let alpha = include_str!("alpha_correction.hlsl");
        let prefix = "#include \"alpha_correction.hlsl\"";
        let body = body
            .strip_prefix(prefix)
            .ok_or("unexpected embedded shader include")?;
        if alpha.contains("#include") || body.contains("#include") {
            return Err("unsupported additional shader include".to_owned());
        }
        if !body.starts_with('\n') && !body.starts_with("\r\n") {
            return Err("unexpected embedded shader include suffix".to_owned());
        }
        Ok((name, format!("{alpha}\n{body}")))
    }
}
impl ShaderTarget {
    pub(crate) const fn suffix(self) -> &'static str {
        match self {
            Self::Vertex => "vertex",
            Self::Fragment => "fragment",
        }
    }
    pub(crate) const fn profile(self) -> &'static str {
        match self {
            Self::Vertex => "vs_4_1",
            Self::Fragment => "ps_4_1",
        }
    }
    pub(crate) fn entry(self, module: ShaderModule) -> String {
        format!("{}_{}", module.as_str(), self.suffix())
    }
    pub(crate) fn constant(self, module: ShaderModule) -> String {
        format!(
            "{}_{}_BYTES",
            module.as_str().to_uppercase(),
            self.suffix().to_uppercase()
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shader_catalog_has_exact_16_existing_entry_points() {
        let mut entries = std::collections::BTreeSet::new();
        let mut constants = std::collections::BTreeSet::new();
        for module in MODULES {
            let (name, source) = module.source().unwrap();
            assert_eq!(
                name,
                if module == ShaderModule::EmojiRasterization {
                    "color_text_raster.hlsl"
                } else {
                    "shaders.hlsl"
                }
            );
            assert!(!source.contains("#include"));
            for target in TARGETS {
                let entry = target.entry(module);
                assert!(
                    source.contains(&format!("{entry}(")) || source.contains(&format!("{entry} (")),
                    "missing {entry}"
                );
                assert!(entries.insert((entry, target.profile())));
                assert!(constants.insert(target.constant(module)));
            }
        }
        assert_eq!(entries.len(), 16);
        assert_eq!(constants.len(), 16);
        assert!(constants.contains("EMOJI_RASTERIZATION_FRAGMENT_BYTES"));
    }
}
