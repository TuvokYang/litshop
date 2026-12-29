//! Windows custom caption built from GPUI's existing non-client hitbox API.
//! Native decorations are unchanged on Linux/macOS. The caption's interactive
//! menus and buttons are never descendants of a drag hitbox.
#[cfg(any(windows,test))]
use crate::design_system as ds;
#[cfg(windows)]
use crate::i18n;
use gpui::{div,px,Div,Pixels,SharedString,TitlebarOptions,Window};
#[cfg(any(windows,test))]
use gpui::{rgb,prelude::*};

const CONTENT_HEIGHT:f32=34.0;
#[cfg(any(windows,test))]
const FALLBACK_RESIZE_INSET:f32=9.0;

pub(super) fn titlebar(title:impl Into<SharedString>)->TitlebarOptions{
    TitlebarOptions{
        title:Some(title.into()),
        // Transparent on Win32 specifically uses GPUI hide_title_bar, not
        // a popup/no-frame style. WS_THICKFRAME, min-size and system menu stay.
        appears_transparent:cfg!(windows),
        traffic_light_position:None,
    }
}

#[cfg(any(windows,test))]
fn resize_inset(maximized:bool,physical_frame:i32,dpi_scale:f32)->f32{
    if maximized{return 0.0;}
    // Win32 GPUI's fallback HTTOP test uses SM_CYFRAME in physical pixels.
    // Leave strictly greater than that many logical pixels without any
    // custom control hitbox; the native top/corner resize strip still wins.
    if physical_frame>0&&dpi_scale.is_finite()&&dpi_scale>0.0{
        ((physical_frame as f32/dpi_scale).ceil()+1.0).max(FALLBACK_RESIZE_INSET)
    }else{FALLBACK_RESIZE_INSET}
}

pub(super) fn header_inset(window:&Window)->Pixels{
    #[cfg(windows)]
    {
        let frame=win32::resize_frame(window);
        px(resize_inset(window.is_maximized()||window.is_fullscreen(),frame,window.scale_factor()))
    }
    #[cfg(not(windows))]{let _=window;px(0.)}
}
pub(super) fn header_height(window:&Window)->Pixels{px(CONTENT_HEIGHT)+header_inset(window)}

/// Only unoccupied space is marked Drag. Do not wrap a menu/control in this
/// element: GPUI maps this hitbox to HTCAPTION (drag, double-click, system menu).
pub(super) fn drag_space(window:&Window)->Div{
    #[cfg(windows)]
    {
        div().flex_1().min_w_0().h_full()
            .when(!window.is_fullscreen(),|d|d.window_control_area(gpui::WindowControlArea::Drag))
    }
    #[cfg(not(windows))]{let _=window;div()}
}

#[cfg(any(windows,test))]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum CaptionCommand{Minimize,ToggleMaximize,Close}
#[cfg(any(windows,test))]
impl CaptionCommand{
    fn id(self)->&'static str{
        match self{
            Self::Minimize=>"caption-minimize",
            Self::ToggleMaximize=>"caption-maximize",
            Self::Close=>"caption-close",
        }
    }
    fn icon_name(self,maximized:bool)->&'static str{
        match self{
            Self::Minimize=>"window-minimize",
            Self::ToggleMaximize if maximized=>"window-restore",
            Self::ToggleMaximize=>"window-maximize",
            Self::Close=>"window-close",
        }
    }
    fn message(self,maximized:bool)->(u32,usize){
        // WM_SYSCOMMAND preserves normal maximize/restore state and extent.
        // WM_CLOSE goes through GPUI's registered on_window_should_close.
        match self{
            Self::Minimize=>(0x0112,0xF020), // SC_MINIMIZE
            Self::ToggleMaximize=>(0x0112,if maximized{0xF120}else{0xF030}), // SC_RESTORE/SC_MAXIMIZE
            Self::Close=>(0x0010,0), // WM_CLOSE
        }
    }
}

