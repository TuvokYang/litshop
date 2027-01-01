//! Local immutable prompt-attachment previews. The preview worker receives
//! only the conversation UUID + attachment UUID; it never opens arbitrary
//! source paths from a provider, model response, or the rendering callback.
use anyhow::{Context as _, Result, ensure};
use gpui::{Context, Div, Render, Window, div, img, px, prelude::*};
use crate::native_theme::rgb;
use litshop_research::prompt_attachments::{AttachmentKind, AttachmentStore, DraftAttachment, VerifiedAttachment, AudioInfo, inspect_pcm_audio};
#[path="prompt_audio_preview.rs"] mod audio_preview;
use std::{io::{Cursor, Write}, sync::mpsc, time::Duration};
use crate::{design_system as ds, i18n, owned_dialog::{self, DialogSpec}, reader::PageImage};

const THUMB_W:u32=240;
const FULL_W:u32=1100;
const IMAGE_MAX_DIM:u32=8192;
const IMAGE_MAX_PIXELS:u64=16_000_000;
const TEXT_PAGE_BYTES:usize=4096;

fn tr(en:&'static str,zh:&'static str)->&'static str{
    if i18n::locale()==i18n::Locale::ZhCn{zh}else{en}
}
// Never allow control/bidirectional formatting to impersonate trusted labels.
fn visible(s:&str)->String{
    s.chars().map(|c|match c{'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'=>'�',c=>c}).collect()
}
fn image_limits()->image::Limits{
    let mut limits=image::Limits::default();
    limits.max_image_width=Some(IMAGE_MAX_DIM);limits.max_image_height=Some(IMAGE_MAX_DIM);
    limits.max_alloc=Some(128*1024*1024);
    limits
}
fn raster(width:u32,height:u32,bytes:Vec<u8>)->Result<PageImage>{
    PageImage::from_reply(&mut crate::reader::PageReply{width,height,rgba:bytes,page:1,pages:1,text:String::new()})
}
fn decode_image(a:&VerifiedAttachment,max_side:u32)->Result<PageImage>{
    let format=match a.meta.media_type.as_str(){
        "image/png"=>image::ImageFormat::Png,"image/jpeg"=>image::ImageFormat::Jpeg,
        "image/gif"=>image::ImageFormat::Gif,"image/webp"=>image::ImageFormat::WebP,
        _=>anyhow::bail!("Unsupported image media type"),
    };
    let mut dims=image::ImageReader::with_format(Cursor::new(&a.bytes),format);dims.limits(image_limits());
    let(w,h)=dims.into_dimensions()?;
    ensure!(w>0&&h>0&&w<=IMAGE_MAX_DIM&&h<=IMAGE_MAX_DIM&&u64::from(w)*u64::from(h)<=IMAGE_MAX_PIXELS,"Image dimensions exceed preview budget");
    let mut decoder=image::ImageReader::with_format(Cursor::new(&a.bytes),format);decoder.limits(image_limits());
    let decoded=decoder.decode()?;
    // Thumbnail the first frame, not animated/unbounded image data.
    let rgba=decoded.thumbnail(max_side,max_side).to_rgba8();
    raster(rgba.width(),rgba.height(),rgba.into_raw())
}
fn render_pdf(a:&VerifiedAttachment,page:u32,width:u32)->Result<(PageImage,u32)>{
    // PdfEngine accepts a local path rather than memory. Materialize only
    // verified bytes into a fresh private, short-lived temp directory.
    let dir=tempfile::tempdir()?;
    let path=dir.path().join("verified.pdf");
    let mut options=std::fs::OpenOptions::new();options.create_new(true).write(true);
    #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
    let mut file=options.open(&path)?;
    file.write_all(&a.bytes)?;file.flush()?;drop(file);
    let engine=litshop_pdf::PdfEngine::bind_with_cache_bytes(None,0)?;
    let pages=engine.page_count(&path)?;
    ensure!(page>0&&page<=pages,"PDF page is out of range");
    let img=engine.render_page(&path,page,width)?;
    Ok((raster(img.width,img.height,img.rgba)?,pages))
}
fn text_body(a:&VerifiedAttachment)->Result<&str>{
    std::str::from_utf8(&a.bytes).context("Attachment is not UTF-8 text")
}
fn page_ranges(text:&str)->Vec<(usize,usize)>{
    let mut pages=Vec::new();let mut start=0;
    while start<text.len(){
        let mut end=(start+TEXT_PAGE_BYTES).min(text.len());
        while !text.is_char_boundary(end){end-=1;}
        // Prefer a complete line if it avoids a nearly empty page.
        if end<text.len(){if let Some(n)=text[start..end].rfind('\n'){if n>=TEXT_PAGE_BYTES/2{end=start+n+1;}}}
        pages.push((start,end));start=end;
    }
    if pages.is_empty(){pages.push((0,0));}
    pages
}
fn text_snippet(text:&str)->String{visible(&text.chars().take(90).collect::<String>())}
fn display_size(bytes:u64)->String{
    if bytes>=1024*1024 {format!("{:.2} MB",bytes as f64/(1024.*1024.))}
    else if bytes>=1024 {format!("{:.2} KB",bytes as f64/1024.)}else{format!("{bytes} B")}
}
fn fit(img:&PageImage,width:f32,height:f32)->(f32,f32){
    let scale=(width/img.width as f32).min(height/img.height as f32).min(1.);
    (img.width as f32*scale,img.height as f32*scale)
}

