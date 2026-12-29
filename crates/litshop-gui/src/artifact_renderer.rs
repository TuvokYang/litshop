//! Renderer boundary. No HTML/JS execution until an audited native embedded
//! browser driver can enforce independent profile, no host bridge, no local
//! file/navigation, no external egress and verified process lifetime.
use litshop_research::workspace_artifact::ArtifactSnapshot;
#[path="artifact_svg.rs"]
mod svg;
#[path="artifact_static_html.rs"]
pub(super) mod static_html;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) enum PreviewBlocker{
    UnsupportedType,
    RestrictedSvg,
    RestrictedHtml,
    InteractiveDriverUnavailable,
}
pub(super) enum Preview {
    NativeSvg(svg::Raster),
    NativeHtml(static_html::StaticHtmlDocument),
    SourceOnly(PreviewBlocker),
}
pub(super) trait ArtifactRendererProvider{
    /// Receives immutable, exact current committed snapshot only, never a
    /// workspace path. Future drivers must not accept URL or host callbacks.
    fn preview(&self,artifact:&ArtifactSnapshot)->Preview;
}
pub(super) struct NativeArtifactRenderer;
impl ArtifactRendererProvider for NativeArtifactRenderer {
    fn preview(&self,artifact:&ArtifactSnapshot)->Preview{
        match artifact.file_name().rsplit_once('.').map(|(_,s)|s.to_ascii_lowercase()).as_deref(){
            Some("svg")=>match svg::render(artifact.bytes()){
                Ok(raster)=>Preview::NativeSvg(raster),
                Err(_)=>Preview::SourceOnly(PreviewBlocker::RestrictedSvg),
            },
            // Inert structure only. No JS/CSS, resource fetch or browser.
            Some("html"|"htm")=>match static_html::parse(artifact.bytes()){
                Ok(doc)=>Preview::NativeHtml(doc),
                Err(_)=>Preview::SourceOnly(PreviewBlocker::RestrictedHtml),
            },
            // Standalone scripts remain source-only. No unsafe evaluator.
            Some("js"|"mjs"|"jsx"|"ts"|"tsx")=>Preview::SourceOnly(PreviewBlocker::InteractiveDriverUnavailable),
            _=>Preview::SourceOnly(PreviewBlocker::UnsupportedType),
        }
    }
}
