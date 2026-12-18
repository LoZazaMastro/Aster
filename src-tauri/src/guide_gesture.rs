use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct GuideGesture {
    started: Option<Instant>,
}

impl GuideGesture {
    /// How long the press under way has lasted (request 145: the log tells how much of the wait is the hold).
    pub(super) fn held(&self, now: Instant) -> Option<Duration> {
        self.started.map(|started| now.duration_since(started))
    }

    /// Home was held for something else (Home + a trigger is the volume): this press opens neither the
    /// panel nor the window manager, whenever it ends.
    pub(super) fn consume(&mut self) { self.started = None; }

    // A controller and its Steam Input mapping can both report the same press.
    // Sample all pads together before deciding whether the gesture has ended.
    pub(super) fn sample(
        &mut self,
        now: Instant,
        down: bool,
        previously_down_on_connected_pad: bool,
        dismiss_keyboard: impl FnOnce() -> bool,
    ) -> Option<bool> {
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

pub(super) fn same_presentation_owner(previous_pid: u32, foreground_pid: u32) -> bool {
    previous_pid != 0 && previous_pid == foreground_pid
}

/// A visible presentation whose foreground went to another program: Aster still shows the panel
/// above it, but that program has the focus and the pad.
pub(super) fn presentation_left_behind(foreground_is_aster: bool, foreground_pid: u32, aster_pid: u32) -> bool {
    !foreground_is_aster && foreground_pid != 0 && foreground_pid != aster_pid
}

#[cfg(test)]
mod tests {
    use super::*;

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
                states.contains(&true), previous.contains(&true), || { dismissals += 1; dismiss }) {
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
    fn home_held_for_the_volume_opens_nothing() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut gesture = GuideGesture::default();
        assert_eq!(gesture.sample(at(0), true, false, || false), None);
        gesture.consume();
        assert_eq!(gesture.sample(at(700), true, true, || false), None);
        assert_eq!(gesture.sample(at(900), false, true, || false), None);
        // The next press is an ordinary one again.
        assert_eq!(gesture.sample(at(1000), true, false, || false), None);
        assert_eq!(gesture.sample(at(1100), false, true, || false), Some(false));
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
    fn disappearing_controller_does_not_open_the_panel() {
        let start = Instant::now();
        let mut gesture = GuideGesture::default();
        assert_eq!(gesture.sample(start,true,false,|| false),None);
        assert_eq!(gesture.sample(start + Duration::from_secs(1),false,false,|| unreachable!()),None);
    }
}
