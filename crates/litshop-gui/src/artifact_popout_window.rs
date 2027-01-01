//! Non-modal view transfer of a validated, owner-side research dock. The
//! parent keeps all tabs, receipt bindings, list state and renderer outputs.
//! This view owns no session, workspace file, model credentials or data copy.
use super::*;

struct PreviewWindow{
    owner:gpui::WeakEntity<AgentWindow>,
    conversation:String,
    token:Arc<()>,
    closing:bool,
    #[cfg(windows)] pin_failed:bool,
}
impl PreviewWindow{
    fn release(&self,cx:&mut App){
        let id=&self.conversation;let token=&self.token;
        let _=self.owner.update(cx,|this,cx|this.release_popout(id,token,cx));
    }
    fn request_return(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.closing{return;}
        self.closing=true;
        let weak=cx.weak_entity();
        // A return is only a view change. Never call AgentWindow::shutdown
        // or cancel a running research task/attachment worker here.
        window.defer(cx,move|window,app|{
            let _=weak.update(app,|this,cx|this.release(cx));
            window.remove_window();
        });
    }
    #[cfg(windows)]
    fn pin(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let weak=cx.weak_entity();
        window.defer(cx,move|window,app|{
            let _=weak.update(app,|this,cx|{
                if this.closing{return;}
                let valid=this.owner.update(cx,|owner,_|owner.popout_can_show(&this.conversation,&this.token)).unwrap_or(false);
                if !valid{this.request_return(window,cx);return;}
                // Query the actual HWND state at action time; never toggle a
                // guessed boolean or apply TOPMOST to a captured stale hwnd.
                this.pin_failed=native::topmost(window).and_then(|pinned|native::set_topmost(window,!pinned)).is_err();
                cx.notify();
            });
        });
    }
}
impl Render for PreviewWindow{
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let width=f32::from(window.viewport_size().width);
        let body=if self.closing{None}else{
            self.owner.update(cx,|owner,cx|owner.render_popout_dock(&self.conversation,&self.token,width,cx)).ok().flatten()
        };
        if body.is_none(){
            self.request_return(window,cx);
            // No stale pixels are rendered while an unauthorized view is
            // being removed. Never fall back to a cached/synthetic artifact.
            return div().size_full().bg(rgb(ds::SURFACE));
        }
        let title=tr("Research preview","研究预览");
        let return_tip=if cfg!(windows){tr("Return to dock","返回右侧面板")}else{tr("Return to dock (pinning unavailable on this platform)","返回右侧面板（当前平台暂不支持置顶）")};
        let return_button=mini("research-preview-return","panel-right",return_tip,false)
            .tab_index(0).on_click(cx.listener(|this,_,window,cx|this.request_return(window,cx)));
        // Use the native frame on non-Windows; do not duplicate its close
        // and title. The only toolbar item there is Return to dock. GPUI
        // exposes no verified always-on-top operation on these platforms.
        #[cfg(not(windows))]
        let header=div().w_full().h(px(28.)).flex_shrink_0().flex().items_center().px_1().gap_1().border_b_1().border_color(rgb(LINE))
            .child(return_button);
        #[cfg(not(windows))] let _=title;
        #[cfg(windows)]
        let header={
            let pinned=native::topmost(window).ok();
            div().w_full().h(crate::window_chrome::header_height()).flex_shrink_0().flex().items_center().gap_1().pl_1()
                .bg(rgb(0xE9E9E9)).border_b_1().border_color(rgb(ds::LINE))
                // The pin is the very first action and never an OS drag zone.
                .children(pinned.map(|pinned|mini("research-preview-pin","pin",if pinned{tr("Unpin from top","取消置顶")}else{tr("Pin above other windows","置顶")},pinned)
                    .tab_index(0).on_click(cx.listener(|this,_,window,cx|this.pin(window,cx)))))
                .child(return_button)
                .children(self.pin_failed.then(||div().text_xs().text_color(rgb(ds::DANGER)).child(tr("Pin unavailable","置顶失败"))))
                .child(div().h_full().min_w_0().flex_1().flex().items_center().pl_1()
                    .when(!window.is_fullscreen(),|d|d.window_control_area(gpui::WindowControlArea::Drag))
                    .child(div().min_w_0().truncate().text_sm().child(title)))
                .child(crate::window_chrome::controls(window,true,true))
        };
        div().size_full().min_h_0().min_w_0().flex().flex_col().bg(rgb(ds::SURFACE))
            .child(header)
            .child(div().flex_1().min_h_0().min_w_0().overflow_hidden().flex().children(body))
    }
}

