//! Pure helpers for the local music library, modelled on Kodi's music scanner:
//! artist credits, album identity, compilations, multi-disc sets, `.nfo` sidecars and
//! the choice of local artwork. Nothing here touches the network or the disk, so every
//! rule can be tested on its own.

use std::collections::HashMap;

/// The album artist Kodi (and MusicBrainz) use for compilations.
pub(crate) const VARIOUS_ARTISTS: &str = "Various Artists";
const MAX_NFO_BYTES: usize = 256 * 1024;
const MAX_GENRES: usize = 8;

/// ASCII-only lowercase keeps byte offsets identical to the original string.
fn ascii_lower(value: &str) -> String {
    value.to_ascii_lowercase()
}

/// Splits an artist credit into its artists: `;`, ` / `, NUL and featuring markers
/// (`feat.`, `ft.`, `featuring`, also in brackets). `&`, `and`, `x` and commas are kept,
/// as Kodi does, because they are part of many band names (Simon & Garfunkel,
/// Earth, Wind & Fire). Use the ARTISTS tag when it is present.
pub(crate) fn split_artist_credit(credit: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for chunk in credit.split([';', '\0']).flat_map(|part| part.split(" / ")) {
        let mut rest = chunk.trim();
        loop {
            let lower = ascii_lower(rest);
            let found = [" feat. ", " feat ", " ft. ", " ft ", " featuring ", "(feat. ", "(feat ", "(ft. ", "(featuring ",
                "[feat. ", "[feat ", "[ft. ", " f/ "]
                .iter().filter_map(|marker| lower.find(marker).map(|at| (at, marker.len()))).min_by_key(|(at, _)| *at);
            let Some((at, length)) = found else { break; };
            let head = rest[..at].trim();
            if !head.is_empty() { parts.push(head.to_owned()); }
            rest = rest[at + length..].trim().trim_end_matches([')', ']']).trim();
        }
        let rest = rest.trim_end_matches([')', ']']).trim();
        if !rest.is_empty() { parts.push(rest.to_owned()); }
    }
    let mut seen = Vec::<String>::new();
    parts.retain(|name| {
        let key = artist_key(name);
        if key.is_empty() || seen.contains(&key) { return false; }
        seen.push(key);
        true
    });
    parts
}

fn fold_latin(ch: char) -> char {
    match ch {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
        'ç' | 'č' | 'ć' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' => 'u',
        'ý' | 'ÿ' => 'y',
        'š' | 'ś' => 's',
        'ž' | 'ź' | 'ż' => 'z',
        'ł' => 'l',
        'ř' => 'r',
        other => other,
    }
}

/// Comparison key for an artist name: case, accents, punctuation, `&`/`and` and a
/// leading or trailing "The" don't matter ("The Beatles" = "Beatles, The" = "beatles").
pub(crate) fn artist_key(name: &str) -> String {
    let lower = name.trim().to_lowercase().replace(['&', '+'], " and ");
    let mut words: Vec<String> = lower
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.chars().map(fold_latin).collect())
        .collect();
    if words.len() > 1 && words.first().is_some_and(|word| word == "the") { words.remove(0); }
    if words.len() > 1 && words.last().is_some_and(|word| word == "the") { words.pop(); }
    words.join(" ")
}

/// Comparison key for an album title (same rules as artists, keeping a leading "The").
pub(crate) fn title_key(title: &str) -> String {
    title.trim().to_lowercase().replace('&', " and ")
        .split(|ch: char| !ch.is_alphanumeric()).filter(|word| !word.is_empty())
        .map(|word| word.chars().map(fold_latin).collect::<String>())
        .collect::<Vec<_>>().join(" ")
}

pub(crate) fn is_various_artists(name: &str) -> bool {
    matches!(artist_key(name).as_str(),
        "various artists" | "various" | "va" | "v a" | "artisti vari" | "vari" | "artisti diversi"
        | "verschiedene interpreten" | "verschiedene kunstler" | "verschiedene" | "varios artistas" | "varios"
        | "artistes divers" | "artistes varies" | "divers" | "разные исполнители" | "сборник" | "various artist")
}

/// "Album (Disc 2)", "Album [CD 1]", "Album - CD2", "Album, Disc 1 of 2" → ("Album", Some(n)).
pub(crate) fn album_title_and_disc(title: &str) -> (String, Option<u16>) {
    let trimmed = title.trim();
    let lower = ascii_lower(trimmed);
    for marker in ["disc", "disk", "cd"] {
        let mut search = lower.len();
        while let Some(at) = lower[..search].rfind(marker) {
            search = at;
            let before = lower[..at].trim_end();
            let opener = before.chars().last();
            if at == 0 || !matches!(opener, Some('(' | '[' | '-' | ',' | ':')) && !lower[..at].ends_with(' ') { continue; }
            let after = lower[at + marker.len()..].trim_start_matches([' ', '.', '_', '#']);
            let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
            if digits.is_empty() || digits.len() > 2 { continue; }
            let mut tail = after[digits.len()..].trim_start();
            if let Some(rest) = tail.strip_prefix("of") {
                let rest = rest.trim_start();
                let count = rest.chars().take_while(char::is_ascii_digit).count();
                if count == 0 { continue; }
                tail = rest[count..].trim_start();
            }
            let tail = tail.trim_start_matches([')', ']']).trim();
            if !tail.is_empty() { continue; }
            let head = trimmed[..at].trim_end().trim_end_matches(['(', '[']).trim_end()
                .trim_end_matches(['-', ',', ':']).trim_end();
            if head.is_empty() { continue; }
            return (head.to_owned(), digits.parse().ok().filter(|disc| *disc > 0));
        }
    }
    (trimmed.to_owned(), None)
}

/// A per-disc folder inside an album ("CD1", "Disc 2", "disk_01 - Bonus").
pub(crate) fn disc_folder(name: &str) -> Option<u16> {
    let lower = ascii_lower(name.trim());
    let rest = ["disc", "disk", "cd"].iter().find_map(|marker| lower.strip_prefix(marker))?;
    let rest = rest.trim_start_matches([' ', '-', '_', '.', '#']);
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() || digits.len() > 2 { return None; }
    let next = rest[digits.len()..].chars().next();
    if next.is_some_and(char::is_alphanumeric) { return None; }
    digits.parse().ok().filter(|disc| *disc > 0)
}

/// First plausible year in a date tag ("1999", "1999-03-01", "03/01/1999", "1999T…").
pub(crate) fn year_of(value: &str) -> Option<u16> {
    let bytes = value.trim().as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_digit() {
            let start = index;
            while index < bytes.len() && bytes[index].is_ascii_digit() { index += 1; }
            if index - start == 4 {
                let year: u16 = value.trim()[start..index].parse().ok()?;
                if (1000..=2999).contains(&year) { return Some(year); }
            }
        } else {
            index += 1;
        }
    }
    None
}

