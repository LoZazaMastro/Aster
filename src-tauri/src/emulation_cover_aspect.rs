//! The shape of each console's boxes, as LaunchBox scanned them (Andrea, 9 Dec): a PS3 box is shorter
//! than a DVD case, a Switch case taller, an American N64 box lies on its side. The emulation library
//! lays its "original cover" grid out to it, one console at a time.
//!
//! Measured, not assumed: the median width-to-height of the covers already saved for that console's
//! games, read from each file's header. One odd scan (a box photographed with its sleeve) doesn't move a
//! median.
use std::collections::BTreeMap;
use std::io::Read;

use tauri::{AppHandle, Manager};

use crate::store::AppState;

/// Enough covers to settle a median, few enough to read in a moment.
const SAMPLES: usize = 25;
/// The header of a picture holds its size; JPEG files can carry a preview first.
const HEADER: u64 = 256 * 1024;
/// Boxes outside these bounds are no box front.
const NARROWEST: f64 = 0.4;
const WIDEST: f64 = 2.5;

fn ratio(path: &str) -> Option<f64> {
    let mut header = Vec::new();
    std::fs::File::open(path).ok()?.take(HEADER).read_to_end(&mut header).ok()?;
    let (width, height, _) = crate::artwork_providers::image_size(&header)?;
    if width < 8 || height < 8 { return None; }
    Some(width as f64 / height as f64).filter(|ratio| (NARROWEST..=WIDEST).contains(ratio))
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() { return None; }
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    Some(if values.len() % 2 == 1 { values[middle] } else { (values[middle - 1] + values[middle]) / 2.0 })
}

/// Console ids and the covers to measure for each: the first original cover of up to [`SAMPLES`] games,
/// only files Aster saved itself.
fn samples(games: &[crate::model::Game]) -> BTreeMap<String, Vec<String>> {
    let mut found = BTreeMap::<String, Vec<String>>::new();
    for game in games {
        let Some(console) = game.emulation_platform.as_deref().filter(|id| !id.is_empty()) else { continue };
        if !crate::emulation_review_artwork::has_original_cover(&game.art) { continue; }
        let Some(cover) = game.art.cover.first() else { continue };
        let list = found.entry(console.to_owned()).or_default();
        if list.len() < SAMPLES { list.push(cover.clone()); }
    }
    found
}

#[tauri::command]
pub(crate) async fn emulation_cover_aspects(app: AppHandle) -> Result<BTreeMap<String, f64>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let wanted = samples(&crate::snapshot_inner(&state, false));
        wanted.into_iter().filter_map(|(console, covers)| {
            let ratio = median(covers.iter().filter_map(|path| ratio(path)).collect())?;
            Some((console, (ratio * 1000.0).round() / 1000.0))
        }).collect()
    }).await.map_err(|_| "Could not read the covers".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_odd_scan_does_not_move_the_median() {
        // Measured on LaunchBox's European boxes, 9 Dec: PS3 0.870, and one 3DS scan at 1.129 among 0.9s.
        assert_eq!(median(vec![0.87, 0.86, 0.88]), Some(0.87));
        assert_eq!(median(vec![0.9, 1.129, 0.91, 0.9]), Some(0.905));
        assert_eq!(median(Vec::new()), None);
    }
}
