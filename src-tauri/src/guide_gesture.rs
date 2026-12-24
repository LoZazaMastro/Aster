use std::time::{Duration, Instant};

/// SDL button numbers. View means the pad's navigation key, including a
/// DualShock 4 or DualSense touchpad click. Read both on the same controller.
pub(super) fn home_down(shortcut: u8, touchpad: bool, pressed: impl Fn(i32) -> bool) -> bool {
    let view = if touchpad { 20 } else { 4 };
    match shortcut {
        1 => pressed(view) && pressed(6),
        2 => pressed(view) && pressed(7),
        3 => pressed(view) && pressed(8),
        4 => pressed(6) && pressed(7),
        5 => pressed(6) && pressed(8),
        _ => pressed(5),
    }
}

#[test]
fn shortcuts_replace_the_guide_without_combining_players() {
    for (index, (a, b)) in [(4,6), (4,7), (4,8), (6,7), (6,8)].into_iter().enumerate() {
        let shortcut = index as u8 + 1;
        assert!(home_down(shortcut, false, |key| key == a || key == b));
        assert!(!home_down(shortcut, false, |key| key == a || key == 5));
        assert!(!home_down(shortcut, false, |key| key == b));
    }
    assert!(home_down(1, true, |key| matches!(key, 20 | 6)));
    assert!(!home_down(1, true, |key| matches!(key, 4 | 6)));
    assert!(home_down(0, false, |key| key == 5));
}

#[derive(Default)]
pub(super) struct GuideGesture {
    started: Option<Instant>,
}

impl GuideGesture {
    /// How long the press under way has lasted (request 145: the log tells how much of the wait is the hold).
    pub(super) fn held(&self, now: Instant) -> Option<Duration> {
        self.started.map(|started| now.duration_since(started))
    }

    // A controller and its Steam Input mapping can both report the same press.
    // Sample all pads together before deciding whether the gesture has ended.
    pub(super) fn sample(
        &mut self,
        now: Instant,
        down: bool,
        previously_down_on_connected_pad: bool,
        volume: bool,
        dismiss_keyboard: impl FnOnce() -> bool,
    ) -> Option<bool> {
        // Consume a volume chord before it can create a gesture, including
        // when Guide and the trigger first appear in the same sample.
        if volume {
            self.started = None;
            return None;
        }
        if !previously_down_on_connected_pad {
            self.started = if down && !dismiss_keyboard() { Some(now) } else { None };
        }
        let started = self.started?;
        let long = now.duration_since(started) >= Duration::from_millis(650);
        if long || !down {
            self.started = None;
            Some(long)
        } else {
            None
        }
    }
}

/// Home + LT / RT (Andrea, 15 Dec): one volume point at the press, then, held, as a keyboard key repeats.
#[derive(Default)]
pub(super) struct VolumeHold { direction: i32, next: Option<Instant> }

impl VolumeHold {
    /// The points to move now: `direction` is -1 (LT), 1 (RT) or 0 (neither, or Home released).
    pub(super) fn sample(&mut self, now: Instant, direction: i32) -> i32 {
        if direction == 0 { *self = Self::default(); return 0; }
        if direction != self.direction {
            (self.direction, self.next) = (direction, Some(now + Duration::from_millis(400)));
            return direction;
        }
        match self.next {
            Some(at) if now >= at => { self.next = Some(now + Duration::from_millis(50)); direction }
            _ => 0,
        }
    }
}

/// The pad's mouse and keyboard as the shortcut left it for one process: on or off whatever that program's
/// default is (an app's Properties), until the shortcut is pressed again or the process ends.
/// Every program keeps its own choice. One opened by a program that has the mouse on gets it too («followed»),
/// so a game's launcher and its settings are used the same way; a press there still decides for itself.
#[derive(Default)]
pub(super) struct PadMouseOverride { held: Vec<MouseChoice> }

#[derive(Clone, Copy)]
struct MouseChoice { pid: u32, created: Option<u64>, on: bool, followed: bool }

impl PadMouseOverride {
    pub(super) fn get(&self, pid: u32) -> Option<bool> {
        self.held.iter().find(|choice| pid != 0 && choice.pid == pid).map(|choice| choice.on)
    }