pub(crate) fn truthy(value: &str) -> bool {
    matches!(ascii_lower(value.trim()).as_str(), "1" | "true" | "yes" | "y" | "on")
}

const ID3V1_GENRES: [&str; 80] = [
    "Blues", "Classic Rock", "Country", "Dance", "Disco", "Funk", "Grunge", "Hip-Hop", "Jazz", "Metal",
    "New Age", "Oldies", "Other", "Pop", "R&B", "Rap", "Reggae", "Rock", "Techno", "Industrial",
    "Alternative", "Ska", "Death Metal", "Pranks", "Soundtrack", "Euro-Techno", "Ambient", "Trip-Hop", "Vocal", "Jazz+Funk",
    "Fusion", "Trance", "Classical", "Instrumental", "Acid", "House", "Game", "Sound Clip", "Gospel", "Noise",
    "Alternative Rock", "Bass", "Soul", "Punk", "Space", "Meditative", "Instrumental Pop", "Instrumental Rock", "Ethnic", "Gothic",
    "Darkwave", "Techno-Industrial", "Electronic", "Pop-Folk", "Eurodance", "Dream", "Southern Rock", "Comedy", "Cult", "Gangsta",
    "Top 40", "Christian Rap", "Pop/Funk", "Jungle", "Native American", "Cabaret", "New Wave", "Psychedelic", "Rave", "Showtunes",
    "Trailer", "Lo-Fi", "Tribal", "Acid Punk", "Acid Jazz", "Polka", "Retro", "Musical", "Rock & Roll", "Hard Rock",
];

fn genre_name(raw: &str) -> Option<String> {
    let value = raw.trim();
    // "(17)", "17" and "(17)Rock" from old ID3 tags.
    let (number, rest) = match value.strip_prefix('(').and_then(|inner| inner.split_once(')')) {
        Some((number, rest)) if number.bytes().all(|b| b.is_ascii_digit()) => (Some(number), rest.trim()),
        _ if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => (Some(value), ""),
        _ => (None, value),
    };
    if !rest.is_empty() { return Some(rest.to_owned()); }
    let index: usize = number?.parse().ok()?;
    ID3V1_GENRES.get(index).map(|name| (*name).to_owned())
}

/// Genres from any number of tag values: split on `;`, `/`, `|` and NUL, legacy ID3 numbers
/// translated, duplicates (any case) removed.
pub(crate) fn normalize_genres<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut genres: Vec<String> = Vec::new();
    for value in values {
        let numeric = genre_name(value).filter(|_| value.trim().starts_with('(') || value.trim().bytes().all(|b| b.is_ascii_digit()));
        let parts: Vec<String> = match numeric {
            Some(name) => vec![name],
            None => value.split([';', '/', '|', '\0']).filter_map(genre_name).collect(),
        };
        for genre in parts {
            let genre = genre.trim().to_owned();
            if genre.is_empty() || genre.chars().count() > 60 || genre.chars().any(char::is_control) { continue; }
            if matches!(ascii_lower(&genre).as_str(), "other" | "unknown" | "genre" | "misc") { continue; }
            if genres.iter().any(|known| known.to_lowercase() == genre.to_lowercase()) { continue; }
            genres.push(genre);
            if genres.len() >= MAX_GENRES { return genres; }
        }
    }
    genres
}

/// A MusicBrainz identifier in canonical lowercase form.
pub(crate) fn musicbrainz_id(value: &str) -> Option<String> {
    let value = value.trim();
    if value.len() != 36 || !value.bytes().enumerate().all(|(index, ch)| {
        if matches!(index, 8 | 13 | 18 | 23) { ch == b'-' } else { ch.is_ascii_hexdigit() }
    }) { return None; }
    Some(value.to_ascii_lowercase())
}

/// The MusicBrainz id inside a link such as `https://musicbrainz.org/release/<id>`.
fn linked_musicbrainz_id(text: &str, kind: &str) -> Option<String> {
    let marker = format!("musicbrainz.org/{kind}/");
    let at = text.find(&marker)? + marker.len();
    musicbrainz_id(text.get(at..at + 36)?)
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct AlbumNfo {
    pub title: Option<String>,
    pub artists: Vec<String>,
    pub artist_mbid: Option<String>,
    pub release_mbid: Option<String>,
    pub release_group_mbid: Option<String>,
    pub genres: Vec<String>,
    pub year: Option<u16>,
    pub release_year: Option<u16>,
    pub compilation: Option<bool>,
    pub review: Option<String>,
    pub thumbs: Vec<String>,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct ArtistNfo {
    pub name: Option<String>,
    pub mbid: Option<String>,
    pub genres: Vec<String>,
    pub biography: Option<String>,
    pub thumbs: Vec<String>,
    pub fanart: Vec<String>,
}

fn nfo_document(xml: &str) -> Option<roxmltree::Document<'_>> {
    if xml.len() > MAX_NFO_BYTES { return None; }
    // Kodi writes a BOM and sometimes a trailing URL after the XML; parse up to the root's end.
    roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')).ok()
}

fn text_of(node: roxmltree::Node) -> Option<String> {
    let text = node.text()?.trim();
    (!text.is_empty() && text.chars().count() <= 8_000).then(|| text.to_owned())
}

fn child_text(root: roxmltree::Node, name: &str) -> Option<String> {
    root.children().filter(|node| node.is_element() && node.tag_name().name().eq_ignore_ascii_case(name)).find_map(text_of)
}

fn children_text(root: roxmltree::Node, name: &str) -> Vec<String> {
    root.children().filter(|node| node.is_element() && node.tag_name().name().eq_ignore_ascii_case(name)).filter_map(text_of).collect()
}

fn xml_root<'a>(xml: &'a str, root: &str) -> Option<(roxmltree::Document<'a>, bool)> {
    // Kodi allows trailing text (a scraper URL) after the closing tag.
    let end = ascii_lower(xml).rfind(&format!("</{root}>")).map(|at| at + root.len() + 3);
    let document = nfo_document(&xml[..end.unwrap_or(xml.len())])?;
    let matches = document.root_element().tag_name().name().eq_ignore_ascii_case(root);
    Some((document, matches))
}

