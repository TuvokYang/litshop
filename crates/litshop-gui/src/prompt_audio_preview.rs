//! Native, read-only audio attachment preview. Drawing the waveform has no
//! provider interaction and cannot start playback. Only the explicit Play
//! action creates an isolated local media engine on its own worker thread.
use anyhow::{Result,ensure};
use gpui::{Context,Div,Render,Window,div,px,prelude::*};
use crate::native_theme::rgb;
use litshop_research::prompt_attachments::{AttachmentStore,DraftAttachment,AudioInfo,inspect_pcm_audio};
use litshop_media::{MediaOptions,MediaPlayer,MediaStatus};
use std::{io::Write,sync::{Arc,atomic::{AtomicBool,Ordering},mpsc},time::Duration};
use crate::{design_system as ds,i18n,owned_dialog::{self,DialogSpec}};
fn tr(en:&'static str,zh:&'static str)->&'static str{
    if i18n::locale()==i18n::Locale::ZhCn{zh}else{en}
}
fn duration(ms:u64)->String{format!("{:02}:{:02}.{:03}",ms/60000,(ms/1000)%60,ms%1000)}

/// All waveform peaks originate in validated PCM samples. A silent bucket is
/// a one-pixel neutral mark, not an invented signal.
pub(super) fn waveform(info:&AudioInfo,width:f32,height:f32)->Div{
    let bucket_width=(width/32.-1.).max(1.);
    div().w(px(width)).h(px(height)).flex().items_center().justify_between()
        .children(info.peaks.iter().map(|peak|{
            let amplitude=(*peak as f32/32768.).clamp(0.,1.);
            div().w(px(bucket_width)).h(px((amplitude*(height-4.)).max(1.))).rounded_sm()
                .bg(rgb(if *peak==0{ds::MUTED}else{ds::ACCENT}))
        }))
}
pub(super) fn thumbnail(info:&AudioInfo)->Div{
    div().w(px(106.)).h(px(70.)).flex().flex_col().items_center().justify_center().gap_1()
        .child(waveform(info,100.,37.))
        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(duration(info.duration_ms)))
}
pub(super) fn open<T:'static>(meta:DraftAttachment,info:AudioInfo,window:&mut Window,cx:&mut Context<T>)->Result<()>{
    owned_dialog::open(window,cx,DialogSpec::new(tr("Audio preview","音频预览"),500.,250.).min_size(380.,220.),
        move|_,_,_|AudioDialog{meta,info,playback:None,status:None,loading:false,error:None,generation:0}).map(|_|())
}

