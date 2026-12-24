//! Steam can ask a question in the ordinary Library window. Use only task names
//! from this launch. Never copy a key or license text into Aster.
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Question {
    License,
    ProductKey,
    LaunchOptions,
    /// Steam's notice before some games (a third-party account, a launch message) that Steam
    /// kept waiting on the player. Usually it goes on by itself; see `NOTICE_WAIT`.
    Notice,
}

/// Steam passes through ShowInterstitials on its own in a moment. Waiting longer means its notice
/// needs an answer.
const NOTICE_WAIT: std::time::Duration = std::time::Duration::from_secs(4);
/// Steam says «waiting for user response» at this task for every game and goes on by itself at once: 148
/// launches out of 148 in Steam's own log on 23 Dec, none of them for a full second.
const AUTOMATIC: &str = "CreatingProcess";

impl Question {
    fn task(task: &str) -> Option<Self> {
        match task {
            "ShowEula" => Some(Self::License),
            "ShowCDKey" => Some(Self::ProductKey),
            "ShowLaunchOption" => Some(Self::LaunchOptions),
            // Steam also reports "waiting for user response" for automatic
            // tasks, including CreatingProcess and ShowInterstitials.
            _ => None,
        }
    }
}

#[derive(Default, Clone)]
struct Prompt {
    action: Option<(u64, Question)>,
    waiting: bool,
    /// The action whose task is ShowInterstitials, and since when Steam waits on it.
    notice: Option<(u64, Option<std::time::Instant>)>,
    /// Any other task Steam says it waits on the player for (a cloud conflict, a session open elsewhere,
    /// whatever a later Steam adds), and since when. Told by what Steam says, never by the task's name.
    other: Option<(u64, String, std::time::Instant)>,
}

impl Prompt {
    fn observe(&mut self, app: u32, line: &str) {
        let Some((_, entry)) = line.strip_prefix('[').and_then(|s| s.split_once("] GameAction [AppID ")) else { return };
        let Some((id, entry)) = entry.split_once(", ActionID ") else { return };
        if id.parse() != Ok(app) { return; }
        let Some((action, event)) = entry.split_once("] : LaunchApp ") else { return };
        let Ok(action) = action.parse::<u64>() else { return };
        if let Some(task) = event.strip_prefix("changed task to ").and_then(|s| s.split_whitespace().next()) {
            self.action = Question::task(task).map(|question| (action, question));
            self.waiting = false;
            self.notice = (task == "ShowInterstitials").then_some((action, None));
            self.other = None;
        } else if let Some((_, since)) = self.notice.as_mut().filter(|(id, _)| *id == action) {
            let waits = event.strip_prefix("waiting for user response to ")
                .and_then(|s| s.split_whitespace().next()) == Some("ShowInterstitials");
            if waits { since.get_or_insert_with(std::time::Instant::now); } else { self.notice = None; }
        } else if let Some((_, question)) = self.action.filter(|(id, _)| *id == action) {
            // A reply, task transition or cancellation invalidates this exact question.
            self.waiting = event.strip_prefix("waiting for user response to ")
                .and_then(|s| s.split_whitespace().next()).and_then(Question::task) == Some(question);
            if !self.waiting { self.action = None; }
        } else if let Some(task) = event.strip_prefix("waiting for user response to ").and_then(|s| s.split_whitespace().next())
            .filter(|task| *task != AUTOMATIC && *task != "ShowInterstitials" && Question::task(task).is_none()) {
            if !self.other.as_ref().is_some_and(|(id, name, _)| *id == action && name == task) {
                self.other = Some((action, task.to_owned(), std::time::Instant::now()));
            }
        } else if self.other.as_ref().is_some_and(|(id, ..)| *id == action) {
            // A reply or anything else Steam says about this action ends the wait.
            self.other = None;
        }
    }
}