/// Kodi `album.nfo`. A "URL nfo" holding only a MusicBrainz release link is accepted too.
pub(crate) fn parse_album_nfo(xml: &str) -> Option<AlbumNfo> {
    if xml.len() > MAX_NFO_BYTES { return None; }
    let Some((document, true)) = xml_root(xml, "album") else {
        let release_mbid = linked_musicbrainz_id(xml, "release");
        let release_group_mbid = linked_musicbrainz_id(xml, "release-group");
        return (release_mbid.is_some() || release_group_mbid.is_some())
            .then(|| AlbumNfo { release_mbid, release_group_mbid, ..AlbumNfo::default() });
    };
    let root = document.root_element();
    let mut nfo = AlbumNfo {
        title: child_text(root, "title"),
        release_mbid: child_text(root, "musicbrainzalbumid").and_then(|id| musicbrainz_id(&id)),
        release_group_mbid: child_text(root, "musicbrainzreleasegroupid").and_then(|id| musicbrainz_id(&id)),
        genres: normalize_genres(children_text(root, "genre").iter().map(String::as_str)),
        compilation: child_text(root, "compilation").map(|value| truthy(&value)),
        review: child_text(root, "review"),
        thumbs: children_text(root, "thumb"),
        ..AlbumNfo::default()
    };
    let release = child_text(root, "releasedate").or_else(|| child_text(root, "year")).and_then(|value| year_of(&value));
    let original = child_text(root, "originalreleasedate").and_then(|value| year_of(&value));
    nfo.year = original.or(release);
    nfo.release_year = release.filter(|year| Some(*year) != nfo.year);
    for credit in root.children().filter(|node| node.is_element() && node.tag_name().name().eq_ignore_ascii_case("albumArtistCredits")) {
        if let Some(name) = child_text(credit, "artist") { nfo.artists.push(name); }
        if nfo.artist_mbid.is_none() {
            nfo.artist_mbid = child_text(credit, "musicBrainzArtistID").and_then(|id| musicbrainz_id(&id));
        }
    }
    if nfo.artists.is_empty() {
        nfo.artists = children_text(root, "artist").iter().flat_map(|name| split_artist_credit(name)).collect();
    }
    if nfo.compilation.is_none() && nfo.artists.iter().any(|name| is_various_artists(name)) { nfo.compilation = Some(true); }
    Some(nfo)
}

/// Kodi `artist.nfo`.
pub(crate) fn parse_artist_nfo(xml: &str) -> Option<ArtistNfo> {
    if xml.len() > MAX_NFO_BYTES { return None; }
    let Some((document, true)) = xml_root(xml, "artist") else {
        let mbid = linked_musicbrainz_id(xml, "artist")?;
        return Some(ArtistNfo { mbid: Some(mbid), ..ArtistNfo::default() });
    };
    let root = document.root_element();
    let fanart = root.children()
        .filter(|node| node.is_element() && node.tag_name().name().eq_ignore_ascii_case("fanart"))
        .flat_map(|node| children_text(node, "thumb")).collect();
    Some(ArtistNfo {
        name: child_text(root, "name"),
        mbid: child_text(root, "musicBrainzArtistID").and_then(|id| musicbrainz_id(&id)),
        genres: normalize_genres(children_text(root, "genre").iter().map(String::as_str)),
        biography: child_text(root, "biography"),
        thumbs: children_text(root, "thumb"),
        fanart,
    })
}

/// Artist information found on disk (artist folder art and `artist.nfo`).
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
pub(crate) struct LocalArtist {
    pub name: String,
    pub mbid: Option<String>,
    pub portrait: Option<String>,
    pub background: Option<String>,
    pub biography: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ArtKind {
    AlbumCover,
    ArtistPortrait,
    ArtistBackground,
}

const IMAGE_EXTENSIONS: [&str; 5] = ["jpg", "jpeg", "png", "webp", "gif"];

fn art_rank(name: &str, kind: ArtKind) -> Option<(usize, usize)> {
    let lower = ascii_lower(name);
    let (stem, extension) = lower.rsplit_once('.')?;
    let extension = IMAGE_EXTENSIONS.iter().position(|known| *known == extension)?;
    let stems: &[&str] = match kind {
        ArtKind::AlbumCover => &["cover", "folder", "front", "album", "thumb", "albumartlarge", "albumart", "albumartsmall"],
        ArtKind::ArtistPortrait => &["artist", "folder", "thumb", "portrait", "photo"],
        ArtKind::ArtistBackground => &["fanart", "backdrop", "background", "fanart1", "artist-fanart"],
    };
    if let Some(rank) = stems.iter().position(|known| *known == stem) { return Some((rank, extension)); }
    // Windows Media Player names: AlbumArt_{GUID}_Large.jpg / _Small.jpg.
    if kind == ArtKind::AlbumCover && stem.starts_with("albumart_{") {
        return Some((if stem.ends_with("_large") { 5 } else { 7 }, extension));
    }
    None
}

/// Picks the local image Kodi would use among the file names of one folder.
pub(crate) fn pick_art<'a>(names: impl IntoIterator<Item = &'a str>, kind: ArtKind) -> Option<&'a str> {
    names.into_iter().filter_map(|name| art_rank(name, kind).map(|rank| (rank, name))).min_by_key(|(rank, _)| *rank).map(|(_, name)| name)
}

/// Name order of a local album cover (lower is better), `None` when the file isn't one.
pub(crate) fn album_art_rank(name: &str) -> Option<usize> {
    let lower = ascii_lower(name);
    let (stem, extension) = lower.rsplit_once('.')?;
    // "Front Cover.jpg", "cover_front.png", "Cover (front).jpg" are covers too.
    let words: Vec<&str> = stem.split(|ch: char| !ch.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let joined = format!("{}.{extension}", words.join(""));
    let rank = art_rank(&joined, ArtKind::AlbumCover).or_else(|| art_rank(name, ArtKind::AlbumCover))
        .or_else(|| matches!(words.as_slice(), ["front", "cover"] | ["cover", "front"] | ["album", "cover"]).then(|| (2, 0)))?;
    Some(rank.0 * IMAGE_EXTENSIONS.len() + rank.1)
}

/// Pixel size from an image header (JPEG, PNG, GIF, WebP, BMP), without decoding the image.
pub(crate) fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let be16 = |at: usize| Some(u32::from(u16::from_be_bytes([*bytes.get(at)?, *bytes.get(at + 1)?])));
    let le16 = |at: usize| Some(u32::from(u16::from_le_bytes([*bytes.get(at)?, *bytes.get(at + 1)?])));
    let le24 = |at: usize| Some(u32::from(*bytes.get(at)?) | u32::from(*bytes.get(at + 1)?) << 8 | u32::from(*bytes.get(at + 2)?) << 16);
    let size = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.get(12..16) == Some(b"IHDR") {
        let word = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        (word(16)?, word(20)?)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        (le16(6)?, le16(8)?)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        match bytes.get(12..16)? {
            b"VP8 " => (le16(26)? & 0x3fff, le16(28)? & 0x3fff),
            b"VP8L" => {
                let bits = u32::from_le_bytes(bytes.get(21..25)?.try_into().ok()?);
                ((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)
            }
            b"VP8X" => (le24(24)? + 1, le24(27)? + 1),
            _ => return None,
        }
    } else if bytes.starts_with(b"BM") {
        let word = |at: usize| Some(i32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        (word(18)?.unsigned_abs(), word(22)?.unsigned_abs())
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        let mut at = 2;
        loop {
            while bytes.get(at) == Some(&0xff) && bytes.get(at + 1) == Some(&0xff) { at += 1; }
            if *bytes.get(at)? != 0xff { return None; }
            let marker = *bytes.get(at + 1)?;
            if matches!(marker, 0xd8 | 0x01 | 0xd0..=0xd7) { at += 2; continue; }
            if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
                break (be16(at + 7)?, be16(at + 5)?);
            }
            at += 2 + usize::try_from(be16(at + 2)?).ok()?;
        }
    } else {
        return None;
    };
    (size.0 > 0 && size.1 > 0).then_some(size)
}

/// One possible album cover: a picture beside the music or artwork extracted from the tags.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CoverCandidate {
    pub path: String,
    /// Pixel size, when the header could be read.
    pub size: Option<(u32, u32)>,
    /// Name order beside the music (see `album_art_rank`); embedded artwork comes after.
    pub rank: usize,
}

