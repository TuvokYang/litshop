//! Owner-only device snapshot preference. No workspace mount, migration,
//! installation, or agent authority is acquired by opening this dialog.
use crate::{design_system as ds, file_picker, i18n, native_theme::rgb, owned_dialog::{self,DialogOwner,DialogSpec}};
use anyhow::{ensure, Result};
use gpui::{div, px, Context, Div, Entity, IntoElement, Render, Window, prelude::*};
use gpui_component::{button::Button, input::{Input, InputState}, menu::{DropdownMenu, PopupMenuItem}, Disableable, Sizable};
use litshop_research::{
    layerfs_snapshot_backend::{self as layerfs, Candidate, WslStatus, WSL_INSTALL_URL},
    workspace_snapshot_settings::{LayerFsEndpoint, SnapshotPreference, SnapshotSettings},
};
use std::{cell::Cell, path::PathBuf, rc::Rc};

fn candidate(endpoint: &LayerFsEndpoint) -> Candidate {
    match endpoint {
        LayerFsEndpoint::Native { executable } => Candidate::Native { executable: executable.clone() },
        LayerFsEndpoint::Wsl { distro, executable, linux_home } => Candidate::Wsl {
            distro: distro.clone(), executable: executable.clone(), linux_home: linux_home.clone(),
        },
    }
}
fn status_key(status: &WslStatus) -> &'static str {
    match status {
        WslStatus::NotWindows => "snapshot.settings.not-windows",
        WslStatus::Missing => "snapshot.settings.wsl-missing",
        WslStatus::NeedsRestart => "snapshot.settings.wsl-restart",
        WslStatus::NoWsl2Distribution => "snapshot.settings.wsl-no-distro",
        WslStatus::Ready(_) => "snapshot.settings.wsl-ready",
        WslStatus::CheckFailed => "snapshot.settings.wsl-failed",
    }
}
fn needs_install(status: &WslStatus) -> bool {
    matches!(status, WslStatus::Missing | WslStatus::NeedsRestart | WslStatus::NoWsl2Distribution)
}