#[derive(Clone)]
pub(super) struct Watch {
    app: u32,
    path: PathBuf,
    offset: u64,
    created: Option<SystemTime>,
    prompt: Prompt,
    /// The action whose unnamed wait is already in Aster's log.
    told: Option<u64>,
}

impl Watch {
    pub(super) fn capture(id: &str) -> Option<Self> {
        let app = id.strip_prefix("steam:")?.parse().ok()?;
        let path = crate::library::steam::steam_root()?.join("logs").join("console_log.txt");
        Self::at(app, path)
    }

    fn at(app: u32, path: PathBuf) -> Option<Self> {
        let (offset, created) = match path.metadata() {
            Ok(meta) if meta.is_file() => (meta.len(), meta.created().ok()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (0, None),
            _ => return None,
        };
        Some(Self { app, path, offset, created, prompt: Prompt::default(), told: None })
    }

    // Called at the client poll interval. A partial trailing record is read
    // again next time. If the reader falls behind, only inspect the latest complete records.
    fn update(&mut self) -> std::io::Result<()> {
        const LIMIT: u64 = 64 * 1024;
        let mut file = std::fs::File::open(&self.path)?;
        let meta = file.metadata()?;
        let created = meta.created().ok();
        if meta.len() < self.offset || self.created.is_some() && self.created != created {
            self.offset = 0;
            self.prompt = Prompt::default();
        }
        self.created = created;
        let delta = meta.len() - self.offset;
        if delta == 0 { return Ok(()); }
        let burst = delta > LIMIT;
        if burst {
            // Include the byte before the tail. A newline here means its first
            // line is complete. Without any newline the next poll must still
            // discard the unfinished prefix, even if the current read failed.
            self.offset = meta.len() - LIMIT - 1;
            self.prompt = Prompt::default();
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let remaining = meta.len() - self.offset;
        let mut bytes = Vec::with_capacity(remaining as usize);
        file.take(remaining).read_to_end(&mut bytes)?;
        for (index, line) in bytes.split_inclusive(|&byte| byte == b'\n').enumerate() {
            if !line.ends_with(b"\n") { break; }
            self.offset += line.len() as u64;
            if burst && index == 0 { continue; }
            if let Ok(line) = std::str::from_utf8(line) { self.prompt.observe(self.app, line); }
        }
        Ok(())
    }

    pub(super) fn current_license(&mut self) -> Option<u64> {
        if self.question()? != Question::License { return None; }
        self.prompt.action.map(|(action, _)| action)
    }

    /// Whether Steam's launch of this game is at its notices right now: the last task its log names
    /// for the launch is ShowInterstitials. False as soon as the log can't be read.
    pub(super) fn at_notices(&mut self) -> bool {
        self.update().is_ok() && self.prompt.notice.is_some()
    }

    pub(super) fn question(&mut self) -> Option<Question> {
        self.update().ok()?;
        let named = self.prompt.action.filter(|_| self.prompt.waiting).map(|(_, question)| question).or_else(|| {
            self.prompt.notice.and_then(|(_, since)| since)
                .filter(|since| since.elapsed() >= NOTICE_WAIT).map(|_| Question::Notice)
        });
        if named.is_some() { return named; }
        let (action, task, _) = self.prompt.other.as_ref().filter(|(_, _, since)| since.elapsed() >= NOTICE_WAIT)?;
        if self.told != Some(*action) {
            self.told = Some(*action);
            crate::log::info(&format!("launch steam:{}: Steam waits on the player at its task {task}", self.app));
        }
        Some(Question::Notice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_task_steam_waits_on_is_a_question_whatever_its_name() {
        let line = |event: &str| format!("[2026-12-23 18:00:00] GameAction [AppID 584400, ActionID 7] : LaunchApp {event}\r\n");
        let mut state = Prompt::default();
        state.observe(584400, &line("changed task to CreatingProcess with \"\""));
        state.observe(584400, &line("waiting for user response to CreatingProcess \"\""));
        assert!(state.other.is_none(), "every game passes here by itself");
        state.observe(584400, &line("changed task to SomethingNew with \"\""));
        state.observe(584400, &line("waiting for user response to SomethingNew \"\""));
        assert_eq!(state.other.as_ref().map(|(action, task, _)| (*action, task.as_str())), Some((7, "SomethingNew")));
        state.observe(584401, &line("continues with user response \"\""));
        state.observe(584400, &line("continues with user response \"\""));
        assert!(state.other.is_none(), "answered");
        // The tasks with a rule of their own keep it.
        state.observe(584400, &line("waiting for user response to ShowEula \"\""));
        state.observe(584400, &line("waiting for user response to ShowInterstitials \"\""));
        assert!(state.other.is_none());
    }

    const OFFER: &str = "[2026-12-20 16:20:54] GameAction [AppID 584400, ActionID 12] : LaunchApp changed task to ShowEula with \"\"\r\n";
    const WAIT: &str = "[2026-12-20 16:20:54] GameAction [AppID 584400, ActionID 12] : LaunchApp waiting for user response to ShowEula \"\"\r\n";

    #[test]
    fn steam_license_burst_requires_a_complete_start_and_wait() {
        let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("aster-license-tail-{}-{nonce}.txt", std::process::id()));
        let mut file = std::fs::File::create_new(&path).unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); }
        }
        let fixture = Fixture(path);
        let mut watch = Watch::at(584400, fixture.0.clone()).unwrap();
        let limit = 64 * 1024;
        let padding = "x".repeat(limit - OFFER.len() - WAIT.len() - 1);
        write!(file, "prefix\n{OFFER}{WAIT}{padding}\n").unwrap();
        assert_eq!(watch.current_license(), Some(12));
        let noise = "x".repeat(limit + 1);
        write!(file, "{OFFER}{WAIT}{noise}\n").unwrap();
        assert_eq!(watch.question(), None);
        // An apparent offer within a long line must not become a record on re-read.
        let fragment = "x".repeat(limit - OFFER.len() + 2);
        write!(file, "prefix{}{fragment}", OFFER.trim_end()).unwrap();
        assert_eq!(watch.question(), None);
        assert_eq!(watch.question(), None);
        write!(file, "\n{WAIT}").unwrap();
        assert_eq!(watch.question(), None);
        write!(file, "{noise}\n{OFFER}{}", WAIT.trim_end()).unwrap();
        assert_eq!(watch.question(), None);
        writeln!(file).unwrap();
        assert_eq!(watch.current_license(), Some(12));
    }

