use tauri::AppHandle;

#[cfg(windows)]
use std::path::{Component, Path, PathBuf, Prefix};

#[cfg(windows)]
const EXECUTABLE: &str = "Amazon Games.exe";

#[cfg(windows)]
pub(crate) fn client_path(path: &Path) -> Option<String> {
    fn local_drive(path: &Path) -> bool {
        path.is_absolute()
            && matches!(path.components().next(), Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
            && !path.components().any(|part| part == Component::ParentDir)
    }

    if !local_drive(path) {
        return None;
    }
    let resolved = path.canonicalize().ok()?;
    if !local_drive(&resolved)
        || !resolved.file_name()?.to_str()?.eq_ignore_ascii_case(EXECUTABLE)
        || !resolved.is_file()
    {
        return None;
    }
    let resolved = resolved.to_str()?;
    Some(resolved.strip_prefix(r"\\?\").unwrap_or(resolved).to_owned())
}

#[cfg(windows)]
fn installed_client() -> Option<String> {
    if let Some(path) = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .and_then(|base| client_path(&base.join("Amazon Games").join("App").join(EXECUTABLE)))
    {
        return Some(path);
    }

    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    const APP_PATH: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\Amazon Games.exe";
    const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let windows = RegKey::predef(hive);
            let flags = KEY_READ | view;
            if let Ok(key) = windows.open_subkey_with_flags(APP_PATH, flags) {
                if let Ok(value) = key.get_value::<String, _>("") {
                    if let Some(path) = client_path(Path::new(value.trim().trim_matches('"'))) {
                        return Some(path);
                    }
                }
            }
            let Ok(installs) = windows.open_subkey_with_flags(UNINSTALL, flags) else { continue };
            for id in installs.enum_keys().take(4096).flatten() {
                let Ok(key) = installs.open_subkey_with_flags(id, flags) else { continue };
                if !key.get_value::<String, _>("DisplayName").is_ok_and(|name| name == "Amazon Games")
                    || !key.get_value::<String, _>("UninstallString")
                        .is_ok_and(|command| command.to_ascii_lowercase().contains("uninstall amazon games.exe"))
                {
                    continue;
                }
                if let Ok(dir) = key.get_value::<String, _>("InstallLocation") {
                    if let Some(path) = client_path(&Path::new(dir.trim().trim_matches('"')).join(EXECUTABLE)) {
                        return Some(path);
                    }
                }
            }
        }
    }
    None
}

#[tauri::command]
pub async fn amazon_games_client_available() -> bool {
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn_blocking(|| installed_client().is_some()).await.unwrap_or(false)
    }
    #[cfg(not(windows))]
    false
}

#[tauri::command]
pub async fn open_amazon_games_client(app: AppHandle) -> Result<(), String> {
    #[cfg(windows)]
    {
        let path = tauri::async_runtime::spawn_blocking(installed_client).await
            .map_err(|_| "Amazon Games app is unavailable")?
            .ok_or("Amazon Games app is unavailable")?;
        crate::launcher::open_external_window(app, path).await
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("Amazon Games app is unavailable".into())
    }
}
