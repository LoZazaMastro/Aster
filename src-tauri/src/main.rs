// No console window, dev builds included: they log to aster.log instead.
#![windows_subsystem = "windows"]

fn main() {
    match std::env::args().nth(1).as_deref() {
        #[cfg(windows)]
        Some("--gaming-background") => aster_lib::watch_background_budget(),
        #[cfg(windows)]
        Some("--launch-audio") => aster_lib::watch_launch_audio(),
        #[cfg(windows)]
        Some("--setup-pad") => aster_lib::run_setup_pad(),
        #[cfg(windows)]
        Some("--lossless-host") => aster_lib::run_lossless_host(),
        Some("--restore-shell-on-exit") => aster_lib::restore_shell_on_parent_exit(),
        #[cfg(windows)]
        Some("--recover-desktop-on-exit") => aster_lib::recover_desktop_on_exit(),
        // Waits for the Aster that started it to end, then gives Windows its own pointers back.
        Some("--restore-pointer-on-exit") => aster_lib::restore_pointer_on_parent_exit(),
        // Waits for the Aster that started it to end, then gives Windows its own device sounds back.
        Some("--restore-device-sounds-on-exit") => aster_lib::restore_device_sounds_on_exit(),
        // Started elevated from Settings to install the waiting Windows updates (windows_update.rs).
        Some("--install-windows-updates") => aster_lib::install_windows_updates(),
        // Started by an Aster that has just installed its update: waits for it to end and starts Aster again.
        Some("--relaunch-after") => aster_lib::relaunch_after_update(),
        // Started by Windows after sign-in, as this account's shell (shell_mode.rs).
        Some("--shell") => aster_lib::shell_launcher(),
        _ => aster_lib::run(),
    }
}