    #[test]
    fn steam_license_requires_the_same_app_action_and_explicit_wait() {
        let mut state = Prompt::default();
        state.observe(584400, WAIT);
        assert!(!state.waiting);
        state.observe(584400, OFFER);
        state.observe(584400, &WAIT.replace("ActionID 12", "ActionID 13"));
        state.observe(584400, &WAIT.replace("584400", "5844000"));
        assert!(!state.waiting);
        state.observe(584400, WAIT);
        assert!(state.waiting);
        let answer = WAIT.replace("waiting for user response to ShowEula", "continues with user response");
        state.observe(584400, &answer.replace("584400", "620"));
        assert!(state.waiting);
        state.observe(584400, &answer);
        assert!(!state.waiting);
    }

    #[test]
    fn steam_license_does_not_uncover_automatic_steam_tasks() {
        for task in ["ShowInterstitials", "CreatingProcess", "ShowEulaStatus", "WaitingGameWindow"] {
            let mut state = Prompt::default();
            state.observe(584400, &OFFER.replace("ShowEula", task));
            state.observe(584400, &WAIT.replace("ShowEula", task));
            assert!(!state.waiting);
        }
    }

    #[test]
    fn a_steam_notice_counts_only_while_steam_waits_on_it() {
        let mut state = Prompt::default();
        state.observe(584400, &OFFER.replace("ShowEula", "ShowInterstitials"));
        assert_eq!(state.notice, Some((12, None)));
        state.observe(584400, &WAIT.replace("ShowEula", "ShowInterstitials"));
        assert!(state.notice.is_some_and(|(_, since)| since.is_some()));
        assert!(!state.waiting);
        state.observe(584400, &OFFER.replace("ShowEula", "CreatingProcess"));
        assert_eq!(state.notice, None);
    }

