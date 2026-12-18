/// The VisualIdentityTrait groups follow Spot5's service/home.cpp. Group 1 is
/// square, group 2 is landscape and group 6 contains the full-bleed banner.
fn varint(input: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..=63).step_by(7) {
        let (&byte,rest) = input.split_first()?;
        *input = rest;
        if shift==63 && byte>1 { return None; }
        value |= u64::from(byte & 127) << shift;
        if byte < 128 {return Some(value);}
    }
    None
}

enum Field<'a> { Number(u64), Bytes(&'a [u8]), Other }
fn fields(mut data: &[u8]) -> impl Iterator<Item=(u64,Field<'_>)> {
    std::iter::from_fn(move || {
        let key = varint(&mut data)?;
        let (wire,number) = (key & 7,key >> 3);
        if number == 0 {return None;}
        let field = match wire {
            0 => Field::Number(varint(&mut data)?),
            1 | 2 | 5 => {
                let size = match wire {1=>8,5=>4,_=>usize::try_from(varint(&mut data)?).ok()?};
                let (value,rest) = data.split_at_checked(size)?;
                data = rest;
                if wire == 2 {Field::Bytes(value)} else {Field::Other}
            },
            _=>return None,
        };
        Some((number,field))
    }).fuse()
}

fn bytes(data: &[u8], tag: u64) -> Option<&[u8]> {
    fields(data).find_map(|(n,f)| match f {Field::Bytes(b) if n==tag=>Some(b),_=>None})
}

fn largest(group: &[u8]) -> Option<String> {
    fields(group).filter_map(|(n,f)| {
        let (1,Field::Bytes(entry))=(n,f) else {return None};
        let url=std::str::from_utf8(bytes(bytes(entry,1)?,1)?).ok()?;
        if !url.starts_with("https://") {return None;}
        let size=fields(entry).find_map(|(n,f)|match f {Field::Number(v) if n==2=>Some(v),_=>None}).unwrap_or(0);
        Some((size,url))
    }).max_by_key(|(size,_)|*size).map(|(_,url)|url.to_owned())
}

/// The sharpest square picture and the wide header. An artist's header is the full-bleed
/// banner (group 6), the picture Spotify draws across the top of the artist page; group 2 is
/// only a 16:9 version of the square picture, so an artist without a banner gets none and the
/// page falls back to the colour of the portrait. Playlists and albums keep Spot5's order: the
/// 16:9 editorial visual first, then the full-bleed one.
pub(super) fn assets(data: &[u8], artist: bool) -> (Option<String>,Option<String>) {
    let square=bytes(data,1).and_then(largest);
    let groups: &[u64] = if artist {&[6]} else {&[2,6]};
    let banner=groups.iter().find_map(|&n|bytes(data,n).and_then(largest));
    (square,banner)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn message(tag:u8,contents:&[u8])->Vec<u8>{
        assert!(contents.len()<128);
        [vec![tag<<3|2,contents.len() as u8],contents.to_vec()].concat()
    }
    fn image(url:&str, size:u8)->Vec<u8>{
        message(1,&[message(1,&message(1,url.as_bytes())),vec![16,size]].concat())
    }
    #[test]
    fn the_largest_square_and_landscape_are_separate() {
        let group=[image("https://cdn/portrait-large",3),image("https://cdn/portrait-small",1)].concat();
        let square=message(1,&group);
        let wide=message(6,&image("https://cdn/wide",3));
        assert_eq!(assets(&square,false),(Some("https://cdn/portrait-large".into()),None));
        assert_eq!(assets(&[square.clone(),wide.clone()].concat(),false),(Some("https://cdn/portrait-large".into()),Some("https://cdn/wide".into())));
        assert_eq!(assets(&[10,127,1],false),(None,None));
    }
    #[test]
    fn an_artist_header_is_only_the_full_bleed_banner() {
        let square=message(1,&image("https://cdn/portrait",3));
        let landscape=message(2,&image("https://cdn/landscape",3));
        let banner=message(6,&image("https://cdn/banner",3));
        assert_eq!(assets(&[square.clone(),landscape.clone()].concat(),true),(Some("https://cdn/portrait".into()),None));
        assert_eq!(assets(&[square.clone(),landscape.clone(),banner.clone()].concat(),true).1,Some("https://cdn/banner".into()));
        assert_eq!(assets(&[square,landscape,banner].concat(),false).1,Some("https://cdn/landscape".into()));
    }
}
