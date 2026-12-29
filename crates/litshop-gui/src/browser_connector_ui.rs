//! Browser capture preferences. All mutations dispatch to the existing single
//! native library owner job, never a second writer.
use super::*;use gpui::ClipboardItem;
use litshop_capture::browser_session::{BrowserSelection, BrowserSession};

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
}
pub(super) struct BrowserConnectorUi{port:Entity<InputState>,service:Option<litshop_capture::OwnerConnector>,token:Option<String>,last_selection:Option<BrowserSelection>}
impl BrowserConnectorUi{
 pub(super) fn rebind_inputs(&mut self,window:&mut Window,cx:&mut Context<Workbench>){crate::operation_dialog::rebind_input(&mut self.port,window,cx,"",false)}
 pub(super) fn new(window:&mut Window,cx:&mut Context<Workbench>)->Self{Self{port:cx.new(|cx|InputState::new(window,cx).default_value("17653")),service:None,token:None,last_selection:None}}
 pub(super) fn stop(&mut self){if let Some(service)=&self.service{service.stop();}self.token=None;self.last_selection=None;}
}
impl Workbench{
 /// True while a browser connector exists, including asynchronous stop.
 pub(super) fn browser_capture_active(&self)->bool{self.browser_connector.service.is_some()}
 /// Called only by an explicit native Connect action. Reuse the existing
 /// writer-bound service only when its scope exactly matches the active library.
 pub(super) fn prepare_literature_capture(&mut self,collection:Option<(&str,u64)>,cx:&mut Context<Self>)->Result<BrowserCaptureAccess>{
  let collection=collection.map(|(id,revision)|litshop_capture::provider_handoff::CaptureCollectionTarget::review(self.lib()?,revision,id)).transpose()?;
  let scope=collection.as_ref().map(|target|target.capture_scope()).unwrap_or(litshop_capture::capture_scope_for_root(self.lib()?.root())?);
  anyhow::ensure!(self.job.is_none(),crate::i18n::text("status.browser-connector-library-busy"));
  if self.browser_connector.service.is_none(){self.start_browser_connector_for(collection,cx)?;}
  let service=self.browser_connector.service.as_ref().context(crate::i18n::text("status.browser-connector-stopped"))?;
  anyhow::ensure!(service.running()&&service.scope()==scope,crate::i18n::text("status.browser-connector-wait-stop"));
  let token=self.browser_connector.token.as_ref().context(crate::i18n::text("status.browser-connector-stopped"))?.clone();
  Ok(BrowserCaptureAccess{port:service.port(),token,scope})
 }
 fn start_browser_connector(&mut self,cx:&mut Context<Self>)->Result<()>{self.start_browser_connector_for(None,cx)}
 fn start_browser_connector_for(&mut self,collection:Option<litshop_capture::provider_handoff::CaptureCollectionTarget>,cx:&mut Context<Self>)->Result<()>{
  self.lib()?;anyhow::ensure!(self.browser_connector.service.is_none(),crate::i18n::text("status.browser-connector-wait-stop"));anyhow::ensure!(self.job.is_none(),crate::i18n::text("status.browser-connector-library-busy"));
  let port=self.browser_connector.port.read(cx).value().trim().parse::<u16>().ok().filter(|p|*p>=1024).context(crate::i18n::text("status.browser-connector-invalid-port"))?;
  // Existing OS-backed CSPRNG. Ephemeral token, not a sync encryption key.
  let token=litshop_sync::generate_key().iter().map(|b|format!("{b:02x}")).collect::<String>();let service=litshop_capture::OwnerConnector::start_with_collection(self.lib()?.root(),port,&token,collection)?;
  cx.set_global(SharedBrowserSession{root:self.lib()?.root().to_owned(),session:service.browser_session()});self.browser_connector.service=Some(service);self.browser_connector.token=Some(token);self.report(Ok(()),crate::i18n::format_text("dynamic.browser-connector-listening",&[("port",port.to_string())]));let executor=cx.background_executor().clone();
  cx.spawn(async move|weak,cx|loop{executor.timer(Duration::from_millis(100)).await;let keep=weak.update(cx,|this,cx|this.poll_browser_connector(cx));if !matches!(keep,Ok(true)){break}}).detach();Ok(())
 }
 pub(super) fn stop_browser_connector(&mut self){if self.browser_connector.service.is_some(){self.browser_connector.stop();self.report(Ok(()),crate::i18n::text("status.browser-connector-stopping"));}}
 fn poll_browser_connector(&mut self,cx:&mut Context<Self>)->bool{
  let Some(service)=self.browser_connector.service.as_ref() else{return false};if service.finished(){self.browser_connector.stop();self.browser_connector.service=None;self.report(Ok(()),crate::i18n::text("status.browser-connector-stopped"));cx.notify();return false}
  let selection=service.browser_session().review();if selection!=self.browser_connector.last_selection{self.browser_connector.last_selection=selection;cx.notify();if let Some(agent)=&self.embedded_agent{agent.update(cx,|_,cx|cx.notify());}}
  if let Some(request)=service.try_capture(){if !service.running(){request.reject("connector stopped before capture");}else if self.job.is_some()||self.library.is_none(){request.reject("native library owner busy; retry same capture operation");}else{let result=self.start_job(crate::i18n::text("status.browser-connector-capturing"),false,move|lib,_|{let _id=request.execute(lib)?;Ok(jobs::Outcome::message(crate::i18n::text("status.browser-connector-captured")))},cx);if let Err(e)=result{self.report(Err(e),"");}}cx.notify();}true
 }
 pub(super) fn render_browser_connector(&self,cx:&mut Context<Self>)->Div{
  let state=&self.browser_connector;let running=state.service.as_ref().is_some_and(|s|s.running());let stopping=state.service.is_some()&&!running;let status=match(state.service.as_ref(),running){(Some(s),true)=>crate::i18n::format_text("dynamic.browser-connector-listening",&[("port",s.port().to_string())]),(Some(_),false)=>crate::i18n::text("status.browser-connector-stopping").to_owned(),_=>crate::i18n::text("status.browser-connector-stopped").to_owned()};
  crate::services_ui::pref_group(crate::i18n::text("text.browser-connector"))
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