pub(super) fn open(owner:gpui::WeakEntity<AgentWindow>,conversation:String,token:Arc<()>,display:Option<gpui::DisplayId>,cx:&mut App)->Result<gpui::AnyWindowHandle>{
    let owner_entity=owner.upgrade().context("Research preview owner has closed")?;
    let title=tr("Research preview","研究预览");
    let bounds=Bounds::centered(display,size(px(740.),px(560.)),cx);
    let handle=cx.open_window(WindowOptions{
        // A Normal view is not an owned_dialog/modal and never disables the
        // workbench. Not a PopUp or automatically always-on-top window.
        kind:gpui::WindowKind::Normal,
        window_bounds:Some(WindowBounds::Windowed(bounds)),
        window_min_size:Some(size(px(320.),px(280.))),
        titlebar:Some(crate::window_chrome::titlebar(title)),
        app_id:Some("org.litshop.desktop.research-preview".into()),
        display_id:display,
        is_minimizable:true,
        ..Default::default()
    },move|window,cx|{
        let window_handle=window.window_handle();
        let view=cx.new(|cx|{
            // Invalidate the detached view even while it is minimized and
            // receives no paint. Owner notification is independent of the
            // child window's rendering lifecycle.
            cx.observe(&owner_entity,move|this:&mut PreviewWindow,owner,cx|{
                if this.closing{return;}
                if owner.read(cx).popout_can_show(&this.conversation,&this.token){cx.notify();return;}
                this.closing=true;
                let owner=this.owner.clone();let id=this.conversation.clone();let token=this.token.clone();
                cx.defer(move|app|{
                    let _=owner.update(app,|this,cx|this.release_popout(&id,&token,cx));
                    let _=window_handle.update(app,|_,window,_|window.remove_window());
                });
            }).detach();
            // Explicitly revoke a visible native window when its owner view
            // is actually dropped, even when no further frame is scheduled.
            cx.observe_release(&owner_entity,move|this,_,cx|{
                this.closing=true;
                cx.defer(move|app|{let _=window_handle.update(app,|_,window,_|window.remove_window());});
            }).detach();
            // If an OS close bypasses a button or the window is destroyed,
            // release only this exact token. An older window cannot redock a
            // newer one which reused the same conversation identity.
            cx.on_release(|this,cx|this.release(cx)).detach();
            PreviewWindow{owner,conversation,token,closing:false,#[cfg(windows)] pin_failed:false}
        });
        let weak=view.downgrade();
        window.on_window_should_close(cx,move|_,cx|{
            let _=weak.update(cx,|this,cx|{this.closing=true;this.release(cx);});true
        });
        cx.new(|cx|crate::native_theme::root(view,window,cx))
    })?;
    Ok(handle.into())
}

#[cfg(windows)]
mod native{
    use super::*;
    use raw_window_handle::{HasWindowHandle,RawWindowHandle};
    use std::ffi::c_void;
    type Hwnd=*mut c_void;
    const GWL_EXSTYLE:i32=-20;
    const WS_EX_TOPMOST:isize=0x00000008;
    // z-order only: no resize, move, activation, owner-order or synchronous
    // frame-change request. This operation runs on the exact GPUI UI thread.
    const ZORDER_ONLY:u32=0x0001|0x0002|0x0010|0x0200|0x0400;
    #[link(name="user32")]
    unsafe extern "system"{
        fn IsWindow(hwnd:Hwnd)->i32;
        fn GetWindowThreadProcessId(hwnd:Hwnd,pid:*mut u32)->u32;
        #[cfg_attr(target_pointer_width="32",link_name="GetWindowLongW")]
        fn GetWindowLongPtrW(hwnd:Hwnd,index:i32)->isize;
        fn SetWindowPos(hwnd:Hwnd,after:Hwnd,x:i32,y:i32,cx:i32,cy:i32,flags:u32)->i32;
    }
    #[link(name="kernel32")]
    unsafe extern "system"{
        fn GetCurrentProcessId()->u32;
        fn GetCurrentThreadId()->u32;
        fn SetLastError(code:u32);
        fn GetLastError()->u32;
    }
    fn exact_hwnd(window:&Window)->Result<Hwnd>{
        let handle=HasWindowHandle::window_handle(window).map_err(|_|anyhow!("Native window handle unavailable"))?;
        let RawWindowHandle::Win32(handle)=handle.as_raw()else{anyhow::bail!("Not a Win32 preview window")};
        let hwnd=handle.hwnd.get() as Hwnd;let mut process=0;
        let thread=unsafe{GetWindowThreadProcessId(hwnd,&mut process)};
        anyhow::ensure!(unsafe{IsWindow(hwnd)}!=0&&thread!=0&&thread==unsafe{GetCurrentThreadId()}&&process==unsafe{GetCurrentProcessId()},"Native preview window changed");
        Ok(hwnd)
    }
    pub(super) fn topmost(window:&Window)->Result<bool>{
        let hwnd=exact_hwnd(window)?;
        unsafe{SetLastError(0);}
        let style=unsafe{GetWindowLongPtrW(hwnd,GWL_EXSTYLE)};
        let error=unsafe{GetLastError()};
        anyhow::ensure!(style!=0||error==0,"Could not query preview pin state");
        Ok(style&WS_EX_TOPMOST!=0)
    }
    pub(super) fn set_topmost(window:&Window,pinned:bool)->Result<bool>{
        let hwnd=exact_hwnd(window)?;
        let after=(if pinned{-1isize}else{-2isize}) as Hwnd; // HWND_TOPMOST / HWND_NOTOPMOST
        anyhow::ensure!(unsafe{SetWindowPos(hwnd,after,0,0,0,0,ZORDER_ONLY)}!=0,"Could not change preview pin state");
        anyhow::ensure!(exact_hwnd(window)?==hwnd,"Native preview window changed");
        let actual=topmost(window)?;
        anyhow::ensure!(actual==pinned,"Preview pin state was not applied");
        Ok(actual)
    }
}