enum PlaybackCommand{Toggle}
enum PlaybackEvent{Status(MediaStatus),Error(String)}
struct Playback{
    commands:mpsc::SyncSender<PlaybackCommand>,
    events:mpsc::Receiver<PlaybackEvent>,
    stop:Arc<AtomicBool>,
}
impl Drop for Playback{fn drop(&mut self){self.stop.store(true,Ordering::Release);}}
impl Playback{
    fn start(meta:DraftAttachment)->Result<Self>{
        let (tx,commands)=mpsc::sync_channel(4);
        let (events,rx)=mpsc::sync_channel(4);
        let stop=Arc::new(AtomicBool::new(false));let stopped=stop.clone();
        std::thread::Builder::new().name("prompt-audio-local-playback".into()).spawn(move||{
            let result=(||->Result<()>{
                // Revalidate the exact receipt after user clicks Play; removed
                // drafts or corrupted data never materialize a playable file.
                let item=AttachmentStore::device()?.read_verified(&meta.conversation_id,&meta.id)?;
                ensure!(item.meta==meta,"Audio attachment receipt changed");
                inspect_pcm_audio(&item.bytes)?;
                if stopped.load(Ordering::Acquire){return Ok(())}
                let dir=tempfile::tempdir()?;
                let path=dir.path().join("verified.wav");
                let mut options=std::fs::OpenOptions::new();options.create_new(true).write(true);
                #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
                let mut file=options.open(&path)?;file.write_all(&item.bytes)?;file.flush()?;drop(file);
                // The existing engine enforces local-only file and demuxer
                // policies; no scripts, external references or network lookup.
                let mut player=MediaPlayer::open(&path,None,MediaOptions{
                    audio_enabled:true,start_paused:true,load_timeout:Duration::from_secs(10),
                })?;
                if stopped.load(Ordering::Acquire){return Ok(())}
                player.play()?;
                while !stopped.load(Ordering::Acquire){
                    loop{match commands.try_recv(){
                        Ok(PlaybackCommand::Toggle)=>{let s=player.poll()?;if s.paused||s.ended{player.play()?}else{player.pause()?}}
                        Err(mpsc::TryRecvError::Empty)=>break,
                        Err(mpsc::TryRecvError::Disconnected)=>return Ok(()),
                    }}
                    let status=player.poll()?;
                    if let Some(e)=&status.last_error{anyhow::bail!("Audio playback failed: {e}")}
                    if matches!(events.try_send(PlaybackEvent::Status(status)),Err(mpsc::TrySendError::Disconnected(_))){break}
                    std::thread::sleep(Duration::from_millis(80));
                }
                // The native player drops before the private temporary
                // directory and closes its audio device/handle.
                Ok(())
            })();
            if let Err(e)=result{let _=events.try_send(PlaybackEvent::Error(format!("{e:#}")));}
        })?;
        Ok(Self{commands:tx,events:rx,stop})
    }
    fn send(&self,command:PlaybackCommand)->Result<()>{
        self.commands.try_send(command).map_err(|_|anyhow::anyhow!("Audio playback command unavailable"))
    }
}
struct AudioDialog{
    meta:DraftAttachment,
    info:AudioInfo,
    playback:Option<Playback>,
    status:Option<MediaStatus>,
    loading:bool,
    error:Option<String>,
    generation:u64,
}
impl AudioDialog{
    fn toggle(&mut self,cx:&mut Context<Self>){
        if self.loading{return;}
        if let Some(playback)=&self.playback{
            if let Err(e)=playback.send(PlaybackCommand::Toggle){self.error=Some(format!("{e:#}"));}
            cx.notify();return;
        }
        self.error=None;self.loading=true;self.generation=self.generation.wrapping_add(1);let generation=self.generation;
        match Playback::start(self.meta.clone()){
            Ok(p)=>self.playback=Some(p),
            Err(e)=>{self.error=Some(format!("{e:#}"));self.loading=false;cx.notify();return;}
        }
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|loop{
            executor.timer(Duration::from_millis(80)).await;
            let keep=weak.update(cx,|this,cx|{
                if this.generation!=generation{return false;}
                let Some(p)=this.playback.as_ref()else{return false;};
                let mut closed=false;let mut changed=false;
                loop{match p.events.try_recv(){
                    Ok(PlaybackEvent::Status(s))=>{this.status=Some(s);this.loading=false;changed=true;}
                    Ok(PlaybackEvent::Error(e))=>{this.error=Some(e);this.loading=false;closed=true;break;}
                    Err(mpsc::TryRecvError::Empty)=>break,
                    Err(mpsc::TryRecvError::Disconnected)=>{if this.error.is_none(){this.error=Some(tr("Playback ended","播放已关闭").into());}this.loading=false;closed=true;break;}
                }}
                if closed{this.playback=None;this.status=None;}
                if changed||closed{cx.notify();}
                !closed
            });if !matches!(keep,Ok(true)){break;}
        }).detach();cx.notify();
    }
    fn stop(&mut self,cx:&mut Context<Self>){
        // Drop the worker owner and release the native device on Stop,
        // including during initial load. Replaying requires new verification.
        self.generation=self.generation.wrapping_add(1);self.playback=None;self.status=None;self.loading=false;self.error=None;cx.notify();
    }
}
impl Render for AudioDialog{
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let playing=self.status.as_ref().is_some_and(|s|!s.paused&&!s.ended);
        let ms=self.status.as_ref().and_then(|s|s.position_seconds).map(|s|(s*1000.).round().max(0.) as u64).unwrap_or(0).min(self.info.duration_ms);
        let width=(f32::from(window.viewport_size().width)-40.).max(100.);
        let info=&self.info;
        div().size_full().flex().flex_col().p_3().gap_2().bg(rgb(ds::SURFACE))
            .child(div().flex().items_center().gap_2().child(ds::icon("mic",ds::MUTED,17.))
                .child(div().flex_1().min_w_0().truncate().font_weight(gpui::FontWeight::SEMIBOLD).text_sm().child(self.meta.display_name.clone()))
                .child(div().text_xs().text_color(rgb(ds::MUTED)).child(format!("PCM16 · {} Hz · {}",info.sample_rate,if info.channels==1{tr("mono","单声道")}else{tr("stereo","双声道")}))))
            .child(div().flex_1().min_h_0().flex().items_center().justify_center().child(waveform(info,width.min(450.),64.)))
            .child(div().flex().items_center().gap_2()
                .child(ds::chat_action("audio-preview-play",if playing{"pause"}else{"play"},i18n::action(if playing{"play-toggle"}else{"play-toggle-play"}),!self.loading)
                    .when(!self.loading,|el|el.on_click(cx.listener(|this,_,_,cx|this.toggle(cx)))))
                .child(ds::chat_action("audio-preview-stop","stop",i18n::action("agent.cancel"),self.playback.is_some())
                    .when(self.playback.is_some(),|el|el.on_click(cx.listener(|this,_,_,cx|this.stop(cx)))))
                .child(div().text_xs().text_color(rgb(ds::MUTED)).child(format!("{} / {}",duration(ms),duration(info.duration_ms))))
                .child(div().flex_1())
                .children(self.loading.then(||div().text_xs().text_color(rgb(ds::MUTED)).child(tr("Loading…","载入中…"))))
                .child(ds::chat_action("audio-preview-close","close",i18n::action("feedback.dismiss"),true).on_click(cx.listener(|_,_,window,_|window.remove_window()))))
            .children(self.error.as_ref().map(|e|div().text_xs().text_color(rgb(ds::DANGER)).whitespace_normal().child(e.clone())))
    }
}
