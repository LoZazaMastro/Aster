use std::{fs, path::Path};

pub(crate) fn load(path: &Path) -> Option<f64> {
    let value = fs::read_to_string(path).ok()?.trim().parse::<f64>().ok()?;
    (0.0..=1.0).contains(&value).then_some(value)
}

pub(crate) fn save(path: &Path, value: f64) {
    let temporary = path.with_extension("tmp");
    if let Err(error) = fs::write(&temporary, value.to_string()).and_then(|()| fs::rename(temporary, path)) {
        crate::log::warn(&format!("Could not save music volume: {error}"));
    }
}
