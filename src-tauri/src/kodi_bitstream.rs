extern "C" {
    fn aster_hevc_profile(data: *const u8, profile: *mut u8);
}

/// HEVC configuration record (ISO 14496-15) to an RFC 6381 codec label.
pub(crate) fn hevc_codec(config: &[u8]) -> Option<String> {
    if config.len() < 23 || config[0] != 1 {
        return None;
    }
    let mut fields = [0u8; 14];
    // The native reader consumes 13 bytes and writes exactly 14 fields.
    unsafe { aster_hevc_profile(config.as_ptr(), fields.as_mut_ptr()) };
    let space = ["", "A", "B", "C"][fields[0] as usize];
    let tier = if fields[1] == 0 { 'L' } else { 'H' };
    let compatibility = u32::from_be_bytes(fields[3..7].try_into().ok()?).reverse_bits();
    let mut label = format!("hvc1.{space}{}.{compatibility:X}.{tier}{}", fields[2], fields[13]);
    let flags = &fields[7..13];
    if let Some(last) = flags.iter().rposition(|&flag| flag != 0) {
        use std::fmt::Write;
        for flag in &flags[..=last] {
            write!(label, ".{flag:02X}").ok()?;
        }
    }
    Some(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn main10_and_profile_spaces_are_preserved() {
        let mut config = [0u8; 23];
        config[..13].copy_from_slice(&[1, 2, 0x60, 0, 0, 0, 0xb0, 0, 0, 0, 0, 0, 153]);
        assert_eq!(hevc_codec(&config).as_deref(), Some("hvc1.2.6.L153.B0"));
        config[1] = 0xa2;
        config[8] = 1;
        assert_eq!(hevc_codec(&config).as_deref(), Some("hvc1.B2.6.H153.B0.00.01"));
        assert_eq!(hevc_codec(&config[..12]), None);
        config[0] = 0;
        assert_eq!(hevc_codec(&config), None);
    }
}
