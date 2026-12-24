//! Driver-reported Radeon controls for Aster.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum ControlValue {
    Toggle(bool),
    Number(i32),
}

#[derive(Clone, Copy, Serialize)]
struct Range {
    min: i32,
    max: i32,
    step: i32,
}

impl Range {
    fn contains(self, value: i32) -> bool {
        (self.min..=self.max).contains(&value) && (i64::from(value) - i64::from(self.min)) % i64::from(self.step) == 0
    }
}

#[derive(Serialize)]
struct Control {
    id: &'static str,
    value: ControlValue,
    range: Option<Range>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    available: bool,
    controls: Vec<Control>,
}

#[tauri::command]
pub(crate) async fn amd_controls_status(app: AppHandle) -> Result<Status, String> {
    let resources = app.path().resource_dir().map_err(|_| "AMD controls unavailable")?;
    Ok(platform::status(&resources).await)
}

#[tauri::command]
pub(crate) async fn amd_controls_set(app: AppHandle, id: String, value: ControlValue) -> Result<Status, String> {
    let resources = app.path().resource_dir().map_err(|_| "AMD controls unavailable")?;
    platform::set(&resources, &id, value).await
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
mod platform {
    use super::{ControlValue, Status};
    use std::path::Path;

    pub(super) async fn status(_: &Path) -> Status { Status::default() }
    pub(super) async fn set(_: &Path, _: &str, _: ControlValue) -> Result<Status, String> { Err("AMD controls unavailable".into()) }
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod platform {
    use super::{Control, ControlValue, Range, Status};
    use serde_json::Value;
    use sha2::{Digest, Sha256};
    use std::fs::{self, File, OpenOptions};
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;
    use tokio::{process::Command, sync::Mutex, time::timeout};
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    const UNAVAILABLE: &str = "AMD controls unavailable";
    const REJECTED: &str = "AMD did not confirm the requested setting";
    const DIRECTORY: &str = "AMDPlayHub";
    const HELPER: &str = "adlx_helper.exe";
    // The last three are Microsoft's Visual C++ runtime, which the binding needs and Windows does not come with.
    const FILES: [(&str, usize, &str); 5] = [
        (HELPER, 310_272, "205375cba7514a1cc4feb4b047f6c27c655095d02d70a9f227f9749d54404735"),
        ("ADLXCSharpBind.dll", 89_600, "2082eb917e33d2edd7642021a13e273e9d18dd6c8f5c5bd30dd27f476f0bb481"),
        ("msvcp140.dll", 652_224, "dc1a23807996fa7876a73df67568e1d447e11c100bdcd55bd93c16102b342264"),
        ("vcruntime140.dll", 176_496, "79fff492268d30dd8a9b0d36ad40f9fb1128fe9c94f3b1fb5059f31a38584055"),
        ("vcruntime140_1.dll", 50_624, "6355ae86da8aa1ae02abd22dec90ef1cf84157eb208312380674dfe056912a47"),
    ];
    static ACCESS: Mutex<()> = Mutex::const_new(());

    fn driver_present() -> bool {
        std::env::var_os("SystemRoot").is_some_and(|system| PathBuf::from(system).join("System32/amdadlx64.dll").is_file())
    }

    fn authentic(bytes: &[u8], len: usize, hash: &str) -> bool {
        bytes.len() == len && format!("{:x}", Sha256::digest(bytes)) == hash
    }

    struct Companion {
        executable: PathBuf,
        // Keep read-only sharing while the verified executable and native binding run.
        _files: Vec<File>,
    }

    fn companion(folder: &Path) -> Option<Companion> {
        let folder = folder.canonicalize().ok()?;
        let mut held = Vec::with_capacity(FILES.len());
        if fs::read_dir(&folder).ok()?.count() != FILES.len() { return None; }
        for (name, len, hash) in FILES {
            let path = folder.join(name);
            if fs::symlink_metadata(&path).ok()?.file_type().is_symlink() { return None; }
            let mut file = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path).ok()?;
            let mut bytes = Vec::with_capacity(len);
            (&mut file).take(len as u64 + 1).read_to_end(&mut bytes).ok()?;
            if !authentic(&bytes, len, hash) { return None; }
            held.push(file);
        }
        Some(Companion { executable: folder.join(HELPER), _files: held })
    }

    async fn run(companion: &Companion, args: &[&str]) -> Result<Value, &'static str> {
        let directory = companion.executable.parent().ok_or(UNAVAILABLE)?;
        let mut child = Command::new(&companion.executable);
        child.args(args).current_dir(directory).creation_flags(CREATE_NO_WINDOW).kill_on_drop(true);
        let operation = args.first().copied().unwrap_or("unknown");
        let failure = |reason: &str| {
            crate::log::warn(&format!("Radeon ADLX {operation}: {reason}"));
            UNAVAILABLE
        };
        let output = timeout(Duration::from_secs(9), child.output()).await
            .map_err(|_| failure("helper timed out"))?
            .map_err(|error| failure(&format!("could not start helper (OS error {:?})", error.raw_os_error())))?;
        if !output.status.success() {
            return Err(failure(&format!("helper exited with status {:?}", output.status.code())));
        }
        if output.stdout.len() > 32_768 { return Err(failure("helper output exceeded the size limit")); }
        let value: Value = serde_json::from_slice(&output.stdout).map_err(|_| failure("helper returned invalid JSON"))?;
        if value.get("ok").and_then(Value::as_bool) != Some(true) { return Err(failure("driver operation returned unsuccessful status")); }
        Ok(value)
    }

    fn toggled(value: &Value, id: &'static str, supported: &str, enabled: &str) -> Option<Control> {
        if value.get(supported)?.as_bool()? != true { return None; }
        Some(Control { id, value: ControlValue::Toggle(value.get(enabled)?.as_bool()?), range: None })
    }

    fn bounded(value: &Value, id: &'static str, keys: [&str; 3], step: i32) -> Option<Control> {
        let read = |key| i32::try_from(value.get(key)?.as_i64()?).ok();
        let [current, min, max] = keys;
        let range = Range { min: read(min)?, max: read(max)?, step };
        let value = read(current)?;
        if range.min >= range.max || step <= 0 || !(range.min..=range.max).contains(&value) { return None; }
        Some(Control { id, value: ControlValue::Number(value), range: Some(range) })
    }

    fn controls(data: &Value) -> Vec<Control> {
        // Super Resolution and Fluid Motion Frames belong to the whole system: the driver offers
        // them even when it reports no graphics card of its own to tune (`gpu` false, as some
        // driver versions do). Everything else is a setting of that card.
        let gpu = data.get("gpu").and_then(Value::as_bool) == Some(true);
        let offered = |id: &str| gpu || matches!(id, "rsr" | "afmf");
        let mut list = Vec::new();
        for id in ["rsr", "afmf", "antilag", "chill", "boost", "enhanced_sync", "sharpening"] {
            if !offered(id) { continue; }
            if let Some(value) = data.get(id) { list.extend(toggled(value, id, "supported", "enabled")); }
        }
        for (id, owner, keys) in [
            ("rsr_sharpness", "rsr", ["sharpness", "smin", "smax"]),
            ("chill_min", "chill", ["min", "fmin", "fmax"]),
            ("chill_max", "chill", ["max", "fmin", "fmax"]),
            ("boost_resolution", "boost", ["resolution", "rmin", "rmax"]),
            ("sharpening_value", "sharpening", ["value", "smin", "smax"]),
        ] {
            if !offered(owner) { continue; }
            if let Some(value) = data.get(owner).filter(|value| value["supported"] == true && value["enabled"] == true) {
                let step = value.get("step").and_then(Value::as_i64).and_then(|step| i32::try_from(step).ok()).unwrap_or(1);
                list.extend(bounded(value, id, keys, step));
            }
        }
        for (key, id, step) in [
            ("brightness", "display_brightness", 1), ("contrast", "display_contrast", 1),
            ("saturation", "display_saturation", 1), ("temperature", "display_temperature", 100),
        ] {
            if !gpu { break; }
            if let Some(value) = data["display_color"].get(key).filter(|value| value["supported"] == true) {
                list.extend(bounded(value, id, ["value", "min", "max"], step));
            }
        }
        list
    }

    fn status_from(data: &Value) -> Status {
        let controls = controls(data);
        Status { available: !controls.is_empty(), controls }
    }

    async fn read_status(companion: &Companion) -> Result<Status, &'static str> {
        Ok(status_from(&run(companion, &["status"]).await?))
    }

    pub(super) async fn status(root: &Path) -> Status {
        if !driver_present() { return Status::default(); }
        let _lock = ACCESS.lock().await;
        match companion(&root.join(DIRECTORY)) {
            Some(companion) => read_status(&companion).await.unwrap_or_default(),
            None => Status::default(),
        }
    }

    fn setting_argument(controls: &[Control], control: &Control, value: ControlValue) -> Option<String> {
        match (control.value, value, control.range) {
            (ControlValue::Toggle(_), ControlValue::Toggle(value), None) => Some(if value { "on" } else { "off" }.into()),
            (ControlValue::Number(_), ControlValue::Number(value), Some(range)) if range.contains(value) => {
                let ordered = controls.iter().all(|other| match (control.id, other.id, other.value) {
                    ("chill_min", "chill_max", ControlValue::Number(max)) => value <= max,
                    ("chill_max", "chill_min", ControlValue::Number(min)) => value >= min,
                    _ => true,
                });
                ordered.then(|| value.to_string())
            }
            _ => None,
        }
    }

    pub(super) async fn set(root: &Path, id: &str, value: ControlValue) -> Result<Status, String> {
        if !driver_present() { return Err(UNAVAILABLE.into()); }
        let _lock = ACCESS.lock().await;
        let helper = companion(&root.join(DIRECTORY)).ok_or(UNAVAILABLE)?;
        let before = read_status(&helper).await?;
        let control = before.controls.iter().find(|control| control.id == id).ok_or(UNAVAILABLE)?;
        let argument = setting_argument(&before.controls, control, value).ok_or(REJECTED)?;
        if control.value == value { return Ok(before); }
        let result = run(&helper, &["set", control.id, &argument]).await.map_err(|_| REJECTED)?;
        // The helper returns the state read in the same ADLX session as the change.
        let after = if result["gpu"] == true {
            status_from(&result)
        } else {
            read_status(&helper).await.map_err(|_| REJECTED)?
        };
        if after.controls.iter().any(|control| control.id == id && control.value == value) {
            return Ok(after);
        }
        crate::log::warn(&format!("Radeon ADLX set: driver readback did not confirm {}", control.id));
        Err(REJECTED.into())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn driver_capabilities_and_live_ranges_define_the_only_allowed_writes() {
            let status = serde_json::json!({
                "gpu": true,
                "afmf": {"supported": false, "enabled": false},
                "rsr": {"supported": true, "enabled": false, "sharpness": 50, "smin": 0, "smax": 100},
                "chill": {"supported": true, "enabled": true, "min": 60, "max": 120, "fmin": 30, "fmax": 300},
                "display_color": {"temperature": {"supported": true, "value": 6500, "min": 4000, "max": 10000}}
            });
            let found = controls(&status);
            let get = |id| found.iter().find(|control| control.id == id);
            assert!(get("afmf").is_none() && get("rsr_sharpness").is_none());
            assert_eq!(setting_argument(&found, get("rsr").unwrap(), ControlValue::Toggle(true)).as_deref(), Some("on"));
            assert!(setting_argument(&found, get("rsr").unwrap(), ControlValue::Number(1)).is_none());
            let min = get("chill_min").unwrap();
            assert!(setting_argument(&found, min, ControlValue::Number(121)).is_none());
            assert_eq!(setting_argument(&found, min, ControlValue::Number(90)).as_deref(), Some("90"));
            let temperature = get("display_temperature").unwrap();
            assert!(setting_argument(&found, temperature, ControlValue::Number(6501)).is_none());
        }

        #[test]
        fn system_wide_features_stay_when_the_driver_reports_no_card() {
            // What the driver answered on a PC whose Radeon controls had disappeared.
            let status = serde_json::json!({
                "ok": true, "scope": "global", "gpu": false,
                "rsr": {"supported": true, "enabled": false, "sharpness": 50, "smin": 0, "smax": 100},
                "afmf": {"supported": false, "enabled": false}, "antilag": {"supported": false},
                "chill": {"supported": true, "enabled": true, "min": 60, "max": 120, "fmin": 30, "fmax": 300},
                "display_color": {"available": false, "temperature": {"supported": true, "value": 6500, "min": 4000, "max": 10000}}
            });
            let found = controls(&status);
            assert_eq!(found.iter().map(|control| control.id).collect::<Vec<_>>(), ["rsr"]);
            assert!(status_from(&status).available);
        }

        #[tokio::test]
        #[ignore = "requires a Radeon ADLX driver"]
        async fn packaged_radeon_reports_supported_controls() {
            let resources = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources");
            let detected = status(&resources).await;
            assert!(detected.available);
            println!("Radeon controls: {:?}", detected.controls.iter().map(|c| c.id).collect::<Vec<_>>());
        }

        #[test]
        fn companion_validation_requires_matching_size_and_sha256() {
            let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
            assert!(authentic(b"abc", 3, digest));
            assert!(!authentic(b"abc", 2, digest));
            assert!(!authentic(b"abd", 3, digest));
        }

    }
}
