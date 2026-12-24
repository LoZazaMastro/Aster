use crate::pad_battery::PadBattery;
use serde::Serialize;

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PadState {
    sequence: u64,
    activity_sequence: u64,
    activity_at_unix_ms: Option<u64>,
    available: bool,
    pub(super) active_id: Option<u32>,
    pads: Vec<PadIdentity>,
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PadIdentity {
    id: u32,
    name: Option<String>,
    vendor_id: Option<u16>,
    product_id: Option<u16>,
    family: &'static str,
    model: Option<&'static str>,
    r#virtual: bool,
    pub(super) battery: PadBattery,
}

impl PadState {
    pub(super) fn update(
        &mut self,
        inventory: Option<Vec<PadIdentity>>,
        activity: Option<(u32, Option<u64>)>,
    ) -> bool {
        let mut changed = false;
        if let Some(mut inventory) = inventory {
            inventory.sort_unstable_by_key(|pad| pad.id);
            changed = !self.available || inventory != self.pads;
            if changed {
                self.available = true;
                self.active_id = self
                    .active_id
                    .filter(|id| inventory.iter().any(|pad| pad.id == *id));
                self.pads = inventory;
            }
        }
        if let Some((id, unix_ms)) =
            activity.filter(|(id, _)| self.pads.iter().any(|pad| pad.id == *id))
        {
            self.active_id = Some(id);
            self.activity_sequence += 1;
            self.activity_at_unix_ms = unix_ms;
            changed = true;
        }
        if changed {
            self.sequence += 1;
        }
        changed
    }
}

impl PadIdentity {
    pub(super) fn touchpad_view(&self) -> bool {
        matches!(self.model, Some("dualshock4" | "dualsense"))
    }

    pub(super) fn is_virtual(&self) -> bool { self.r#virtual }

    #[cfg(windows)]
    pub(super) fn steam_controller(&self) -> bool {
        !self.r#virtual && self.model == Some("steam-controller")
    }

    /// Andrea, 22 Dec: «Use Controller as Xbox One Controller… non soltanto al DualSense, ma a tutti i
    /// controller». Every real pad a game may not understand; one Windows already shows as an Xbox pad
    /// would only be doubled. The Steam Controller counts: outside Steam nothing speaks for it.
    #[cfg(windows)]
    pub(super) fn becomes_xbox(&self) -> bool {
        !self.r#virtual && (self.family != "xbox" || self.model == Some("steam-controller"))
    }

    #[cfg(windows)]
    pub(super) fn physical_dualsense(&self) -> bool {
        !self.r#virtual && self.vendor_id == Some(0x054c) && self.model == Some("dualsense")
    }

    pub(super) fn new(
        id: u32,
        name: Option<String>,
        vendor_id: u16,
        product_id: u16,
        actual_type: i32,
        mapped_type: i32,
        virtual_device: bool,
    ) -> Self {
        let label = name.as_deref().unwrap_or_default().to_ascii_lowercase();
        let steam_virtual = (vendor_id, product_id) == (0x28de, 0x11ff)
            || matches!(
                label.as_str(),
                "steam virtual gamepad" | "steam virtual controller"
            );
        // The reported device can be more specific than its layout or default mapping name.
        let model = match (vendor_id, product_id) {
            _ if steam_virtual => Some("steam-virtual"),
            (0x28de, 0x1102 | 0x1142 | 0x1106 | 0x1302..=0x1305) => Some("steam-controller"),
            (0x2dc8, 0x310a | 0x301b) => Some("8bitdo-ultimate-2c-wireless"),
            // The pinned SDL has no Switch 2 type. This pair is the upstream Nintendo Pro mapping.
            (0x057e, 0x2069) => Some("switch2-pro"),
            (0x054c, product) => sony_model(product).or_else(|| sdl_model(actual_type)),
            _ => None,
        }
        .or_else(|| explicit_model(&label))
        .or_else(|| sdl_model(actual_type))
        .or_else(|| sdl_model(mapped_type))
        .or_else(|| match label.as_str() {
            "xbox 360 controller" | "controller (xbox 360 for windows)" => Some("xbox360"),
            "xbox one controller" | "xbox wireless controller" => Some("xbox-one"),
            "nintendo switch pro controller" => Some("switch-pro"),
            _ => None,
        });
        let family = match model {
            Some("dualshock3" | "dualshock4" | "dualsense") => "playstation",
            Some(
                "switch-pro"
                | "switch2-pro"
                | "switch-joycon-left"
                | "switch-joycon-right"
                | "switch-joycon-pair",
            ) => "nintendo",
            Some("xbox360" | "xbox-one" | "8bitdo-ultimate-2c-wireless" | "steam-controller") => "xbox",
            Some("steam-virtual")
                if matches!(actual_type, 2 | 3) || matches!(mapped_type, 2 | 3) =>
            {
                "xbox"
            }
            _ => "generic",
        };
        Self {
            id,
            name,
            vendor_id: (vendor_id != 0).then_some(vendor_id),
            product_id: (product_id != 0).then_some(product_id),
            family,
            model,
            r#virtual: steam_virtual || virtual_device,
            battery: PadBattery::Unknown,
        }
    }

    #[cfg(windows)]
    pub(super) fn hardware(&self) -> Option<(u16, u16)> { self.vendor_id.zip(self.product_id) }

    #[cfg(windows)]
    pub(super) fn battery_target(
        &self,
        xinput_slot: Option<u32>,
        read_sdl: impl FnOnce() -> (bool, Option<PadBattery>),
    ) -> Option<crate::pad_battery::Target> {
        if self.r#virtual { return None; }
        let (wired, reported_power) = read_sdl();
        let hardware = self.vendor_id.zip(self.product_id);
        if !wired && hardware.is_none() && xinput_slot.is_none() && reported_power.is_none() {
            return None;
        }
        Some(crate::pad_battery::Target { id: self.id, hardware, xinput_slot, wired, reported_power })
    }
}

fn sony_model(product: u16) -> Option<&'static str> {
    match product {
        0x0268 => Some("dualshock3"),
        0x05c4 | 0x09cc | 0x0ba0 => Some("dualshock4"),
        0x0ce6 | 0x0df2 | 0x0e5f => Some("dualsense"),
        _ => None,
    }
}

fn sdl_model(kind: i32) -> Option<&'static str> {
    // SDL_GamepadType in SDL 3.2.26. STANDARD and UNKNOWN carry no hardware identity.
    match kind {
        2 => Some("xbox360"),
        3 => Some("xbox-one"),
        4 => Some("dualshock3"),
        5 => Some("dualshock4"),
        6 => Some("dualsense"),
        7 => Some("switch-pro"),
        8 => Some("switch-joycon-left"),
        9 => Some("switch-joycon-right"),
        10 => Some("switch-joycon-pair"),
        _ => None,
    }
}

