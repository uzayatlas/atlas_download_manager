//! Download queues: `ir.amirab.downloader.queue` (`QueueManager`, `DownloadQueue`) and
//! `db/QueueFileStorage.kt`. Each queue is `config/download_db/queues/<id>.json` (pretty JSON,
//! 4 spaces, `<file>.tmp` then a move, as the downloads). The main queue (id 0, "Main") is made
//! at boot when it is missing. A started queue runs up to `maxConcurrent` of its downloads, in
//! queue order, and takes each finished or removed one out.
//!
//! The start and end times (`ScheduleTimes`) start and stop a queue at the local time of the
//! chosen days (`setUpAutoStartJob`, `setUpAutoStopJob`): a check each second fires when the
//! minute of the time begins. `QueueEvent`s go to `QueueManager::subscribe`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{Engine, Event, Starter, db};

/// `QueueEvent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueEvent {
    /// `OnQueueBecomesEmpty`: the last download of an active queue ended.
    BecomesEmpty(i64),
    /// `OnQueueStartTimeReached` with `wasActive`.
    StartTimeReached(i64, bool),
    /// `QueueEndTimeReached` with `wasActive`.
    EndTimeReached(i64, bool),
}

/// `DefaultQueueInfo`.
pub const MAIN_QUEUE_ID: i64 = 0;
pub const MAIN_QUEUE_NAME: &str = "Main";
/// `QueueManager.RESERVED_UNTIL_QUEUE_ID`: new queues get ids above it.
pub const RESERVED_UNTIL_QUEUE_ID: i64 = 10;
/// The `debouncedShake` delay.
const SHAKE_DELAY: Duration = Duration::from_millis(500);

/// `kotlinx.datetime.DayOfWeek`, written by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum DayOfWeek {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

const ALL_DAYS: [DayOfWeek; 7] = [
    DayOfWeek::Monday,
    DayOfWeek::Tuesday,
    DayOfWeek::Wednesday,
    DayOfWeek::Thursday,
    DayOfWeek::Friday,
    DayOfWeek::Saturday,
    DayOfWeek::Sunday,
];

/// `ScheduleTimes`. The times stay as written (`LocalTime.toString`, `02:30`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleTimes {
    pub days_of_week: Vec<DayOfWeek>,
    pub start_time: String,
    pub end_time: String,
    pub enabled_start_time: bool,
    pub enabled_end_time: bool,
}

impl Default for ScheduleTimes {
    /// `ScheduleTimes.default()`.
    fn default() -> Self {
        ScheduleTimes {
            days_of_week: ALL_DAYS.to_vec(),
            start_time: "02:30".into(),
            end_time: "07:30".into(),
            enabled_start_time: false,
            enabled_end_time: false,
        }
    }
}

impl ScheduleTimes {
    /// What decoding checks: a `Set` (repeated days kept once), at least one day (`init`), and
    /// times `LocalTime` parses.
    fn checked(mut self) -> Option<Self> {
        let mut seen = Vec::new();
        self.days_of_week.retain(|d| {
            let first = !seen.contains(d);
            seen.push(*d);
            first
        });
        (!self.days_of_week.is_empty()
            && is_local_time(&self.start_time)
            && is_local_time(&self.end_time))
        .then_some(self)
    }
}

/// `LocalTime.parse`: `hh:mm`, `hh:mm:ss` or `hh:mm:ss.f` with 1 to 9 digits of fraction.
fn is_local_time(text: &str) -> bool {
    let two = |s: &str, max: u32| {
        s.len() == 2
            && s.bytes().all(|b| b.is_ascii_digit())
            && s.parse::<u32>().is_ok_and(|n| n <= max)
    };
    let mut parts = text.splitn(3, ':');
    let (Some(h), Some(m)) = (parts.next(), parts.next()) else {
        return false;
    };
    if !two(h, 23) || !two(m, 59) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(rest) => {
            let (s, fraction) = rest
                .split_once('.')
                .map_or((rest, None), |(s, f)| (s, Some(f)));
            two(s, 59)
                && fraction.is_none_or(|f| {
                    (1..=9).contains(&f.len()) && f.bytes().all(|b| b.is_ascii_digit())
                })
        }
    }
}