#[derive(Clone)]
pub(crate) struct AttachmentPreview {
    pub meta:DraftAttachment,
    content:Thumbnail,
}
#[derive(Clone)]
enum Thumbnail { Raster(PageImage), Text(String), Audio(AudioInfo) }

/// Background only. A removed or corrupted item cannot acquire a new preview.
pub(crate) fn load_preview(conversation_id:&str,id:&str)->Result<AttachmentPreview>{
    let a=AttachmentStore::device()?.read_verified(conversation_id,id)?;
    let content=match a.meta.kind{
        AttachmentKind::Image=>Thumbnail::Raster(decode_image(&a,THUMB_W)?),
        AttachmentKind::Pdf=>Thumbnail::Raster(render_pdf(&a,1,THUMB_W)?.0),
        AttachmentKind::Text=>Thumbnail::Text(text_snippet(text_body(&a)?)),
        AttachmentKind::Audio=>Thumbnail::Audio(inspect_pcm_audio(&a.bytes)?),
    };
    Ok(AttachmentPreview{meta:a.meta,content})
}
impl AttachmentPreview {
    /// Compact visual content only; the caller supplies filename and remove
    /// affordance. No IO, decoding, or provider requests on GPUI render.
    pub(crate) fn thumbnail(&self)->Div{
        let body=div().w(px(108.)).h(px(72.)).overflow_hidden().rounded_sm().bg(rgb(0xF2F3F5))
            .flex().items_center().justify_center();
        match &self.content{
            Thumbnail::Raster(frame)=>{let(w,h)=fit(frame,106.,70.);body.child(img(frame.image.clone()).w(px(w)).h(px(h)))}
            Thumbnail::Text(text)=>body.child(div().size_full().p_1().text_xs().text_color(rgb(ds::INK)).whitespace_normal().child(text.clone())),
            Thumbnail::Audio(info)=>body.child(audio_preview::thumbnail(info)),
        }
    }
    /// Use the existing owner-bound GPUI modal infrastructure and native PDF
    /// rendering; history and drafts share the same verified preview pipeline.
    pub(crate) fn open<T:'static>(&self,window:&mut Window,cx:&mut Context<T>)->Result<()>{
        let meta=self.meta.clone();
        if let Thumbnail::Audio(info)=&self.content{return audio_preview::open(meta,info.clone(),window,cx);}
        owned_dialog::open(window,cx,DialogSpec::new(tr("Attachment preview","附件预览"),840.,680.).min_size(420.,320.),
            move|_,_,cx|PreviewDialog::new(meta,cx)).map(|_|())
    }
}

