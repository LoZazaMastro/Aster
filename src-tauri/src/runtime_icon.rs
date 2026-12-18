const SIZE: usize = 64;
const RGBA_BYTES: usize = SIZE * SIZE * 4;

#[cfg(windows)]
mod windows {
    use std::{cell::RefCell, io, ptr};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateIcon, DestroyIcon, SendMessageW, HICON, ICON_BIG, ICON_SMALL, WM_SETICON,
    };

    use super::{RGBA_BYTES, SIZE};

    struct OwnedIcon(HICON);

    impl Drop for OwnedIcon {
        fn drop(&mut self) {
            unsafe { DestroyIcon(self.0) };
        }
    }

    thread_local! {
        static WINDOW_ICON: RefCell<Option<OwnedIcon>> = const { RefCell::new(None) };
    }

    pub fn install(hwnd: HWND, mut rgba: [u8; RGBA_BYTES]) -> Result<(), String> {
        let mut mask = [0u8; SIZE * SIZE / 8];
        for (index, pixel) in rgba.chunks_exact_mut(4).enumerate() {
            if pixel[3] == 0 {
                mask[index / 8] |= 0x80 >> (index % 8);
            }
            pixel.swap(0, 2);
        }
        let handle = unsafe {
            CreateIcon(ptr::null_mut(), SIZE as i32, SIZE as i32, 1, 32, mask.as_ptr(), rgba.as_ptr())
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        let icon = OwnedIcon(handle);
        unsafe {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, handle as isize);
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, handle as isize);
        }
        WINDOW_ICON.with(|stored| stored.replace(Some(icon)));
        Ok(())
    }

    pub fn clear() {
        WINDOW_ICON.with(|stored| stored.replace(None));
    }
}

pub fn clear() {
    #[cfg(windows)]
    windows::clear();
}

#[tauri::command]
pub async fn set_aster_window_icon(
    webview: tauri::Webview,
    request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("Aster icon can only be set on the main window".into());
    }
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("Expected raw RGBA pixels".into());
    };
    let rgba: [u8; RGBA_BYTES] = bytes.as_slice().try_into()
        .map_err(|_| "Expected a 64×64 RGBA icon")?;
    #[cfg(windows)]
    {
        let main = webview.window();
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        webview.run_on_main_thread(move || {
            let result = main.hwnd()
                .map_err(|error| error.to_string())
                .and_then(|hwnd| windows::install(hwnd.0, rgba));
            let _ = result_tx.send(result);
        }).map_err(|error| error.to_string())?;
        result_rx.await.map_err(|error| error.to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = rgba;
        Ok(())
    }
}
