use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use tokio::sync::oneshot;

pub(super) const CANCELLED: &str = "Download cancelled.";
type Active = HashMap<String, Option<oneshot::Sender<()>>>;
static ACTIVE: LazyLock<Mutex<Active>> = LazyLock::new(Mutex::default);

pub(super) struct Ticket<'a> {
    key: &'a str,
    registered: bool,
}

impl<'a> Ticket<'a> {
    pub(super) fn register(key: &'a str) -> Result<(Self, oneshot::Receiver<()>), &'static str> {
        if key.is_empty() || key.len() > 160 || key.chars().any(char::is_control) {
            return Err("Invalid download request.");
        }
        let mut jobs = ACTIVE.lock().unwrap();
        let Entry::Vacant(slot) = jobs.entry(key.to_owned()) else {
            return Err("This download request is already running.");
        };
        let (send, receive) = oneshot::channel();
        slot.insert(Some(send));
        Ok((
            Self {
                key,
                registered: true,
            },
            receive,
        ))
    }

    pub(super) fn finish(mut self) -> bool {
        self.registered = false;
        ACTIVE.lock().unwrap().remove(self.key).flatten().is_some()
    }
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        if self.registered {
            ACTIVE.lock().unwrap().remove(self.key);
        }
    }
}

pub(super) fn cancel(key: &str) -> bool {
    ACTIVE
        .lock()
        .unwrap()
        .get_mut(key)
        .and_then(Option::take)
        .is_some_and(|signal| signal.send(()).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn youtube_cancel_is_scoped_rejects_duplicates_and_releases_ids() {
        let (a, rx) = Ticket::register("youtube-cancel-test-a").unwrap();
        let (b, mut other) = Ticket::register("youtube-cancel-test-b").unwrap();
        assert!(Ticket::register(a.key).is_err());
        assert!(cancel(a.key));
        assert!(!cancel(a.key));
        assert!(rx.await.is_ok());
        assert!(other.try_recv().is_err());
        assert!(b.finish());
        assert!(!a.finish());
        let (again, _) = Ticket::register("youtube-cancel-test-a").unwrap();
        drop(again);
        assert!(!cancel("youtube-cancel-test-a"));
    }
}
