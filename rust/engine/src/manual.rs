//! `ManualDownloadQueue`: the downloads the user starts (`userManualResume`, `manualPause`)
//! run `maxConcurrentDownloads` at a time (`setMaxConcurrent`: 0 or less is no limit); the
//! others wait in the order they were asked for.
//!
//! Kept from Kotlin: `resume` appends even when the download is already waiting; a download
//! started by anyone else (a queue) leaves this one (`OnJobStarting` with another
//! `ResumedBy`); a stopped download leaves it unless this queue stopped it to trim; an item
//! that can no longer be started is dropped when its turn comes. Not ported: `move`,
//! `swapOrders` and `getOrder` (UI only).

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::{Engine, Event, Starter};

/// The `shakeDebounce` delay.
const SHAKE_DELAY: Duration = Duration::from_millis(500);

#[derive(Debug, Default)]
struct State {
    max_concurrent: usize,
    /// `totalItemsFlow`.
    total: Vec<u64>,
    /// `activeItemsFlow`, newest last.
    active: Vec<u64>,
    trimmed: HashSet<u64>,
    shake_generation: u64,
}

/// `ManualDownloadQueue`.
pub struct ManualQueue {
    engine: Engine,
    state: Mutex<State>,
}

impl ManualQueue {
    /// `boot` with `maxConcurrent` set from the settings.
    pub fn boot(engine: Engine, max_concurrent: i32) -> Arc<Self> {
        let queue = Arc::new(ManualQueue {
            engine,
            state: Mutex::new(State {
                max_concurrent: limit(max_concurrent),
                ..State::default()
            }),
        });
        let mut events = queue.engine.subscribe();
        let weak = Arc::downgrade(&queue);
        tokio::spawn(async move {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                let Some(queue) = weak.upgrade() else {
                    break;
                };
                queue.on_event(event);
            }
        });
        queue
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("manual queue lock")
    }

    /// `setMaxConcurrent`.
    pub fn set_max_concurrent(self: &Arc<Self>, value: i32) {
        self.lock().max_concurrent = limit(value);
        self.shake();
    }

    /// `resume`: to the end of the line, then fill the free places now.
    pub fn resume(self: &Arc<Self>, id: u64) {
        self.lock().total.push(id);
        self.actual_shake();
    }

    /// `pause`: the user stopped it, so it is no longer a trimmed one. One that waits only leaves
    /// the line (Kotlin's pause sends `OnJobCanceled` for it, which does that).
    pub async fn pause(&self, id: u64) {
        {
            let mut st = self.lock();
            st.trimmed.remove(&id);
            if !st.active.contains(&id) {
                Self::remove(&mut st, id);
            }
        }
        self.engine.pause(id).await;
    }

    /// `pendingItems`: the downloads of the user waiting for a free place.
    pub fn is_waiting(&self, id: u64) -> bool {
        let st = self.lock();
        st.total.contains(&id) && !st.active.contains(&id)
    }

    /// `clearQueue`.
    pub fn clear(&self) {
        let mut st = self.lock();
        st.trimmed.clear();
        st.active.clear();
        st.total.clear();
    }

    /// `removeFromQueue`.
    fn remove(st: &mut State, id: u64) {
        st.total.retain(|&i| i != id);
        st.active.retain(|&i| i != id);
        st.trimmed.remove(&id);
    }

    /// `shakeDebounce`: 500 ms after the last call.
    fn shake(self: &Arc<Self>) {
        let generation = {
            let mut st = self.lock();
            st.shake_generation += 1;
            st.shake_generation
        };
        let queue = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(SHAKE_DELAY).await;
            if queue.lock().shake_generation == generation {
                queue.actual_shake();
            }
        });
    }

    /// `actualShake`: `extend` or `trim` to `maxConcurrent`.
    fn actual_shake(&self) {
        let mut st = self.lock();
        if st.active.len() < st.max_concurrent {
            while st.max_concurrent > st.active.len() {
                let Some(id) = self.inactive_item(&mut st) else {
                    break;
                };
                st.active.push(id);
                self.engine.start_by(id, Starter::User);
            }
        } else if st.active.len() > st.max_concurrent {
            while st.active.len() > st.max_concurrent {
                let Some(id) = st.active.pop() else {
                    break;
                };
                st.trimmed.insert(id);
                let engine = self.engine.clone();
                tokio::spawn(async move {
                    engine.pause(id).await;
                });
            }
        }
    }

    /// `getAnInactiveITemFromTheQueue`: the first waiting one; one that cannot start any more
    /// is dropped.
    fn inactive_item(&self, st: &mut State) -> Option<u64> {
        loop {
            let id = *st.total.iter().find(|i| !st.active.contains(i))?;
            if self.engine.can_activate(id) {
                return Some(id);
            }
            Self::remove(st, id);
        }
    }

    fn on_event(self: &Arc<Self>, event: Event) {
        let id = match event {
            Event::Completed(id)
            | Event::Canceled(id)
            | Event::Removed(id)
            | Event::Starting(id, _) => id,
        };
        {
            let mut st = self.lock();
            if !st.total.contains(&id) {
                return;
            }
            match event {
                // `onDownloadCanceled`: a trimmed one waits again, any other leaves.
                Event::Canceled(_) => {
                    if st.trimmed.remove(&id) {
                        st.active.retain(|&i| i != id);
                    } else {
                        Self::remove(&mut st, id);
                    }
                }
                Event::Completed(_) | Event::Removed(_) => Self::remove(&mut st, id),
                // Started by someone else: it is theirs now.
                Event::Starting(_, by) => {
                    if by != Starter::User {
                        Self::remove(&mut st, id);
                    }
                    return;
                }
            }
            if matches!(event, Event::Removed(_)) {
                return;
            }
        }
        self.shake();
    }
}

/// 0 or less is no limit (`Int.MAX_VALUE`).
fn limit(value: i32) -> usize {
    usize::try_from(value)
        .ok()
        .filter(|&v| v > 0)
        .unwrap_or(usize::MAX)
}