#[derive(Clone)]
enum FullBody{Raster(PageImage),Text(String)}
struct FullPage{current:u32,total:u32,body:FullBody}
fn load_full(meta:&DraftAttachment,page:u32)->Result<FullPage>{
    let a=AttachmentStore::device()?.read_verified(&meta.conversation_id,&meta.id)?;
    ensure!(a.meta==*meta,"Attachment receipt changed");
    let (body,total)=match a.meta.kind{
        AttachmentKind::Image=>{ensure!(page==1,"Image page out of range");(FullBody::Raster(decode_image(&a,FULL_W)?),1)}
        AttachmentKind::Pdf=>{let(img,pages)=render_pdf(&a,page,FULL_W)?;(FullBody::Raster(img),pages)}
        AttachmentKind::Audio=>anyhow::bail!("Audio requires the local audio preview"),
        AttachmentKind::Text=>{
            let text=text_body(&a)?;let ranges=page_ranges(text);
            let (s,e)=ranges.get(page.checked_sub(1).context("Text page is out of range")? as usize).context("Text page is out of range")?;
            (FullBody::Text(visible(&text[*s..*e])),ranges.len() as u32)
        }
    };
    Ok(FullPage{current:page,total,body})
}
struct PreviewDialog{
    meta:DraftAttachment,
    page:Option<FullPage>,
    requested:u32,
    pending:bool,
    error:Option<String>,
}
impl PreviewDialog{
    fn new(meta:DraftAttachment,cx:&mut Context<Self>)->Self{
        let mut this=Self{meta,page:None,requested:1,pending:false,error:None};this.load(1,cx);this
    }
    fn load(&mut self,page:u32,cx:&mut Context<Self>){
        if self.pending{return;}
        self.pending=true;self.requested=page;self.error=None;
        let(tx,rx)=mpsc::sync_channel(1);let meta=self.meta.clone();
        match std::thread::Builder::new().name("prompt-attachment-preview".into()).spawn(move||{let _=tx.send(load_full(&meta,page));}){
            Ok(_)=>{},
            Err(e)=>{self.pending=false;self.error=Some(e.to_string());cx.notify();return;}
        }
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|loop{
            executor.timer(Duration::from_millis(50)).await;
            match rx.try_recv(){
                Err(mpsc::TryRecvError::Empty)=>{if weak.upgrade().is_none(){break}}
                result=>{
                    let _=weak.update(cx,|this,cx|{
                        this.pending=false;
                        match result{
                            Ok(Ok(p))=>{this.page=Some(p);this.error=None;}
                            Ok(Err(e))=>{this.page=None;this.error=Some(format!("{e:#}"));}
                            Err(_)=>{this.page=None;this.error=Some(tr("Preview worker closed","预览任务已关闭").into());}
                        }
                        cx.notify();
                    });break;
                }
            }
        }).detach();cx.notify();
    }
}
impl Render for PreviewDialog {
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let (current,total)=self.page.as_ref().map(|p|(p.current,p.total)).unwrap_or((self.requested,0));
        let ready=!self.pending&&self.error.is_none();
        let width=(f32::from(window.viewport_size().width)-42.).max(100.);
        let mut content=div().id("prompt-attachment-preview-content").flex_1().min_h_0().min_w_0().w_full().overflow_y_scroll().p_2();
        if self.meta.kind == AttachmentKind::Pdf { content = content.bg(crate::native_theme::pdf_surround()); }
        if self.pending{
            content=content.child(div().size_full().flex().items_center().justify_center().text_sm().child(tr("Loading…","载入中…")));
        }else if let Some(error)=&self.error{
            content=content.child(div().text_sm().text_color(rgb(ds::DANGER)).whitespace_normal().child(visible(error)));
        }else if let Some(page)=&self.page{
            content=match &page.body{
                FullBody::Raster(frame)=>{
                    let scale=(width/frame.width as f32).min(1.);
                    content.child(div().flex().justify_center().w_full().child(img(frame.image.clone()).w(px(frame.width as f32*scale)).h(px(frame.height as f32*scale))))
                }
                FullBody::Text(text)=>content.child(div().flex().flex_col().gap_1().w_full().text_sm()
                    .children(text.split('\n').map(|line|div().w_full().min_h(px(16.)).whitespace_normal().child(line.to_owned())))),
            };
        }
        div().size_full().flex().flex_col().bg(rgb(ds::SURFACE)).gap_2().p_3()
            .child(div().flex().items_center().gap_2()
                .child(ds::icon(match self.meta.kind{AttachmentKind::Pdf=>"pdf",AttachmentKind::Image=>"document",AttachmentKind::Text=>"note",AttachmentKind::Audio=>"mic"},ds::MUTED,16.))
                .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(visible(&self.meta.display_name)))
                .child(div().text_xs().text_color(rgb(ds::MUTED)).child(display_size(self.meta.size))))
            .child(content)
            .child(div().flex().items_center().gap_2()
                .children((self.meta.kind!=AttachmentKind::Image).then(||ds::chat_action("attachment-prev","chevron-left",i18n::action("study.previous"),ready&&current>1)
                    .on_click(cx.listener(move|this,_,_,cx|if ready&&current>1{this.load(current-1,cx)}))))
                .children((total>0&&self.meta.kind!=AttachmentKind::Image).then(||div().text_xs().child(format!("{current}/{total}"))))
                .children((self.meta.kind!=AttachmentKind::Image).then(||ds::chat_action("attachment-next","chevron-right",i18n::action("study.next"),ready&&current<total)
                    .on_click(cx.listener(move|this,_,_,cx|if ready&&current<total{this.load(current+1,cx)}))))
                .children((self.error.is_some()&&!self.pending).then(||ds::chat_action("attachment-retry","refresh",i18n::action("agent.refresh"),true)
                    .on_click(cx.listener(move|this,_,_,cx|this.load(current,cx)))))
                .child(div().flex_1())
                .child(ds::chat_action("attachment-close","close",i18n::action("feedback.dismiss"),true)
                    .on_click(cx.listener(|_,_,window,_|window.remove_window()))))
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn utf8_text_pages_are_lossless_and_bounded(){
        let text="研究🔬 long line\n".repeat(1000);
        let ranges=page_ranges(&text);
        assert!(ranges.len()>1);
        assert!(ranges.iter().all(|(s,e)|e-s<=TEXT_PAGE_BYTES&&text.is_char_boundary(*s)&&text.is_char_boundary(*e)));
        assert_eq!(ranges.into_iter().map(|(s,e)|&text[s..e]).collect::<String>(),text);
    }
    #[test]
    #[ignore = "requires the pinned native PDFium runtime"]
    fn native_pdfium_renders_verified_two_page_fixture(){
        let stream=|color:&str|{
            let commands=format!("{color} rg 0 0 100 140 re f\n");
            format!("<< /Length {} >>\nstream\n{}endstream",commands.len(),commands)
        };
        let objects=[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 140] /Resources << >> /Contents 4 0 R >>".to_owned(),
            stream("1 0 0"),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 140] /Resources << >> /Contents 6 0 R >>".to_owned(),
            stream("0 0 1"),
        ];
        let mut pdf=b"%PDF-1.4\n".to_vec();
        let mut offsets=Vec::new();
        for (i,obj) in objects.iter().enumerate(){offsets.push(pdf.len());write!(&mut pdf,"{} 0 obj\n{}\nendobj\n",i+1,obj).unwrap();}
        let xref=pdf.len();write!(&mut pdf,"xref\n0 {}\n0000000000 65535 f \n",objects.len()+1).unwrap();
        for offset in offsets{write!(&mut pdf,"{offset:010} 00000 n \n").unwrap();}
        write!(&mut pdf,"trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",objects.len()+1).unwrap();
        let fixture=VerifiedAttachment{meta:DraftAttachment{id:String::new(),conversation_id:String::new(),display_name:"two-pages.pdf".into(),kind:AttachmentKind::Pdf,media_type:"application/pdf".into(),size:pdf.len() as u64,sha256:String::new()},bytes:pdf};
        let (first,pages)=render_pdf(&fixture,1,120).unwrap();
        let (second,pages2)=render_pdf(&fixture,2,120).unwrap();
        assert_eq!((pages,pages2),(2,2));assert_eq!((first.width,first.height),(120,168));
        assert_ne!(first.image.as_bytes(0).unwrap(),second.image.as_bytes(0).unwrap());
        assert!(render_pdf(&fixture,3,120).is_err());
    }
    #[test]
    fn thumbnail_uses_a_real_raster_and_decoder_limits(){
        let raw=image::RgbaImage::from_pixel(32,16,image::Rgba([30,120,240,255]));
        let mut bytes=Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(raw).write_to(&mut bytes,image::ImageFormat::Png).unwrap();
        let a=VerifiedAttachment{meta:DraftAttachment{id:String::new(),conversation_id:String::new(),display_name:"fixture.png".into(),kind:AttachmentKind::Image,media_type:"image/png".into(),size:bytes.get_ref().len() as u64,sha256:String::new()},bytes:bytes.into_inner()};
        let frame=decode_image(&a,16).unwrap();
        assert_eq!((frame.width,frame.height),(16,8));
        let mut invalid=a;invalid.bytes.truncate(8);
        assert!(decode_image(&invalid,16).is_err());
    }
}