fn default_max_concurrent() -> i32 {
    2
}

/// `QueueModel`, with Kotlin's field order and defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueModel {
    pub id: i64,
    pub name: String,
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent: i32,
    #[serde(default)]
    pub queue_items: Vec<i64>,
    #[serde(default)]
    pub scheduled_times: ScheduleTimes,
    #[serde(default)]
    pub stop_queue_on_empty: bool,
}

impl QueueModel {
    pub fn new(id: i64, name: &str) -> Self {
        QueueModel {
            id,
            name: name.to_string(),
            max_concurrent: default_max_concurrent(),
            queue_items: Vec::new(),
            scheduled_times: ScheduleTimes::default(),
            stop_queue_on_empty: false,
        }
    }
}

/// `DownloadQueueFileStorageDatabase`.
#[derive(Debug, Clone)]
struct QueueStore {
    dir: PathBuf,
}

impl QueueStore {
    fn file(&self, id: i64) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// `getAllQueueIds`: the names of `*.json` files that are numbers.
    fn ids(&self) -> Vec<i64> {
        let Ok(dir) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        dir.filter_map(|e| e.ok())
            .filter(|e| e.path().is_file())
            .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json")?.parse().ok())
            .collect()
    }

    /// `getAllQueues`: every queue that reads; the others are skipped.
    fn load(&self) -> Vec<QueueModel> {
        self.ids()
            .into_iter()
            .filter_map(|id| self.read(id))
            .collect()
    }

    fn read(&self, id: i64) -> Option<QueueModel> {
        let text = std::fs::read_to_string(self.file(id)).ok()?;
        let mut model: QueueModel = serde_json::from_str(&text).ok()?;
        model.scheduled_times = model.scheduled_times.checked()?;
        Some(model)
    }

    fn write(&self, model: &QueueModel) -> std::io::Result<()> {
        db::write_text(&self.file(model.id), &db::pretty(model)?)
    }

    fn delete(&self, id: i64) {
        let _ = std::fs::remove_file(self.file(id));
    }
}

/// The running state of one queue.
#[derive(Debug)]
struct QueueState {
    model: QueueModel,
    /// `QueueInfoPersistedData.cached`: the last model written.
    saved: Option<QueueModel>,
    active: bool,
    stopping: bool,
    /// `activeItems`, in the order they started (`lastOrNull` is the newest).
    active_items: Vec<u64>,
    canceled_items: HashSet<u64>,
    trimmed_items: HashSet<u64>,
    /// `debounce`: the value of the last call (never cleared) and the latest call's number.
    shake_previous: Option<bool>,
    shake_generation: u64,
}

/// `DownloadQueue`.
#[derive(Debug)]
pub struct DownloadQueue {
    pub id: i64,
    state: Mutex<QueueState>,
    store: QueueStore,
    events: tokio::sync::broadcast::Sender<QueueEvent>,
}

fn as_id(id: i64) -> Option<u64> {
    u64::try_from(id).ok()
}

impl DownloadQueue {
    fn new(
        model: QueueModel,
        store: QueueStore,
        events: tokio::sync::broadcast::Sender<QueueEvent>,
    ) -> Arc<Self> {
        Arc::new(DownloadQueue {
            events,
            id: model.id,
            state: Mutex::new(QueueState {
                saved: None,
                model,
                active: false,
                stopping: false,
                active_items: Vec::new(),
                canceled_items: HashSet::new(),
                trimmed_items: HashSet::new(),
                shake_previous: None,
                shake_generation: 0,
            }),
            store,
        })
    }

