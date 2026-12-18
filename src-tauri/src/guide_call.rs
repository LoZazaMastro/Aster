// A banner belongs to one game window. Only the separate, focused options
// window may turn a fresh button press into a response to that call.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Banner { id: u64, window: isize },
    Options { id: u64, window: isize },
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Open { id: u64, window: isize },
    Respond { id: u64, accept: bool },
}

#[derive(Default)]
pub(super) struct Buttons {
    pub tab: bool,
    pub accept: bool,
    pub decline: bool,
    pub modified: bool,
}

#[derive(Default)]
pub(super) struct CallInput {
    target: Option<Target>,
    neutral: bool,
}

impl CallInput {
    pub(super) fn sample(&mut self, target: Option<Target>, buttons: Buttons, devices_changed: bool) -> Option<Action> {
        let ready = self.target == target && self.neutral && !buttons.modified && !devices_changed;
        self.target = target;
        // A chord must be released in full. Releasing just one of its keys
        // cannot become a fresh press of the other one.
        self.neutral = target.is_some()
            && !(buttons.modified || buttons.accept || buttons.decline || buttons.tab);
        if !ready { return None; }
        match target? {
            Target::Banner { id, window } if buttons.tab => Some(Action::Open { id, window }),
            Target::Options { id, .. } if !buttons.tab && buttons.accept != buttons.decline =>
                Some(Action::Respond { id, accept: buttons.accept }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod call_tests {
    use super::*;

    const BANNER: Option<Target> = Some(Target::Banner { id: 8, window: 10 });
    const OPTIONS: Option<Target> = Some(Target::Options { id: 8, window: 20 });
    fn tab() -> Buttons { Buttons { tab: true, ..Default::default() } }
    fn a() -> Buttons { Buttons { accept: true, ..Default::default() } }
    fn b() -> Buttons { Buttons { decline: true, ..Default::default() } }

    #[test]
    fn banner_only_opens_for_a_fresh_unmodified_tab() {
        let mut input = CallInput::default();
        for buttons in [tab(), tab(), Buttons::default(), a(), Buttons::default(), b(),
            Buttons::default(), Buttons { modified: true, ..tab() }, tab(), Buttons::default()] {
            assert_eq!(input.sample(BANNER, buttons, false), None);
        }
        assert_eq!(input.sample(BANNER, tab(), false), Some(Action::Open { id: 8, window: 10 }));
        assert_eq!(input.sample(BANNER, tab(), false), None);
    }

    #[test]
    fn opening_never_answers_a_button_held_in_the_game() {
        for (button, accept) in [(a as fn() -> Buttons, true), (b, false)] {
            let mut input = CallInput::default();
            input.sample(BANNER, Buttons::default(), false);
            assert_eq!(input.sample(OPTIONS, button(), false), None);
            assert_eq!(input.sample(OPTIONS, button(), false), None);
            assert_eq!(input.sample(OPTIONS, Buttons::default(), false), None);
            assert_eq!(input.sample(OPTIONS, button(), false), Some(Action::Respond { id: 8, accept }));
            assert_eq!(input.sample(OPTIONS, button(), false), None);
        }
    }

    #[test]
    fn focus_window_call_and_new_pad_each_require_neutral() {
        for next in [None, Some(Target::Options { id: 8, window: 21 }), Some(Target::Options { id: 9, window: 20 }), OPTIONS] {
            let mut input = CallInput::default();
            input.sample(OPTIONS, Buttons::default(), false);
            assert_eq!(input.sample(next, a(), next == OPTIONS), None);
            assert_eq!(input.sample(next, a(), false), None);
            assert_eq!(input.sample(OPTIONS, a(), false), None);
        }
    }

    #[test]
    fn conflicting_buttons_and_shortcuts_are_consumed_until_both_release() {
        for chord in [Buttons { decline: true, ..a() }, Buttons { modified: true, ..a() }] {
            let mut input = CallInput::default();
            input.sample(OPTIONS, Buttons::default(), false);
            assert_eq!(input.sample(OPTIONS, chord, false), None);
            assert_eq!(input.sample(OPTIONS, a(), false), None);
            assert_eq!(input.sample(OPTIONS, Buttons::default(), false), None);
            assert_eq!(input.sample(OPTIONS, b(), false), Some(Action::Respond { id: 8, accept: false }));
        }
    }
}
