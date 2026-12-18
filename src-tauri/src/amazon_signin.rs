use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tauri::{webview::WebviewBuilder, AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Url, Webview, WebviewUrl};

const PANEL: &str = "amazon-games-login";
const CANCELLED: &str = "Amazon sign-in cancelled or unavailable";
static CANCEL_EPOCH: AtomicU64 = AtomicU64::new(0);

#[cfg(windows)]
static PARENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(windows)]
pub(crate) fn owns(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    !hwnd.is_null() && PARENT.load(Ordering::Acquire) == hwnd as usize
}

#[cfg(windows)]
pub(crate) fn cancel_for_window(hwnd: windows_sys::Win32::Foundation::HWND) {
    if owns(hwnd) { CANCEL_EPOCH.fetch_add(1, Ordering::AcqRel); }
}

pub(super) fn current_epoch() -> u64 { CANCEL_EPOCH.load(Ordering::Acquire) }

#[tauri::command]
pub(crate) fn amazon_login_cancel(caller: Webview) -> Result<(), String> {
    if caller.label() != "main" { return Err(CANCELLED.into()); }
    CANCEL_EPOCH.fetch_add(1,Ordering::AcqRel);
    Ok(())
}

fn secure(url: &Url) -> bool {
    url.scheme()=="https" && url.port().is_none() && url.username().is_empty() && url.password().is_none()
}

fn single_param(url: &Url, name: &str) -> Option<String> {
    let mut fields = url.query_pairs().filter(|(k,_)| k == name);
    let value = fields.next()?.1.into_owned();
    fields.next().is_none().then_some(value)
}

/// A fresh device identity and PKCE pair for one sign-in (amazon_download::challenge).
fn new_challenge() -> Result<crate::amazon_download::Challenge, String> {
    let (mut verifier, mut serial) = ([0u8; 32], [0u8; 16]);
    getrandom::getrandom(&mut verifier).and_then(|_| getrandom::getrandom(&mut serial)).map_err(|_| "Could not start Amazon sign-in.")?;
    Ok(crate::amazon_download::challenge(verifier, serial))
}

fn callback(url: &Url) -> Option<String> {
    if !secure(url) || url.host_str()!=Some("www.amazon.com") || url.path()!="/" || url.fragment().is_some() { return None; }
    let code=single_param(url,"openid.oa2.authorization_code")?;
    (!code.is_empty() && code.len()<=4096 && code.bytes().all(|b|b.is_ascii_graphic())).then_some(code)
}

pub(super) async fn login(app: &AppHandle, http: &reqwest::Client, epoch: u64) -> Result<crate::amazon_download::Session,String> {
    let challenge=new_challenge()?;
    let url=challenge.url.clone();
    if epoch!=current_epoch() {return Err(CANCELLED.into());}
    let main=app.get_window("main").ok_or(super::UNAVAILABLE)?;
    let size=main.inner_size().map_err(|_|super::UNAVAILABLE)?;
    let width=size.width as f64;
    let height=size.height as f64;
    let scale=main.scale_factor().map_err(|_|super::UNAVAILABLE)?;
    let (tx,mut rx)=tokio::sync::mpsc::channel(1);
    let builder=WebviewBuilder::new(PANEL,WebviewUrl::External(url)).incognito(true).auto_resize()
        .data_directory(crate::paths::get().main_webview().to_path_buf())
        .disable_drag_drop_handler().devtools(false)
        .initialization_script(crate::login_window::scrollbar_script(app))
        .on_new_window(|_,_|tauri::webview::NewWindowResponse::Deny)
        .on_page_load(|_, page| {
            if page.event() == tauri::webview::PageLoadEvent::Finished && secure(page.url())
                && matches!(page.url().host_str(), Some("amazon.com" | "www.amazon.com")) && page.url().path() == "/ap/signin" {
                crate::log::info("Amazon sign-in page loaded");
            }
        })
        .on_navigation(move |url| {
            if let Some(code)=callback(url) {let _=tx.try_send(code); return false;}
            secure(url)
        });
    let builder = match crate::login_window::browser_args(app) {
        Some(args) => builder.additional_browser_args(args),
        None => builder,
    };
    let child=main.add_child(builder,LogicalPosition::new(width*0.04/scale,height*0.05/scale),
        LogicalSize::new(width*0.92/scale,height*0.82/scale)).map_err(|_| "Could not open the Amazon sign-in page.")?;
    #[cfg(windows)]
    if let Ok(hwnd) = main.hwnd() { PARENT.store(hwnd.0 as usize,Ordering::Release); }
    let result=tokio::time::timeout(Duration::from_secs(600),async {
        loop {
            if epoch!=current_epoch() || app.get_webview(PANEL).is_none() {return Err(CANCELLED);}
            tokio::select! {
                result=rx.recv()=>return result.ok_or(CANCELLED),
                _=tokio::time::sleep(Duration::from_millis(100))=>{}
            }
        }
    }).await.unwrap_or(Err("Amazon sign-in expired"));
    #[cfg(windows)]
    PARENT.store(0,Ordering::Release);
    let _=child.close();
    let _=app.emit_to("main", "amazon-login-page-closed", ());

    let code=result?;
    if epoch!=current_epoch(){return Err(CANCELLED.into());}
    crate::amazon_download::register(http,&code,&challenge).await.map_err(|_| CANCELLED.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_requires_one_code_on_the_registered_amazon_origin() {
        let valid = "https://www.amazon.com/?openid.oa2.authorization_code=example%7Cfixture";
        assert_eq!(callback(&Url::parse(valid).unwrap()).as_deref(), Some("example|fixture"));
        for wrong in [
            valid.replace(".com/", ".com.invalid/"), valid.replace(".com/", ".com:444/"),
            valid.replace("https:", "http:"), valid.replace(".com/", ".com/ap/signin"),
            format!("{valid}&openid.oa2.authorization_code=second"), format!("{valid}#fragment"),
            valid.replace("example%7Cfixture", ""), valid.replace("example%7Cfixture", "a%0Ab"),
        ] {
            assert!(callback(&Url::parse(&wrong).unwrap()).is_none());
        }
    }

    #[test]
    fn each_sign_in_gets_its_own_device_identity() {
        let (a, b) = (new_challenge().unwrap(), new_challenge().unwrap());
        assert_ne!(a.serial, b.serial);
        assert_ne!(a.verifier, b.verifier);
        assert!(secure(&a.url) && a.url.path() == "/ap/signin");
    }
}