    pub fn model(&self) -> QueueModel {
        self.lock().model.clone()
    }

    pub fn is_active(&self) -> bool {
        self.lock().active
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, QueueState> {
        self.state.lock().expect("queue lock")
    }

    /// `_queueModel.update` with `setupAutoSave`: the file is written when the model changed.
    fn update(&self, f: impl FnOnce(&mut QueueModel)) {
        let mut st = self.lock();
        f(&mut st.model);
        Self::persist(&self.store, &mut st);
    }

    fn persist(store: &QueueStore, st: &mut QueueState) {
        if st.saved.as_ref() == Some(&st.model) {
            return;
        }
        if store.write(&st.model).is_ok() {
            st.saved = Some(st.model.clone());
        }
    }

    pub fn contains(&self, download: u64) -> bool {
        self.lock()
            .model
            .queue_items
            .iter()
            .any(|&i| as_id(i) == Some(download))
    }

    /// `start`: forget the stopped ones and fill the free places now.
    pub fn start(self: &Arc<Self>, engine: &Engine) {
        {
            let mut st = self.lock();
            if st.stopping {
                return;
            }
            st.canceled_items.clear();
            st.trimmed_items.clear();
            st.active = true;
        }
        self.actual_shake(engine, false);
    }

    /// `stopAsync`: inactive, then every download the queue started is paused.
    pub async fn stop(&self, engine: &Engine) {
        let items = {
            let mut st = self.lock();
            if st.stopping {
                return;
            }
            st.active = false;
            st.stopping = true;
            st.active_items.clone()
        };
        let pauses = items.into_iter().map(|id| engine.pause(id));
        futures_util::future::join_all(pauses).await;
        self.lock().stopping = false;
    }

    /// `addToQueue`: at the end, once.
    fn add(self: &Arc<Self>, engine: &Engine, download: i64) {
        self.update(|m| {
            if !m.queue_items.contains(&download) {
                m.queue_items.push(download);
            }
        });
        self.shake(engine, true);
    }

    /// `removeFromQueue`.
    pub fn remove(&self, downloads: &[i64]) {
        self.update(|m| m.queue_items.retain(|i| !downloads.contains(i)));
        let mut st = self.lock();
        for id in downloads.iter().filter_map(|&d| as_id(d)) {
            st.active_items.retain(|&a| a != id);
            st.canceled_items.remove(&id);
            st.trimmed_items.remove(&id);
        }
    }

    /// `clearQueue`.
    pub fn clear(&self) {
        self.update(|m| m.queue_items.clear());
        let mut st = self.lock();
        st.active_items.clear();
        st.canceled_items.clear();
        st.trimmed_items.clear();
    }

    pub fn set_max_concurrent(self: &Arc<Self>, engine: &Engine, value: i32) {
        self.update(|m| m.max_concurrent = value);
        self.shake(engine, false);
    }

    pub fn set_stop_queue_on_empty(self: &Arc<Self>, engine: &Engine, enabled: bool) {
        self.update(|m| m.stop_queue_on_empty = enabled);
        self.shake(engine, false);
    }

    pub fn set_name(&self, name: &str) {
        self.update(|m| m.name = name.to_string());
    }

    /// `setScheduledTimes`: the timer reads them at its next check.
    pub fn set_scheduled_times(&self, f: impl FnOnce(&mut ScheduleTimes)) {
        self.update(|m| {
            let mut times = m.scheduled_times.clone();
            f(&mut times);
            if let Some(times) = times.checked() {
                m.scheduled_times = times;
            }
        });
    }

    /// `move`: each listed download `diff` places along, the far ones first; one that would
    /// leave the list or land on one that stayed does not move.
    pub fn move_items(&self, ids: &[i64], diff: i64) {
        if diff == 0 {
            return;
        }
        self.update(|m| {
            let mut indexes: Vec<usize> = ids
                .iter()
                .filter_map(|id| m.queue_items.iter().position(|x| x == id))
                .collect();
            indexes.sort_unstable_by(|a, b| b.cmp(a));
            if diff < 0 {
                indexes.reverse();
            }
            let mut stayed: HashSet<usize> = HashSet::new();
            for index in indexes {
                let to = index as i64 + diff;
                if to < 0 || to >= m.queue_items.len() as i64 || stayed.contains(&(to as usize)) {
                    stayed.insert(index);
                    continue;
                }
                m.queue_items.swap(index, to as usize);
            }
        });
    }

    /// `debouncedShake`: run 500 ms after the last call. Like Kotlin's `debounce`, the flag is
    /// the call's own value or-ed with the previous call's, which is never cleared.
    fn shake(self: &Arc<Self>, engine: &Engine, item_change_happened: bool) {
        let (generation, flag) = {
            let mut st = self.lock();
            let flag = st
                .shake_previous
                .map_or(item_change_happened, |p| p || item_change_happened);
            st.shake_previous = Some(item_change_happened);
            st.shake_generation += 1;
            (st.shake_generation, flag)
        };
        let queue = self.clone();
        let engine = engine.clone();
        tokio::spawn(async move {
            tokio::time::sleep(SHAKE_DELAY).await;
            if queue.lock().shake_generation == generation {
                queue.actual_shake(&engine, flag);
            }
        });
    }

    /// `actualShake`: stop when empty and asked to, start or stop downloads to reach
    /// `maxConcurrent`.
    fn actual_shake(self: &Arc<Self>, engine: &Engine, item_change_happened: bool) {
        let mut st = self.lock();
        if !st.active {
            return;
        }
        if st.active_items.is_empty() && Self::downloadable(&st, engine).is_none() {
            let stop = st.model.stop_queue_on_empty;
            drop(st);
            if stop {
                let queue = self.clone();
                let engine = engine.clone();
                tokio::spawn(async move { queue.stop(&engine).await });
            }
            if item_change_happened {
                let _ = self.events.send(QueueEvent::BecomesEmpty(self.id));
            }
            return;
        }
        let max = usize::try_from(st.model.max_concurrent).unwrap_or(0);
        if st.active_items.len() < max {
            // `extend`
            for _ in 0..max - st.active_items.len() {
                let Some(id) = Self::downloadable(&st, engine) else {
                    break;
                };
                st.active_items.push(id);
                engine.start_by(id, Starter::Queue(st.model.id));
            }
        } else if st.active_items.len() > max {
            // `trim`: stop the newest ones.
            for _ in 0..st.active_items.len() - max {
                let Some(id) = st.active_items.pop() else {
                    break;
                };
                st.trimmed_items.insert(id);
                let engine = engine.clone();
                tokio::spawn(async move {
                    engine.pause(id).await;
                });
            }
        }
    }

    /// `getDownloadableItemFromQueue`: the first item that is not running, not stopped while
    /// the queue ran, and can be started.
    fn downloadable(st: &QueueState, engine: &Engine) -> Option<u64> {
        st.model
            .queue_items
            .iter()
            .filter_map(|&i| as_id(i))
            .find(|id| {
                !st.active_items.contains(id)
                    && !st.canceled_items.contains(id)
                    && engine.can_activate(*id)
            })
    }

    /// The `listOfJobsEvents` listener, for a download of this queue.
    fn on_event(self: &Arc<Self>, engine: &Engine, event: Event) {
        match event {
            Event::Canceled(id) => {
                // `onDownloadCanceled`
                let removed = {
                    let mut st = self.lock();
                    let before = st.active_items.len();
                    st.active_items.retain(|&a| a != id);
                    let removed = st.active_items.len() != before;
                    if st.active && !st.trimmed_items.remove(&id) {
                        st.canceled_items.insert(id);
                    }
                    removed
                };
                self.shake(engine, removed);
            }
            Event::Completed(id) => {
                // `onDownloadFinished`
                self.remove(&[id as i64]);
                self.shake(engine, true);
            }
            Event::Removed(id) => self.remove(&[id as i64]),
            // `OnJobStarting`: nothing for a download queue.
            Event::Starting(..) => {}
        }
    }
}

/// `QueueManager`.
pub struct QueueManager {
    engine: Engine,
    store: QueueStore,
    queues: Mutex<Vec<Arc<DownloadQueue>>>,
    events: tokio::sync::broadcast::Sender<QueueEvent>,
}

/// Why a queue operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueError {
    /// `getQueue`'s `requireNotNull`: Kotlin throws `IllegalArgumentException: Required value
    /// was null.`
    NoSuchQueue(i64),
}

