use crate::types::*;
use anyhow::{ensure, Result};
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,BTreeSet},io::Cursor};
use uuid::Uuid;

pub(crate) fn opaque_id()->String { Uuid::new_v4().to_string() }
pub(crate) fn bounded_text(value:&str,limit:usize,allow_empty:bool)->bool {
    value.len()<=limit && (allow_empty||!value.trim().is_empty())
        && !value.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t'))
}
pub(crate) fn valid_key(value:&str)->bool {
    !value.is_empty()&&value.len()<=256&&!value.chars().any(char::is_control)
}
pub(crate) fn validate_elements(elements:&[BackendElement])->Result<()> {
    ensure!(elements.len()<=MAX_ELEMENTS,"CUA element budget exceeded");
    let mut parents=BTreeMap::new();
    let mut text_bytes=0usize;
    for e in elements {
        ensure!(valid_key(&e.key)&&bounded_text(&e.role,128,false)&&bounded_text(&e.label,4096,true),
            "Invalid CUA element record");
        ensure!(parents.insert(e.key.as_str(),e.parent_key.as_deref()).is_none(),"Duplicate CUA element");
        text_bytes=text_bytes.saturating_add(e.label.len()+e.role.len());
        ensure!(text_bytes<=512*1024,"CUA element text budget exceeded");
    }
    // Forest rooted in the selected surface; no orphan, self-link or cycle.
    for key in parents.keys() {
        let mut current=Some(*key);let mut visited=BTreeSet::new();
        while let Some(id)=current {
            ensure!(visited.len()<64&&visited.insert(id),"Invalid CUA element hierarchy");
            current=*parents.get(id).ok_or_else(||anyhow::anyhow!("CUA element parent absent"))?;
        }
    }
    Ok(())
}
pub(crate) fn image(raw:BackendScreenshot,ctx:&CallContext)->Result<Screenshot> {
    ensure!(!raw.png.is_empty()&&raw.png.len()<=MAX_PNG_BYTES,"CUA screenshot exceeds byte limit");
    ensure!(raw.width>0&&raw.height>0&&raw.width<=MAX_IMAGE_DIMENSION&&raw.height<=MAX_IMAGE_DIMENSION
        &&u64::from(raw.width)*u64::from(raw.height)<=MAX_IMAGE_PIXELS,"CUA screenshot exceeds dimension limit");
    ctx.check()?;
    // Check IHDR dimensions before allocating the decoder buffer, then fully
    // decode under a fixed limit. Re-encode pixels, stripping ancillary source
    // metadata (e.g. raw backend paths, text or hidden unrelated image data).
    ensure!(raw.png.len()>=33&&&raw.png[..8]==b"\x89PNG\r\n\x1a\n"&&&raw.png[12..16]==b"IHDR",
        "Invalid CUA PNG header");
    ensure!(u32::from_be_bytes(raw.png[16..20].try_into()?)==raw.width&&u32::from_be_bytes(raw.png[20..24].try_into()?)==raw.height,
        "CUA screenshot dimensions differ");
    let mut decoder=png::Decoder::new(Cursor::new(raw.png));
    decoder.set_limits(png::Limits{bytes:80*1024*1024});
    decoder.set_transformations(png::Transformations::EXPAND|png::Transformations::STRIP_16);
    let mut reader=decoder.read_info().map_err(|_|anyhow::anyhow!("Invalid CUA PNG"))?;
    ensure!(reader.info().animation_control.is_none(),"Animated CUA screenshot denied");
    let size=reader.output_buffer_size();
    ensure!(size<=64*1024*1024,"CUA screenshot decode budget exceeded");
    let mut pixels=vec![0u8;size];
    let frame=reader.next_frame(&mut pixels).map_err(|_|anyhow::anyhow!("Invalid CUA PNG pixels"))?;
    ensure!(frame.width==raw.width&&frame.height==raw.height,"CUA screenshot dimensions changed");
    ctx.check()?;
    let mut canonical=Vec::new();
    {
        let mut encoder=png::Encoder::new(&mut canonical,frame.width,frame.height);
        encoder.set_color(frame.color_type);
        encoder.set_depth(frame.bit_depth);
        let mut writer=encoder.write_header().map_err(|_|anyhow::anyhow!("CUA PNG encode failed"))?;
        writer.write_image_data(&pixels[..frame.buffer_size()]).map_err(|_|anyhow::anyhow!("CUA PNG encode failed"))?;
    }
    ensure!(canonical.len()<=MAX_PNG_BYTES,"Canonical CUA screenshot exceeds byte limit");
    ctx.check()?;
    let sha256=format!("{:x}",Sha256::digest(&canonical));
    Ok(Screenshot{png:canonical,width:raw.width,height:raw.height,sha256})
}
#[derive(Clone)]
pub(crate) struct ElementRecord {
    pub public:Element,
    pub native:BackendElement,
}
pub(crate) fn normalize(raw:BackendSnapshot,request:SnapshotRequest,grant:Grant,ctx:&CallContext)
    ->Result<(Option<Screenshot>,BTreeMap<String,ElementRecord>)> {
    ensure!(request.screenshot==raw.screenshot.is_some(),"CUA screenshot response differs from request");
    ensure!(request.element_tree||raw.elements.is_empty(),"Unexpected CUA accessibility content");
    validate_elements(&raw.elements)?;
    ctx.check()?;
    let screenshot=raw.screenshot.map(|r|image(r,ctx)).transpose()?;
    let ids: BTreeMap<_,_>=raw.elements.iter().map(|e|(e.key.clone(),opaque_id())).collect();
    let records=raw.elements.into_iter().map(|native|{
        let id=ids[&native.key].clone();
        let public=Element{id:id.clone(),parent_id:native.parent_key.as_ref().map(|p|ids[p].clone()),
            role:native.role.clone(),label:native.label.clone(),enabled:native.enabled,
            clickable:native.clickable&&grant.element_click,editable:native.editable&&grant.element_set_text,
            scrollable:native.scrollable&&grant.element_scroll};
        (id,ElementRecord{public,native})
    }).collect();
    Ok((screenshot,records))
}
pub(crate) fn digest(session_id:&str,generation:u64,shot:&Option<Screenshot>,elements:&[Element])->Result<String> {
    let mut hash=Sha256::new();hash.update(b"litshop-cua-snapshot-v1\0");
    hash.update(session_id.as_bytes());hash.update(generation.to_be_bytes());
    if let Some(shot)=shot{hash.update([1]);hash.update(shot.sha256.as_bytes());}else{hash.update([0]);}
    hash.update(serde_json::to_vec(&elements.iter().map(WireElement::from).collect::<Vec<_>>())?);
    Ok(format!("{:x}",hash.finalize()))
}