    #[test]
    fn steam_is_at_its_notices_only_between_that_task_and_the_next() {
        let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("aster-steam-notices-{}-{nonce}.txt", std::process::id()));
        let mut file = std::fs::File::create_new(&path).unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); }
        }
        let fixture = Fixture(path);
        let mut watch = Watch::at(584400, fixture.0.clone()).unwrap();
        assert!(!watch.at_notices());
        // Another game's notices are not this launch's.
        write!(file, "{}", OFFER.replace("ShowEula", "ShowInterstitials").replace("584400", "620")).unwrap();
        assert!(!watch.at_notices());
        write!(file, "{}", OFFER.replace("ShowEula", "ShowInterstitials")).unwrap();
        assert!(watch.at_notices());
        write!(file, "{}", WAIT.replace("ShowEula", "ShowInterstitials")).unwrap();
        assert!(watch.at_notices());
        // A licence, the game's process: the notices are over.
        write!(file, "{OFFER}").unwrap();
        assert!(!watch.at_notices());
        write!(file, "{}", OFFER.replace("ShowEula", "ShowInterstitials")).unwrap();
        assert!(watch.at_notices());
        write!(file, "{}", OFFER.replace("ShowEula", "CreatingProcess")).unwrap();
        assert!(!watch.at_notices());
        write!(file, "{}", OFFER.replace("ShowEula", "ShowInterstitials")).unwrap();
        assert!(watch.at_notices());
        drop(file);
        std::fs::remove_file(&fixture.0).unwrap();
        assert!(!watch.at_notices(), "a log that can't be read proves nothing");
    }

    #[test]
    fn steam_prompt_requires_a_matching_task_and_never_uses_its_payload() {
        for (task, kind) in [("ShowCDKey", Question::ProductKey), ("ShowLaunchOption", Question::LaunchOptions)] {
            let mut state = Prompt::default();
            state.observe(584400, &OFFER.replace("ShowEula", task));
            state.observe(584400, WAIT);
            assert!(!state.waiting);
            state.observe(584400, &OFFER.replace("ShowEula", task));
            state.observe(584400, &WAIT.replace("ShowEula", task));
            assert!(state.waiting);
            assert_eq!(state.action, Some((12, kind)));
            state.observe(584400, &OFFER.replace("ShowEula", "CreatingProcess"));
            assert!(!state.waiting);
        }
    }

    #[test]
    fn steam_license_skips_old_entries_and_waits_for_a_complete_record() {
        let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("aster-steam-license-{}-{nonce}.txt", std::process::id()));
        let mut file = std::fs::File::create_new(&path).unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); }
        }
        let fixture = Fixture(path);
        write!(file, "{OFFER}{WAIT}").unwrap();
        let mut watch = Watch::at(584400, fixture.0.clone()).unwrap();
        assert_eq!(watch.question(), None);
        write!(file, "{OFFER}{}", WAIT.trim_end()).unwrap();
        assert_eq!(watch.question(), None);
        writeln!(file).unwrap();
        assert_eq!(watch.question(), Some(Question::License));
        write!(file, "{}", OFFER.replace("ShowEula", "Completed")).unwrap();
        assert_eq!(watch.question(), None);
        write!(file, "{OFFER}{WAIT}").unwrap();
        assert_eq!(watch.question(), Some(Question::License));
        drop(file);
        std::fs::remove_file(&fixture.0).unwrap();
        assert_eq!(watch.question(), None);
    }
}