impl std::fmt::Display for QueueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            QueueError::NoSuchQueue(_) => f.write_str("Required value was null."),
        }
    }
}

impl std::error::Error for QueueError {}

impl QueueManager {
    /// `boot`: the queues of `<db_dir>/queues`, the main queue made when missing, and the
    /// listener for download events.
    pub fn boot(engine: Engine, db_dir: &Path) -> Arc<Self> {
        let store = QueueStore {
            dir: db_dir.join("queues"),
        };
        let (events, _) = tokio::sync::broadcast::channel(64);
        let mut queues: Vec<Arc<DownloadQueue>> = store
            .load()
            .into_iter()
            .map(|m| {
                let q = DownloadQueue::new(m.clone(), store.clone(), events.clone());
                q.lock().saved = Some(m);
                q
            })
            .collect();
        if !queues.iter().any(|q| q.id == MAIN_QUEUE_ID) {
            let main = QueueModel::new(MAIN_QUEUE_ID, MAIN_QUEUE_NAME);
            let _ = store.write(&main);
            let q = DownloadQueue::new(main.clone(), store.clone(), events.clone());
            q.lock().saved = Some(main);
            queues.insert(0, q);
        }
        let manager = Arc::new(QueueManager {
            engine,
            store,
            queues: Mutex::new(queues),
            events,
        });
        // The start and end times: each second, a time whose minute just began fires.
        let weak = Arc::downgrade(&manager);
        tokio::spawn(async move {
            // A time that has begun before the start waits for its next day, as Kotlin's
            // `getNearestTimeToStart` does.
            let mut last: Option<(DayOfWeek, u32)> = Some(local_now());
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            loop {
                tick.tick().await;
                let Some(manager) = weak.upgrade() else {
                    break;
                };
                let (day, minute) = local_now();
                if last == Some((day, minute)) {
                    continue;
                }
                last = Some((day, minute));
                for queue in manager.all() {
                    let times = queue.model().scheduled_times;
                    if !times.days_of_week.contains(&day) {
                        continue;
                    }
                    let was_active = queue.is_active();
                    if times.enabled_start_time && minute_of(&times.start_time) == Some(minute) {
                        let _ = manager
                            .events
                            .send(QueueEvent::StartTimeReached(queue.id, was_active));
                        queue.start(&manager.engine);
                    }
                    if times.enabled_end_time && minute_of(&times.end_time) == Some(minute) {
                        let _ = manager
                            .events
                            .send(QueueEvent::EndTimeReached(queue.id, was_active));
                        queue.stop(&manager.engine).await;
                    }
                }
            }
        });
        let mut events = manager.engine.subscribe();
        let weak = Arc::downgrade(&manager);
        tokio::spawn(async move {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                let Some(manager) = weak.upgrade() else {
                    break;
                };
                let id = match event {
                    Event::Completed(id)
                    | Event::Canceled(id)
                    | Event::Removed(id)
                    | Event::Starting(id, _) => id,
                };
                for queue in manager.all() {
                    if queue.contains(id) {
                        queue.on_event(&manager.engine, event);
                    }
                }
            }
        });
        manager
    }

    /// `QueueEvent`s of every queue.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<QueueEvent> {
        self.events.subscribe()
    }

    /// `canDelete`: every queue but the main one.
    pub fn can_delete(&self, id: i64) -> bool {
        id != MAIN_QUEUE_ID
    }

    /// `getAll`, in order: as loaded, the main queue first when it was made at boot.
    pub fn all(&self) -> Vec<Arc<DownloadQueue>> {
        self.queues.lock().expect("queues lock").clone()
    }

    pub fn models(&self) -> Vec<QueueModel> {
        self.all().iter().map(|q| q.model()).collect()
    }

    /// `getQueue`.
    pub fn get(&self, id: i64) -> Result<Arc<DownloadQueue>, QueueError> {
        self.all()
            .into_iter()
            .find(|q| q.id == id)
            .ok_or(QueueError::NoSuchQueue(id))
    }

    /// `findItemInQueue`.
    pub fn find_item(&self, download: u64) -> Option<i64> {
        self.all()
            .iter()
            .find(|q| q.contains(download))
            .map(|q| q.id)
    }

    /// `addToQueue`: out of any other queue, into this one.
    pub fn add_to_queue(&self, queue_id: i64, download: u64) -> Result<(), QueueError> {
        let found = self.find_item(download);
        if found == Some(queue_id) {
            return Ok(());
        }
        if let Some(other) = found {
            self.get(other)?.remove(&[download as i64]);
        }
        self.get(queue_id)?.add(&self.engine, download as i64);
        Ok(())
    }

    /// `DownloadSystem.startQueue`: start it unless it runs.
    pub fn start_queue(&self, queue_id: i64) -> Result<(), QueueError> {
        let queue = self.get(queue_id)?;
        if !queue.is_active() {
            queue.start(&self.engine);
        }
        Ok(())
    }

    /// `DownloadSystem.stopQueue`.
    pub async fn stop_queue(&self, queue_id: i64) -> Result<(), QueueError> {
        self.get(queue_id)?.stop(&self.engine).await;
        Ok(())
    }

    /// `addQueue`: the next id above the reserved ones.
    pub fn add_queue(&self, name: &str) -> i64 {
        let max = self
            .store
            .ids()
            .into_iter()
            .max()
            .map_or(RESERVED_UNTIL_QUEUE_ID, |m| m.max(RESERVED_UNTIL_QUEUE_ID));
        let model = QueueModel::new(max + 1, name);
        let _ = self.store.write(&model);
        let queue = DownloadQueue::new(model.clone(), self.store.clone(), self.events.clone());
        queue.lock().saved = Some(model);
        self.queues.lock().expect("queues lock").push(queue);
        max + 1
    }

    /// `deleteQueue`: never the main queue.
    pub fn delete_queue(&self, id: i64) {
        if id == MAIN_QUEUE_ID {
            return;
        }
        let mut queues = self.queues.lock().expect("queues lock");
        if queues.iter().any(|q| q.id == id) {
            self.store.delete(id);
            queues.retain(|q| q.id != id);
        }
    }
}