pub(crate) fn open<T: 'static>(window: &mut Window, cx: &mut Context<T>) -> Result<()> {
    owned_dialog::open(window,cx,DialogSpec::new(i18n::text("snapshot.settings.title"), 510., 362.)
        .min_size(420., 274.).icon("settings"), SettingsDialog::<T>::new)?;
    Ok(())
}
struct SettingsDialog<T: 'static> {
    owner: DialogOwner<T>, loaded: Option<SnapshotSettings>, layerfs: bool,
    executable: Entity<InputState>, home: Entity<InputState>, distro: String,
    wsl: Option<WslStatus>, verified: Option<(LayerFsEndpoint,String)>,
    busy: bool, saving: Rc<Cell<bool>>, notice: Option<&'static str>,
}
impl<T: 'static> SettingsDialog<T> {
    fn new(owner: DialogOwner<T>,window:&mut Window,cx:&mut Context<Self>)->Self {
        let executable=cx.new(|cx|InputState::new(window,cx).placeholder(if cfg!(windows){"/usr/bin/layerfs"}else{"/usr/local/bin/layerfs"}));
        let home=cx.new(|cx|InputState::new(window,cx).placeholder("/home/.../.layerfs"));
        let saving=Rc::new(Cell::new(false)); let veto=saving.clone();
        window.on_window_should_close(cx,move|window,cx|{
            if veto.get(){return false} file_picker::cancel(window);
            owned_dialog::prepare_child_close(window,cx)
        });
        for field in [&executable,&home] {
            cx.subscribe(field,|this,_,event,cx|{
                if matches!(event,gpui_component::input::InputEvent::Change) {this.verified=None;cx.notify();}
            }).detach();
        }
        let load=cx.background_executor().spawn(async move {SnapshotSettings::load_device()});
        cx.spawn_in(window,async move|weak,cx|{
            let result=load.await;
            let _=cx.update(|window,app|{let _=weak.update(app,|this,cx|{
                this.busy=false;
                match result {
                    Ok(s)=>{
                        if let SnapshotPreference::LayerFs{endpoint}=&s.preference{
                            this.layerfs=true;
                            match endpoint {
                                LayerFsEndpoint::Native{executable}=>{
                                    let value=executable.to_string_lossy().into_owned();
                                    this.executable.update(cx,|state,cx|state.set_value(value,window,cx));
                                },
                                LayerFsEndpoint::Wsl{distro,executable,linux_home}=>{
                                    this.distro=distro.clone();
                                    this.executable.update(cx,|state,cx|state.set_value(executable.clone(),window,cx));
                                    this.home.update(cx,|state,cx|state.set_value(linux_home.clone(),window,cx));
                                },
                            }
                        }
                        this.loaded=Some(s);
                        if cfg!(windows)&&this.layerfs {this.check_wsl(false,window,cx);}
                    },
                    Err(_)=>this.notice=Some("snapshot.settings.load-failed"),
                }
                cx.notify();
            });});
        }).detach();
        Self{owner,loaded:None,layerfs:false,executable,home,distro:String::new(),wsl:None,verified:None,busy:true,saving,notice:None}
    }
    fn close(&self,window:&mut Window,cx:&mut Context<Self>){
        if self.saving.get(){return}
        window.defer(cx,|window,cx|{file_picker::cancel(window);if owned_dialog::prepare_child_close(window,cx){window.remove_window();}});
    }
    fn choose(&mut self,layerfs:bool,window:&mut Window,cx:&mut Context<Self>){
        if self.busy||self.loaded.is_none()||!self.owner.is_current(cx){return}
        self.layerfs=layerfs;self.verified=None;self.notice=None;
        if cfg!(windows)&&layerfs{self.check_wsl(true,window,cx);}
        cx.notify();
    }
    fn check_wsl(&mut self,prompt_install:bool,window:&mut Window,cx:&mut Context<Self>){
        if self.busy||!self.layerfs||!self.owner.is_current(cx){return}
        self.busy=true;self.wsl=None;self.verified=None;
        let work=cx.background_executor().spawn(async move{layerfs::probe_wsl()});
        cx.spawn_in(window,async move|weak,cx|{
            let status=work.await;
            let _=cx.update(|window,app|{let _=weak.update(app,|this,cx|{
                this.busy=false;
                let install=needs_install(&status);
                if let WslStatus::Ready(rows)=&status {
                    if !rows.contains(&this.distro){this.distro=if rows.len()==1{rows[0].clone()}else{String::new()};}
                } else {this.distro.clear();}
                this.wsl=Some(status);cx.notify();
                if install&&prompt_install&&this.owner.is_current(cx)&&cx.active_window().is_some_and(|h|h.window_id()==window.window_handle().window_id()){
                    this.install_help(window,cx);
                }
            });});
        }).detach();cx.notify();
    }
    fn install_help(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let Some(status)=self.wsl.as_ref().filter(|status|needs_install(status))else{return};
        let message=status_key(status);
        let opened=owned_dialog::open(window,cx,DialogSpec::new(i18n::text("snapshot.settings.wsl-install"),460.,230.)
            .min_size(400.,200.).icon("download"),move|_owner,_,_|InstallHelp{message});
        if opened.is_err(){ self.notice=Some("snapshot.settings.help-failed");cx.notify(); }
    }
    fn endpoint(&self,cx:&Context<Self>)->Result<LayerFsEndpoint>{
        ensure!(self.layerfs,"No LayerFS selected");
        let executable=self.executable.read(cx).value().to_string();
        let result=if cfg!(windows){
            ensure!(matches!(&self.wsl,Some(WslStatus::Ready(rows)) if rows.contains(&self.distro)),"WSL2 distribution is not verified");
            LayerFsEndpoint::Wsl{distro:self.distro.clone(),executable,linux_home:self.home.read(cx).value().to_string()}
        }else{LayerFsEndpoint::Native{executable:PathBuf::from(executable)}};
        result.validate()?;Ok(result)
    }
    fn browse(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.busy||cfg!(windows)||file_picker::active(window){return}
        if file_picker::request(file_picker::Request::file().title(i18n::text("snapshot.settings.executable")),window,cx,
            |this,result,window,cx|{
                if !this.owner.is_current(cx)||this.busy{return}
                match result{
                    Ok(Some(paths))=>if let Some(path)=paths.first(){if let Some(path)=path.to_str(){this.executable.update(cx,|s,cx|s.set_value(path.to_owned(),window,cx));}},
                    Ok(None)=>{},Err(_)=>this.notice=Some("snapshot.settings.probe-failed"),
                }
                this.verified=None;cx.notify();
            }).is_err(){self.notice=Some("snapshot.settings.probe-failed");cx.notify();}
    }
    fn check(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.busy||file_picker::active(window)||!self.owner.is_current(cx){return}
        let Ok(endpoint)=self.endpoint(cx)else{self.notice=Some("snapshot.settings.invalid");cx.notify();return};
        self.busy=true;self.notice=None;self.verified=None;
        let job_endpoint=endpoint.clone();
        let job=cx.background_executor().spawn(async move{layerfs::probe(&candidate(&job_endpoint)).map(|p|p.version)});
        cx.spawn_in(window,async move|weak,cx|{
            let result=job.await;
            let _=cx.update(|_,app|{let _=weak.update(app,|this,cx|{
                this.busy=false;
                match result{Ok(version) if this.endpoint(cx).ok().as_ref()==Some(&endpoint)=>this.verified=Some((endpoint,version)),_=>this.notice=Some("snapshot.settings.probe-failed")};cx.notify();
            });});
        }).detach();cx.notify();
    }
    fn apply(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.busy||file_picker::active(window)||!self.owner.is_current(cx){return}
        let Some(old)=self.loaded.clone()else{return};
        let preference=if self.layerfs{
            let Ok(endpoint)=self.endpoint(cx)else{return};
            if !self.verified.as_ref().is_some_and(|(verified,_)|verified==&endpoint){return}
            SnapshotPreference::LayerFs{endpoint}
        }else{SnapshotPreference::Native};
        if old.preference==preference{self.close(window,cx);return}
        self.busy=true;self.saving.set(true);self.notice=None;
        let job=cx.background_executor().spawn(async move{
            // Recheck the exact owner-reviewed executable, not a PATH lookup,
            // before persisting that preference. Probe ≠ execution admission.
            if let SnapshotPreference::LayerFs{endpoint}=&preference{layerfs::probe(&candidate(endpoint))?;}
            old.save_device(preference)
        });
        cx.spawn_in(window,async move|weak,cx|{
            let result=job.await;let _=cx.update(|window,app|{let _=weak.update(app,|this,cx|{
                this.busy=false;this.saving.set(false);
                match result{Ok(s)=>{this.loaded=Some(s);this.close(window,cx)},Err(_)=>{this.verified=None;this.notice=Some("snapshot.settings.save-failed");cx.notify();}}
            });});
        }).detach();cx.notify();
    }
}
fn field(label:&'static str,value:impl IntoElement)->Div{
    div().w_full().min_w_0().flex().items_center().gap_2()
        .child(div().w(px(100.)).flex_shrink_0().text_color(rgb(ds::MUTED)).text_sm().child(i18n::text(label)))
        .child(div().flex_1().min_w_0().child(value))
}
impl<T:'static> Render for SettingsDialog<T>{
    fn render(&mut self,_window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let busy=self.busy||self.loaded.is_none();
        let applicable=!busy&&(!self.layerfs||self.endpoint(cx).ok().is_some_and(|v|self.verified.as_ref().is_some_and(|(r,_)|r==&v)));
        let choices=div().flex().gap_2().items_center().children([false,true].into_iter().map(|selected|{
            let active=selected==self.layerfs;
            div().id(if selected{"snapshot-backend-layerfs"}else{"snapshot-backend-native"}).h(px(30.)).px_3().flex().items_center().gap_2().rounded_md().border_1().border_color(rgb(if active{ds::MUTED}else{ds::LINE}))
                .when(active,|d|d.bg(rgb(ds::SIDEBAR))).when(!busy,|d|d.cursor_pointer().hover(|d|d.bg(rgb(ds::HOVER))))
                .child(ds::icon(if active{"check"}else{"folder"},ds::MUTED,15.))
                .child(if selected{"LayerFS"}else{"Native"})
                .on_click(cx.listener(move|this,_,window,cx|this.choose(selected,window,cx)))
        }));
        let mut form=div().id("snapshot-settings-body").w_full().flex_1().min_h_0().overflow_y_scroll().flex().flex_col().p_3().gap_3().text_sm()
            .child(field("snapshot.settings.backend",choices))
            .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("snapshot.settings.future-only")));
        if self.layerfs {
            if cfg!(windows){
                let status=self.wsl.as_ref().map(status_key).unwrap_or(if self.busy{"snapshot.settings.checking"}else{"snapshot.settings.wsl-unchecked"});
                form=form.child(field("snapshot.settings.wsl",div().flex().min_w_0().gap_2().items_center()
                    .child(div().flex_1().min_w_0().text_sm().child(i18n::text(status)))
                    .children(self.wsl.as_ref().is_some_and(needs_install).then(||Button::new("snapshot-wsl-install").small().outline().disabled(busy).label(i18n::compact("snapshot.settings.wsl-install")).on_click(cx.listener(|this,_,w,cx|this.install_help(w,cx)))))
                    .child(Button::new("snapshot-wsl-recheck").small().outline().disabled(busy).label(i18n::compact("snapshot.settings.recheck")).on_click(cx.listener(|this,_,w,cx|this.check_wsl(true,w,cx))))));
                if let Some(WslStatus::Ready(rows))=&self.wsl{
                    let weak=cx.weak_entity();let rows=rows.clone();
                    form=form.child(field("snapshot.settings.distro",Button::new("snapshot-wsl-distro").small().outline().disabled(busy)
                        .label(if self.distro.is_empty(){i18n::text("snapshot.settings.choose-distro").to_owned()}else{self.distro.clone()})
                        .dropdown_menu(move|menu,_,_|{
                            let mut menu=menu;for distro in &rows {let weak=weak.clone();let distro=distro.clone();menu=menu.item(PopupMenuItem::new(distro.clone()).on_click(move|_,_,cx|{let _=weak.update(cx,|this,cx|{if !this.busy{this.distro=distro.clone();this.verified=None;cx.notify();}});}));}menu
                        })))
                        .child(field("snapshot.settings.home",Input::new(&self.home).disabled(busy)));
                }
            }
            let endpoint_ready=!cfg!(windows)||matches!(&self.wsl,Some(WslStatus::Ready(_)));
            if endpoint_ready{
                form=form.child(field("snapshot.settings.executable",div().flex().gap_2().items_center().min_w_0()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.executable).disabled(busy)))
                    .children((!cfg!(windows)).then(||Button::new("snapshot-executable-browse").small().outline().label(i18n::compact("agent.browse")).disabled(busy).on_click(cx.listener(|this,_,w,cx|this.browse(w,cx)))))))
                    .child(div().flex().items_center().justify_end().gap_2()
                        .children(self.verified.as_ref().map(|(_,version)|div().text_xs().text_color(rgb(ds::MUTED)).child(format!("{} · {version}",i18n::text("snapshot.settings.verified")))))
                        .child(Button::new("snapshot-layerfs-guide").small().outline().label(i18n::compact("snapshot.settings.docs")).on_click(cx.listener(|_,_,_,cx|cx.open_url(layerfs::INSTALL_GUIDE_URL))))
                        .child(Button::new("snapshot-probe").small().outline().disabled(busy).label(i18n::compact("snapshot.settings.check")).on_click(cx.listener(|this,_,w,cx|this.check(w,cx)))));
            }
            // Do not label a binary probe or saved preference as a mounted backend.
            form=form.child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("snapshot.settings.admission")));
        }
        form=form.children(self.notice.map(|key|div().text_xs().text_color(rgb(ds::DANGER)).child(i18n::text(key))))
            .children(self.busy.then(||div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("snapshot.settings.checking"))));
        div().size_full().min_h_0().flex().flex_col().bg(rgb(ds::SURFACE)).child(form)
            .child(div().w_full().flex_shrink_0().flex().items_center().justify_end().px_3().py_2().gap_2()
                .child(Button::new("snapshot-settings-cancel").small().outline().disabled(self.saving.get()).label(i18n::compact("study.cancel")).on_click(cx.listener(|this,_,w,cx|this.close(w,cx))))
                .child(Button::new("snapshot-settings-apply").small().outline().disabled(!applicable).label(i18n::compact("mcp.review.apply")).on_click(cx.listener(|this,_,w,cx|this.apply(w,cx)))))
    }
}
struct InstallHelp {message:&'static str}
impl Render for InstallHelp {
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        div().size_full().min_h_0().flex().flex_col().bg(rgb(ds::SURFACE)).p_3().gap_2()
            .child(div().text_sm().child(i18n::text(self.message)))
            .child(div().text_sm().child(i18n::text("snapshot.settings.install-manual")))
            .child(div().px_2().py_1().bg(rgb(ds::SIDEBAR)).border_1().border_color(rgb(ds::LINE)).rounded_md().text_sm().child("wsl --install"))
            .child(div().text_xs().text_color(rgb(ds::MUTED)).child(i18n::text("snapshot.settings.install-recheck")))
            .child(div().flex_1())
            .child(div().flex().items_center().justify_end().gap_2()
                .child(Button::new("snapshot-wsl-docs").small().outline().label(i18n::compact("snapshot.settings.docs")).on_click(cx.listener(|_,_,_,cx|cx.open_url(WSL_INSTALL_URL))))
                .child(Button::new("snapshot-wsl-help-close").small().outline().label(i18n::compact("study.cancel")).on_click(cx.listener(|_,_,w,cx|w.defer(cx,|w,cx|{if owned_dialog::prepare_child_close(w,cx){w.remove_window();}})))))
    }
}
