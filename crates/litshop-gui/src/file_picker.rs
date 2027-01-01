//! A native chooser can hang inside a shell extension or a desktop portal.
//! Keep the native modal loop outside the GUI process, with one cancellable
//! generation per window; do not run FileDialog in a GPUI callback.
use anyhow::{Context as _, Result, anyhow, ensure};
use gpui::{AppContext as _, Context, Window};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, Command, ExitCode, Stdio},
    sync::{Arc, Mutex, OnceLock, atomic::{AtomicBool, Ordering}, mpsc},
    time::{Duration, Instant},
};

const HELPER_ARG: &str = "--internal-file-picker-v1";
const MAX_REQUEST: usize = 8 * 1024;
const MAX_RESPONSE: usize = 1024 * 1024;
const STARTUP_LIMIT: Duration = Duration::from_secs(15);
// A slow human selection is allowed, but a stuck shell extension cannot live
// forever. A replacement request or closing its owning window cancels earlier.
const DIALOG_LIMIT: Duration = Duration::from_secs(15 * 60);
const POLL: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode { File, Files, Folder, Save }
#[derive(Debug, Clone)]
pub(crate) struct Request {
    mode: Mode,
    title: String,
    name: String,
    filters: Vec<(String,Vec<String>)>,
    #[cfg(windows)]
    owner: Option<windows::OwnerHint>,
    #[cfg(unix)]
    parent_pid: Option<u32>,
}
impl Request {
    fn new(mode: Mode) -> Self { Self { mode, title: String::new(), name: String::new(), filters:vec![], #[cfg(windows)] owner:None, #[cfg(unix)] parent_pid:None } }
    pub(crate) fn file() -> Self { Self::new(Mode::File) }
    pub(crate) fn files() -> Self { Self::new(Mode::Files) }
    pub(crate) fn folder() -> Self { Self::new(Mode::Folder) }
    pub(crate) fn save() -> Self { Self::new(Mode::Save) }
    pub(crate) fn title(mut self, value: impl Into<String>) -> Self { self.title=value.into(); self }
    pub(crate) fn name(mut self, value: impl Into<String>) -> Self { self.name=value.into(); self }
    pub(crate) fn filter(mut self, label: impl Into<String>, extensions: &[&str]) -> Self {
        self.filters.push((label.into(), extensions.iter().map(|s|s.to_string()).collect())); self
    }
    fn encode(&self) -> Result<Vec<u8>> {
        let mode = match self.mode { Mode::File=>"file",Mode::Files=>"files",Mode::Folder=>"folder",Mode::Save=>"save" };
        let value=json!({"mode":mode,"title":self.title,"name":self.name,"filters":self.filters});
        #[cfg(windows)]
        let value={let mut value=value; if let Some(owner)=self.owner {value["owner"]=json!({"hwnd":owner.hwnd,"pid":owner.pid});} value};
        #[cfg(unix)]
        let value={let mut value=value; if let Some(parent_pid)=self.parent_pid{value["parent_pid"]=json!(parent_pid);} value};
        let bytes=serde_json::to_vec(&value)?;
        ensure!(bytes.len()<=MAX_REQUEST,"File picker request is too large");
        Ok(bytes)
    }
    fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len()<=MAX_REQUEST,"Invalid picker request length");
        let value: Value=serde_json::from_slice(bytes)?;
        let mode=match value["mode"].as_str() {Some("file")=>Mode::File,Some("files")=>Mode::Files,Some("folder")=>Mode::Folder,Some("save")=>Mode::Save,_=>return Err(anyhow!("Invalid picker mode"))};
        let title=value["title"].as_str().context("Missing picker title")?.to_owned();
        let name=value["name"].as_str().context("Missing picker name")?.to_owned();
        let filters:Vec<(String,Vec<String>)>=serde_json::from_value(value["filters"].clone())?;
        ensure!(title.len()<=2048 && name.len()<=1024 && filters.len()<=16 && !title.contains('\0') && !name.contains('\0'),"Invalid picker text");
        ensure!(filters.iter().all(|(label,extensions)|label.len()<=512 && !label.contains('\0') && extensions.len()<=64 && extensions.iter().all(|s|!s.is_empty()&&s.len()<=64&&!s.contains(['\0','/','\\']))),"Invalid picker filters");
        #[cfg(windows)]
        let owner=value.get("owner").map(|v|->Result<windows::OwnerHint>{
            Ok(windows::OwnerHint{
                hwnd:v["hwnd"].as_u64().context("Invalid owner HWND")?.try_into()?,
                pid:v["pid"].as_u64().context("Invalid owner process")?.try_into()?,
            })
        }).transpose()?;
        #[cfg(unix)]
        let parent_pid=value.get("parent_pid").map(|v|->Result<u32>{
            Ok(v.as_u64().context("Invalid parent PID")?.try_into()?)
        }).transpose()?;
        Ok(Self {mode,title,name,filters,#[cfg(windows)] owner,#[cfg(unix)] parent_pid})
    }
    fn choose(self) -> Option<Vec<PathBuf>> {
        let mut dialog=rfd::FileDialog::new();
        if !self.title.is_empty(){dialog=dialog.set_title(self.title);}
        if !self.name.is_empty(){dialog=dialog.set_file_name(self.name);}
        for (label,extensions) in self.filters {
            dialog=dialog.add_filter(label,&extensions);
        }
        match self.mode {
            Mode::File=>dialog.pick_file().map(|p|vec![p]),
            Mode::Files=>dialog.pick_files(),
            Mode::Folder=>dialog.pick_folder().map(|p|vec![p]),
            Mode::Save=>dialog.save_file().map(|p|vec![p]),
        }
    }
}

/// Dispatch before opening a library, touching settings, or starting GPUI.
/// The helper inherits no library path or unit ID. Only a chooser specification
/// is sent on its private stdin, and only chosen paths return on stdout.
pub(crate) fn maybe_run_helper() -> Option<ExitCode> {
    let mut args=std::env::args_os().skip(1);
    if args.next().as_deref()!=Some(std::ffi::OsStr::new(HELPER_ARG)) {return None;}
    if args.next().is_some(){return Some(ExitCode::FAILURE);}
    let result=(||->Result<()>{
        let mut bytes=Vec::new();
        std::io::stdin().take(MAX_REQUEST as u64+1).read_to_end(&mut bytes)?;
        let request=Request::decode(&bytes)?;
        // Windows only acknowledges startup when the helper's actual native
        // dialog is visible. A wedged shell during creation hits the short
        // startup deadline rather than the human-selection deadline.
        #[cfg(windows)]
        let ready=windows::watch(request.owner.context("Native chooser owner missing")?)?;
        #[cfg(unix)]
        watch_unix_parent(request.parent_pid.context("File picker parent missing")?)?;
        #[cfg(not(windows))]
        { write_ready()?; }
        let paths=request.choose();
        #[cfg(windows)]
        ensure!(ready.load(Ordering::Acquire),"Native dialog did not appear");
        // UTF-8 Unicode works losslessly. Refuse platform strings that cannot
        // be represented instead of replacing characters in an actual path.
        let paths:Option<Vec<String>>=paths.map(|items|items.into_iter().map(|p|p.into_os_string().into_string().map_err(|_|anyhow!("Selected path cannot be represented as UTF-8"))).collect::<Result<Vec<_>>>()).transpose()?;
        let encoded=serde_json::to_vec(&json!({"paths":paths}))?;
        ensure!(encoded.len()<=MAX_RESPONSE,"File picker result exceeds limit");
        let mut stdout=std::io::stdout().lock();
        stdout.write_all(&encoded)?;
        stdout.write_all(b"\n")?;
        stdout.flush()?;
        Ok(())
    })();
    Some(if result.is_ok(){ExitCode::SUCCESS}else{ExitCode::FAILURE})
}
fn write_ready()->Result<()> {
    let mut stdout=std::io::stdout().lock();
    writeln!(stdout,"{{\"ready\":true}}")?;
    stdout.flush()?;
    Ok(())
}

// A hard parent process death drops the GUI's monitors without running Drop.
// The isolated group watcher only signals its own group when the direct
// parent changes. A manually invoked helper outside a dedicated group fails
// closed before it can open a chooser or signal anything.
#[cfg(unix)]
fn watch_unix_parent(expected:u32)->Result<()>{
    unsafe extern "C" { fn getppid()->i32; fn getpgrp()->i32; fn kill(pid:i32,signal:i32)->i32; }
    let pid=i32::try_from(std::process::id())?;
    let parent=i32::try_from(expected)?;
    ensure!(parent>1&&pid>1&&unsafe{getpgrp()}==pid&&unsafe{getppid()}==parent,"File picker parent or process group changed");
    std::thread::Builder::new().name("litshop-picker-parent".into()).spawn(move||{
        loop{
            if unsafe{getppid()}!=parent{
                if unsafe{getpgrp()}==pid{unsafe{kill(-pid,9);}}
                std::process::exit(1);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    })?;
    Ok(())
}

// Keep the actual GPUI owner enabled even while the native shell blocks.
// The native IID selector starts without modal ownership. Once its own
// top-level dialog is visible, establish an *owned* window relation and
// request foreground activation once. No repeated focus stealing, no
// disabling the owner's input. The watcher also kills only its own helper
// process if the exact reviewed owner window disappears.
#[cfg(windows)]
mod windows {
    use super::*;
    use raw_window_handle::{HasWindowHandle,RawWindowHandle};
    use std::ffi::c_void;
    type Hwnd=*mut c_void;
    const GW_OWNER:u32=4;
    const GWLP_HWNDPARENT:i32=-8;
    #[link(name="user32")]
    unsafe extern "system"{
        fn IsWindow(hwnd:Hwnd)->i32;
        fn IsWindowVisible(hwnd:Hwnd)->i32;
        fn GetWindowThreadProcessId(hwnd:Hwnd,pid:*mut u32)->u32;
        fn GetClassNameW(hwnd:Hwnd,class:*mut u16,max:i32)->i32;
        fn GetWindow(hwnd:Hwnd,cmd:u32)->Hwnd;
        #[cfg_attr(target_pointer_width="32",link_name="SetWindowLongW")]
        fn SetWindowLongPtrW(hwnd:Hwnd,index:i32,value:isize)->isize;
        fn EnumWindows(callback:unsafe extern "system" fn(Hwnd,isize)->i32,data:isize)->i32;
        fn SetForegroundWindow(hwnd:Hwnd)->i32;
        fn AllowSetForegroundWindow(pid:u32)->i32;
    }
    #[derive(Clone,Copy,Debug)]
    pub(super) struct OwnerHint{pub hwnd:usize,pub pid:u32}
    impl OwnerHint{
        pub(super) fn capture(window:&Window)->Result<Self>{
            let handle=HasWindowHandle::window_handle(window).map_err(|e|anyhow!("Native file picker owner unavailable: {e:?}"))?;
            let RawWindowHandle::Win32(raw)=handle.as_raw() else{return Err(anyhow!("Expected a Win32 file picker owner"));};
            let owner=Self{hwnd:raw.hwnd.get() as usize,pid:std::process::id()};
            ensure!(owner.valid(),"Native file picker owner changed");
            Ok(owner)
        }
        fn valid(self)->bool{
            let hwnd=self.hwnd as Hwnd;
            let mut pid=0;
            // SAFETY: only querying a handle, and PID must match the parent.
            unsafe{IsWindow(hwnd)!=0&&GetWindowThreadProcessId(hwnd,&mut pid)!=0&&pid==self.pid}
        }
    }
    pub(super) fn permit_foreground(pid:u32){unsafe{AllowSetForegroundWindow(pid);}}
    unsafe extern "system" fn find_dialog(hwnd:Hwnd,data:isize)->i32{
        let found=unsafe{&mut *(data as *mut usize)};
        let mut pid=0;
        if unsafe{GetWindowThreadProcessId(hwnd,&mut pid)}==0||pid!=std::process::id()||unsafe{IsWindowVisible(hwnd)}==0{return 1;}
        let mut class=[0u16;64];
        let n=unsafe{GetClassNameW(hwnd,class.as_mut_ptr(),class.len() as i32)};
        if n>0&&String::from_utf16_lossy(&class[..n as usize])=="#32770" {
            *found=hwnd as usize;return 0;
        }
        1
    }
    pub(super) fn watch(owner:OwnerHint)->Result<Arc<AtomicBool>>{
        ensure!(owner.valid(),"Native file picker owner closed");
        let ready=Arc::new(AtomicBool::new(false));
        let state=ready.clone();
        std::thread::Builder::new().name("litshop-picker-window".into()).spawn(move||{
            loop{
                if !owner.valid(){std::process::exit(1);}
                if !state.load(Ordering::Acquire){
                    let mut found=0usize;
                    unsafe{EnumWindows(find_dialog,(&mut found as *mut usize) as isize);}
                    if found!=0{
                        let hwnd=found as Hwnd;
                        let mut pid=0;
                        // Recheck exact identity before any ownership change.
                        if owner.valid()&&unsafe{GetWindowThreadProcessId(hwnd,&mut pid)}!=0&&pid==std::process::id(){
                            unsafe {
                                if GetWindow(hwnd,GW_OWNER).is_null(){
                                    SetWindowLongPtrW(hwnd,GWLP_HWNDPARENT,owner.hwnd as isize);
                                }
                                SetForegroundWindow(hwnd);
                            }
                            if write_ready().is_err(){std::process::exit(1);}
                            state.store(true,Ordering::Release);
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        })?;
        Ok(ready)
    }
}
type Selection=Option<Vec<PathBuf>>;
fn decode_result(line: &[u8], mode: Mode) -> Result<Selection> {
    let value:Value=serde_json::from_slice(line)?;
    let paths=value.get("paths").context("Invalid picker response")?;
    if paths.is_null(){return Ok(None);}
    let paths:Vec<String>=serde_json::from_value(paths.clone())?;
    ensure!(!paths.is_empty() && paths.len()<=4096 && (mode==Mode::Files||paths.len()==1),"Invalid picker selection count");
    ensure!(paths.iter().all(|p|!p.contains('\0')&&PathBuf::from(p).is_absolute()),"Invalid picker path");
    Ok(Some(paths.into_iter().map(PathBuf::from).collect()))
}
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            // A chooser backend can spawn zenity/kdialog. The helper starts
            // in its own dedicated process group. Signal only that group,
            // while its leader PID is still reserved by our unreaped child.
            // This cannot kill the GUI's process group or another chooser.
            unsafe extern "C" { fn kill(pid:i32,signal:i32)->i32; }
            if let Ok(pid)=i32::try_from(self.0.id()) {
                if pid>1 { unsafe { kill(-pid,9); } }
            }
        }
        let _=self.0.kill();
        let _=self.0.wait();
    }
}
fn run_helper(request: Request, cancel: Arc<AtomicBool>) -> Result<Selection> {
    if cancel.load(Ordering::Acquire){return Ok(None);}
    let bytes=request.encode()?;
    let mut command=Command::new(std::env::current_exe()?);
    command.arg(HELPER_ARG).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Same GUI-subsystem executable, and explicit CREATE_NO_WINDOW.
        command.creation_flags(0x0800_0000);
    }
    let mut child=ChildGuard(command.spawn().context("Could not start isolated file picker")?);
    #[cfg(windows)]
    windows::permit_foreground(child.0.id());
    let mut input=child.0.stdin.take().context("File picker input unavailable")?;
    let output=child.0.stdout.take().context("File picker output unavailable")?;
    // Both pipes are bounded and asynchronously drained. A stalled helper
    // cannot block the supervisor while the startup timer or cancellation runs.
    std::thread::spawn(move||{let _=input.write_all(&bytes);});
    let (tx,rx)=mpsc::sync_channel(2);
    std::thread::spawn(move||{
        let mut reader=BufReader::new(output);
        for _ in 0..2 {
            let mut line=Vec::new();
            let result=reader.by_ref().take(MAX_RESPONSE as u64+1).read_until(b'\n',&mut line)
                .map_err(anyhow::Error::from).and_then(|n|{
                    ensure!(n>0&&n<=MAX_RESPONSE&&line.last()==Some(&b'\n'),"File picker closed or returned an invalid response");
                    Ok(line)
                });
            let finished=result.is_err();
            if tx.send(result).is_err()||finished {break;}
        }
    });
    wait_result(rx,request.mode,&cancel,STARTUP_LIMIT,DIALOG_LIMIT)
}
fn wait_result(rx:mpsc::Receiver<Result<Vec<u8>>>,mode:Mode,cancel:&AtomicBool,startup:Duration,dialog:Duration)->Result<Selection>{
    let mut ready=false;
    let mut deadline=Instant::now()+startup;
    loop {
        if cancel.load(Ordering::Acquire){return Ok(None);}
        if Instant::now()>=deadline{
            return Err(anyhow!(if ready{"File picker did not complete; retry"}else{"File picker did not start; retry"}));
        }
        match rx.recv_timeout(POLL) {
            Ok(result)=>{
                let line=result?;
                if !ready {
                    let v:Value=serde_json::from_slice(&line)?;
                    ensure!(v==json!({"ready":true}),"File picker startup failed");
                    ready=true;
                    deadline=Instant::now()+dialog;
                } else {
                    if cancel.load(Ordering::Acquire){return Ok(None);}
                    return decode_result(&line,mode);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout)=>{},
            Err(mpsc::RecvTimeoutError::Disconnected)=>return Err(anyhow!("File picker closed unexpectedly; retry")),
        }
    }
}

#[derive(Default)]
struct Generation{
    cancelled:AtomicBool,
    manual:AtomicBool,
    worker_cancel:Arc<AtomicBool>,
}
impl Generation{
    fn stop(&self){self.cancelled.store(true,Ordering::Release);self.worker_cancel.store(true,Ordering::Release);}
    fn use_manual(&self){self.manual.store(true,Ordering::Release);self.worker_cancel.store(true,Ordering::Release);}
}
#[derive(Default)]
struct Generations(Mutex<HashMap<u64,Arc<Generation>>>);
impl Generations {
    fn begin(&self,id:u64)->Arc<Generation>{
        let token=Arc::new(Generation::default());
        if let Some(previous)=self.0.lock().unwrap_or_else(|x|x.into_inner()).insert(id,token.clone()){
            previous.stop();
        }
        token
    }
    fn is_current(&self,id:u64,token:&Arc<Generation>)->bool{
        !token.cancelled.load(Ordering::Acquire)&&self.0.lock().unwrap_or_else(|x|x.into_inner()).get(&id).is_some_and(|t|Arc::ptr_eq(t,token))
    }
    fn take(&self,id:u64,token:&Arc<Generation>)->bool{
        let mut map=self.0.lock().unwrap_or_else(|x|x.into_inner());
        if map.get(&id).is_some_and(|t|Arc::ptr_eq(t,token)){
            map.remove(&id);
            !token.cancelled.load(Ordering::Acquire)
        }else{false}
    }
    fn cancel(&self,id:u64){
        if let Some(token)=self.0.lock().unwrap_or_else(|x|x.into_inner()).remove(&id){
            token.stop();
        }
    }
    fn manual(&self,id:u64){
        if let Some(token)=self.0.lock().unwrap_or_else(|x|x.into_inner()).get(&id) {
            token.use_manual();
        }
    }
}
fn generations()->&'static Generations { static VALUE:OnceLock<Generations>=OnceLock::new();VALUE.get_or_init(Generations::default) }
struct Ticket { window:u64, token:Arc<Generation> }
impl Drop for Ticket {
    fn drop(&mut self){self.token.stop();generations().take(self.window,&self.token);}
}
fn id(window:&Window)->u64{window.window_handle().window_id().as_u64()}
pub(crate) fn cancel(window:&Window){generations().cancel(id(window));}
pub(crate) fn use_manual(window:&Window){generations().manual(id(window));}
pub(crate) fn active(window:&Window)->bool{
    generations().0.lock().unwrap_or_else(|x|x.into_inner()).contains_key(&id(window))
}
pub(crate) fn manual_available(window:&Window)->bool{
    generations().0.lock().unwrap_or_else(|x|x.into_inner()).get(&id(window))
        .is_some_and(|token|!token.manual.load(Ordering::Acquire))
}
fn localized(zh:&'static str,en:&'static str)->&'static str{
    match crate::i18n::locale(){crate::i18n::Locale::ZhCn=>zh,crate::i18n::Locale::EnUs=>en}
}
pub(crate) fn cancel_label()->&'static str {localized("取消文件选择窗口","Cancel file chooser")}
pub(crate) fn cancelled_label()->&'static str {localized("已取消文件选择","File chooser cancelled")}
pub(crate) fn manual_label()->&'static str {localized("输入绝对路径","Enter an absolute path")}
pub(crate) fn manual_action()->crate::i18n::ActionText{
    crate::i18n::ActionText{label:localized("路径","Path").into(),full:manual_label().into(),selected:false}
}

fn parse_manual_paths(input:&str,mode:Mode)->Result<Vec<PathBuf>>{
    ensure!(input.len()<=MAX_RESPONSE,"{}",localized("路径过长","Path input too long"));
    let paths=input.lines().filter(|s|!s.is_empty()).map(str::to_owned).collect::<Vec<_>>();
    let selection=decode_result(&serde_json::to_vec(&json!({"paths":paths}))?,mode)?;
    selection.context("Expected selected paths")
}
struct ManualPrompt {
    request:Request,
    explanation:String,
    input:gpui::Entity<gpui_component::input::InputState>,
    tx:Option<mpsc::SyncSender<Selection>>,
    error:Option<String>,
}
impl gpui::Render for ManualPrompt {
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl gpui::IntoElement {
        use gpui::{div,prelude::*,px};
        use crate::native_theme::rgb;
        use gpui_component::input::Input;
        use super::muted;
        use crate::design_system as ds;
        let prompt=if self.request.title.is_empty(){manual_label().to_owned()}else{self.request.title.clone()};
        let filter=self.request.filters.iter().flat_map(|(_,ext)|ext.iter().cloned()).collect::<Vec<_>>().join(", ");
        let body=div().id("file-picker-manual-body").flex_1().min_h_0().min_w_0()
            .overflow_y_scroll().p_3().flex().flex_col().gap_2()
            .children((!self.explanation.is_empty()).then(||muted(self.explanation.clone())))
            .children((self.request.mode==Mode::Files).then(||muted(localized("每行输入一个绝对路径","Enter one absolute path per line"))))
            .children((!filter.is_empty()).then(||muted(filter)))
            .children((!self.request.name.is_empty()).then(||muted(self.request.name.clone())))
            .child(Input::new(&self.input))
            .children(self.error.as_ref().map(|e|div().text_sm().text_color(rgb(0xB42318)).child(e.clone())))
            ;
        div().size_full().min_h_0().min_w_0().flex().flex_col().bg(rgb(ds::SURFACE))
            .child(crate::window_chrome::standalone_header_with_icon(window,prompt,"folder-open",false,false))
            .child(body)
            .child(div().w_full().flex_shrink_0().flex().items_center().justify_end().gap_2()
                .px_3().py_2().border_t_1().border_color(rgb(ds::LINE))
                .child(ds::dialog_button("file-picker-manual-cancel",crate::i18n::action("package-path-cancel")).on_click(cx.listener(|this,_,window,_|{
                    if let Some(tx)=this.tx.take(){let _=tx.send(None);}
                    window.remove_window();
                })))
                .child(ds::dialog_button("file-picker-manual-confirm",crate::i18n::ActionText{
                    label:localized("确定","OK").into(),full:localized("使用输入的路径","Use entered path").into(),selected:false
                }).on_click(cx.listener(|this,_,window,cx|{
                    match parse_manual_paths(this.input.read(cx).value().as_ref(),this.request.mode){
                        Ok(paths)=>{
                            if let Some(tx)=this.tx.take(){let _=tx.send(Some(paths));}
                            window.remove_window();
                        }
                        Err(e)=>{this.error=Some(format!("{e:#}"));cx.notify();}
                    }
                }))))
    }
}
fn manual_prompt(request:Request,explanation:String,tx:mpsc::SyncSender<Selection>,owner:&Window,cx:&mut gpui::App)->Result<gpui::AnyWindowHandle>{
    use gpui::{Bounds,WindowBounds,WindowOptions,px,size};
    use gpui_component::input::InputState;
    let multi=request.mode==Mode::Files;
    let (height,min_height)=if multi{(390.,330.)}else{(240.,190.)};
    let title=if request.title.is_empty(){manual_label().to_owned()}else{request.title.clone()};
    let display=owner.display(cx);
    let display_id=display.as_ref().map(|d|d.id());
    let mut bounds=Bounds::centered(display_id,size(px(620.),px(height)),cx);
    if let Some(monitor)=display{
        let host=owner.bounds();let screen=monitor.bounds();
        bounds.origin.x=(host.center().x-bounds.size.width/2.).max(screen.origin.x)
            .min((screen.origin.x+screen.size.width-bounds.size.width).max(screen.origin.x));
        bounds.origin.y=(host.center().y-bounds.size.height/2.).max(screen.origin.y)
            .min((screen.origin.y+screen.size.height-bounds.size.height).max(screen.origin.y));
    }
    let handle=cx.open_window(WindowOptions{
        window_bounds:Some(WindowBounds::Windowed(bounds)),
        window_min_size:Some(size(px(500.),px(min_height))),
        display_id,
        is_minimizable:false,
        titlebar:Some(crate::window_chrome::titlebar(title)),
        ..Default::default()
    },move|window,cx|{
        let view=cx.new(|cx|{
            let input=cx.new(|cx|InputState::new(window,cx).multi_line(request.mode==Mode::Files).rows(if request.mode==Mode::Files{4}else{1}).placeholder(manual_label()));
            ManualPrompt{request,explanation,input,tx:Some(tx),error:None}
        });
        cx.new(|cx|crate::native_theme::root(view,window,cx))
    })?;
    Ok(handle.into())
}

/// Results cannot outlive the specific window incarnation or a newer picker.
/// Callers additionally compare their operation's immutable target snapshot.
pub(crate) fn request<T:'static>(
    request:Request,window:&mut Window,cx:&mut Context<T>,
    finish:impl FnOnce(&mut T,Result<Selection>,&mut Window,&mut Context<T>)+'static,
)->Result<()>{
    #[cfg(windows)]
    let request={let mut request=request;request.owner=Some(windows::OwnerHint::capture(window)?);request};
    #[cfg(unix)]
    let request={let mut request=request;request.parent_pid=Some(std::process::id());request};
    let id=id(window);
    let token=generations().begin(id);
    let ticket=Ticket{window:id,token:token.clone()};
    let manual_request=request.clone();
    let (tx,rx)=mpsc::sync_channel(1);
    let worker_cancel=token.worker_cancel.clone();
    std::thread::Builder::new().name("litshop-file-picker".into()).spawn(move||{
        let _=tx.send(run_helper(request,worker_cancel));
    })?;
    let executor=cx.background_executor().clone();
    cx.spawn_in(window,async move|weak,cx|{
        let mut result=loop {
            if !generations().is_current(id,&ticket.token)||weak.upgrade().is_none()||cx.update(|_,_|()).is_err(){return;}
            if ticket.token.manual.load(Ordering::Acquire){break Err(anyhow!("{}",manual_label()));}
            match rx.try_recv(){
                Ok(r)=>break r,
                Err(mpsc::TryRecvError::Disconnected)=>break Err(anyhow!("File picker supervisor stopped unexpectedly")),
                Err(mpsc::TryRecvError::Empty)=>executor.timer(POLL).await,
            }
        };
        if let Err(error)=&result{
            // A failed native backend (or an explicit manual request) still
            // permits the user to enter the exact path without shell APIs.
            // The same owner generation and operation guards remain active.
            ticket.token.use_manual();
            let (tx,rx)=mpsc::sync_channel(1);
            match cx.update(|owner,app|manual_prompt(manual_request,format!("{error:#}"),tx,owner,app)){
                Ok(Ok(handle))=>{
                    let deadline=Instant::now()+DIALOG_LIMIT;
                    result=loop{
                        if !generations().is_current(id,&ticket.token)||weak.upgrade().is_none()
                            ||cx.update(|_,_|()).is_err()||Instant::now()>=deadline {
                            let _=handle.update(cx,|_,window,_|window.remove_window());
                            return;
                        }
                        match rx.try_recv(){
                            Ok(paths)=>break Ok(paths),
                            Err(mpsc::TryRecvError::Disconnected)=>break Ok(None),
                            Err(mpsc::TryRecvError::Empty)=>executor.timer(POLL).await,
                        }
                    };
                }
                Ok(Err(e))=>{result=Err(e.context("Could not open manual path input"));},
                Err(_)=>return,
            }
        }
        if !generations().take(id,&ticket.token){return;}
        let _=cx.update(|window,app|{let _=weak.update(app,|this,cx|finish(this,result,window,cx));});
    }).detach();
    cx.notify();
    Ok(())
}

use super::Workbench;
impl Workbench {
    pub(crate) fn pick_paths(
        &mut self, request:Request, window:&mut Window,cx:&mut Context<Self>,
        finish:impl FnOnce(&mut Self,Vec<PathBuf>,&mut Window,&mut Context<Self>)->Result<()>+'static
    )->Result<()>{
        let target=(self.root.clone(),self.selected.clone(),self.item.as_ref().map(|i|i.revision),self.mode,self.picker_epoch);
        crate::file_picker::request(request,window,cx,move|this,result,window,cx|{
            let now=(this.root.clone(),this.selected.clone(),this.item.as_ref().map(|i|i.revision),this.mode,this.picker_epoch);
            let outcome=match result {
                Ok(Some(paths)) if now==target=>finish(this,paths,window,cx),
                Ok(Some(_))=>Err(anyhow!("File picker selection expired: the workbench has changed. Please retry.")),
                Ok(None)=>Ok(()),
                Err(e)=>Err(e),
            };
            if let Err(e)=outcome{this.report(Err(e),"");}
            cx.notify();
        })
    }
    pub(crate) fn pick_path(
        &mut self, request:Request,window:&mut Window,cx:&mut Context<Self>,
        finish:impl FnOnce(&mut Self,PathBuf,&mut Window,&mut Context<Self>)->Result<()>+'static
    )->Result<()>{
        self.pick_paths(request,window,cx,move|this,mut paths,window,cx|{
            ensure!(paths.len()==1,"Expected one path");
            finish(this,paths.remove(0),window,cx)
        })
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn new_generation_cancels_only_its_window_and_old_reply_cannot_consume_new_ticket(){
        let g=Generations::default();let old=g.begin(1);let other=g.begin(2);let new=g.begin(1);
        assert!(old.cancelled.load(Ordering::Acquire));assert!(old.worker_cancel.load(Ordering::Acquire));assert!(!g.take(1,&old));assert!(g.is_current(1,&new));
        assert!(g.is_current(2,&other));g.cancel(1);assert!(!g.take(1,&new));assert!(g.take(2,&other));
    }
    #[test]
    fn explicit_manual_mode_cancels_helper_without_discarding_review_generation(){
        let g=Generations::default();
        let token=g.begin(1);
        g.manual(1);
        assert!(token.manual.load(Ordering::Acquire));
        assert!(token.worker_cancel.load(Ordering::Acquire));
        assert!(g.is_current(1,&token));
        let path=if cfg!(windows){"C:\\資料\\实验.pdf"}else{"/資料/实验.pdf"};
        assert_eq!(parse_manual_paths(path,Mode::File).unwrap(),vec![PathBuf::from(path)]);
        assert!(parse_manual_paths("relative",Mode::File).is_err());
        assert!(parse_manual_paths(&format!("{path}\n{path}"),Mode::File).is_err());
    }
    #[test]
    fn protocol_rejects_bad_paths_and_preserves_unicode(){
        let req=Request::save().title("保存实验").filter("PDF",&["pdf"]).name("实验.pdf");
        assert_eq!(Request::decode(&req.encode().unwrap()).unwrap().name,"实验.pdf");
        let path=if cfg!(windows){"C:\\資料\\实验.pdf"}else{"/資料/实验.pdf"};
        let raw=serde_json::to_vec(&json!({"paths":[path]})).unwrap();
        assert_eq!(decode_result(&raw,Mode::Save).unwrap(),Some(vec![PathBuf::from(path)]));
        assert!(decode_result(br#"{"paths":["relative"]}"#,Mode::File).is_err());
        assert!(decode_result(br#"{"paths":[]}"#,Mode::File).is_err());
        assert_eq!(decode_result(br#"{"paths":null}"#,Mode::File).unwrap(),None);
    }
    #[cfg(windows)]
    #[test]
    fn picker_preserves_verbatim_dos_and_unc_authority(){
        for path in [r"\\?\C:\資料\实验.pdf",r"\\?\UNC\server\share\实验.pdf"] {
            let raw=serde_json::to_vec(&json!({"paths":[path]})).unwrap();
            let selected=decode_result(&raw,Mode::File).unwrap().unwrap();
            assert_eq!(selected[0],PathBuf::from(path));
            assert_ne!(crate::path_display::visible_path(&selected[0]),path);
        }
    }
    #[test]
    fn helper_wait_errors_on_exit_timeout_and_cancellation(){
        let cancel=AtomicBool::new(false);let (tx,rx)=mpsc::channel();drop(tx);
        assert!(wait_result(rx,Mode::File,&cancel,Duration::from_millis(5),POLL).is_err());
        let (_tx,rx)=mpsc::channel();
        assert!(wait_result(rx,Mode::File,&cancel,Duration::from_millis(5),POLL).is_err());
        let (tx,rx)=mpsc::channel();tx.send(Ok(b"{\"ready\":true}\n".to_vec())).unwrap();
        assert!(wait_result(rx,Mode::File,&cancel,POLL,Duration::from_millis(5)).is_err());
        cancel.store(true,Ordering::Release);let (_tx,rx)=mpsc::channel();
        assert_eq!(wait_result(rx,Mode::File,&cancel,POLL,POLL).unwrap(),None);
    }
    #[cfg(target_os="linux")]
    #[test]
    fn helper_guard_terminates_its_own_unix_group_including_dialog_child(){
        use std::os::unix::process::CommandExt;
        let mut cmd=Command::new("/bin/sh");
        cmd.args(["-c","sleep 60 & echo $!; wait"]).process_group(0).stdout(Stdio::piped());
        let mut child=ChildGuard(cmd.spawn().unwrap());
        let mut reader=BufReader::new(child.0.stdout.take().unwrap());
        let mut line=String::new();
        reader.read_line(&mut line).unwrap();
        let pid:u32=line.trim().parse().unwrap();
        // Ensure the subordinate exists before terminating our own child group.
        assert!(std::path::Path::new(&format!("/proc/{pid}/stat")).exists());
        drop(child);
        let limit=Instant::now()+Duration::from_secs(2);
        loop{
            match std::fs::read_to_string(format!("/proc/{pid}/stat")){
                Ok(stat) if stat.rsplit_once(") ").is_some_and(|(_,s)|s.starts_with('Z')||s.starts_with('X'))=>break,
                Err(e) if e.kind()==std::io::ErrorKind::NotFound=>break,
                _=>{}
            }
            assert!(Instant::now()<limit,"owned subordinate still running");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    #[test]
    fn helper_wait_handles_cancel_response_and_bad_handshake(){
        let cancel=AtomicBool::new(false);let (tx,rx)=mpsc::channel();
        tx.send(Ok(b"{\"ready\":true}\n".to_vec())).unwrap();
        tx.send(Ok(b"{\"paths\":null}\n".to_vec())).unwrap();
        assert_eq!(wait_result(rx,Mode::File,&cancel,POLL,POLL).unwrap(),None);
        let (tx,rx)=mpsc::channel();tx.send(Ok(b"{}\n".to_vec())).unwrap();
        assert!(wait_result(rx,Mode::File,&cancel,POLL,POLL).is_err());
    }
}
