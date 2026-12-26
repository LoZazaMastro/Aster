// No console window, dev builds included: they log to aster.log instead.
#![windows_subsystem = "windows"]

fn main() {
    // The signed copy the setup makes for administrator windows runs its controller session and
    // nothing else, whatever it is asked (ui_access.rs).
    #[cfg(windows)]
    if aster_lib::is_ui_access_helper() {
        aster_lib::run_ui_access_helper();
        return;
    }
    match std::env::args().nth(1).as_deref() {
        #[cfg(windows)]
        Some("--gaming-background") => aster_lib::watch_background_budget(),
        #[cfg(windows)]
        Some("--launch-audio") => aster_lib::watch_launch_audio(),
        #[cfg(windows)]
        Some("--setup-pad") => aster_lib::run_setup_pad(),
        // Started elevated by the task the setup registers when its terms are accepted (Setup.cs PadTask).
        // The same task also points GOG's keys at a game Aster has moved (gog_move.rs).
        #[cfg(windows)]
        Some("--setup-pad-task") => if !aster_lib::run_gog_move_request() { aster_lib::run_setup_pad_task() },
        // Started elevated once, when somebody who updated Aster accepts the controller permission (setup_pad.rs).
        #[cfg(windows)]
        Some("--register-setup-pad-task") => aster_lib::register_setup_pad_task(),
        Some("--restore-shell-on-exit") => aster_lib::restore_shell_on_parent_exit(),
        #[cfg(windows)]
        Some("--recover-desktop-on-exit") => aster_lib::recover_desktop_on_exit(),
        // Waits for the Aster that started it to end, then gives Windows its own pointers back.
        Some("--restore-pointer-on-exit") => aster_lib::restore_pointer_on_parent_exit(),
        // Waits for the Aster that started it to end, then gives Windows its own device sounds back.
        Some("--restore-device-sounds-on-exit") => aster_lib::restore_device_sounds_on_exit(),
        // Started elevated from Settings to install the waiting Windows updates (windows_update.rs).
        Some("--install-windows-updates") => aster_lib::install_windows_updates(),
        // Started elevated from Settings to install one controller driver (controller_drivers.rs).
        Some("--install-controller-driver") => aster_lib::install_controller_driver(),
        // Started by the setup at every installation and update.
        Some("--install-controller-drivers") => aster_lib::install_controller_drivers(),
        // Started elevated from Settings for one change to a network (network.rs).
        Some("--change-network") => aster_lib::change_network(),
        // Started elevated from Settings or uninstall to configure Windows automatic sign-in (console_logon.rs).
        Some("--windows-autologon") => aster_lib::run_windows_autologon(),
        // Started by an Aster that has just installed its update: waits for it to end and starts Aster again.
        Some("--relaunch-after") => aster_lib::relaunch_after_update(),
        // Started by Windows after sign-in, as this account's shell (shell_mode.rs).
        Some("--shell") => aster_lib::shell_launcher(),
        _ => aster_lib::run(),
    }
}