    /// The programs with the mouse on: what they open gets it too.
    pub(super) fn with_mouse(&self) -> Vec<u32> {
        self.held.iter().filter(|choice| choice.on).map(|choice| choice.pid).collect()
    }

    /// The mouse reached `pid` from a program that has it. A choice already made there stays.
    pub(super) fn follow(&mut self, pid: u32, created: Option<u64>) {
        if pid != 0 && self.get(pid).is_none() { self.held.push(MouseChoice { pid, created, on: true, followed: true }); }
    }

    /// `pid` turned out to be a game being played: only a press of the shortcut gives it the mouse.
    pub(super) fn drop_followed(&mut self, pid: u32) {
        self.held.retain(|choice| choice.pid != pid || !choice.followed || !choice.on);
    }

    /// `created`: the process's creation time, so a later process reusing the id never inherits the choice.
    pub(super) fn set(&mut self, pid: u32, created: Option<u64>, on: bool) {
        self.held.retain(|choice| choice.pid != pid);
        if pid != 0 { self.held.push(MouseChoice { pid, created, on, followed: false }); }
    }

    /// The shortcut was used on the program `pid`. `default_on`: whether the pad drives that window now when
    /// no choice is held (a setup window, a dialog, an app Aster opened: yes; a game, another program: no).
    /// Returns the new state. The choice is held only while it differs from what the window does by itself:
    /// turning the pad back on where it already works must leave the window its own controls (a dialog's
    /// buttons, a setup's pages), not the plain mouse, and never leave it off.
    pub(super) fn toggle(&mut self, pid: u32, created: Option<u64>, default_on: bool) -> bool {
        let on = !self.get(pid).unwrap_or(default_on);
        // Turned off where the mouse had only followed: said once, it does not come back by itself.
        let followed = self.held.iter().any(|choice| choice.pid == pid && choice.followed);
        if on == default_on && !followed {
            self.held.retain(|choice| choice.pid != pid);
        } else {
            self.set(pid, created, on);
        }
        on
    }

    /// Forgets the choice once its process has gone. `alive` gives a live process's creation time.
    pub(super) fn expire(&mut self, alive: impl Fn(u32) -> Option<u64>) {
        self.held.retain(|choice| alive(choice.pid).is_some_and(|now| choice.created.is_none_or(|created| created == now)));
    }
}

/// View (Back, Create, -) or a press of the touchpad on its own: Aster's keyboard, opened by hand. It answers on
/// release, and not at all when another button joined it (a Home combination) or it was already down before
/// the pad became a mouse.
#[derive(Default)]
pub(super) struct KeyboardButton { armed: bool, since: Option<Instant>, joined: bool }

impl KeyboardButton {
    pub(super) fn reset(&mut self) { *self = Self::default(); }

    pub(super) fn sample(&mut self, now: Instant, down: bool, other: bool) -> bool {
        if !self.armed {
            self.armed = !down;
            return false;
        }
        if down {
            self.joined |= other;
            self.since.get_or_insert(now);
            return false;
        }
        let joined = std::mem::take(&mut self.joined);
        self.since.take().is_some_and(|since| !joined && now.duration_since(since) < Duration::from_millis(650))
    }
}

/// The extra buttons of a Home chord on one pad: LT and RT (volume), R1 and Start (the pad's mouse).
pub(super) const CHORD_LT: u8 = 1;
pub(super) const CHORD_RT: u8 = 2;
pub(super) const CHORD_R1: u8 = 4;
pub(super) const CHORD_START: u8 = 8;

/// Tells a chord from a button that was simply held. In a racing game RT is down all the time, in a
/// shooter LT: Home pressed then is Home, not «Home + RT». A button counts for the chord only when it
/// goes down after Home did; one held from before counts again once it has been released.
#[derive(Clone, Copy, Default)]
pub(super) struct ChordButtons { home: bool, held_before: u8 }

impl ChordButtons {
    /// `home`: Home (or its combination) is down on this pad. `down`: the extra buttons down now.
    /// Returns the ones that belong to the chord.
    pub(super) fn fresh(&mut self, home: bool, down: u8) -> u8 {
        if !home {
            *self = Self::default();
            return 0;
        }
        if !self.home {
            self.home = true;
            self.held_before = down;
        }
        self.held_before &= down;
        down & !self.held_before
    }
}

