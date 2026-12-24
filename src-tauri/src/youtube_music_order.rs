use serde::Serialize;

use super::{content_url, YouTubeMusicItem};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Entry {
    pub(super) id: String,
    pub(super) uri: String,
    pub(super) title: String,
    pub(super) artist: Option<String>,
    pub(super) art: Option<String>,
    pub(super) can_remove: bool,
}

#[derive(Default, Clone)]
pub(super) struct Order {
    pub(super) current: Option<Entry>,
    pub(super) next: Vec<Entry>,
    previous: Vec<Entry>,
}

impl Order {
    pub(super) fn start(items: &[YouTubeMusicItem], path: &str) -> Self {
        let entries: Vec<_> = items
            .iter()
            .filter(|item| item.kind == "track")
            .filter_map(|item| content_url(&item.path).map(|url| (item, url)))
            .filter(|(_, url)| url.path() == "/watch")
            .map(|(item, url)| Entry {
                id: item.id.clone(),
                uri: format!("/watch?{}", url.query().unwrap_or_default()),
                title: item.title.clone(),
                artist: item.subtitle.clone(),
                art: item.art.clone(),
                can_remove: true,
            })
            .collect();
        let Some(position) = entries.iter().position(|item| item.uri == path) else {
            return Self::default();
        };
        let mut previous = entries;
        let mut next = previous.split_off(position);
        let mut selected = next.remove(0);
        selected.can_remove = false;
        Self {
            current: Some(selected),
            next,
            previous,
        }
    }

    pub(super) fn previous(&mut self) -> bool {
        let Some(mut prev) = self.previous.pop() else {
            return false;
        };
        prev.can_remove = false;
        if let Some(mut old) = self.current.replace(prev) {
            old.can_remove = true;
            self.next.insert(0, old);
        }
        true
    }

    pub(super) fn rewind(&mut self) {
        while self.previous() {}
    }

    pub(super) fn advance(&mut self, pos: usize) {
        let mut selected = self.next.remove(pos);
        selected.can_remove = false;
        if let Some(mut old) = self.current.replace(selected) {
            old.can_remove = true;
            self.previous.push(old);
        }
    }
    pub(super) fn locate(&self, id: &str, uri: &str) -> Option<usize> {
        self.next
            .iter()
            .position(|entry| entry.id == id && entry.uri == uri)
    }

    pub(super) fn remove(&mut self, position: usize) {
        self.next.remove(position);
    }

    pub(super) fn select(&mut self, position: usize) {
        for _ in 0..=position {
            self.advance(0);
        }
    }

    pub(super) fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({ "current":self.current, "next":self.next })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, video: &str) -> YouTubeMusicItem {
        YouTubeMusicItem {
            id: id.into(),
            title: id.into(),
            section: None, description: None, background: None, portrait: None,
            subtitle: None,
            art: None,
            kind: "track".into(),
            more: None,
            path: format!("/watch?v={video}"),
        }
    }

    #[test]
    fn going_to_one_occurrence_and_removing_another_preserves_the_other_entries() {
        let items = [
            track("A", "aaaaaaaaaaa"),
            track("B", "bbbbbbbbbbb"),
            track("C", "bbbbbbbbbbb"),
            track("D", "ddddddddddd"),
        ];
        let mut order = Order::start(&items, &items[0].path);
        let duplicate = order.locate("C", &items[2].path).unwrap();
        assert_eq!(duplicate, 1);
        assert!(order.locate("C", &items[3].path).is_none());
        order.remove(duplicate);
        assert_eq!(
            order
                .next
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["B", "D"]
        );
        order.select(0);
        assert_eq!(order.current.unwrap().id, "B");
        assert_eq!(order.next[0].id, "D");
    }
}