/// Rank given to artwork embedded in the tags: after any picture file of the same size.
pub(crate) const EMBEDDED_COVER_RANK: usize = 1_000;

/// The sharpest cover: the smaller side decides (a 200 px `folder.jpg` written by Windows
/// Media Player must never hide a 1400 px front cover inside the tags), then the pixel count,
/// then the usual name order (cover, folder, front…), so equal pictures keep Kodi's choice.
pub(crate) fn best_cover(candidates: &[CoverCandidate]) -> Option<&CoverCandidate> {
    candidates.iter().max_by(|a, b| {
        let side = |candidate: &CoverCandidate| candidate.size.map_or(0, |(width, height)| width.min(height));
        let pixels = |candidate: &CoverCandidate| candidate.size.map_or(0, |(width, height)| u64::from(width) * u64::from(height));
        side(a).cmp(&side(b)).then_with(|| pixels(a).cmp(&pixels(b))).then_with(|| b.rank.cmp(&a.rank)).then_with(|| b.path.cmp(&a.path))
    })
}

/// Below this side the tags are worth reading even when a cover file sits beside the music.
pub(crate) const SHARP_COVER_SIDE: u32 = 1_000;

/// One track as seen by the album resolver.
#[derive(Clone, Debug, Default)]
pub(crate) struct AlbumInput {
    pub album: Option<String>,
    /// Folder that holds the album (a disc folder "CD1" already replaced by its parent).
    pub folder: String,
    pub album_artist: Option<String>,
    pub artists: Vec<String>,
    pub release_mbid: Option<String>,
    pub compilation: bool,
    pub disc: Option<u16>,
    pub track: Option<u16>,
    /// Original release year, to keep apart same-named records of different years.
    pub year: Option<u16>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AlbumResolution {
    pub id: String,
    pub title: String,
    pub album_artist: String,
    pub compilation: bool,
    /// Disc number taken from a "(Disc 2)" suffix when the tag had none.
    pub disc: Option<u16>,
}

fn stable_id(key: &str) -> String {
    // FNV-1a: deterministic across runs and platforms.
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in key.bytes() { hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3); }
    format!("al{hash:016x}")
}

fn most_common<'a>(values: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for value in values {
        match counts.iter_mut().find(|(known, _)| artist_key(known) == artist_key(value)) {
            Some((_, count)) => *count += 1,
            None => counts.push((value, 1)),
        }
    }
    counts.into_iter().max_by_key(|(_, count)| *count).map(|(value, _)| value)
}

/// (disc, track) of a track, for telling one album from two albums that share a title.
fn position(input: &AlbumInput, title_disc: Option<u16>) -> Option<(u16, u16)> {
    Some((input.disc.or(title_disc).unwrap_or(1), input.track?))
}

/// True when the same disc and track number appear twice.
fn positions_repeat(positions: impl IntoIterator<Item = (u16, u16)>) -> bool {
    let mut seen = std::collections::HashSet::new();
    positions.into_iter().any(|position| !seen.insert(position))
}

/// One provisional album while resolving.
struct Draft {
    key: String,
    members: Vec<usize>,
    folders: Vec<String>,
    /// No album artist tag of its own, or one that only repeats each track's artist (taggers
    /// often copy TPE1 into TPE2 track by track), or "Various Artists": such albums may be
    /// pieces of one record spread by artist.
    loose: bool,
}