/// GPUI Svg::paint requires its own computed style.text.color. A color set
/// only on the surrounding Div does not supply that value, and the SVG is
/// skipped entirely. Apply both normal and hovered foreground to the glyph
/// itself. Group hover follows the entire native-sized caption hitbox.
#[cfg(any(windows,test))]
fn caption_icon(command:CaptionCommand,maximized:bool)->gpui::Svg{
    ds::icon(command.icon_name(maximized),ds::INK,17.)
        .when(command==CaptionCommand::Close,|glyph|
            glyph.group_hover(command.id(),|s|s.text_color(rgb(ds::SURFACE))))
}

#[cfg(windows)]
fn caption_button(command:CaptionCommand,maximized:bool)->gpui::Stateful<Div>{
    use gpui::WindowControlArea;
    let (label,area)=match command{
        CaptionCommand::Minimize=>("window.caption.minimize",WindowControlArea::Min),
        CaptionCommand::ToggleMaximize if maximized=>("window.caption.restore",WindowControlArea::Max),
        CaptionCommand::ToggleMaximize=>("window.caption.maximize",WindowControlArea::Max),
        CaptionCommand::Close=>("window.caption.close",WindowControlArea::Close),
    };
    let close=command==CaptionCommand::Close;
    let tooltip=i18n::text(label);
    div().group(command.id()).id(command.id()).tab_index(0).w(px(44.)).h_full().flex_shrink_0()
        .window_control_area(area)
        .flex().items_center().justify_center()
        .hover(move|s|if close{s.bg(rgb(0xC42B1C))}else{s.bg(rgb(0xD9D9D9))})
        .focus(|s|s.border_1().border_color(rgb(ds::ACCENT)))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tooltip).build(window,cx))
        .child(caption_icon(command,maximized))
        // GPUI's auto-focus mouse-down prevents the native default on
        // focusable Divs. Handle that click explicitly and suppress the
        // non-client mouse-up fallback, otherwise focusable native controls
        // could fail to activate or fire twice. Standard GPUI keyboard click
        // (Enter/Space) also reaches this callback. We post one native message,
        // not remove_window(), which would bypass the orderly close callback.
        .on_click(move|_,window,cx|{
            cx.stop_propagation();
            window.prevent_default();
            win32::request(window,command);
        })
}

pub(super) fn controls(window:&Window,minimizable:bool,maximizable:bool)->Div{
    #[cfg(windows)]
    {
        div().flex().h_full().items_center().flex_shrink_0()
            .children(minimizable.then(||caption_button(CaptionCommand::Minimize,window.is_maximized())))
            .children(maximizable.then(||caption_button(CaptionCommand::ToggleMaximize,window.is_maximized())))
            .child(caption_button(CaptionCommand::Close,window.is_maximized()))
    }
    #[cfg(not(windows))]{let _=(window,minimizable,maximizable);div()}
}

/// A standalone Agent/settings/owned-dialog header. Embedded Agent content
/// inherits the workspace shell header and must not create a second one.
pub(super) fn standalone_header(window:&Window,title:impl Into<SharedString>,minimizable:bool,maximizable:bool)->Div{
    #[cfg(windows)]
    {
        div().h(header_height(window)).w_full().flex_shrink_0().flex().items_center()
            .pt(header_inset(window)).pr(header_inset(window))
            .bg(rgb(0xE9E9E9)).border_b_1().border_color(rgb(ds::LINE))
            .child(div().h_full().flex_1().min_w_0().flex().items_center().gap_2().pl_3()
                .when(!window.is_fullscreen(),|d|d.window_control_area(gpui::WindowControlArea::Drag))
                .child(ds::icon("app-mark",ds::ACCENT,21.))
                .child(div().min_w_0().text_sm().text_color(rgb(ds::INK)).truncate().child(title.into())))
            .child(controls(window,minimizable,maximizable))
    }
    #[cfg(not(windows))]{let _=(window,title,minimizable,maximizable);div()}
}