/// What a Home chord keeps away from Aster's own pages. Andrea, 23 Dec: Home + R2 / L2 changed the volume
/// and the page under it changed tab as well. Every button and trigger that is down while Home (or its
/// combination) is held stays hidden from the interface until it has been let go: the interface sees
/// neither the press, nor a repeat, nor a release it could take for a press that ended.
#[derive(Clone, Copy, Default)]
pub(super) struct ChordMute {
    home: bool, buttons: u32, triggers: [bool; 2],
    /// For the game behind Aster's virtual pad: what was already down when Home went down (an accelerator,
    /// a button held to run) is the game's and keeps flowing; only what is pressed after Home is the chord.
    before: u32, before_triggers: [bool; 2], game: u32, game_triggers: [bool; 2],
}

impl ChordMute {
    /// Something of a chord is still down although Home itself may have been let go.
    pub(super) fn active(self) -> bool { self.buttons != 0 || self.triggers.contains(&true) }

    /// A chord is in progress: Home is down, or part of its chord still is.
    pub(super) fn in_progress(self) -> bool { self.home || self.active() }

    /// One sample of the pad. `home`: Home or its combination is down. `buttons`: SDL button bits;
    /// `axes`: SDL order, 4 and 5 the triggers.
    pub(super) fn update(&mut self, home: bool, buttons: u32, axes: &[i16; 6]) {
        let down = [axes[4] > 3_000, axes[5] > 3_000];
        if home && !self.home { (self.before, self.before_triggers) = (buttons, down); }
        if !home { (self.before, self.before_triggers) = (0, [false; 2]); }
        self.before &= buttons;
        self.home = home;
        if home {
            self.buttons |= buttons;
            self.game |= buttons & !self.before;
        } else {
            self.buttons &= buttons;
            self.game &= buttons;
        }
        for side in 0..2 {
            self.before_triggers[side] &= down[side];
            self.triggers[side] = down[side] && (home || self.triggers[side]);
            self.game_triggers[side] = down[side] && (home && !self.before_triggers[side] || self.game_triggers[side]);
        }
    }

    /// A button (SDL number) the game must not see: pressed after Home, and not let go since.
    pub(super) fn hides_from_game(self, button: i32) -> bool {
        (0..32).contains(&button) && self.game & (1 << button) != 0
    }

    /// The same for a trigger: SDL axis 4 (left) or 5 (right).
    pub(super) fn hides_axis_from_game(self, axis: i32) -> bool {
        matches!(axis, 4 | 5) && self.game_triggers[axis as usize - 4]
    }

    /// Clears what belongs to the chord from a sample meant for the interface.
    pub(super) fn hide(self, buttons: &mut u32, axes: &mut [i16; 6]) {
        *buttons &= !self.buttons;
        for side in 0..2 {
            if self.triggers[side] { axes[4 + side] = 0; }
        }
    }
}

#[test]
fn a_home_chord_reaches_the_interface_neither_pressed_nor_released() {
    let rt = |value: i16| [0, 0, 0, 0, 0, value];
    let mut mute = ChordMute::default();
    let mut sample = |home: bool, mut buttons: u32, mut axes: [i16; 6]| {
        mute.update(home, buttons, &axes);
        mute.hide(&mut buttons, &mut axes);
        (mute.in_progress(), buttons, axes[5])
    };
    // Nothing held: everything passes.
    assert_eq!(sample(false, 1, rt(20_000)), (false, 1, 20_000));
    assert_eq!(sample(false, 0, rt(0)), (false, 0, 0));
    // Home, then RT and Start: hidden, also in the sample where they first appear.
    assert_eq!(sample(true, 1 << 5, rt(0)), (true, 0, 0));
    assert_eq!(sample(true, (1 << 5) | (1 << 6), rt(20_000)), (true, 0, 0));
    // Home let go first: RT and Start stay hidden until they are released too.
    assert_eq!(sample(false, 1 << 6, rt(20_000)), (true, 0, 0));
    assert_eq!(sample(false, 0, rt(20_000)), (true, 0, 0));
    assert_eq!(sample(false, 0, rt(0)), (false, 0, 0));
    // The next press is an ordinary one.
    assert_eq!(sample(false, 1 << 6, rt(20_000)), (false, 1 << 6, 20_000));
    // A button held from before Home is hidden as well, so its release is not taken for a press that ended.
    assert_eq!(sample(true, (1 << 5) | (1 << 6), rt(0)), (true, 0, 0));
    assert_eq!(sample(false, 0, rt(0)), (false, 0, 0));
}