/// Groups tracks into albums. The MusicBrainz release id wins; otherwise the album title
/// with its album artist (ALBUMARTIST / TPE2); without one, the album title within its
/// folder. A compilation flag (TCMP / cpil) without an album artist means "Various Artists".
///
/// One record is never shown once per track artist: pieces of the same title whose album
/// artist is missing or only repeats the track artist are joined when their disc and track
/// numbers fit together (a soundtrack ripped into one folder per artist, or tagged with the
/// track artist as album artist). Same-named albums in one folder are split by artist only
/// when each part is a real album on its own (several tracks, no repeated numbers).
pub(crate) fn resolve_albums(inputs: &[AlbumInput]) -> Vec<Option<AlbumResolution>> {
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    let mut titles: Vec<Option<(String, Option<u16>)>> = Vec::with_capacity(inputs.len());
    for (index, input) in inputs.iter().enumerate() {
        let Some(album) = input.album.as_deref().map(str::trim).filter(|album| !album.is_empty()) else { titles.push(None); continue; };
        let (title, disc) = album_title_and_disc(album);
        let tagged = input.album_artist.as_deref().filter(|name| !name.trim().is_empty());
        let key = if let Some(release) = &input.release_mbid {
            format!("mb:{release}")
        } else if tagged.is_some_and(is_various_artists) || (tagged.is_none() && input.compilation) {
            format!("aa:various artists:{}", title_key(&title))
        } else if let Some(artist) = tagged {
            format!("aa:{}:{}", artist_key(artist), title_key(&title))
        } else {
            format!("dir:{}:{}", input.folder.to_lowercase(), title_key(&title))
        };
        titles.push(Some((title, disc)));
        groups.entry(key).or_default().push(index);
    }
    let primary = |index: usize| inputs[index].artists.first().map(String::as_str).unwrap_or("");
    let place = |index: usize| position(&inputs[index], titles[index].as_ref().and_then(|(_, disc)| *disc));

    // Same title in one folder with repeated numbers: separate albums only if every artist's
    // part is an album on its own; otherwise (a soundtrack without disc numbers) one record.
    let mut sorted: Vec<(String, Vec<usize>)> = groups.into_iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut drafts: Vec<Draft> = Vec::new();
    for (key, members) in sorted {
        let untagged = members.iter().all(|index| inputs[*index].album_artist.as_deref().is_none_or(|name| name.trim().is_empty()));
        let flagged = members.iter().any(|index| inputs[*index].compilation);
        if key.starts_with("dir:") && untagged && !flagged && positions_repeat(members.iter().filter_map(|index| place(*index))) {
            let mut parts: Vec<(String, Vec<usize>)> = Vec::new();
            for index in &members {
                let artist = artist_key(primary(*index));
                match parts.iter_mut().find(|(known, _)| *known == artist) {
                    Some((_, part)) => part.push(*index),
                    None => parts.push((artist, vec![*index])),
                }
            }
            // Each part must look like a record: two tracks or more, all numbered, starting at
            // track 1, without repeated numbers.
            let albums = parts.len() > 1 && parts.iter().all(|(_, part)| part.len() >= 2
                && part.iter().all(|index| place(*index).is_some())
                && part.iter().any(|index| inputs[*index].track == Some(1))
                && !positions_repeat(part.iter().filter_map(|index| place(*index))));
            if albums {
                for (artist, part) in parts {
                    drafts.push(Draft { key: format!("{key}:by:{artist}"), folders: vec![inputs[part[0]].folder.to_lowercase()], members: part, loose: false });
                }
                continue;
            }
        }
        let various = key.starts_with("aa:various artists:");
        let mirrored = members.iter().all(|index| {
            let Some(tag) = inputs[*index].album_artist.as_deref().filter(|name| !name.trim().is_empty()) else { return true; };
            let tag = artist_key(tag);
            inputs[*index].artists.iter().any(|name| artist_key(name) == tag)
        });
        let mut folders: Vec<String> = members.iter().map(|index| inputs[*index].folder.to_lowercase()).collect();
        folders.sort();
        folders.dedup();
        drafts.push(Draft { loose: !key.starts_with("mb:") && (various || mirrored), key, members, folders });
    }

    // Join the loose pieces of one record: same title, numbers that fit together, no
    // conflicting years; across folders only small pieces (one artist's track or three).
    let year_of_member = |index: usize| inputs[index].year;
    let mut order: Vec<usize> = (0..drafts.len()).collect();
    order.sort_by(|a, b| drafts[*b].members.len().cmp(&drafts[*a].members.len()).then_with(|| drafts[*a].key.cmp(&drafts[*b].key)));
    let mut clusters: Vec<Vec<usize>> = Vec::new();
    'draft: for draft in order {
        let piece = &drafts[draft];
        if piece.loose {
            let title = titles[piece.members[0]].as_ref().map(|(title, _)| title_key(title));
            for cluster in clusters.iter_mut() {
                let head = &drafts[cluster[0]];
                if !head.loose || titles[head.members[0]].as_ref().map(|(title, _)| title_key(title)) != title { continue; }
                let members: Vec<usize> = cluster.iter().flat_map(|draft| drafts[*draft].members.iter().copied()).collect();
                let numbered = members.iter().chain(&piece.members).all(|index| place(*index).is_some());
                if !numbered || positions_repeat(members.iter().chain(&piece.members).filter_map(|index| place(*index))) { continue; }
                let years: Vec<u16> = members.iter().chain(&piece.members).filter_map(|index| year_of_member(*index)).collect();
                if years.iter().any(|year| Some(year) != years.first()) { continue; }
                let shared_folder = cluster.iter().any(|draft| drafts[*draft].folders.iter().any(|folder| piece.folders.contains(folder)));
                if !shared_folder && piece.members.len() > 3 && members.len() > 3 { continue; }
                cluster.push(draft);
                continue 'draft;
            }
        }
        clusters.push(vec![draft]);
    }

    let mut result = vec![None; inputs.len()];
    for cluster in clusters {
        let head = &drafts[cluster[0]];
        let members: Vec<usize> = cluster.iter().flat_map(|draft| drafts[*draft].members.iter().copied()).collect();
        let tags: Vec<&str> = members.iter().filter_map(|index| inputs[*index].album_artist.as_deref()).filter(|name| !name.trim().is_empty()).collect();
        let mut tag_keys: Vec<String> = tags.iter().map(|name| if is_various_artists(name) { "various artists".to_owned() } else { artist_key(name) }).collect();
        tag_keys.sort();
        tag_keys.dedup();
        let mut primaries: Vec<String> = members.iter().map(|index| artist_key(primary(*index))).filter(|key| !key.is_empty()).collect();
        primaries.sort();
        primaries.dedup();
        let flagged = members.iter().any(|index| inputs[*index].compilation);
        let various = flagged || tag_keys.iter().any(|key| key == "various artists") || tag_keys.len() > 1;
        let (album_artist, compilation) = if various {
            (VARIOUS_ARTISTS.to_owned(), true)
        } else if let Some(tag) = tag_keys.first() {
            let untagged_differ = members.iter().any(|index| inputs[*index].album_artist.as_deref().is_none_or(|name| name.trim().is_empty())
                && !primary(*index).is_empty() && artist_key(primary(*index)) != *tag);
            if cluster.len() > 1 && untagged_differ { (VARIOUS_ARTISTS.to_owned(), true) }
            else { (most_common(tags.iter().copied()).unwrap_or(tag).to_owned(), false) }
        } else if primaries.len() <= 1 {
            (most_common(members.iter().map(|index| primary(*index)).filter(|name| !name.is_empty())).unwrap_or("").to_owned(), false)
        } else {
            (VARIOUS_ARTISTS.to_owned(), true)
        };
        let id = stable_id(&head.key);
        let title = titles[head.members[0]].as_ref().map(|(title, _)| title.clone()).unwrap_or_default();
        for index in members {
            let disc = titles[index].as_ref().and_then(|(_, disc)| *disc);
            result[index] = Some(AlbumResolution { id: id.clone(), title: title.clone(), album_artist: album_artist.clone(), compilation,
                disc: if inputs[index].disc.is_none() { disc } else { None } });
        }
    }
    result
}

/// Chooses one spelling per artist (the most frequent) so "The Beatles", "Beatles" and
/// "the beatles" become one artist. Returns key → display name.
pub(crate) fn canonical_artist_names<'a>(names: impl IntoIterator<Item = &'a str>) -> HashMap<String, String> {
    let mut counts: HashMap<String, Vec<(&str, usize)>> = HashMap::new();
    for name in names {
        let key = artist_key(name);
        if key.is_empty() { continue; }
        let spellings = counts.entry(key).or_default();
        match spellings.iter_mut().find(|(known, _)| *known == name) {
            Some((_, count)) => *count += 1,
            None => spellings.push((name, 1)),
        }
    }
    counts.into_iter().map(|(key, spellings)| {
        let best = spellings.iter().max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0))).map(|(name, _)| (*name).to_owned()).unwrap_or_default();
        (key, best)
    }).collect()
}

