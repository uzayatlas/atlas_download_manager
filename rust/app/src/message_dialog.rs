//! `MessageDialog` (`sendDialogNotification`): a message in a window of its own over the others,
//! closed with OK. The app sends errors only; several can be open (`dialogMessages`).

use std::cell::{Cell, RefCell};

use slint::ComponentHandle;

use crate::ui::MessageWindow;

thread_local! {
    static OPEN: RefCell<Vec<(u64, MessageWindow)>> = const { RefCell::new(Vec::new()) };
    static SEQ: Cell<u64> = const { Cell::new(0) };
}

/// `sendDialogNotification(title, description, MessageDialogType.Error)`.
pub fn show_error(title: &str, description: &str) {
    let Ok(w) = MessageWindow::new() else {
        return;
    };
    crate::ui::translate(&w);
    w.set_message_title(title.into());
    w.set_description(description.into());
    let id = SEQ.get();
    SEQ.set(id + 1);
    w.on_dismiss(move || dismiss(id));
    w.on_drag({
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                crate::add::drag(w.window());
            }
        }
    });
    if w.show().is_ok() {
        crate::add::center(&w, 400.0, 200.0);
        OPEN.with(|o| o.borrow_mut().push((id, w)));
    }
}

/// `onDismissDialogMessage`.
fn dismiss(id: u64) {
    let closed = OPEN.with(|o| {
        let mut open = o.borrow_mut();
        let i = open.iter().position(|(other, _)| *other == id)?;
        Some(open.remove(i).1)
    });
    if let Some(w) = closed {
        let _ = w.hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_message_has_its_window_until_ok() {
        i_slint_backend_testing::init_no_event_loop();
        show_error("Can't run browser integration", "port in use");
        show_error("Can't run browser integration", "no permission");
        let texts = || {
            OPEN.with(|o| {
                let open = o.borrow();
                open.iter()
                    .map(|(_, w)| w.get_description().to_string())
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(texts(), ["port in use", "no permission"]);
        let first = OPEN.with(|o| o.borrow()[0].1.clone_strong());
        first.invoke_dismiss();
        assert_eq!(texts(), ["no permission"]);
        assert!(!first.window().is_visible());
        // A second press on its button closes nothing else.
        first.invoke_dismiss();
        assert_eq!(texts(), ["no permission"]);
        OPEN.with(|o| o.borrow_mut().clear());
    }
}