#[test]
fn a_home_chord_does_not_reach_the_game_but_what_was_held_before_does() {
    let axes = |lt: i16, rt: i16| [0, 0, 0, 0, lt, rt];
    let mut mute = ChordMute::default();
    let mut sample = |home: bool, buttons: u32, axes: [i16; 6]| {
        mute.update(home, buttons, &axes);
        (mute.hides_from_game(0), mute.hides_from_game(6), mute.hides_axis_from_game(4), mute.hides_axis_from_game(5))
    };
    // Driving with RT and A down, then Home: both stay with the game.
    assert_eq!(sample(false, 1, axes(0, 30_000)), (false, false, false, false));
    assert_eq!(sample(true, 1 | (1 << 5), axes(0, 30_000)), (false, false, false, false));
    // LT and Start pressed after Home: the chord, hidden from the first sample; RT and A still flow.
    assert_eq!(sample(true, 1 | (1 << 5) | (1 << 6), axes(20_000, 30_000)), (false, true, true, false));
    // Home let go: each stays hidden until it is released, one by one.
    assert_eq!(sample(false, 1 | (1 << 6), axes(20_000, 30_000)), (false, true, true, false));
    assert_eq!(sample(false, 1, axes(20_000, 30_000)), (false, false, true, false));
    assert_eq!(sample(false, 1, axes(0, 30_000)), (false, false, false, false));
    // Pressed again without Home: ordinary input.
    assert_eq!(sample(false, 1 | (1 << 6), axes(20_000, 30_000)), (false, false, false, false));
    // RT released and pressed again while Home is held: now it is meant for the chord.
    assert_eq!(sample(true, 1 << 5, axes(0, 30_000)), (false, false, false, false));
    assert_eq!(sample(true, 1 << 5, axes(0, 0)), (false, false, false, false));
    assert_eq!(sample(true, 1 << 5, axes(0, 30_000)), (false, false, false, true));
    assert_eq!(sample(false, 0, axes(0, 30_000)), (false, false, false, true));
    assert_eq!(sample(false, 0, axes(0, 0)), (false, false, false, false));
}

/// The pad's mouse and keyboard shortcut: Home + Start (Options, +), or the Home combination + R1. One toggle per
/// press of the last button, and only when Home (or the whole combination) was already held before it went down.
#[derive(Default)]
pub(super) struct PadControlChord { right: bool }

impl PadControlChord {
    /// `held_before`: Home or the combination was down in the previous sample. `right`: the whole shortcut is down now.
    pub(super) fn sample(&mut self, held_before: bool, right: bool) -> bool {
        let fire = right && !self.right && held_before;
        self.right = right;
        fire
    }
}

pub(super) fn same_presentation_owner(previous_pid: u32, foreground_pid: u32) -> bool {
    previous_pid != 0 && previous_pid == foreground_pid
}

/// A visible presentation whose foreground went to another program: Aster still shows the panel
/// above it, but that program has the focus and the pad.
pub(super) fn presentation_left_behind(foreground_is_aster: bool, foreground_pid: u32, aster_pid: u32) -> bool {
    !foreground_is_aster && foreground_pid != 0 && foreground_pid != aster_pid
}

/// A Guide press that began on a visible Control Center. Never transfer it
/// to the next panel, even if Windows reuses the same window handle.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct PanelPress {
    pub ticket: u32,
    pub surface: isize,
    pressed: Instant,
    input: Option<u32>,
    released_over: Option<isize>,
}

impl PanelPress {
    pub fn begin(ticket: u32, surface: isize, foreground: isize, pressed: Instant, input: Option<u32>) -> Option<Self> {
        (surface != 0 && surface == foreground).then_some(Self { ticket, surface, pressed, input, released_over: None })
    }

    pub fn matches(self, ticket: u32, surface: isize) -> bool {
        self.ticket == ticket && self.surface == surface
    }

    pub fn released(self, foreground: isize) -> Self {
        Self { released_over: Some(foreground), ..self }
    }

    pub fn may_return(self, foreground: isize) -> bool {
        foreground != 0 && foreground != self.surface
            && self.released_over.is_some_and(|window| window == self.surface || window == foreground)
    }

