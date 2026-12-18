use std::ffi::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::GetProcAddress;

// This ABI is loaded only in the dedicated test build and only for an isolated Aster run.
#[repr(C)]
struct Description {
    version: u32,
    kind: u16,
    padding: u16,
    vendor: u16,
    product: u16,
    axes: u16,
    buttons: u16,
    balls: u16,
    hats: u16,
    touchpads_count: u16,
    sensors_count: u16,
    reserved: [u16; 2],
    button_mask: u32,
    axis_mask: u32,
    name: *const c_char,
    touchpads: *const c_void,
    sensors: *const c_void,
    userdata: *mut c_void,
    callbacks: [*const c_void; 8],
}

type Open = unsafe extern "C" fn(u32) -> *mut c_void;
type SetButton = unsafe extern "C" fn(*mut c_void, c_int, bool) -> bool;
type Update = unsafe extern "C" fn();

pub(crate) struct VirtualPad {
    open: Open,
    set_button: SetButton,
    update: Update,
    id: u32,
    joystick: *mut c_void,
    signal: PathBuf,
    down: bool,
}

impl VirtualPad {
    pub(crate) unsafe fn attach(module: HMODULE, data: &Path) -> Option<Self> {
        if !data.join("qa-use-virtual-pad").is_file() { return None; }
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(
                    GetProcAddress(module, concat!($name, "\0").as_ptr())?,
                )
            };
        }
        let attach = symbol!("SDL_AttachVirtualJoystick", unsafe extern "C" fn(*const Description) -> u32);
        let open = symbol!("SDL_OpenJoystick", Open);
        let set_button = symbol!("SDL_SetJoystickVirtualButton", SetButton);
        let update = symbol!("SDL_UpdateJoysticks", Update);
        let mut description: Description = std::mem::zeroed();
        description.version = std::mem::size_of::<Description>() as u32;
        description.kind = 1;
        description.axes = 6;
        description.buttons = 16;
        description.axis_mask = 0x3f;
        description.button_mask = 0xffff;
        description.name = c"Aster QA controller".as_ptr();
        let id = attach(&description);
        if id == 0 { return None; }
        Some(Self {
            open, set_button, update, id, joystick: std::ptr::null_mut(),
            signal: data.join("qa-guide-down"), down: false,
        })
    }

    pub(crate) unsafe fn poll(&mut self) {
        if self.joystick.is_null() {
            self.joystick = (self.open)(self.id);
            if self.joystick.is_null() { return; }
        }
        let requested = self.signal.is_file();
        if requested != self.down && (self.set_button)(self.joystick, 5, requested) {
            self.down = requested;
            (self.update)();
        }
    }
}