/// `LocalTime`'s minute of the day from `HH:MM` or `HH:MM:SS`.
fn minute_of(time: &str) -> Option<u32> {
    let mut parts = time.split(':');
    let h: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// The local day of the week and minute of the day (`TimeZone.currentSystemDefault()`).
#[cfg(windows)]
fn local_now() -> (DayOfWeek, u32) {
    // SAFETY: GetLocalTime only writes the SYSTEMTIME it is given.
    let t = unsafe {
        let mut t = std::mem::zeroed::<windows_sys::Win32::Foundation::SYSTEMTIME>();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t
    };
    // wDayOfWeek: 0 is Sunday.
    let day = ALL_DAYS[(usize::from(t.wDayOfWeek) + 6) % 7];
    (day, u32::from(t.wHour) * 60 + u32::from(t.wMinute))
}

/// Without a time zone database the port uses UTC off Windows.
#[cfg(not(windows))]
fn local_now() -> (DayOfWeek, u32) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    // 1970-01-01 was a Thursday.
    let day = ALL_DAYS[((secs / 86_400 + 3) % 7) as usize];
    (day, ((secs % 86_400) / 60) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_to_minutes() {
        assert_eq!(minute_of("02:30"), Some(150));
        assert_eq!(minute_of("23:59:10"), Some(1439));
        assert_eq!(minute_of("24:00"), None);
    }

    #[tokio::test]
    async fn moving_items_as_kotlin() {
        let dir = std::env::temp_dir().join("atlas-queue-move-test");
        let _ = std::fs::remove_dir_all(&dir);
        let store = QueueStore { dir: dir.clone() };
        let (events, _) = tokio::sync::broadcast::channel(4);
        let mut model = QueueModel::new(11, "q");
        model.queue_items = vec![1, 2, 3, 4, 5];
        let q = DownloadQueue::new(model, store, events);
        q.move_items(&[2, 4], -1);
        assert_eq!(q.model().queue_items, vec![2, 1, 4, 3, 5]);
        // The first stays at the top, so the one below it cannot take its place.
        q.move_items(&[2, 1], -1);
        assert_eq!(q.model().queue_items, vec![2, 1, 4, 3, 5]);
        // The last cannot go down, so the one above it stays too.
        q.move_items(&[5, 3], 1);
        assert_eq!(q.model().queue_items, vec![2, 1, 4, 3, 5]);
        q.move_items(&[4], 1);
        assert_eq!(q.model().queue_items, vec![2, 1, 3, 4, 5]);
        q.set_scheduled_times(|t| t.days_of_week.clear());
        assert_eq!(q.model().scheduled_times.days_of_week.len(), 7);
    }

    #[test]
    fn main_queue_file_matches_kotlin() {
        let text = db::pretty(&QueueModel::new(0, "Main")).expect("json");
        let expected = "{\n    \"id\": 0,\n    \"name\": \"Main\",\n    \"maxConcurrent\": 2,\n    \"queueItems\": [],\n    \"scheduledTimes\": {\n        \"daysOfWeek\": [\n            \"MONDAY\",\n            \"TUESDAY\",\n            \"WEDNESDAY\",\n            \"THURSDAY\",\n            \"FRIDAY\",\n            \"SATURDAY\",\n            \"SUNDAY\"\n        ],\n        \"startTime\": \"02:30\",\n        \"endTime\": \"07:30\",\n        \"enabledStartTime\": false,\n        \"enabledEndTime\": false\n    },\n    \"stopQueueOnEmpty\": false\n}";
        assert_eq!(text, expected);
    }

    #[test]
    fn reads_what_kotlin_reads() {
        let m: QueueModel =
            serde_json::from_str(r#"{"id":12,"name":"q","extra":1}"#).expect("json");
        assert_eq!(m.max_concurrent, 2);
        assert_eq!(m.scheduled_times, ScheduleTimes::default());
        let days = ScheduleTimes {
            days_of_week: vec![DayOfWeek::Friday, DayOfWeek::Friday],
            ..ScheduleTimes::default()
        };
        assert_eq!(
            days.checked().map(|d| d.days_of_week),
            Some(vec![DayOfWeek::Friday])
        );
        let none = ScheduleTimes {
            days_of_week: vec![],
            ..ScheduleTimes::default()
        };
        assert!(none.checked().is_none());
    }

    #[test]
    fn local_times() {
        for ok in [
            "02:30",
            "23:59",
            "00:00:59",
            "12:00:00.5",
            "12:00:00.123456789",
        ] {
            assert!(is_local_time(ok), "{ok}");
        }
        for bad in [
            "2:30",
            "24:00",
            "12:60",
            "12:00:",
            "12:00:00.",
            "12:00:00.1234567890",
            "x",
        ] {
            assert!(!is_local_time(bad), "{bad}");
        }
    }
}
