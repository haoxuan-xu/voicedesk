//! Win32 and WinRT bindings for Windows microphone privacy status and Settings URI launching.

use std::ffi::{CStr, c_void};
use std::marker::PhantomData;
use std::ptr::{NonNull, null_mut};

use dictation_types::{AppResult, PermissionStatus};
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE, RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED, CoInitializeEx,
    CoUninitialize,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_sys::core::{GUID, HRESULT, HSTRING, IInspectable_Vtbl, IUnknown_Vtbl, w};

use crate::permissions::{
    PermissionBackend, check_shell_execute_result, map_capability_access_status,
};

const APP_CAPABILITY_CLASS: &str =
    "Windows.Security.Authorization.AppCapabilityAccess.AppCapability";
const MICROPHONE_CAPABILITY: &str = "microphone";

const IID_IAPP_CAPABILITY_STATICS: GUID = GUID::from_u128(0x7c353e2a_46ee_44e5_af3d_6ad3fc49bd22);

type RoGetActivationFactoryFn = unsafe extern "system" fn(
    activatable_class_id: HSTRING,
    iid: *const GUID,
    factory: *mut *mut c_void,
) -> HRESULT;
type WindowsCreateStringFn =
    unsafe extern "system" fn(source: *const u16, length: u32, string: *mut HSTRING) -> HRESULT;
type WindowsDeleteStringFn = unsafe extern "system" fn(string: HSTRING) -> HRESULT;

#[repr(C)]
struct IAppCapabilityStaticsVtbl {
    base: IInspectable_Vtbl,
    _request_access_for_capabilities_async: usize,
    _request_access_for_capabilities_for_user_async: usize,
    create: unsafe extern "system" fn(
        this: *mut c_void,
        capability_name: HSTRING,
        result: *mut *mut c_void,
    ) -> HRESULT,
    _create_with_process_id_for_user: usize,
}

#[repr(C)]
struct IAppCapabilityVtbl {
    base: IInspectable_Vtbl,
    _capability_name: usize,
    _user: usize,
    _request_access_async: usize,
    check_access: unsafe extern "system" fn(this: *mut c_void, result: *mut i32) -> HRESULT,
    _access_changed: usize,
    _remove_access_changed: usize,
}

struct ComGuard {
    uninitialize: bool,
}