#[cfg(windows)]
mod win32{
    use super::*;
    use raw_window_handle::{HasWindowHandle,RawWindowHandle};
    use std::ffi::c_void;
    type Hwnd=*mut c_void;
    const SM_CYFRAME:i32=33;
    #[link(name="user32")]
    unsafe extern "system"{
        fn PostMessageW(hwnd:Hwnd,msg:u32,wparam:usize,lparam:isize)->i32;
        fn GetDpiForWindow(hwnd:Hwnd)->u32;
        fn GetSystemMetricsForDpi(index:i32,dpi:u32)->i32;
        fn GetWindowThreadProcessId(hwnd:Hwnd,pid:*mut u32)->u32;
    }
    #[link(name="kernel32")]
    unsafe extern "system"{
        fn GetCurrentThreadId()->u32;
        fn GetCurrentProcessId()->u32;
    }
    fn hwnd(window:&Window)->Option<Hwnd>{
        let raw=HasWindowHandle::window_handle(window).ok()?.as_raw();
        let RawWindowHandle::Win32(handle)=raw else{return None};
        let hwnd=handle.hwnd.get() as Hwnd;
        let mut pid=0;
        let thread=unsafe{GetWindowThreadProcessId(hwnd,&mut pid)};
        // This handler runs only on the current GUI thread against its own
        // live window. Do not post an OS command to an unrelated HWND.
        (thread!=0&&thread==unsafe{GetCurrentThreadId()}&&pid==unsafe{GetCurrentProcessId()}).then_some(hwnd)
    }
    pub(super) fn resize_frame(window:&Window)->i32{
        let Some(hwnd)=hwnd(window)else{return 0};
        let dpi=unsafe{GetDpiForWindow(hwnd)};
        if dpi==0{return 0;}
        unsafe{GetSystemMetricsForDpi(SM_CYFRAME,dpi)}
    }
    pub(super) fn request(window:&Window,command:CaptionCommand){
        let Some(hwnd)=hwnd(window)else{return};
        let (message,wparam)=command.message(window.is_maximized());
        // On failure keep the live window and all state; do not pretend the
        // request succeeded or fall back to an unguarded direct close.
        if unsafe{PostMessageW(hwnd,message,wparam,0)}==0{
            eprintln!("Caption command could not be queued: {}",std::io::Error::last_os_error());
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn caption_native_message_paths_preserve_restore_and_guarded_close(){
        assert_eq!(CaptionCommand::Minimize.message(false),(0x0112,0xF020));
        assert_eq!(CaptionCommand::ToggleMaximize.message(false),(0x0112,0xF030));
        assert_eq!(CaptionCommand::ToggleMaximize.message(true),(0x0112,0xF120));
        assert_eq!(CaptionCommand::Close.message(false),(0x0010,0));
    }
    #[test]
    fn caption_glyphs_have_explicit_foreground_and_embedded_distinct_assets(){
        use gpui::AssetSource;
        let mut names=std::collections::BTreeSet::new();
        for (command,maximized) in [(CaptionCommand::Minimize,false),
            (CaptionCommand::ToggleMaximize,false),(CaptionCommand::ToggleMaximize,true),
            (CaptionCommand::Close,false)]{
            let name=command.icon_name(maximized);
            assert!(names.insert(name));
            let path=format!("lit/icons/{name}.svg");
            let bytes=ds::DesignAssets.load(&path).unwrap().expect("embedded caption glyph");
            let text=std::str::from_utf8(&bytes).unwrap();
            assert!(text.contains("stroke=\"currentColor\"") && text.contains("<path " ));
            let mut glyph=caption_icon(command,maximized);
            // Directly test the property consumed by GPUI Svg::paint.
            assert_eq!(glyph.text_style().as_ref().and_then(|style|style.color),
                Some(gpui::Hsla::from(rgb(ds::INK))));
        }
    }
    #[test]
    fn inset_excludes_native_resize_strip_at_multiple_dpi(){
        for (physical,scale) in [(8,1.0),(10,1.25),(12,1.5),(16,2.0),(21,1.75)]{
            let inset=resize_inset(false,physical,scale);
            assert!(inset*scale>physical as f32);
            assert_eq!(resize_inset(true,physical,scale),0.);
        }
        assert_eq!(resize_inset(false,0,1.),FALLBACK_RESIZE_INSET);
    }
    #[test]
    fn title_policy_is_windows_only_and_keeps_native_window_name(){
        let title=titlebar("litshop · sample");
        assert_eq!(title.appears_transparent,cfg!(windows));
        assert_eq!(title.title.as_ref().map(|s|s.as_ref()),Some("litshop · sample"));
    }
}