    pub fn uninterrupted(self, now: Instant, input: Option<u32>, shortcut: u8) -> bool {
        shortcut == 0 && self.input.is_some() && self.input == input
            && now.saturating_duration_since(self.pressed) <= Duration::from_millis(1500)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_guide_belongs_to_the_focused_panel_only() {
        let now = Instant::now();
        assert!(PanelPress::begin(7, 11, 12, now, Some(99)).is_none());
        assert!(PanelPress::begin(7, 0, 0, now, Some(99)).is_none());
        let press = PanelPress::begin(7, 11, 11, now, Some(99)).unwrap();
        assert!(press.matches(7, 11));
        assert!(!press.matches(8, 11));
        assert!(!press.matches(7, 13));
        assert!(!press.may_return(12));
        assert!(press.released(12).may_return(12));
        assert!(press.released(11).may_return(12));
        assert!(!press.released(12).may_return(13));
        assert!(!press.released(11).may_return(0));
        assert!(!press.released(11).may_return(11));
    }

    #[test]
    fn closing_guide_never_reclaims_after_an_input_change_or_timeout() {
        let now = Instant::now();
        let press = PanelPress::begin(7, 11, 11, now, Some(99)).unwrap();
        let at = |ms| now + Duration::from_millis(ms);
        assert!(press.uninterrupted(at(1500), Some(99), 0));
        assert!(!press.uninterrupted(at(1501), Some(99), 0));
        assert!(!press.uninterrupted(at(320), Some(100), 0));
        assert!(!press.uninterrupted(at(320), Some(98), 0));
        assert!(!press.uninterrupted(at(320), None, 0));
        assert!(!press.uninterrupted(at(320), Some(99), 1));
        assert!(!PanelPress::begin(7, 11, 11, now, None).unwrap().uninterrupted(at(320), None, 0));
    }

    #[test]
    fn acknowledge_accepts_replaced_window_only_with_the_same_owner() {
        assert!(same_presentation_owner(7, 7));
        assert!(!same_presentation_owner(7, 8));
        assert!(!same_presentation_owner(7, 0));
        assert!(!same_presentation_owner(0, 0));
    }

    #[test]
    fn presentation_is_left_behind_only_when_another_program_is_in_front() {
        assert!(presentation_left_behind(false, 7, 3));
        assert!(!presentation_left_behind(true, 3, 3));
        // Aster's own windows (login, dialogs) and no foreground at all keep the presentation.
        assert!(!presentation_left_behind(false, 3, 3));
        assert!(!presentation_left_behind(false, 0, 3));
    }

    fn run(frames: &[(u64, [bool; 2])], dismiss: bool) -> (Vec<bool>, usize) {
        let start = Instant::now();
        let mut gesture = GuideGesture::default();
        let mut previous = [false; 2];
        let mut actions = Vec::new();
        let mut dismissals = 0;
        for &(ms, states) in frames {
            if let Some(long) = gesture.sample(start + Duration::from_millis(ms),
                states.contains(&true), previous.contains(&true), false, || { dismissals += 1; dismiss }) {
                actions.push(long);
            }
            previous = states;
        }
        (actions, dismissals)
    }

    #[test]
    fn mirrored_short_press_opens_once_and_next_press_still_works() {
        let samples = [(0,[true,false]),(12,[true,true]),(88,[false,true]),(100,[false,false]),
            (190,[false,true]),(250,[false,false])];
        assert_eq!(run(&samples, false), (vec![false, false], 2));
        assert_eq!(run(&samples, true), (vec![], 2));
    }

    #[test]
    fn mirrored_long_press_opens_only_dashboard() {
        let samples = [(0,[true,true]),(660,[true,false]),(800,[true,true]),
            (900,[false,true]),(1000,[false,false])];
        assert_eq!(run(&samples, false), (vec![true], 1));
    }

    #[test]
    fn simultaneous_home_and_trigger_cannot_start_a_panel_or_dismiss_the_keyboard() {
        for release in [12, 700] {
            let start = Instant::now();
            let at = |ms| start + Duration::from_millis(ms);
            let mut gesture = GuideGesture::default();
            assert_eq!(gesture.sample(start, true, false, true, || unreachable!()), None);
            assert_eq!(gesture.sample(at(release), true, true, false, || unreachable!()), None);
            assert_eq!(gesture.sample(at(release + 12), false, true, false, || unreachable!()), None);
            assert_eq!(gesture.sample(at(release + 50), true, false, false, || false), None);
            assert_eq!(gesture.sample(at(release + 80), false, true, false, || false), Some(false));
        }
    }

    #[test]
    fn home_held_for_the_volume_opens_nothing() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut gesture = GuideGesture::default();
        assert_eq!(gesture.sample(at(0), true, false, false, || false), None);
        assert_eq!(gesture.sample(at(50), true, true, true, || unreachable!()), None);
        assert_eq!(gesture.sample(at(700), true, true, false, || false), None);
        assert_eq!(gesture.sample(at(900), false, true, false, || false), None);
        // The next press is an ordinary one again.
        assert_eq!(gesture.sample(at(1000), true, false, false, || false), None);
        assert_eq!(gesture.sample(at(1100), false, true, false, || false), Some(false));
    }