impl ComGuard {
    fn init(flags: u32) -> Result<Self, HRESULT> {
        // SAFETY: `pvReserved` must be null; flags select the thread's COM apartment model.
        let hr = unsafe { CoInitializeEx(null_mut(), flags) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self { uninitialize: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                uninitialize: false,
            })
        } else {
            Err(hr)
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninitialize {
            // SAFETY: balances a successful `CoInitializeEx` on the same thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

struct CombaseRuntime {
    module: HMODULE,
    ro_get_activation_factory: RoGetActivationFactoryFn,
    windows_create_string: WindowsCreateStringFn,
    windows_delete_string: WindowsDeleteStringFn,
}

impl CombaseRuntime {
    fn load() -> Option<Self> {
        // SAFETY: NUL-terminated literal string; `LOAD_LIBRARY_SEARCH_SYSTEM32` requires a null
        let module =
            unsafe { LoadLibraryExW(w!("combase.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return None;
        }
        let ro_get = load_symbol(module, c"RoGetActivationFactory");
        let create_str = load_symbol(module, c"WindowsCreateString");
        let delete_str = load_symbol(module, c"WindowsDeleteString");
        match (ro_get, create_str, delete_str) {
            (Some(ro_get), Some(create_str), Some(delete_str)) => Some(Self {
                module,
                // SAFETY: each symbol is a documented combase.dll export matching the signature.
                ro_get_activation_factory: unsafe {
                    std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        RoGetActivationFactoryFn,
                    >(ro_get)
                },
                windows_create_string: unsafe {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, WindowsCreateStringFn>(
                        create_str,
                    )
                },
                windows_delete_string: unsafe {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, WindowsDeleteStringFn>(
                        delete_str,
                    )
                },
            }),
            _ => {
                // SAFETY: `module` was returned by `LoadLibraryExW` above.
                unsafe {
                    FreeLibrary(module);
                }
                None
            }
        }
    }

    fn create_hstring(&self, text: &str) -> Option<OwnedHString> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let len = u32::try_from(units.len()).ok()?;
        let mut raw: HSTRING = null_mut();
        // SAFETY: `units` has `len` valid UTF-16 code units; `WindowsCreateString` copies them.
        let hr = unsafe { (self.windows_create_string)(units.as_ptr(), len, &mut raw) };
        if hr < 0 {
            return None;
        }
        Some(OwnedHString {
            raw,
            delete: self.windows_delete_string,
        })
    }
}

impl Drop for CombaseRuntime {
    fn drop(&mut self) {
        // SAFETY: balances `LoadLibraryExW` in `CombaseRuntime::load`.
        unsafe {
            FreeLibrary(self.module);
        }
    }
}

fn load_symbol(module: HMODULE, name: &CStr) -> Option<unsafe extern "system" fn() -> isize> {
    // SAFETY: `module` is a live module handle and `name` is NUL-terminated ASCII.
    unsafe { GetProcAddress(module, name.as_ptr().cast::<u8>()) }
}

struct OwnedHString {
    raw: HSTRING,
    delete: WindowsDeleteStringFn,
}

impl OwnedHString {
    fn as_raw(&self) -> HSTRING {
        self.raw
    }
}

impl Drop for OwnedHString {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `self.raw` was allocated by `WindowsCreateString`.
            unsafe {
                (self.delete)(self.raw);
            }
        }
    }
}

struct ComPtr<V> {
    ptr: NonNull<c_void>,
    _vtbl: PhantomData<*const V>,
}

impl<V> ComPtr<V> {
    /// # Safety
    /// `raw` must either be null or an owned COM interface pointer whose vtable begins with
    /// `IUnknown_Vtbl` and matches `V`.
    unsafe fn from_raw(raw: *mut c_void) -> Option<Self> {
        NonNull::new(raw).map(|ptr| Self {
            ptr,
            _vtbl: PhantomData,
        })
    }

    fn as_ptr(&self) -> *mut c_void {
        self.ptr.as_ptr()
    }

    fn vtbl(&self) -> &V {
        // SAFETY: COM objects store a pointer to their vtable as their first field.
        unsafe { &*(*(self.ptr.as_ptr().cast::<*const V>())) }
    }
}

impl<V> Drop for ComPtr<V> {
    fn drop(&mut self) {
        // SAFETY: every COM vtable starts with `IUnknown_Vtbl`.
        unsafe {
            let vtbl = *(self.ptr.as_ptr().cast::<*const IUnknown_Vtbl>());
            ((*vtbl).Release)(self.ptr.as_ptr());
        }
    }
}

/// Queries the OS privacy toggle for microphone access via WinRT `AppCapability::CheckAccess`.
/// Returns `None` when the WinRT class is unavailable (for example on Windows builds before 1903)
/// or any activation step fails, so callers fall back to `PermissionStatus::NotDetermined`.
fn query_microphone_capability() -> Option<i32> {
    let combase = CombaseRuntime::load()?;
    let _com = ComGuard::init(COINIT_MULTITHREADED as u32).ok()?;

    let class_id = combase.create_hstring(APP_CAPABILITY_CLASS)?;
    let mut raw_factory: *mut c_void = null_mut();
    // SAFETY: `class_id` is a valid HSTRING and `IID_IAPP_CAPABILITY_STATICS` identifies
    let hr = unsafe {
        (combase.ro_get_activation_factory)(
            class_id.as_raw(),
            &IID_IAPP_CAPABILITY_STATICS,
            &mut raw_factory,
        )
    };
    if hr < 0 {
        return None;
    }
    // SAFETY: `RoGetActivationFactory` succeeded and returned an owned `IAppCapabilityStatics`.
    let factory: ComPtr<IAppCapabilityStaticsVtbl> = unsafe { ComPtr::from_raw(raw_factory)? };

    let capability_name = combase.create_hstring(MICROPHONE_CAPABILITY)?;
    let mut raw_capability: *mut c_void = null_mut();
    // SAFETY: `factory` is a valid `IAppCapabilityStatics` and `capability_name` is a valid HSTRING.
    let hr = unsafe {
        (factory.vtbl().create)(
            factory.as_ptr(),
            capability_name.as_raw(),
            &mut raw_capability,
        )
    };
    if hr < 0 {
        return None;
    }
    // SAFETY: `IAppCapabilityStatics::Create` succeeded and returned an owned `IAppCapability`.
    let capability: ComPtr<IAppCapabilityVtbl> = unsafe { ComPtr::from_raw(raw_capability)? };

    let mut status: i32 = 0;
    // SAFETY: `capability` is a valid `IAppCapability`; `CheckAccess` queries without prompting.
    let hr = unsafe { (capability.vtbl().check_access)(capability.as_ptr(), &mut status) };
    if hr < 0 {
        return None;
    }
    Some(status)
}

/// Real Windows backend for [`crate::Permissions`].
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemPermissionBackend;

impl PermissionBackend for SystemPermissionBackend {
    fn query_microphone(&self) -> AppResult<PermissionStatus> {
        Ok(match query_microphone_capability() {
            Some(raw) => map_capability_access_status(raw),
            None => PermissionStatus::NotDetermined,
        })
    }

    fn launch_uri(&self, uri: &str) -> AppResult<()> {
        let _com = ComGuard::init((COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32).ok();
        let wide_uri: Vec<u16> = uri.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `w!("open")` and `wide_uri` are NUL-terminated UTF-16 strings.
        let result = unsafe {
            ShellExecuteW(
                null_mut(),
                w!("open"),
                wide_uri.as_ptr(),
                null_mut(),
                null_mut(),
                SW_SHOWNORMAL,
            )
        };
        check_shell_execute_result(result as isize)
    }
}