fn explicit_model(label: &str) -> Option<&'static str> {
    if label.contains("8bitdo ultimate 2c wireless") {
        Some("8bitdo-ultimate-2c-wireless")
    } else if label.contains("switch 2 pro controller") {
        Some("switch2-pro")
    } else if label.contains("dualsense") {
        Some("dualsense")
    } else if label.contains("dualshock 4") {
        Some("dualshock4")
    } else if label.contains("dualshock 3") {
        Some("dualshock3")
    } else {
        None
    }
}

pub(super) fn active_press(
    active: Option<u32>,
    candidates: impl Iterator<Item = u32>,
) -> Option<u32> {
    // Two edges within one SDL sample have no observable order. Keep the active device if it
    // also pressed a new control, otherwise use the oldest live SDL instance ID.
    candidates.min_by_key(|id| (Some(*id) != active, *id))
}

/// Route auxiliary windows to the last pad used and fall back to the first live pad on detach.
pub(super) fn navigation_pad(active: Option<u32>, live: impl Iterator<Item = u32>) -> Option<u32> {
    live.min_by_key(|id| (Some(*id) != active, *id))
}

#[derive(Default)]
pub(super) struct PadEdges {
    previous: Option<u64>,
}

impl PadEdges {
    pub(super) fn sample(&mut self, buttons: u32, axes: [i16; 6]) -> bool {
        let previous = self.previous.unwrap_or_default();
        let mut current = u64::from(buttons);
        for (index, axis) in axes.into_iter().enumerate() {
            if index < 4 {
                set_axis(
                    &mut current,
                    previous,
                    32 + 2 * index,
                    -i32::from(axis),
                    18_022,
                    13_107,
                );
                set_axis(
                    &mut current,
                    previous,
                    33 + 2 * index,
                    i32::from(axis),
                    18_022,
                    13_107,
                );
            } else {
                set_axis(
                    &mut current,
                    previous,
                    36 + index,
                    i32::from(axis),
                    16_384,
                    11_469,
                );
            }
        }
        self.previous
            .replace(current)
            .is_some_and(|before| current & !before != 0)
    }
}

