//! Conservative identity matching for unattended artwork searches.
fn words(title: &str) -> Vec<String> {
    let title = title
        .to_lowercase()
        .replace('&', " and ")
        .replace(['’', '\''], "");
    title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn search_title(title: &str) -> String {
    let mut words = words(title);
    let suffixes: &[&[&str]] = &[
        &["for", "windows", "10"],
        &["windows", "edition"],
        &["for", "windows"],
        &["windows", "10"],
        &["game", "preview"],
        &["pc", "edition"],
    ];
    for suffix in suffixes {
        if words.len() > suffix.len()
            && words[words.len() - suffix.len()..]
                .iter()
                .map(String::as_str)
                .eq(suffix.iter().copied())
        {
            words.truncate(words.len() - suffix.len());
            break;
        }
    }
    words.join(" ")
}

fn canonical(title: &str) -> String {
    let mut key = search_title(title);
    key = format!(" {key} ")
        .replace(" game of the year edition ", " goty ")
        .replace(" game of the year ", " goty ")
        .replace(" goty edition ", " goty ");
    key.trim().to_owned()
}

fn detail_edition(title: &str) -> (&str, Option<&'static str>) {
    const EDITIONS: &[(&str, &str)] = &[
        ("game of the year edition", "goty"), ("game of the year", "goty"), ("goty edition", "goty"), ("goty", "goty"),
        ("remastered edition", "remastered"), ("remastered", "remastered"),
        ("definitive edition", "definitive"), ("definitive", "definitive"),
        ("ultimate edition", "ultimate"), ("ultimate", "ultimate"),
        ("complete edition", "complete"), ("complete", "complete"),
        ("deluxe edition", "deluxe"), ("deluxe", "deluxe"),
    ];
    EDITIONS.iter().find_map(|&(suffix, edition)| {
        let base = title.strip_suffix(suffix)?.strip_suffix(' ')?;
        (!base.is_empty()).then_some((base, Some(edition)))
    }).unwrap_or((title, None))
}

pub(crate) fn detail_search_title(title: &str) -> String {
    let title = search_title(title);
    detail_edition(&title).0.to_owned()
}

/// The lowest match `detail_score` gives: the catalog's title is the game's numbered title plus a subtitle.
pub(crate) const SUBTITLED: u8 = 1;

fn sequel_number(word: &str) -> bool {
    const ROMAN: [&str; 19] = ["ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii", "xiii", "xiv",
        "xv", "xvi", "xvii", "xviii", "xix", "xx"];
    word.len() <= 2 && word.bytes().all(|byte| byte.is_ascii_digit()) || ROMAN.contains(&word)
}

/// A launcher often lists a game by its numbered title alone («Crash Bandicoot 4», as Battle.net's
/// uninstall entry does) where every catalog adds the subtitle («Crash Bandicoot™ 4: It's About Time»).
/// The number already says which game it is, so the part of the catalog's title before a ':' or a
/// spaced dash may stand for the whole. A title without a number never does: «Call of Duty» is not
/// «Call of Duty: Black Ops».
fn numbered_title_with_subtitle(title: &str, candidate: &str) -> bool {
    let mut words = title.split(' ');
    if !words.next_back().is_some_and(sequel_number) || words.next().is_none() { return false; }
    let cuts = candidate.match_indices(':').map(|(at, _)| at)
        .chain([" - ", " – ", " — "].into_iter().flat_map(|dash| candidate.match_indices(dash).map(|(at, _)| at)));
    cuts.into_iter().any(|at| search_title(&candidate[..at]) == title)
}

/// A metadata match preserves every substantive title token, including sequel numbers.
/// A differently named edition only stands in for the base game when the result is unique.
pub(crate) fn detail_score(title: &str, year: Option<i32>, candidate: &str, candidate_year: Option<i32>) -> u8 {
    let compared_years = year.zip(candidate_year);
    if compared_years.is_some_and(|(year, candidate)| year != candidate) { return 0; }
    let raw_candidate = candidate;
    let title = search_title(title);
    let candidate = search_title(candidate);
    let (base, edition) = detail_edition(&title);
    let (candidate_base, candidate_edition) = detail_edition(&candidate);
    if base.is_empty() { return 0; }
    if base != candidate_base {
        return if numbered_title_with_subtitle(&title, raw_candidate) { SUBTITLED } else { 0 };
    }
    let rank = if title == candidate { 3 }
        else if edition == candidate_edition { 2 }
        else if edition.is_none() || candidate_edition.is_none() { 1 }
        else { return 0 };
    2 * rank + u8::from(compared_years.is_some())
}

fn one_typo(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if !a.iter().all(u8::is_ascii_alphabetic) || !b.iter().all(u8::is_ascii_alphabetic) || a.len().min(b.len()) < 8 || a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let start = a
        .iter()
        .zip(b)
        .position(|(a, b)| a != b)
        .unwrap_or(a.len().min(b.len()));
    if a.len() == b.len() {
        return start < a.len()
            && (a[start + 1..] == b[start + 1..]
                || start + 1 < a.len()
                    && a[start] == b[start + 1]
                    && a[start + 1] == b[start]
                    && a[start + 2..] == b[start + 2..]);
    }
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    short[start..] == long[start + 1..]
}

pub(crate) fn score(query: &str, name: &str) -> u8 {
    let a = words(query);
    let b = words(name);
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    if a == b {
        return 3;
    }
    let a = canonical(query);
    let b = canonical(name);
    if a == b {
        return 2;
    }
    let a: Vec<_> = a.split_whitespace().collect();
    let b: Vec<_> = b.split_whitespace().collect();
    if a.len() < 3 || a.len() != b.len() {
        return 0;
    }
    let mut diff = a.iter().zip(&b).filter(|(l, r)| l != r);
    let Some((l, r)) = diff.next() else {
        return 0;
    };
    let release_words = [
        "remastered",
        "remaster",
        "remake",
        "remixed",
        "definitive",
        "collection",
        "expansion",
        "anniversary",
        "enhanced",
        "complete",
        "ultimate",
        "original",
        "edition",
        "artbook",
        "soundtrack",
        "classic",
    ];
    if diff.next().is_none()
        && !release_words.contains(l)
        && !release_words.contains(r)
        && one_typo(l, r)
    {
        1
    } else {
        0
    }
}

/// Equally good names with distinct provider IDs require manual selection.
pub(crate) fn unique<T, I: PartialEq>(
    rows: &[T],
    mut rank: impl FnMut(&T) -> Option<(u8, I)>,
) -> Option<usize> {
    let mut best = None;
    let mut top = 0;
    let mut tie = false;
    for (index, row) in rows.iter().enumerate() {
        let Some((score, id)) = rank(row) else {
            continue;
        };
        if score == 0 {
            continue;
        }
        if score > top {
            best = Some((index, id));
            top = score;
            tie = false;
        } else if score == top && best.as_ref().is_some_and(|(_, current)| current != &id) {
            tie = true;
        }
    }
    if tie {
        None
    } else {
        best.map(|r| r.0)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_match_a_unique_edition_and_preserve_sequels() {
        let hits = [("Control 2", None, 1), ("CONTROL™ Ultimate Edition", Some(2020), 2)];
        let pick = |title, year| unique(&hits, |(name, date, id)| Some((detail_score(title, year, name, *date), *id)));
        assert_eq!(pick("Control", None), Some(1));
        assert_eq!(pick("Control", Some(2019)), None);
        assert_eq!(pick("Control", Some(2020)), Some(1));
        assert_eq!(pick("Control 2", None), Some(0));
        assert_eq!(pick("Control Deluxe Edition", Some(2020)), None);
        assert_eq!(detail_search_title("Control® Ultimate Edition"), "control");
        assert_eq!(detail_search_title("Civilization VI"), "civilization vi");
        assert_eq!(detail_search_title("Ultimate"), "ultimate");
        assert_eq!(detail_score("Control", None, "Control II", None), 0);
    }

    /// Andrea, 21 Dec: Crash Bandicoot 4 from Battle.net had an empty page. Battle.net lists it without
    /// its subtitle, and no catalog has a game called just «Crash Bandicoot 4».
    #[test]
    fn a_numbered_title_matches_the_catalog_title_with_its_subtitle() {
        for (title, catalog) in [
            ("Crash Bandicoot 4", "Crash Bandicoot™ 4: It’s About Time"),
            ("Crash Bandicoot 4", "Crash Bandicoot 4: It's About Time"),
            ("Warcraft III", "Warcraft® III: Reforged"),
            ("Tom Clancy's Rainbow Six 3", "Tom Clancy's Rainbow Six® 3 - Raven Shield"),
            ("Mass Effect 3", "Mass Effect™ 3 – N7 Digital Deluxe"),
        ] {
            assert_eq!(detail_score(title, None, catalog, None), SUBTITLED, "{title} / {catalog}");
            assert_eq!(detail_score(title, Some(2020), catalog, Some(2021)), 0, "{title}: another year");
        }
        // Punctuation, trademarks and apostrophes never decide a match.
        for (title, catalog) in [
            ("Crash Bandicoot 4: It's About Time", "Crash Bandicoot™ 4: It’s About Time"),
            ("STAR WARS Jedi: Fallen Order™", "Star Wars Jedi - Fallen Order"),
            ("Tom Clancy’s The Division® 2", "Tom Clancy's The Division 2"),
            ("Call of Duty®: Black Ops 4", "Call of Duty: Black Ops 4"),
            ("Ratchet & Clank: Rift Apart", "Ratchet and Clank - Rift Apart"),
        ] {
            assert_eq!(detail_score(title, None, catalog, None), 6, "{title} / {catalog}");
        }
        // A subtitle names another game unless the number already told which one it is.
        for (title, catalog) in [
            ("Call of Duty", "Call of Duty: Black Ops 4"),
            ("Diablo", "Diablo: Hellfire"),
            ("Crash Bandicoot", "Crash Bandicoot 4: It's About Time"),
            ("Crash Bandicoot 4", "Crash Bandicoot 4 Remake"),
            ("Crash Bandicoot 4", "Crash Bandicoot N. Sane Trilogy"),
            ("Diablo II: Resurrected", "Diablo II"),
            ("Final Fantasy VII", "Final Fantasy VII Remake Intergrade"),
            ("2", "2: The Game"),
        ] {
            assert_eq!(detail_score(title, None, catalog, None), 0, "{title} / {catalog}");
        }
        // The game's own page wins over a subtitled one, and two subtitled ones stay unresolved.
        let hits = [("Borderlands 3: Bounty of Blood", 1), ("Borderlands 3", 2), ("Borderlands 3: Psycho Krieg", 3)];
        let pick = |rows: &[(&str, i32)]| unique(rows, |(name, id)| Some((detail_score("Borderlands 3", None, name, None), *id)));
        assert_eq!(pick(&hits), Some(1));
        assert_eq!(pick(&[hits[0], hits[2]]), None);
        assert_eq!(pick(&hits[..1]), Some(0));
    }

    #[test]
    fn details_distinguish_releases_by_year_and_keep_ties_unresolved() {
        let tomb_raider = [("Tomb Raider", Some(1996), 1), ("Tomb Raider", Some(2013), 2)];
        let pick = |year| unique(&tomb_raider, |(name, date, id)| Some((detail_score("Tomb Raider GOTY", year, name, *date), *id)));
        assert_eq!(pick(None), None);
        assert_eq!(pick(Some(2013)), Some(1));
        assert_eq!(pick(Some(2014)), None);
        for edition in ["Ultimate", "Definitive", "Game of the Year", "Complete", "Deluxe", "Remastered"] {
            let title = format!("Example {edition} Edition");
            assert!(detail_score(&title, None, "Example", None) > 0);
            assert_eq!(detail_score(&title, None, "Example II", None), 0);
        }
        let competing = [("Control Ultimate Edition", 1), ("Control Deluxe Edition", 2)];
        assert_eq!(unique(&competing, |(name, id)| Some((detail_score("Control", None, name, None), *id))), None);
    }
    #[test]
    fn storefront_suffixes_editions_and_typos_preserve_identity() {
        for (query, provider) in [
            ("RiME: Windows Edition", "RiME"),
            ("Descenders Next (Game Preview)", "Descenders Next"),
            (
                "The Elder Scrolls III: Morrowind GOTY Edition",
                "The Elder Scrolls III: Morrowind - Game of the Year Edition",
            ),
        ] {
            assert!(score(query, provider) > 0, "{query}");
        }
        assert_eq!(
            score(
                "The Elder Scrolls Morrowindd",
                "The Elder Scrolls Morrowind"
            ),
            1
        );
        for (query, provider) in [
            ("Mortal Shell Tech Beta", "Mortal Shell"),
            ("Indiana Jones Digital Artbook", "Indiana Jones"),
            ("Castle of Illusion", "Castle of Illusion Remake"),
            (
                "Star Wars Battlefront II (Classic, 2005)",
                "Star Wars Battlefront II",
            ),
            (
                "The Witcher 3 Wild Hunt Remastered",
                "The Witcher 3 Wild Hunt",
            ),
            (
                "Assassin’s Creed III Remastered Gold Edition",
                "Assassin’s Creed III Remastered",
            ),
            ("Cold Fear II", "Cold Fear III"),
        ] {
            assert_eq!(score(query, provider), 0, "{query}");
        }
        assert_eq!(unique(&[7, 8], |id| Some((2, *id))), None);
        assert_eq!(unique(&[7, 7], |id| Some((2, *id))), Some(0));
    }
}
