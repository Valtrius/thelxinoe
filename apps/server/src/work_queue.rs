//! Work that reads or writes whole media files takes turns: together, such jobs starve
//! playback and every other user of the disk.

use std::{
    cmp::Reverse,
    collections::BTreeSet,
    sync::{Arc, Mutex},
};
use tokio::sync::Notify;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rank {
    /// Prepares the library ahead of playback.
    Library,
    DeviceCopy,
    YouTube,
    /// Someone waits in front of a player.
    Viewer,
}

#[derive(Default)]
struct Queue {
    /// The jobs under way or waiting, the one whose turn it is first.
    turns: BTreeSet<(Reverse<Rank>, u64)>,
    last: u64,
}
#[derive(Clone, Default)]
pub struct WorkQueue(Arc<(Mutex<Queue>, Notify)>);
impl WorkQueue {
    pub(crate) fn join(&self, rank: Rank) -> Turn {
        let mut queue = self.0.0.lock().unwrap();
        queue.last += 1;
        let key = (Reverse(rank), queue.last);
        queue.turns.insert(key);
        Turn {
            queue: self.clone(),
            key,
        }
    }
}

/// A job's place in the queue, until dropped. A job of a higher rank takes the turn of one
/// under way, which pauses or stops until it is first again.
pub(crate) struct Turn {
    queue: WorkQueue,
    key: (Reverse<Rank>, u64),
}
impl Turn {
    pub(crate) fn is_first(&self) -> bool {
        self.queue.0.0.lock().unwrap().turns.first() == Some(&self.key)
    }
    pub(crate) async fn first(&self) {
        loop {
            let changed = self.queue.0.1.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.is_first() {
                return;
            }
            changed.await;
        }
    }
}
impl Drop for Turn {
    fn drop(&mut self) {
        self.queue.0.0.lock().unwrap().turns.remove(&self.key);
        self.queue.0.1.notify_waiters();
    }
}
