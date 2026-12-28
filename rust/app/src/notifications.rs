//! `NotificationSender.sendNotification` with `NotificationManager` and `NotificationArea`:
//! a notification plays its sound and shows for 5 s at the bottom end of the home window
//! (`HandleEffectsForApp`'s `withTimeout(5.seconds)`), one per tag at a time: a later one with
//! the tag of a shown one waits under it (`distinctBy { it.tag }`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use slint::{Model, VecModel};

pub use crate::sound::Kind;
use crate::ui::NotificationRow;

/// How long `NotificationPlace` of `ui/main.slint` fades a notification out.
const FADE: Duration = Duration::from_millis(300);

/// `AppEffects.SimpleNotificationNotification` shows its notification this long.
const SHOWN_FOR: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
struct Notice {
    seq: u64,
    tag: String,
    title: String,
    description: String,
    kind: Kind,
}

thread_local! {
    static ACTIVE: RefCell<Vec<Notice>> = const { RefCell::new(Vec::new()) };
    static SEQ: Cell<u64> = const { Cell::new(0) };
    static MODEL: RefCell<Option<Rc<VecModel<NotificationRow>>>> = const { RefCell::new(None) };
}

/// The kind numbers of `NotificationRow` in `ui/main.slint`.
fn kind_number(kind: Kind) -> i32 {
    match kind {
        Kind::Info => 0,
        Kind::Success => 1,
        Kind::Error => 2,
        Kind::Warning => 3,
        Kind::Loading => 4,
    }
}

/// The home window's list of notifications.
pub(crate) fn attach(model: Rc<VecModel<NotificationRow>>) {
    MODEL.with(|m| *m.borrow_mut() = Some(model));
    show();
}

/// `sendNotification`: the kind's sound (`beep`), then the notification for 5 s.
pub fn send(tag: &str, title: &str, description: &str, kind: Kind) {
    if let Some(shared) = crate::add::shared() {
        crate::sound::play(&shared.config_dir, kind, false);
    }
    let seq = add(tag, title, description, kind);
    slint::Timer::single_shot(SHOWN_FOR, move || remove(seq));
}

/// `ShowNotification`: shown without a sound until `remove`.
pub(crate) fn add(tag: &str, title: &str, description: &str, kind: Kind) -> u64 {
    let seq = SEQ.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    ACTIVE.with(|a| {
        a.borrow_mut().push(Notice {
            seq,
            tag: tag.to_string(),
            title: title.to_string(),
            description: description.to_string(),
            kind,
        })
    });
    show();
    seq
}

pub(crate) fn remove(seq: u64) {
    ACTIVE.with(|a| a.borrow_mut().retain(|n| n.seq != seq));
    show();
}

/// `distinctBy { it.tag }`: the first notification of each tag, oldest first.
fn visible(active: &[Notice]) -> Vec<Notice> {
    let mut seen = std::collections::HashSet::new();
    active
        .iter()
        .filter(|n| seen.insert(n.tag.clone()))
        .cloned()
        .collect()
}

/// Brings the list to the visible notifications row by row: a row that is made anew would fade in
/// again. One that goes fades out first.
fn show() {
    let shown = ACTIVE.with(|a| visible(&a.borrow()));
    let Some(model) = MODEL.with(|m| m.borrow().clone()) else {
        return;
    };
    let place = |seq: u64| model.iter().position(|r| r.seq == seq as i32);
    for (i, mut row) in model.iter().enumerate() {
        if !row.leaving && !shown.iter().any(|n| n.seq as i32 == row.seq) {
            let seq = row.seq;
            row.leaving = true;
            model.set_row_data(i, row);
            slint::Timer::single_shot(FADE, move || drop_row(seq));
        }
    }
    let mut next = 0;
    for n in shown {
        if let Some(i) = place(n.seq) {
            next = i + 1;
            continue;
        }
        model.insert(
            next,
            NotificationRow {
                title: n.title.into(),
                description: n.description.into(),
                kind: kind_number(n.kind),
                leaving: false,
                seq: n.seq as i32,
            },
        );
        next += 1;
    }
}

fn drop_row(seq: i32) {
    MODEL.with(|m| {
        if let Some(model) = m.borrow().as_ref()
            && let Some(i) = model.iter().position(|r| r.seq == seq && r.leaving)
        {
            model.remove(i);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_per_tag_oldest_first_until_it_goes() {
        let model = Rc::new(VecModel::default());
        attach(model.clone());
        let a = add("downloadId=1", "a.bin", "Finished", Kind::Success);
        add("downloadId=2", "b.bin", "Finished", Kind::Success);
        add("downloadId=1", "a.bin", "Server error", Kind::Error);
        let titles = |m: &VecModel<NotificationRow>| {
            m.iter()
                .filter(|r| !r.leaving)
                .map(|r| format!("{} {} {}", r.title, r.description, r.kind))
                .collect::<Vec<_>>()
        };
        assert_eq!(titles(&model), ["a.bin Finished 1", "b.bin Finished 1"]);
        // When the first of a tag goes, the next of that tag shows, at the end.
        remove(a);
        assert_eq!(titles(&model), ["b.bin Finished 1", "a.bin Server error 2"]);
        ACTIVE.with(|a| a.borrow_mut().clear());
        show();
        assert!(titles(&model).is_empty());
        // Those that went are there until they have faded out.
        let seqs: Vec<i32> = model.iter().map(|r| r.seq).collect();
        assert_eq!(seqs.len(), 3);
        for seq in seqs {
            drop_row(seq);
        }
        assert_eq!(model.row_count(), 0);
    }
}
