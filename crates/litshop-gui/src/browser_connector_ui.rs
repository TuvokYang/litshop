//! Browser capture preferences. All mutations dispatch to the existing single
//! native library owner job, never a second writer.
use super::*;use gpui::ClipboardItem;
use litshop_capture::browser_session::{BrowserSelection, BrowserSession};
use litshop_capture::extension_bundle::{self,ExtensionBrowser};

/// Published only by the native owner connector. Research may bind an exact
/// snapshot from the same library, but never receives its pairing credential.
/// Stopping or replacing the connector invalidates every outstanding selection.
struct SharedBrowserSession { root: PathBuf, session: BrowserSession }
impl gpui::Global for SharedBrowserSession {}
pub(crate) fn selected_browser_page(root:&std::path::Path,cx:&gpui::App)->Option<BrowserSelection>{
    let shared=cx.try_global::<SharedBrowserSession>()?;
    (shared.root==root).then(||shared.session.review()).flatten()
}

/// Ephemeral owner-only credentials for the existing loopback connector.
/// Never include this in an external URL, Agent context, or persisted setting.
pub(crate) struct BrowserCaptureAccess {
    pub port: u16,
    pub token: String,
    pub scope: String,
    pub generation: u64,
}
pub(super) struct BrowserConnectorUi{port:Entity<InputState>,service:Option<litshop_capture::OwnerConnector>,token:Option<String>,generation:u64,last_selection:Option<BrowserSelection>,extension_export_pending:bool,extension_manual:Option<ExtensionBrowser>,exported_extension:Option<(ExtensionBrowser,PathBuf)>}
impl BrowserConnectorUi{
 pub(super) fn rebind_inputs(&mut self,window:&mut Window,cx:&mut Context<Workbench>){crate::operation_dialog::rebind_input(&mut self.port,window,cx,"",false)}
 pub(super) fn new(window:&mut Window,cx:&mut Context<Workbench>)->Self{Self{port:cx.new(|cx|InputState::new(window,cx).default_value("17653")),service:None,token:None,generation:0,last_selection:None,extension_export_pending:false,extension_manual:None,exported_extension:None}}
 pub(super) fn stop(&mut self){if let Some(service)=&self.service{service.stop();}self.token=None;self.last_selection=None;}
}
impl Workbench{
 /// True while a browser connector exists, including asynchronous stop.
 pub(super) fn browser_capture_active(&self)->bool{self.browser_connector.service.is_some()}
 pub(super) fn browser_capture_generation_active(&self,generation:u64)->bool{self.browser_connector.generation==generation&&self.browser_connector.token.is_some()&&self.browser_connector.service.as_ref().is_some_and(|s|s.running())}
 /// Called only by an explicit native Connect action. Reuse the existing
 /// writer-bound service only when its scope exactly matches the active library.
 pub(super) fn prepare_literature_capture(&mut self,collection:Option<(&str,u64)>,cx:&mut Context<Self>)->Result<BrowserCaptureAccess>{
  let collection=collection.map(|(id,revision)|litshop_capture::provider_handoff::CaptureCollectionTarget::review(self.lib()?,revision,id)).transpose()?;
  self.prepare_capture_target(collection,cx)
 }
 /// Explicit selected IEEE metadata result + target choice; the native
 /// connector independently fences the exact public DOI on every capture.
 pub(super) fn prepare_ieee_result_capture(&mut self,hit:&litshop_capture::literature_search::LiteratureHit,collection:Option<&str>,revision:u64,cx:&mut Context<Self>)->Result<BrowserCaptureAccess>{
  let target=litshop_capture::provider_handoff::CaptureCollectionTarget::review_ieee_result(self.lib()?,revision,collection,hit)?;
  self.prepare_capture_target(Some(target),cx)
 }
 fn prepare_capture_target(&mut self,collection:Option<litshop_capture::provider_handoff::CaptureCollectionTarget>,cx:&mut Context<Self>)->Result<BrowserCaptureAccess>{
  let scope=collection.as_ref().map(|target|target.capture_scope()).unwrap_or(litshop_capture::capture_scope_for_root(self.lib()?.root())?);
  anyhow::ensure!(self.job.is_none(),crate::i18n::text("status.browser-connector-library-busy"));
  if self.browser_connector.service.is_none(){self.start_browser_connector_for(collection,cx)?;}
  let service=self.browser_connector.service.as_ref().context(crate::i18n::text("status.browser-connector-stopped"))?;
  anyhow::ensure!(service.running()&&service.scope()==scope,crate::i18n::text("status.browser-connector-wait-stop"));
  let token=self.browser_connector.token.as_ref().context(crate::i18n::text("status.browser-connector-stopped"))?.clone();
  Ok(BrowserCaptureAccess{port:service.port(),token,scope,generation:self.browser_connector.generation})
 }
 fn start_browser_connector(&mut self,cx:&mut Context<Self>)->Result<()>{self.start_browser_connector_for(None,cx)}
 fn start_browser_connector_for(&mut self,collection:Option<litshop_capture::provider_handoff::CaptureCollectionTarget>,cx:&mut Context<Self>)->Result<()>{
  self.lib()?;anyhow::ensure!(self.browser_connector.service.is_none(),crate::i18n::text("status.browser-connector-wait-stop"));anyhow::ensure!(self.job.is_none(),crate::i18n::text("status.browser-connector-library-busy"));
  let port=self.browser_connector.port.read(cx).value().trim().parse::<u16>().ok().filter(|p|*p>=1024).context(crate::i18n::text("status.browser-connector-invalid-port"))?;
  // An owner dialog may revoke only the exact service generation it created
  // or deliberately reused, never a subsequently replaced listener.
  let generation=self.browser_connector.generation.checked_add(1).context("browser connector generation exhausted")?;
  // Existing OS-backed CSPRNG. Ephemeral token, not a sync encryption key.
  let token=litshop_sync::generate_key().iter().map(|b|format!("{b:02x}")).collect::<String>();let service=litshop_capture::OwnerConnector::start_with_collection(self.lib()?.root(),port,&token,collection)?;
  cx.set_global(SharedBrowserSession{root:self.lib()?.root().to_owned(),session:service.browser_session()});self.browser_connector.service=Some(service);self.browser_connector.token=Some(token);self.browser_connector.generation=generation;self.report(Ok(()),crate::i18n::format_text("dynamic.browser-connector-listening",&[("port",port.to_string())]));let executor=cx.background_executor().clone();
  cx.spawn(async move|weak,cx|loop{executor.timer(Duration::from_millis(100)).await;let keep=weak.update(cx,|this,cx|this.poll_browser_connector(cx));if !matches!(keep,Ok(true)){break}}).detach();Ok(())
 }
 pub(super) fn stop_browser_capture_generation(&mut self,generation:u64,cx:&mut Context<Self>){
  if self.browser_connector.generation==generation{self.stop_browser_connector();cx.notify();}
 }
 pub(super) fn stop_browser_connector(&mut self){if self.browser_connector.service.is_some(){self.browser_connector.stop();self.report(Ok(()),crate::i18n::text("status.browser-connector-stopping"));}}
 fn poll_browser_connector(&mut self,cx:&mut Context<Self>)->bool{
  let Some(service)=self.browser_connector.service.as_ref() else{return false};if service.finished(){self.browser_connector.stop();self.browser_connector.service=None;self.report(Ok(()),crate::i18n::text("status.browser-connector-stopped"));cx.notify();return false}
  let selection=service.browser_session().review();if selection!=self.browser_connector.last_selection{self.browser_connector.last_selection=selection;cx.notify();if let Some(agent)=&self.embedded_agent{agent.update(cx,|_,cx|cx.notify());}}
  if let Some(request)=service.try_capture(){if !service.running(){request.reject("connector stopped before capture");}else if self.job.is_some()||self.library.is_none(){request.reject("native library owner busy; retry same capture operation");}else{let result=self.start_job(crate::i18n::text("status.browser-connector-capturing"),false,move|lib,_|{let _id=request.execute(lib)?;Ok(jobs::Outcome::message(crate::i18n::text("status.browser-connector-captured")))},cx);if let Err(e)=result{self.report(Err(e),"");}}cx.notify();}true
 }
 fn export_browser_extension(&mut self,browser:ExtensionBrowser,manual:bool,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
  if self.browser_connector.extension_export_pending{return Ok(())}
  let request=crate::file_picker::Request::folder().title(crate::i18n::text("browser.extension.choose-folder"));
  // Some desktop portals report cancellation even when no chooser could be
  // displayed. Keep an explicit owner path action for the selected browser;
  // never reinterpret a cancelled selection as permission to export.
  self.browser_connector.extension_manual=Some(browser);
  self.pick_path(request,window,cx,move|this,folder,_,cx|{
   // Owner chose the parent; export is independent of library authority.
   // Keep installed browser source outside the managed literature root.
   let root=this.root.clone();
   this.browser_connector.extension_export_pending=true;
   this.browser_connector.extension_manual=None;
   this.browser_connector.exported_extension=None;
   let task=cx.background_executor().spawn(async move{
    let parent=folder.canonicalize()?;
    let library=root.canonicalize()?;
    anyhow::ensure!(!parent.starts_with(library),crate::i18n::text("browser.extension.outside-library"));
    extension_bundle::export_unpacked(&parent,browser)
   });
   cx.spawn(async move|weak,cx|{
    let result=task.await;
    let _=weak.update(cx,|this,cx|{
     this.browser_connector.extension_export_pending=false;
     match result{
      Ok(path)=>{
       this.browser_connector.exported_extension=Some((browser,path));
       this.report(Ok(()),crate::i18n::text("browser.extension.saved"));
      }
      Err(_)=>{this.browser_connector.extension_manual=Some(browser);this.report(Err(anyhow!(crate::i18n::text("browser.extension.failed"))),"");},
     }
     cx.notify();
    });
   }).detach();
   cx.notify();Ok(())
  })?;
  // Start the same generation-bound, absolute-path validated manual
  // selector. The helper is cancelled before it can produce a later answer.
  if manual{crate::file_picker::use_manual(window);}
  Ok(())
 }
 pub(super) fn render_browser_connector(&self,cx:&mut Context<Self>)->Div{
  let state=&self.browser_connector;let running=state.service.as_ref().is_some_and(|s|s.running());let stopping=state.service.is_some()&&!running;let status=match(state.service.as_ref(),running){(Some(s),true)=>crate::i18n::format_text("dynamic.browser-connector-listening",&[("port",s.port().to_string())]),(Some(_),false)=>crate::i18n::text("status.browser-connector-stopping").to_owned(),_=>crate::i18n::text("status.browser-connector-stopped").to_owned()};
  crate::services_ui::pref_group(crate::i18n::text("text.browser-connector"))
  .child(div().flex().items_center().gap_2().child(div().w(px(95.)).text_sm().child(crate::i18n::text("browser.extension.title")))
   .child(crate::services_ui::pref_button("browser-extension-chromium",crate::i18n::action("browser.extension.chromium"))
    .when(!state.extension_export_pending,|el|el.on_click(cx.listener(|this,_,window,cx|{let result=this.export_browser_extension(ExtensionBrowser::Chromium,false,window,cx);this.report(result,"");cx.notify();}))))
   .children((!state.extension_export_pending&&state.extension_manual==Some(ExtensionBrowser::Chromium)).then(||crate::services_ui::pref_button("browser-extension-chromium-path",crate::file_picker::manual_action()).on_click(cx.listener(|this,_,window,cx|{let result=this.export_browser_extension(ExtensionBrowser::Chromium,true,window,cx);this.report(result,"");cx.notify();}))))
   .child(crate::services_ui::pref_button("browser-extension-firefox",crate::i18n::action("browser.extension.firefox"))
    .when(!state.extension_export_pending,|el|el.on_click(cx.listener(|this,_,window,cx|{let result=this.export_browser_extension(ExtensionBrowser::Firefox,false,window,cx);this.report(result,"");cx.notify();}))))
   .children((!state.extension_export_pending&&state.extension_manual==Some(ExtensionBrowser::Firefox)).then(||crate::services_ui::pref_button("browser-extension-firefox-path",crate::file_picker::manual_action()).on_click(cx.listener(|this,_,window,cx|{let result=this.export_browser_extension(ExtensionBrowser::Firefox,true,window,cx);this.report(result,"");cx.notify();}))))
   .children(state.extension_export_pending.then(||muted(crate::i18n::text("browser.extension.exporting")))))
  .children(state.exported_extension.as_ref().map(|(browser,path)|{
   let visible=crate::path_display::visible_path(path);
   let instructions=match browser{ExtensionBrowser::Chromium=>"browser.extension.chromium-help",ExtensionBrowser::Firefox=>"browser.extension.firefox-help"};
   div().flex().flex_col().gap_1().min_w_0()
    .child(div().flex().items_center().gap_2().child(div().flex_1().min_w_0().text_xs().truncate().child(visible.clone()))
      .child(crate::services_ui::pref_button("browser-extension-copy-path",crate::i18n::action("browser.extension.copy")).on_click(cx.listener(move|this,_,_,cx|{
       cx.write_to_clipboard(ClipboardItem::new_string(visible.clone()));this.report(Ok(()),crate::i18n::text("browser.extension.copied"));cx.notify();
      }))))
    .child(muted(crate::i18n::text(instructions)))
  }))
  .child(div().flex().items_center().gap_2().child(div().w(px(95.)).text_sm().child(crate::i18n::text("text.browser-connector-port"))).child(div().w(px(112.)).child(Input::new(&state.port).disabled(state.service.is_some())))
  .children(state.service.is_none().then(||crate::services_ui::pref_button("browser-connector-start",crate::i18n::action("browser-connector-start")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.start_browser_connector(cx){this.report(Err(e),"");}cx.notify();}))))
  .children(running.then(||crate::services_ui::pref_button("browser-connector-stop",crate::i18n::action("browser-connector-stop")).on_click(cx.listener(|this,_,_,cx|{this.stop_browser_connector();cx.notify();})))) .child(muted(status)))
  .children(state.token.as_ref().filter(|_|running).map(|token|div().flex().items_center().gap_2().child(div().w(px(95.)).text_sm().child(crate::i18n::text("text.browser-connector-token"))).child(div().flex_1().min_w_0().flex().flex_col().text_xs().child(token[..32].to_owned()).child(token[32..].to_owned())).child(crate::services_ui::pref_button("browser-connector-copy",crate::i18n::action("browser-connector-copy")).on_click(cx.listener(|this,_,_,cx|{if let Some(token)=this.browser_connector.token.as_ref(){cx.write_to_clipboard(ClipboardItem::new_string(token.clone()));this.report(Ok(()),crate::i18n::text("status.browser-connector-token-copied"));cx.notify();}})))))
  .children(running.then(||{
   let selection=state.service.as_ref().and_then(|s|s.browser_session().review());
   let mut row=div().flex().items_center().gap_2().min_w_0()
    .child(design_system::icon("browser",MUTED,16.));
   if let Some(selection)=selection{
    let page=selection.page();
    row=row.child(div().flex_1().min_w_0().flex().flex_col().gap_1().child(div().text_sm().truncate().child(page.title().to_owned())).child(muted(page.origin().to_owned())))
      .child(crate::services_ui::pref_button("browser-clear-share",crate::i18n::action("research.browser.revoke")).on_click(cx.listener(|this,_,_,cx|{
       if let Some(service)=&this.browser_connector.service{service.browser_session().clear();}
       this.browser_connector.last_selection=None;
       if let Some(agent)=&this.embedded_agent{agent.update(cx,|_,cx|cx.notify());}
       cx.notify();
      })));
   }else{row=row.child(muted(crate::i18n::text("research.browser.no-page")));}
   row
  }))
  .children((running&&self.job.is_some()).then(||muted(crate::i18n::text("status.browser-connector-library-busy")))) .children((!stopping).then(||div().id("browser-connector-instructions-tip").flex().items_center().gap_1().child(design_system::icon("info",MUTED,13.)).child(muted(crate::i18n::text("ui.browser-connector-brief"))).tooltip(|window,cx|gpui_component::tooltip::Tooltip::new(crate::i18n::text("ui.browser-connector-instructions")).build(window,cx))))
 }
}
