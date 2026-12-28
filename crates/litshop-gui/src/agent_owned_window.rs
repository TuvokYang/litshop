//! Windows-only ownership for the compact Agent window. Unlike TOPMOST, an
//! owned top-level window remains above its own literature window only.
#[cfg(windows)]
mod windows {
    use anyhow::{Result,ensure};
    use gpui::Window;
    use raw_window_handle::{HasWindowHandle,RawWindowHandle};
    use std::ffi::c_void;
    type Hwnd=*mut c_void;
    const GWLP_HWNDPARENT:i32=-8;
    const GWL_STYLE:i32=-16;
    const GWL_EXSTYLE:i32=-20;
    const WS_CHILD:isize=0x40000000;
    const WS_EX_APPWINDOW:isize=0x00040000;
    const GW_OWNER:u32=4;
    const SWP_NOSIZE:u32=0x0001;
    const SWP_NOMOVE:u32=0x0002;
    const SWP_NOZORDER:u32=0x0004;
    const SWP_NOACTIVATE:u32=0x0010;
    const SWP_FRAMECHANGED:u32=0x0020;
    const SWP_NOOWNERZORDER:u32=0x0200;
    #[link(name="user32")]
    unsafe extern "system" {
        fn IsWindow(hwnd:Hwnd)->i32;
        fn GetWindowThreadProcessId(hwnd:Hwnd,pid:*mut u32)->u32;
        fn GetWindow(hwnd:Hwnd,cmd:u32)->Hwnd;
        #[cfg_attr(target_pointer_width="32",link_name="GetWindowLongW")]
        fn GetWindowLongPtrW(hwnd:Hwnd,index:i32)->isize;
        #[cfg_attr(target_pointer_width="32",link_name="SetWindowLongW")]
        fn SetWindowLongPtrW(hwnd:Hwnd,index:i32,value:isize)->isize;
        fn SetWindowPos(hwnd:Hwnd,after:Hwnd,x:i32,y:i32,w:i32,h:i32,flags:u32)->i32;
    }
    #[link(name="kernel32")]
    unsafe extern "system" {
        fn SetLastError(code:u32);
        fn GetLastError()->u32;
        fn GetCurrentProcessId()->u32;
        fn GetCurrentThreadId()->u32;
    }
    fn hwnd(window:&Window)->Result<Hwnd>{
        match HasWindowHandle::window_handle(window).map_err(|e|anyhow::anyhow!("native window handle unavailable: {e:?}"))?.as_raw(){
            RawWindowHandle::Win32(handle)=>Ok(handle.hwnd.get() as Hwnd),
            _=>anyhow::bail!("expected native Win32 window handle")
        }
    }
    fn checked_window(handle:Hwnd)->Result<()> {
        let mut process=0;
        // Both handles must remain current-process, same UI thread, top-level
        // GPUI windows. All calls are synchronous on the UI thread.
        let thread=unsafe{GetWindowThreadProcessId(handle,&mut process)};
        ensure!(unsafe{IsWindow(handle)}!=0&&thread!=0&&process==unsafe{GetCurrentProcessId()}&&thread==unsafe{GetCurrentThreadId()},"window identity changed");
        ensure!(read_long(handle,GWL_STYLE)?&WS_CHILD==0,"expected top-level window");
        Ok(())
    }
    fn read_long(handle:Hwnd,index:i32)->Result<isize>{
        unsafe{
            SetLastError(0);
            let value=GetWindowLongPtrW(handle,index);
            let err=GetLastError();
            ensure!(value!=0||err==0,"GetWindowLongPtrW failed: {err}");
            Ok(value)
        }
    }
    fn write_long(handle:Hwnd,index:i32,value:isize)->Result<()> {
        unsafe{
            SetLastError(0);
            let prior=SetWindowLongPtrW(handle,index,value);
            let err=GetLastError();
            ensure!(prior!=0||err==0,"SetWindowLongPtrW failed: {err}");
            Ok(())
        }
    }
    pub(crate) struct Owner(Hwnd);
    impl Owner {
        pub(crate) fn capture(parent:&Window)->Result<Self>{
            let owner=hwnd(parent)?;
            checked_window(owner)?;
            Ok(Self(owner))
        }
        pub(crate) fn apply(self,dialog:&Window)->Result<()>{
            let window=hwnd(dialog)?;
            checked_window(self.0)?;
            checked_window(window)?;
            ensure!(window!=self.0&&unsafe{GetWindow(window,GW_OWNER)}.is_null(),"unexpected existing owner");
            write_long(window,GWLP_HWNDPARENT,self.0 as isize)?;
            ensure!(unsafe{GetWindow(window,GW_OWNER)}==self.0,"Win32 owner assignment did not take effect");
            // GPUI uses WS_EX_APPWINDOW for Normal/Floating by default.
            // Remove just the forced taskbar entry; preserve rendering styles.
            let exstyle=read_long(window,GWL_EXSTYLE)?;
            write_long(window,GWL_EXSTYLE,exstyle&!WS_EX_APPWINDOW)?;
            ensure!(unsafe{SetWindowPos(window,std::ptr::null_mut(),0,0,0,0,
                SWP_NOSIZE|SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE|SWP_FRAMECHANGED|SWP_NOOWNERZORDER)}!=0,
                "failed to refresh owned window: {}",std::io::Error::last_os_error());
            ensure!(unsafe{GetWindow(window,GW_OWNER)}==self.0,"Win32 owner relation changed");
            Ok(())
        }
    }
}
#[cfg(windows)]
pub(super) use windows::Owner;

#[cfg(not(windows))]
pub(super) struct Owner;
#[cfg(not(windows))]
impl Owner {
    pub(super) fn capture(_parent:&gpui::Window)->anyhow::Result<Self>{Ok(Self)}
    pub(super) fn apply(self,_dialog:&gpui::Window)->anyhow::Result<()>{Ok(())}
}