fn set_axis(current: &mut u64, previous: u64, bit: usize, level: i32, press: i32, release: i32) {
    let mask = 1 << bit;
    let threshold = if previous & mask == 0 { press } else { release };
    if level >= threshold {
        *current |= mask;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identities_use_device_evidence_and_preserve_mapping_fallback() {
        let a = PadIdentity::new(
            1,
            Some("Xbox 360 Controller".into()),
            0x2dc8,
            0x310a,
            2,
            2,
            false,
        );
        assert_eq!(
            (a.family, a.model),
            ("xbox", Some("8bitdo-ultimate-2c-wireless"))
        );
        let sony = PadIdentity::new(2, None, 0x054c, 0x0ce6, 2, 2, false);
        assert_eq!(
            (sony.family, sony.model),
            ("playstation", Some("dualsense"))
        );
        let switch = PadIdentity::new(3, None, 0x057e, 0x2069, 1, 7, false);
        assert_eq!(
            (switch.family, switch.model),
            ("nintendo", Some("switch2-pro"))
        );
        let left = PadIdentity::new(4, None, 0, 0, 8, 2, false);
        assert_eq!(
            (left.family, left.model),
            ("nintendo", Some("switch-joycon-left"))
        );
        let xbox = PadIdentity::new(5, None, 0, 0, 0, 3, false);
        assert_eq!((xbox.family, xbox.model), ("xbox", Some("xbox-one")));
        let steam = PadIdentity::new(6, None, 0x28de, 0x11ff, 0, 2, false);
        assert_eq!(
            (steam.family, steam.model, steam.r#virtual),
            ("xbox", Some("steam-virtual"), true)
        );
        let physical = PadIdentity::new(
            7,
            Some("Steam Controller".into()),
            0x28de,
            0x1102,
            1,
            1,
            false,
        );
        assert_eq!(
            (physical.family, physical.model, physical.r#virtual),
            ("xbox", Some("steam-controller"), false)
        );
        #[cfg(windows)]
        {
            assert!(physical.steam_controller());
            assert!(!steam.steam_controller());
        }
        let unknown = PadIdentity::new(8, None, 0, 0, 1, 1, false);
        assert_eq!((unknown.family, unknown.model, unknown.r#virtual), ("generic", None, false));
    }

    #[test]
    fn only_new_digital_and_analog_edges_count() {
        let mut edges = PadEdges::default();
        assert!(
            !edges.sample(1, [0, 0, 0, 0, 24_000, 0]),
            "the initial held sample is the baseline"
        );
        assert!(!edges.sample(1, [0, 0, 0, 0, 20_000, 0]));
        assert!(!edges.sample(1, [17_000, 0, 0, 0, 14_000, 0]));
        assert!(edges.sample(1, [18_100, 0, 0, 0, 14_000, 0]));
        assert!(
            !edges.sample(1, [17_900, 0, 0, 0, 12_000, 0]),
            "hysteresis keeps a held control held"
        );
        assert!(!edges.sample(1, [18_100, 0, 0, 0, 16_500, 0]));
        assert!(
            edges.sample(1, [-18_100, 0, 0, 0, 16_500, 0]),
            "opposite direction is a new edge"
        );
        assert!(
            edges.sample(3, [-18_100, 0, 0, 0, 16_500, 0]),
            "pressing another button counts"
        );
        assert!(
            !edges.sample(0, [0, 0, 0, 0, -32_768, 0]),
            "release and negative triggers do not claim ownership"
        );
        assert!(
            edges.sample(0, [0, 0, 0, 0, 16_500, 0]),
            "a released trigger can claim ownership again"
        );
    }

    #[test]
    fn ownership_and_sequences_survive_rescans_and_detach() {
        let mut state = PadState::default();
        let first_press_ms = 1_700_000_000_000;
        assert!(serde_json::to_value(&state).unwrap()["activityAtUnixMs"].is_null());
        let a = PadIdentity::new(4, None, 0, 0, 2, 2, false);
        let b = PadIdentity::new(8, None, 0, 0, 6, 6, false);
        assert!(state.update(Some(vec![b.clone(), a.clone()]), None));
        assert_eq!(
            (state.sequence, state.activity_sequence, state.active_id),
            (1, 0, None)
        );
        assert_eq!(state.activity_at_unix_ms, None);
        assert_eq!(
            state.pads.iter().map(|pad| pad.id).collect::<Vec<_>>(),
            [4, 8]
        );
        assert!(!state.update(Some(vec![a.clone(), b.clone()]), None));
        assert_eq!(active_press(None, [8, 4].into_iter()), Some(4));
        assert_eq!(active_press(Some(8), [8, 4].into_iter()), Some(8));
        assert!(state.update(None, Some((8, Some(first_press_ms)))));
        assert_eq!(state.activity_at_unix_ms, Some(first_press_ms));
        assert!(
            state.update(None, Some((8, Some(first_press_ms - 1)))),
            "another press on the same pad is still input"
        );
        assert_eq!(
            (state.sequence, state.activity_sequence, state.active_id),
            (3, 2, Some(8))
        );
        assert!(state.update(Some(vec![a]), None));
        assert_eq!(
            (state.sequence, state.activity_sequence, state.active_id),
            (4, 2, None)
        );
        assert_eq!(
            state.activity_at_unix_ms,
            Some(first_press_ms - 1),
            "detach preserves the last input time"
        );
        assert!(
            !state.update(None, Some((8, Some(first_press_ms + 1)))),
            "an unplugged device cannot claim ownership"
        );
        assert_eq!(state.activity_at_unix_ms, Some(first_press_ms - 1));
        assert!(state.update(None, Some((4, Some(first_press_ms + 2)))));
        assert_eq!(
            (state.sequence, state.activity_sequence, state.active_id),
            (5, 3, Some(4))
        );
        let payload = serde_json::to_value(&state).unwrap();
        assert_eq!(payload["activitySequence"], 3);
        assert_eq!(payload["activityAtUnixMs"], first_press_ms + 2);
        assert_eq!(payload["activeId"], 4);
        assert_eq!(payload["pads"][0]["virtual"], false);
        assert!(payload["pads"][0]["vendorId"].is_null());
        assert!(state.update(None, Some((4, None))));
        let without_clock = serde_json::to_value(&state).unwrap();
        assert_eq!(without_clock["activitySequence"], 4);
        assert!(without_clock["activityAtUnixMs"].is_null());
    }

    #[test]
    fn navigation_prefers_the_active_pad_and_promotes_the_first_remaining_pad() {
        assert_eq!(navigation_pad(Some(12), [12, 4, 8].into_iter()), Some(12));
        assert_eq!(navigation_pad(Some(4), [12, 8].into_iter()), Some(8));
        assert_eq!(navigation_pad(None, [8, 12].into_iter()), Some(8));
        assert_eq!(navigation_pad(Some(8), [].into_iter()), None);
    }

    #[test]
    fn battery_updates_do_not_claim_pad_ownership() {
        let mut state = PadState::default();
        let mut active = PadIdentity::new(1, None, 0, 0, 2, 2, false);
        let mut idle = PadIdentity::new(2, None, 0, 0, 6, 6, false);
        assert!(state.update(Some(vec![active.clone(), idle.clone()]), Some((1, Some(123)))));
        idle.battery = PadBattery::Wired;
        assert!(state.update(Some(vec![active.clone(), idle.clone()]), None));
        assert!(!state.update(Some(vec![active.clone(), idle]), None));
        let snapshot = serde_json::to_value(&state).unwrap();
        assert_eq!(snapshot["sequence"], 2);
        assert_eq!(snapshot["activitySequence"], 1);
        assert_eq!(snapshot["activityAtUnixMs"], 123);
        assert_eq!(snapshot["activeId"], 1);
        assert_eq!(snapshot["pads"][1]["battery"], serde_json::json!({ "kind": "wired" }));
        active.battery = PadBattery::Unknown;
        assert!(state.update(Some(vec![active]), None));
        assert_eq!(state.active_id, Some(1));
    }
}
