#[derive(Clone, Copy)]
pub(super) struct Tier {
    pub provider: &'static str,
    width: u32,
    height: u32,
}

impl Tier {
    const fn new(provider: &'static str, width: u32, height: u32) -> Self {
        Self { provider, width, height }
    }

    /// Allow up to 1% deviation in aspect ratio, without upscaling either dimension.
    pub fn accepts(self, width: u32, height: u32) -> bool {
        if width < self.width || height < self.height || width > 8192 || height > 8192 {
            return false;
        }
        let expected = u64::from(height) * u64::from(self.width);
        let actual = u64::from(width) * u64::from(self.height);
        actual.abs_diff(expected) * 100 <= expected
    }
}

pub(super) const TIERS: [Tier; 16] = [
    Tier::new("playstation", 3840, 2160), Tier::new("xbox", 3840, 2160),
    Tier::new("playstation", 1920, 1080), Tier::new("xbox", 1920, 1080),
    Tier::new("iidb", 3840, 2160), Tier::new("igdb", 3840, 2160),
    Tier::new("iidb", 1920, 1080), Tier::new("igdb", 1920, 1080),
    Tier::new("igdb", 3840, 1240), Tier::new("iidb", 3840, 1240), Tier::new("steamgriddb", 3840, 1240),
    Tier::new("igdb", 1920, 620), Tier::new("iidb", 1920, 620), Tier::new("steamgriddb", 1920, 620),
    Tier::new("launchbox", 3840, 2160), Tier::new("launchbox", 1920, 1080),
];

pub(super) const EMULATED_TIERS: [Tier; 12] = [
    Tier::new("launchbox", 3840, 2160), Tier::new("iidb", 3840, 2160), Tier::new("igdb", 3840, 2160),
    Tier::new("launchbox", 1920, 1080), Tier::new("igdb", 1920, 1080), Tier::new("iidb", 1920, 1080),
    TIERS[8], TIERS[9], TIERS[10], TIERS[11], TIERS[12], TIERS[13],
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_full_screen_precedes_other_full_screen_and_wide_fallback() {
        let choices = [("steamgriddb", 3840, 1240), ("iidb", 3840, 2160),
            ("playstation", 1920, 1080), ("xbox", 3840, 2160)];
        let select = |count| TIERS.iter().position(|tier| choices[..count].iter().any(|&(provider, w, h)|
            tier.provider == provider && tier.accepts(w, h)));
        assert_eq!(select(4), Some(1));
        assert_eq!(select(3), Some(2));
        assert_eq!(select(2), Some(4));
        assert_eq!(select(1), Some(10));
    }

    #[test]
    fn emulated_curtains_use_console_sources_in_order() {
        let tiers = EMULATED_TIERS.map(|tier| (tier.provider, tier.width, tier.height));
        assert_eq!(tiers, [
            ("launchbox", 3840, 2160), ("iidb", 3840, 2160), ("igdb", 3840, 2160),
            ("launchbox", 1920, 1080), ("igdb", 1920, 1080), ("iidb", 1920, 1080),
            ("igdb", 3840, 1240), ("iidb", 3840, 1240), ("steamgriddb", 3840, 1240),
            ("igdb", 1920, 620), ("iidb", 1920, 620), ("steamgriddb", 1920, 620),
        ]);
        assert!(!tiers.iter().any(|(provider, _, _)| matches!(*provider, "playstation" | "xbox")));
    }

    #[test]
    fn validates_both_dimensions_and_the_aspect_ratio() {
        assert!(TIERS[0].accepts(7680, 4320));
        assert!(TIERS[0].accepts(3848, 2160));
        assert!(!TIERS[0].accepts(3840, 2159));
        assert!(!TIERS[0].accepts(3840, 2200));
        assert!(!TIERS[0].accepts(3840, 1240));
        assert!(!TIERS[0].accepts(3840, 3840));
        assert!(TIERS[11].accepts(1920, 620));
        assert!(!TIERS[11].accepts(1920, 1080));
    }
}
