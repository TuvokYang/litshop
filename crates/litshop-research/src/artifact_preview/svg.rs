//! Restricted static SVG rendering. No file/URL resolver, scripts, CSS,
//! DTD, animation, image elements, or external/recursive use. This is not
//! a browser or arbitrary SVG support.
use anyhow::{ensure,Context,Result};
const SVG_NS:&str="http://www.w3.org/2000/svg";
const MAX_NODES:usize=1200;
pub struct Raster {pub width:u32,pub height:u32,pub rgba:Vec<u8>}
pub fn render(bytes:&[u8])->Result<Raster>{ render_bounded(bytes,1200) }
/// Bound the owner projection without a second parser or a URL resolver.
pub(super) fn render_bounded(bytes:&[u8],max_edge:u32)->Result<Raster>{
    ensure!((1..=1200).contains(&max_edge),"invalid SVG preview bound");
    ensure!(bytes.len()<=crate::workspace_artifact::MAX_ARTIFACT_BYTES,"SVG exceeds preview bound");
    let xml=std::str::from_utf8(bytes)?;
    let doc=roxmltree::Document::parse_with_options(xml,roxmltree::ParsingOptions{allow_dtd:false,nodes_limit:MAX_NODES as u32,..Default::default()})?;
    let root=doc.root_element();
    ensure!(root.tag_name().name()=="svg"&&root.tag_name().namespace()==Some(SVG_NS),"expected SVG document");
    let mut ids=std::collections::BTreeSet::new();
    for n in doc.descendants(){
        ensure!(!n.is_pi(),"processing instructions unavailable");
        if n.is_text(){ensure!(n.text().unwrap_or("").trim().is_empty(),"SVG text unavailable in restricted renderer");}
        if !n.is_element(){continue;}
        ensure!(n.ancestors().count()<=24,"SVG depth exceeds bound");
        ensure!(n.tag_name().namespace()==Some(SVG_NS)&&matches!(n.tag_name().name(),
            "svg"|"g"|"path"|"rect"|"circle"|"ellipse"|"line"|"polyline"|"polygon"|"defs"|"linearGradient"|"radialGradient"|"stop"),
            "SVG element unavailable");
        for a in n.attributes(){
            let key=a.name();let val=a.value();
            ensure!(a.namespace().is_none()&&matches!(key,
                "id"|"width"|"height"|"viewBox"|"preserveAspectRatio"|"x"|"y"|"x1"|"x2"|"y1"|"y2"|"cx"|"cy"|"rx"|"ry"|"r"|"d"|"points"|
                "fill"|"fill-opacity"|"fill-rule"|"stroke"|"stroke-width"|"stroke-opacity"|"stroke-linejoin"|"stroke-linecap"|
                "stroke-dasharray"|"stroke-dashoffset"|"stroke-miterlimit"|"opacity"|"transform"|"gradientUnits"|"gradientTransform"|
                "spreadMethod"|"offset"|"stop-color"|"stop-opacity"),"SVG attribute unavailable");
            ensure!(val.len()<=8192&&!val.chars().any(char::is_control)&&!val.contains(['\\',';','{','}']),"SVG attribute exceeds bound");
            // Only literal paints or intra-document paint references to
            // an explicitly named gradient; no CSS escapes or other urls.
            let lower=val.to_ascii_lowercase();
            if lower.contains("url") {
                ensure!(matches!(key,"fill"|"stroke")&&val.starts_with("url(#")&&val.ends_with(')')&&
                    valid_id(&val[5..val.len()-1]),"external SVG reference denied");
            }
            ensure!(!lower.contains("javascript:")&&!lower.contains("data:")&&!lower.contains("file:")&&!lower.contains("http:")&&!lower.contains("https:"),"external SVG reference denied");
            if key=="id"{ensure!(valid_id(val)&&ids.insert(val),"duplicate or invalid SVG ID");}
        }
    }
    let mut options=resvg::usvg::Options::default();
    options.image_href_resolver=resvg::usvg::ImageHrefResolver{resolve_data:Box::new(|_,_,_|None),resolve_string:Box::new(|_,_|None)};
    let tree=resvg::usvg::Tree::from_str(xml,&options)?;
    let size=tree.size();
    ensure!(size.width().is_finite()&&size.height().is_finite()&&size.width()>=1.&&size.height()>=1.&&
        size.width()<=8192.&&size.height()<=8192.,"invalid SVG viewport");
    let scale=(max_edge as f32/size.width().max(size.height())).min(1.);
    let width=(size.width()*scale).round().max(1.) as u32;
    let height=(size.height()*scale).round().max(1.) as u32;
    let mut pixmap=resvg::tiny_skia::Pixmap::new(width,height).context("SVG allocation unavailable")?;
    resvg::render(&tree,resvg::tiny_skia::Transform::from_scale(scale,scale),&mut pixmap.as_mut());
    Ok(Raster{width,height,rgba:pixmap.take()})
}
fn valid_id(s:&str)->bool{!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'))}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn artifact_svg_exact_pixels_and_external_denial(){
        let r=render(br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="#ff0000"/></svg>"##).unwrap();
        assert_eq!((r.width,r.height),(20,10));assert_eq!(&r.rgba[..4],&[255,0,0,255]);
        for content in [r#"<script>alert(1)</script>"#,r#"<image href="file:///etc/passwd"/>"#,r##"<use href="#foreign"/>"##,r#"<rect fill="url(https://example.com/a)"/>"#,r#"<foreignObject/>"#,r#"<style>@import 'http://x';</style>"#,r#"<rect onclick="x"/>"#]{
            let xml=format!("<svg xmlns=\"{SVG_NS}\" width=\"20\" height=\"10\">{content}</svg>");
            assert!(render(xml.as_bytes()).is_err(),"{content}");
        }
        assert!(render(br#"<!DOCTYPE svg [<!ENTITY s SYSTEM "file:///etc/passwd">]><svg xmlns="http://www.w3.org/2000/svg">&s;</svg>"#).is_err());
    }
}
