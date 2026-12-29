//! Windows built-in D3DCompiler_47 loader. Used only by the native build
//! script and optimized runtime fallback; no SDK tool, PATH or downloaded DLL.
use super::shader_catalog::{ShaderModule, ShaderTarget};
use std::{
    ffi::{CString, OsString, c_char, c_void},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    ptr::{self, NonNull},
};

const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
const D3DCOMPILE_OPTIMIZATION_LEVEL3: u32 = 1 << 15;
const MAX_BLOB: usize = 32 * 1024 * 1024;
type Module = *mut c_void;
type D3DCompileFn = unsafe extern "system" fn(
    *const c_void,
    usize,
    *const c_char,
    *const c_void,
    *const c_void,
    *const c_char,
    *const c_char,
    u32,
    u32,
    *mut *mut RawBlob,
    *mut *mut RawBlob,
) -> i32;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> Module;
    fn GetModuleFileNameW(module: Module, buffer: *mut u16, size: u32) -> u32;
    fn GetProcAddress(module: Module, name: *const c_char) -> Option<unsafe extern "system" fn()>;
    fn FreeLibrary(module: Module) -> i32;
}

// ID3DBlob inherits IUnknown. Layout and ABI are defined by d3dcommon.h.
#[repr(C)]
struct RawBlob {
    vtable: *const BlobVtable,
}
#[repr(C)]
struct BlobVtable {
    query_interface:
        unsafe extern "system" fn(*mut RawBlob, *const c_void, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut RawBlob) -> u32,
    release: unsafe extern "system" fn(*mut RawBlob) -> u32,
    get_buffer_pointer: unsafe extern "system" fn(*mut RawBlob) -> *mut c_void,
    get_buffer_size: unsafe extern "system" fn(*mut RawBlob) -> usize,
}
struct Blob(NonNull<RawBlob>);
impl Blob {
    fn from_raw(raw: *mut RawBlob) -> Option<Self> {
        NonNull::new(raw).map(Self)
    }
    fn bytes(&self) -> Result<&[u8], String> {
        let p = self.0.as_ptr();
        // SAFETY: compiler returned an owned ID3DBlob; its buffer remains
        // alive until Release, and the returned slice borrows this owner.
        unsafe {
            let vt = &*(*p).vtable;
            let size = (vt.get_buffer_size)(p);
            let data = (vt.get_buffer_pointer)(p).cast::<u8>();
            if size == 0 || size > MAX_BLOB || data.is_null() {
                return Err("invalid D3DCompiler blob length/pointer".into());
            }
            Ok(std::slice::from_raw_parts(data, size))
        }
    }
}
impl Drop for Blob {
    fn drop(&mut self) {
        // SAFETY: one owned COM reference from D3DCompile.
        unsafe {
            ((*(*self.0.as_ptr()).vtable).release)(self.0.as_ptr());
        }
    }
}
struct Dll(Module);
impl Drop for Dll {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
pub(crate) struct SystemCompiler {
    _dll: Dll,
    compile: D3DCompileFn,
}
fn os_error(operation: &str) -> String {
    format!("{operation}: {}", io::Error::last_os_error())
}

impl SystemCompiler {
    pub(crate) fn load() -> Result<Self, String> {
        let mut system = vec![0u16; 32768];
        let n = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
        if n == 0 || n >= system.len() {
            return Err(os_error("GetSystemDirectoryW"));
        }
        let path = PathBuf::from(OsString::from_wide(&system[..n])).join("d3dcompiler_47.dll");
        if !path.is_absolute() {
            return Err("Windows System32 directory is not absolute".into());
        }
        let expected = path
            .canonicalize()
            .map_err(|e| format!("Windows system D3DCompiler_47.dll unavailable: {e}"))?;
        let name = path
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>();
        // SAFETY: absolute system pathname, trusted system-only dependency
        // search, valid NUL-terminated UTF-16 buffer, no external handles.
        let handle =
            unsafe { LoadLibraryExW(name.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if handle.is_null() {
            return Err(os_error("LoadLibraryExW (system D3DCompiler_47.dll)"));
        }
        let dll = Dll(handle);
        let n = unsafe { GetModuleFileNameW(handle, system.as_mut_ptr(), system.len() as u32) }
            as usize;
        if n == 0 || n >= system.len() {
            return Err(os_error("GetModuleFileNameW (D3DCompiler_47.dll)"));
        }
        let loaded = PathBuf::from(OsString::from_wide(&system[..n]))
            .canonicalize()
            .map_err(|e| format!("canonicalize loaded D3DCompiler_47.dll: {e}"))?;
        if !expected
            .to_string_lossy()
            .eq_ignore_ascii_case(&loaded.to_string_lossy())
        {
            return Err("D3DCompiler_47.dll resolved outside the reviewed system path".into());
        }
        let address = unsafe { GetProcAddress(handle, c"D3DCompile".as_ptr()) }
            .ok_or_else(|| os_error("GetProcAddress(D3DCompile)"))?;
        // SAFETY: the named documented D3DCompile export has exactly the
        // D3DCompileFn system ABI; the loaded module is held by Self.
        let compile =
            unsafe { std::mem::transmute::<unsafe extern "system" fn(), D3DCompileFn>(address) };
        Ok(Self { _dll: dll, compile })
    }
    pub(crate) fn compile(
        &self,
        module: ShaderModule,
        target: ShaderTarget,
    ) -> Result<Vec<u8>, String> {
        let (source_name, source) = module.source()?;
        let source_name = CString::new(source_name).map_err(|e| e.to_string())?;
        let entry = CString::new(target.entry(module)).map_err(|e| e.to_string())?;
        let profile = CString::new(target.profile()).map_err(|e| e.to_string())?;
        let mut code = ptr::null_mut();
        let mut error = ptr::null_mut();
        // SAFETY: exact source pointer/len, NUL C strings and valid out
        // pointers. No macro list or include handler; include is embedded.
        let hr = unsafe {
            (self.compile)(
                source.as_ptr().cast(),
                source.len(),
                source_name.as_ptr(),
                ptr::null(),
                ptr::null(),
                entry.as_ptr(),
                profile.as_ptr(),
                D3DCOMPILE_OPTIMIZATION_LEVEL3,
                0,
                &mut code,
                &mut error,
            )
        };
        let code = Blob::from_raw(code);
        let error = Blob::from_raw(error);
        if hr < 0 {
            let detail = error
                .as_ref()
                .and_then(|b| b.bytes().ok())
                .map(|b| String::from_utf8_lossy(b).trim_end_matches('\0').to_owned())
                .unwrap_or_default();
            return Err(format!(
                "D3DCompile {module:?}/{target:?} HRESULT 0x{:08X}: {detail}",
                hr as u32
            ));
        }
        let bytes = code
            .as_ref()
            .ok_or("D3DCompile returned no bytecode")?
            .bytes()?;
        if !is_dxbc(bytes) {
            return Err(format!(
                "D3DCompile produced invalid DXBC for {module:?}/{target:?}"
            ));
        }
        Ok(bytes.to_vec())
    }
}
fn is_dxbc(bytes: &[u8]) -> bool {
    bytes.len() >= 32
        && bytes.starts_with(b"DXBC")
        && u32::from_le_bytes(bytes[24..28].try_into().unwrap()) as usize == bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_compiler_builds_every_optimized_shader() {
        let compiler = SystemCompiler::load().unwrap();
        for module in super::super::shader_catalog::MODULES {
            for target in super::super::shader_catalog::TARGETS {
                let blob = compiler.compile(module, target).unwrap();
                assert!(is_dxbc(&blob));
            }
        }
    }
}