    #[test]
    fn a_held_trigger_repeats_like_a_key_and_one_press_is_one_point() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut hold = VolumeHold::default();
        assert_eq!(hold.sample(at(0), 1), 1);
        assert_eq!(hold.sample(at(8), 1), 0);
        assert_eq!(hold.sample(at(399), 1), 0);
        assert_eq!(hold.sample(at(400), 1), 1);
        assert_eq!(hold.sample(at(420), 1), 0);
        assert_eq!(hold.sample(at(450), 1), 1);
        assert_eq!(hold.sample(at(460), 0), 0);
        assert_eq!(hold.sample(at(470), -1), -1);
    }

    #[test]
    fn combination_then_rt_toggles_once_and_never_opens_home() {
        let mut chord = PadControlChord::default();
        // Combination held, then RT: one toggle, however long RT stays down.
        assert!(!chord.sample(false, false));
        assert!(chord.sample(true, true));
        assert!(!chord.sample(true, true));
        // RT released and pressed again with the combination still held: a second toggle.
        assert!(!chord.sample(true, false));
        assert!(chord.sample(true, true));
        // RT held first, then the combination: nothing.
        let mut chord = PadControlChord::default();
        assert!(!chord.sample(false, true));
        assert!(!chord.sample(true, true));
        // The trigger uses up the press: releasing the combination opens neither the panel nor the dashboard.
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut gesture = GuideGesture::default();
        assert_eq!(gesture.sample(at(0), true, false, false, || false), None);
        assert_eq!(gesture.sample(at(80), true, true, true, || unreachable!()), None);
        assert_eq!(gesture.sample(at(900), true, true, false, || false), None);
        assert_eq!(gesture.sample(at(950), false, true, false, || false), None);
    }

    #[test]
    fn the_shortcut_choice_lasts_as_long_as_its_process() {
        let mut choice = PadMouseOverride::default();
        assert_eq!(choice.get(40), None);
        choice.set(40, Some(7), true);
        assert_eq!(choice.get(40), Some(true));
        assert_eq!(choice.get(41), None);
        choice.expire(|_| Some(7));
        assert_eq!(choice.get(40), Some(true));
        // The same id on a new process, or no process at all: the choice is gone.
        choice.expire(|_| Some(8));
        assert_eq!(choice.get(40), None);
        choice.set(40, None, false);
        choice.expire(|_| Some(9));
        assert_eq!(choice.get(40), Some(false));
        choice.expire(|_| None);
        assert_eq!(choice.get(40), None);
        choice.set(0, Some(1), true);
        assert_eq!(choice.get(0), None);
    }

    #[test]
    fn the_mouse_shortcut_starts_from_what_the_window_already_does() {
        // A setup window, a game's dialog, a Steam prompt: the pad already works there. The first press turns
        // it off, the second gives the window its own controls back, with nothing left forced.
        let mut choice = PadMouseOverride::default();
        assert!(!choice.toggle(40, Some(7), true));
        assert_eq!(choice.get(40), Some(false));
        assert!(choice.toggle(40, Some(7), true));
        assert_eq!(choice.get(40), None);
        // A game: off by itself. On, then off again, and again nothing is left forced.
        assert!(choice.toggle(50, Some(8), false));
        assert_eq!(choice.get(50), Some(true));
        assert!(!choice.toggle(50, Some(8), false));
        assert_eq!(choice.get(50), None);
        // The game shows a dialog while the pad's mouse is forced on: the press turns it off there too.
        assert!(choice.toggle(50, Some(8), false));
        assert!(!choice.toggle(50, Some(8), true));
        assert_eq!(choice.get(50), Some(false));
        // A choice held for another program is not dropped by a press that changes nothing here.
        choice.set(60, Some(9), true);
        assert!(choice.toggle(61, Some(1), false));
        assert_eq!(choice.get(61), Some(true));
        assert_eq!(choice.get(60), Some(true));
    }

    #[test]
    fn the_mouse_follows_into_what_the_program_opens_until_told_otherwise() {
        let mut choice = PadMouseOverride::default();
        choice.set(40, Some(7), true);
        assert_eq!(choice.with_mouse(), [40]);
        choice.follow(41, Some(8));
        assert_eq!(choice.get(41), Some(true));
        // Back to the launcher and to its window again: both still have it.
        assert_eq!(choice.get(40), Some(true));
        // Off by hand in the one it followed into: it stays off there, and on in the launcher.
        assert!(!choice.toggle(41, Some(8), false));
        choice.follow(41, Some(8));
        assert_eq!(choice.get(41), Some(false));
        assert_eq!(choice.get(40), Some(true));
        // A game being played loses what it only inherited, never what was asked for.
        choice.follow(42, Some(9));
        choice.drop_followed(42);
        choice.drop_followed(40);
        assert_eq!((choice.get(42), choice.get(40)), (None, Some(true)));
    }

    #[test]
    fn view_alone_opens_the_keyboard_and_a_combination_does_not() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut button = KeyboardButton::default();
        // Down since before the mouse: its release is not a press.
        assert!(!button.sample(at(0), true, false));
        assert!(!button.sample(at(10), false, false));
        assert!(!button.sample(at(20), true, false));
        assert!(button.sample(at(90), false, false));
        assert!(!button.sample(at(100), false, false));
        // View + Start, a Home combination.
        assert!(!button.sample(at(200), true, false));
        assert!(!button.sample(at(220), true, true));
        assert!(!button.sample(at(240), true, false));
        assert!(!button.sample(at(260), false, false));
        // Held too long.
        assert!(!button.sample(at(300), true, false));
        assert!(!button.sample(at(1200), false, false));
    }

    #[test]
    fn a_button_held_before_home_is_not_a_chord() {
        // Driving with RT down, then Home: Home alone.
        let mut pad = ChordButtons::default();
        assert_eq!(pad.fresh(false, CHORD_RT), 0);
        assert_eq!(pad.fresh(true, CHORD_RT), 0);
        assert_eq!(pad.fresh(true, CHORD_RT), 0);
        // LT pressed while Home is held: Home + LT. RT still doesn't count.
        assert_eq!(pad.fresh(true, CHORD_RT | CHORD_LT), CHORD_LT);
        // RT released and pressed again with Home still down: now it is meant.
        assert_eq!(pad.fresh(true, CHORD_LT), CHORD_LT);
        assert_eq!(pad.fresh(true, CHORD_LT | CHORD_RT), CHORD_LT | CHORD_RT);
        // Home released: everything starts over. R1 and Start held from before (aiming, a paused game).
        assert_eq!(pad.fresh(false, CHORD_R1 | CHORD_START), 0);
        assert_eq!(pad.fresh(true, CHORD_R1 | CHORD_START), 0);
        // Home first, then the button: the chord, from the first sample it is down.
        let mut pad = ChordButtons::default();
        assert_eq!(pad.fresh(true, 0), 0);
        assert_eq!(pad.fresh(true, CHORD_START), CHORD_START);
        assert_eq!(pad.fresh(true, CHORD_START), CHORD_START);
        // Pressed in the very same sample as Home: taken as held, Home opens.
        let mut pad = ChordButtons::default();
        assert_eq!(pad.fresh(true, CHORD_R1), 0);
    }

    #[test]
    fn disappearing_controller_does_not_open_the_panel() {
        let start = Instant::now();
        let mut gesture = GuideGesture::default();
        assert_eq!(gesture.sample(start, true, false, false, || false),None);
        assert_eq!(gesture.sample(start + Duration::from_secs(1), false, false, false, || unreachable!()),None);
    }
}