/// Wikipedia-sized excerpt for a local biography: whole sentences, at most `limit` characters.
pub(crate) fn short_biography(text: &str, limit: usize) -> Option<String> {
    let clean: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() < 20 { return None; }
    if clean.chars().count() <= limit { return Some(clean); }
    let short: String = clean.chars().take(limit).collect();
    if let Some(end) = short.rfind(". ").filter(|end| *end > limit / 3) { return Some(short[..=end].to_owned()); }
    Some(format!("{}…", short.rsplit_once(' ').map(|(part, _)| part).unwrap_or(&short)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_featuring_credits_but_keeps_band_names() {
        assert_eq!(split_artist_credit("Daft Punk feat. Pharrell Williams"), ["Daft Punk", "Pharrell Williams"]);
        assert_eq!(split_artist_credit("Calvin Harris (ft. Rihanna)"), ["Calvin Harris", "Rihanna"]);
        assert_eq!(split_artist_credit("A; B ;C"), ["A", "B", "C"]);
        assert_eq!(split_artist_credit("AC/DC"), ["AC/DC"]);
        assert_eq!(split_artist_credit("Queen / David Bowie"), ["Queen", "David Bowie"]);
        assert_eq!(split_artist_credit("Simon & Garfunkel"), ["Simon & Garfunkel"]);
        assert_eq!(split_artist_credit("Earth, Wind & Fire"), ["Earth, Wind & Fire"]);
        assert_eq!(split_artist_credit("Jay-Z Featuring Alicia Keys"), ["Jay-Z", "Alicia Keys"]);
        assert_eq!(split_artist_credit("Beatles; The Beatles"), ["Beatles"]);
        assert!(split_artist_credit("  ").is_empty());
    }

    #[test]
    fn artist_keys_ignore_case_accents_and_the() {
        assert_eq!(artist_key("The Beatles"), "beatles");
        assert_eq!(artist_key("Beatles, The"), "beatles");
        assert_eq!(artist_key("BEYONCÉ"), artist_key("Beyonce"));
        assert_eq!(artist_key("Simon & Garfunkel"), artist_key("Simon and Garfunkel"));
        assert_eq!(artist_key("The The"), "the");
        assert_eq!(artist_key("The"), "the");
        assert!(is_various_artists("V.A."));
        assert!(is_various_artists("Artisti Vari"));
        assert!(!is_various_artists("Various Cruelties"));
    }

    #[test]
    fn strips_disc_markers_from_titles_and_folders() {
        assert_eq!(album_title_and_disc("The Wall (Disc 2)"), ("The Wall".into(), Some(2)));
        assert_eq!(album_title_and_disc("Mellon Collie [CD 1]"), ("Mellon Collie".into(), Some(1)));
        assert_eq!(album_title_and_disc("Live - CD2"), ("Live".into(), Some(2)));
        assert_eq!(album_title_and_disc("Anthology, Disc 1 of 3"), ("Anthology".into(), Some(1)));
        assert_eq!(album_title_and_disc("CD"), ("CD".into(), None));
        assert_eq!(album_title_and_disc("Disco Inferno"), ("Disco Inferno".into(), None));
        assert_eq!(album_title_and_disc("ABCD 2"), ("ABCD 2".into(), None));
        assert_eq!(disc_folder("CD1"), Some(1));
        assert_eq!(disc_folder("Disc 02 - Bonus"), Some(2));
        assert_eq!(disc_folder("disk_3"), Some(3));
        assert_eq!(disc_folder("Discovery"), None);
        assert_eq!(disc_folder("CD Singles"), None);
    }

    #[test]
    fn reads_years_and_genres() {
        assert_eq!(year_of("1999-03-01"), Some(1999));
        assert_eq!(year_of("03/01/1999"), Some(1999));
        assert_eq!(year_of("1999T10:00"), Some(1999));
        assert_eq!(year_of("12345"), None);
        assert_eq!(normalize_genres(["Rock; Pop", "rock", "(17)", "(13)Synthpop", "Other"]), ["Rock", "Pop", "Synthpop"]);
        assert_eq!(normalize_genres(["(62)"]), ["Pop/Funk"]);
        assert_eq!(normalize_genres(["Hip-Hop/Rap"]), ["Hip-Hop", "Rap"]);
    }

    #[test]
    fn parses_kodi_album_and_artist_nfo() {
        let album = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?>
<album>
  <title>Abbey Road</title>
  <musicbrainzalbumid>B84EE12A-09EF-421B-82DE-0441A926375B</musicbrainzalbumid>
  <genre>Rock</genre><genre>Pop</genre>
  <compilation>false</compilation>
  <releasedate>2019-09-27</releasedate>
  <originalreleasedate>1969-09-26</originalreleasedate>
  <albumArtistCredits><artist>The Beatles</artist><musicBrainzArtistID>b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d</musicBrainzArtistID></albumArtistCredits>
  <thumb>cover.jpg</thumb>
</album>
https://musicbrainz.org/release/b84ee12a-09ef-421b-82de-0441a926375b"#;
        let nfo = parse_album_nfo(album).unwrap();
        assert_eq!(nfo.title.as_deref(), Some("Abbey Road"));
        assert_eq!(nfo.release_mbid.as_deref(), Some("b84ee12a-09ef-421b-82de-0441a926375b"));
        assert_eq!(nfo.year, Some(1969));
        assert_eq!(nfo.release_year, Some(2019));
        assert_eq!(nfo.genres, ["Rock", "Pop"]);
        assert_eq!(nfo.compilation, Some(false));
        assert_eq!(nfo.artists, ["The Beatles"]);
        assert_eq!(nfo.artist_mbid.as_deref(), Some("b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d"));
        let url_only = parse_album_nfo("https://musicbrainz.org/release-group/9162580e-5df4-32de-80cc-f45a8d8a9b1d").unwrap();
        assert_eq!(url_only.release_group_mbid.as_deref(), Some("9162580e-5df4-32de-80cc-f45a8d8a9b1d"));
        assert!(parse_album_nfo("<movie><title>x</title></movie>").is_none());
        assert!(parse_album_nfo("<!DOCTYPE album [<!ENTITY a \"aaaa\">]><album><title>&a;&a;</title></album>").is_none_or(|nfo| nfo.title.is_some()));

        let artist = "\u{feff}<artist><name>Björk</name><musicBrainzArtistID>87c5dedd-371d-4a53-9f7f-80522fb7f3cb</musicBrainzArtistID>
<genre>Electronic / Art Pop</genre><biography>Björk Guðmundsdóttir is an Icelandic singer.</biography>
<thumb aspect=\"thumb\">artist.jpg</thumb><fanart><thumb>fanart.jpg</thumb></fanart></artist>";
        let nfo = parse_artist_nfo(artist).unwrap();
        assert_eq!(nfo.name.as_deref(), Some("Björk"));
        assert_eq!(nfo.genres, ["Electronic", "Art Pop"]);
        assert_eq!(nfo.thumbs, ["artist.jpg"]);
        assert_eq!(nfo.fanart, ["fanart.jpg"]);
        assert!(nfo.biography.unwrap().starts_with("Björk"));
    }

    #[test]
    fn picks_local_artwork_like_kodi() {
        let files = ["back.jpg", "Folder.PNG", "cover.jpg", "fanart.jpg", "AlbumArt_{1234}_Large.jpg"];
        assert_eq!(pick_art(files, ArtKind::AlbumCover), Some("cover.jpg"));
        assert_eq!(pick_art(["AlbumArtSmall.jpg", "AlbumArt_{1}_Large.jpg"], ArtKind::AlbumCover), Some("AlbumArt_{1}_Large.jpg"));
        assert_eq!(pick_art(["folder.png", "folder.jpg"], ArtKind::AlbumCover), Some("folder.jpg"));
        assert_eq!(pick_art(files, ArtKind::ArtistBackground), Some("fanart.jpg"));
        assert_eq!(pick_art(["artist.webp", "folder.jpg"], ArtKind::ArtistPortrait), Some("artist.webp"));
        assert_eq!(pick_art(["cover.txt", "notes.jpg"], ArtKind::AlbumCover), None);
    }

    fn input(album: &str, folder: &str, artist: &str, track: u16) -> AlbumInput {
        AlbumInput { album: Some(album.into()), folder: folder.into(), artists: split_artist_credit(artist), track: Some(track), ..AlbumInput::default() }
    }

    #[test]
    fn resolves_albums_compilations_and_discs() {
        let mut tracks = vec![
            input("Now 50 (Disc 1)", "/m/now50", "Madonna", 1),
            input("Now 50 (Disc 1)", "/m/now50", "Prince", 2),
            input("Now 50 (Disc 2)", "/m/now50", "Blur", 1),
            input("Abbey Road", "/m/beatles/abbey", "The Beatles", 1),
            input("Abbey Road", "/m/beatles/abbey", "The Beatles feat. Billy Preston", 2),
            input("Greatest Hits", "/m/mixed", "Queen", 1),
            input("Greatest Hits", "/m/mixed", "ABBA", 1),
        ];
        tracks.push(AlbumInput { album_artist: Some("Daft Punk".into()), ..input("Discovery", "/m/dp/cd1", "Daft Punk", 1) });
        tracks.push(AlbumInput { album_artist: Some("Daft Punk".into()), ..input("Discovery", "/m/elsewhere", "Daft Punk feat. Romanthony", 2) });
        tracks.push(AlbumInput { compilation: true, ..input("Soundtrack", "/m/ost", "Hans Zimmer", 1) });
        tracks.push(AlbumInput { release_mbid: Some("x".into()), ..input("Deluxe", "/m/a", "Muse", 1) });
        tracks.push(AlbumInput { release_mbid: Some("x".into()), ..input("Deluxe Edition", "/m/b", "Muse", 2) });
        // Two real albums with one title in one folder: each part is a record of its own.
        tracks.push(input("Greatest Hits", "/m/mixed", "Queen", 2));
        tracks.push(input("Greatest Hits", "/m/mixed", "ABBA", 2));
        let resolved = resolve_albums(&tracks);
        let r = |i: usize| resolved[i].clone().unwrap();
        assert_eq!(r(0).id, r(2).id);
        assert_eq!(r(0).album_artist, VARIOUS_ARTISTS);
        assert!(r(0).compilation);
        assert_eq!((r(0).title.as_str(), r(0).disc, r(2).disc), ("Now 50", Some(1), Some(2)));
        assert_eq!(r(3).id, r(4).id);
        assert_eq!(r(3).album_artist, "The Beatles");
        assert!(!r(3).compilation);
        assert_ne!(r(5).id, r(6).id, "repeated track numbers split same-named albums");
        assert_eq!(r(5).album_artist, "Queen");
        assert_eq!(r(7).id, r(8).id, "album artist tag joins folders");
        assert_eq!(r(9).album_artist, VARIOUS_ARTISTS);
        assert_eq!(r(10).id, r(11).id, "release MBID wins over titles");
        assert_eq!(r(5).id, r(12).id);
        assert_eq!(r(6).id, r(13).id);
        assert_eq!(r(6).album_artist, "ABBA");
        let again = resolve_albums(&tracks);
        assert_eq!(again[0].as_ref().unwrap().id, r(0).id, "ids are stable");
        assert!(resolve_albums(&[AlbumInput::default()])[0].is_none());
    }

    fn ids(resolved: &[Option<AlbumResolution>]) -> Vec<String> {
        let mut ids: Vec<String> = resolved.iter().flatten().map(|album| album.id.clone()).collect();
        ids.sort();
        ids.dedup();
        ids
    }

    #[test]
    fn a_soundtrack_is_one_album_however_it_is_tagged_or_filed() {
        let title = "Get On Up: The James Brown Story (Original Motion Picture Soundtrack)";
        let cast = ["James Brown", "James Brown & The Famous Flames", "Little Richard", "Sister Rosetta Tharpe", "James Brown", "The J.B.'s"];
        // Compilation flag only (TCMP), no album artist.
        let flagged: Vec<AlbumInput> = cast.iter().enumerate().map(|(index, artist)| AlbumInput { compilation: true,
            ..input(title, "/m/ost/get on up", artist, index as u16 + 1) }).collect();
        let resolved = resolve_albums(&flagged);
        assert_eq!(ids(&resolved).len(), 1);
        assert_eq!(resolved[0].as_ref().unwrap().album_artist, VARIOUS_ARTISTS);
        assert!(resolved[0].as_ref().unwrap().compilation);

        // The track artist copied into ALBUMARTIST / TPE2 track by track.
        let mirrored: Vec<AlbumInput> = cast.iter().enumerate().map(|(index, artist)| AlbumInput { album_artist: Some((*artist).into()),
            ..input(title, "/m/ost/get on up", artist, index as u16 + 1) }).collect();
        let resolved = resolve_albums(&mirrored);
        assert_eq!(ids(&resolved).len(), 1, "one album, not one per track artist");
        assert_eq!(resolved[2].as_ref().unwrap().album_artist, VARIOUS_ARTISTS);

        // Ripped into one folder per artist (Artist/Album/track), no album artist.
        let filed: Vec<AlbumInput> = cast.iter().enumerate().map(|(index, artist)|
            input(title, &format!("/m/{artist}/get on up"), artist, index as u16 + 1)).collect();
        let resolved = resolve_albums(&filed);
        assert_eq!(ids(&resolved).len(), 1, "pieces filed by artist join again");
        assert_eq!(resolved[0].as_ref().unwrap().album_artist, VARIOUS_ARTISTS);
        assert_eq!(resolved[0].as_ref().unwrap().title, title);

        // Two discs without disc numbers in one folder: numbers repeat, still one record.
        let mut discs: Vec<AlbumInput> = cast.iter().enumerate().map(|(index, artist)| input(title, "/m/ost/two", artist, index as u16 % 3 + 1)).collect();
        discs.push(input(title, "/m/ost/two", "James Brown", 4));
        assert_eq!(ids(&resolve_albums(&discs)).len(), 1);
    }

    #[test]
    fn same_titles_stay_apart_when_they_are_different_records() {
        let mut tracks: Vec<AlbumInput> = (1..=4).map(|track| input("Greatest Hits", "/m/queen/gh", "Queen", track)).collect();
        tracks.extend((1..=4).map(|track| input("Greatest Hits", "/m/abba/gh", "ABBA", track)));
        // Tagged albums with one title by different artists.
        tracks.extend((1..=3).map(|track| AlbumInput { album_artist: Some("Nirvana".into()), ..input("Live", "/m/nirvana/live", "Nirvana", track) }));
        tracks.extend((1..=3).map(|track| AlbumInput { album_artist: Some("Pearl Jam".into()), ..input("Live", "/m/pj/live", "Pearl Jam", track) }));
        // Same artist, same title, different years: a reissue in its own folder.
        tracks.extend((1..=2).map(|track| AlbumInput { year: Some(1969), ..input("Abbey Road", "/m/beatles/1969", "The Beatles", track) }));
        tracks.extend((3..=4).map(|track| AlbumInput { year: Some(2019), ..input("Abbey Road", "/m/beatles/2019", "The Beatles", track) }));
        let resolved = resolve_albums(&tracks);
        let r = |i: usize| resolved[i].clone().unwrap();
        assert_ne!(r(0).id, r(4).id, "repeated numbers keep Queen and ABBA apart");
        assert_eq!((r(0).album_artist.as_str(), r(4).album_artist.as_str()), ("Queen", "ABBA"));
        assert_ne!(r(8).id, r(11).id);
        assert_eq!(r(8).album_artist, "Nirvana");
        assert_ne!(r(14).id, r(16).id, "different years stay different records");
        assert_eq!(ids(&resolved).len(), 6);
    }

    #[test]
    fn reads_picture_sizes_from_headers() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(1400u32.to_be_bytes());
        png.extend(1200u32.to_be_bytes());
        assert_eq!(image_size(&png), Some((1400, 1200)));
        // JPEG: an APP1 (EXIF) block before the frame header.
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1, 0x00, 0x06, 1, 2, 3, 4, 0xff, 0xc0, 0x00, 0x11, 0x08];
        jpeg.extend(500u16.to_be_bytes());
        jpeg.extend(640u16.to_be_bytes());
        assert_eq!(image_size(&jpeg), Some((640, 500)));
        let mut gif = b"GIF89a".to_vec();
        gif.extend(300u16.to_le_bytes());
        gif.extend(200u16.to_le_bytes());
        assert_eq!(image_size(&gif), Some((300, 200)));
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
        webp.resize(24, 0);
        webp.extend([0xff, 0x03, 0x00, 0xff, 0x03, 0x00]);
        assert_eq!(image_size(&webp), Some((1024, 1024)));
        assert_eq!(image_size(b"not an image"), None);
        assert_eq!(image_size(&[0xff, 0xd8, 0xff, 0xe0]), None, "a cut header gives no size");
    }

    #[test]
    fn the_sharpest_cover_wins_over_the_name_order() {
        let candidate = |path: &str, size: Option<(u32, u32)>, rank: usize| CoverCandidate { path: path.into(), size, rank };
        let folder = candidate("folder.jpg", Some((200, 200)), album_art_rank("Folder.jpg").unwrap());
        let small = candidate("AlbumArtSmall.jpg", Some((75, 75)), album_art_rank("AlbumArtSmall.jpg").unwrap());
        let embedded = candidate("embedded.jpg", Some((1400, 1400)), EMBEDDED_COVER_RANK);
        assert_eq!(best_cover(&[folder.clone(), small.clone(), embedded.clone()]).unwrap().path, "embedded.jpg");
        let cover = candidate("cover.jpg", Some((1400, 1400)), album_art_rank("cover.jpg").unwrap());
        assert_eq!(best_cover(&[embedded.clone(), cover.clone(), folder.clone()]).unwrap().path, "cover.jpg", "equal sizes keep the file beside the music");
        let front = candidate("front.png", Some((3000, 3000)), album_art_rank("front.png").unwrap());
        assert_eq!(best_cover(&[cover.clone(), front]).unwrap().path, "front.png");
        // A wide banner doesn't beat a square cover with a larger smaller side.
        let banner = candidate("cover.png", Some((3000, 600)), album_art_rank("cover.png").unwrap());
        assert_eq!(best_cover(&[banner, cover.clone()]).unwrap().path, "cover.jpg");
        assert_eq!(best_cover(&[candidate("folder.jpg", None, 5), candidate("cover.jpg", None, 0)]).unwrap().path, "cover.jpg");
        assert!(best_cover(&[]).is_none());
        assert_eq!(album_art_rank("Front Cover.JPG"), album_art_rank("front.jpg").map(|_| 10));
        assert!(album_art_rank("cover_front.png").is_some());
        assert!(album_art_rank("back.jpg").is_none());
        assert!(album_art_rank("AlbumArt_{1234}_Large.jpg").unwrap() < album_art_rank("AlbumArtSmall.jpg").unwrap());
    }

    #[test]
    fn chooses_one_spelling_per_artist() {
        let names = canonical_artist_names(["The Beatles", "The Beatles", "Beatles", "the beatles", "Blur"]);
        assert_eq!(names["beatles"], "The Beatles");
        assert_eq!(names["blur"], "Blur");
    }

    #[test]
    fn shortens_biographies_at_sentences() {
        assert!(short_biography("short", 100).is_none());
        let text = "First sentence is here. Second sentence follows here. Third one is long enough to be cut off.";
        assert_eq!(short_biography(text, 60).unwrap(), "First sentence is here. Second sentence follows here.");
    }
}
