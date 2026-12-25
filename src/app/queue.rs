use crate::config::Config;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::sync::Notify;

pub struct UploadQueue {
    state: Mutex<QueueState>,
    transfers: usize,
    pending: usize,
    transfers_per_user: usize,
    pending_per_user: usize,
}

#[derive(Default)]
struct QueueState {
    closed: bool,
    active: HashMap<i64, usize>,
    waiting: VecDeque<(i64, Arc<Notify>)>,
}

pub struct UploadPermit<'a> {
    queue: &'a UploadQueue,
    user: i64,
    ready: Arc<Notify>,
}

impl UploadQueue {
    pub fn new(config: &Config) -> Self {
        Self {
            state: Mutex::default(),
            transfers: config.transfers,
            pending: config.capacity - config.transfers,
            transfers_per_user: config.transfers_per_user,
            pending_per_user: config.pending_per_user,
        }
    }

    fn lock(&self) -> MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub fn enter(&self, user: i64) -> Result<UploadPermit<'_>, &'static str> {
        let mut state = self.lock();
        if state.closed {
            return Err("The bot is restarting. Please send your file again in a moment.");
        }
        let ready = Arc::new(Notify::new());
        let active = state.active.values().sum::<usize>();
        let user_active = state.active.get(&user).copied().unwrap_or(0);
        if active < self.transfers && user_active < self.transfers_per_user {
            *state.active.entry(user).or_default() += 1;
            ready.notify_one();
        } else {
            if state.waiting.len() >= self.pending {
                return Err("The upload queue is full. Send your file again in a bit.");
            }
            let waiting = state.waiting.iter().filter(|(id, _)| *id == user).count();
            if waiting >= self.pending_per_user {
                return Err(
                    "Your upload queue is full. Wait for a file to finish, then send this one again.",
                );
            }
            state.waiting.push_back((user, ready.clone()));
        }
        Ok(UploadPermit {
            queue: self,
            user,
            ready,
        })
    }

    pub fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        for (_, ready) in &state.waiting {
            ready.notify_one();
        }
    }

    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }
}

impl UploadPermit<'_> {
    pub async fn wait(&self) -> bool {
        self.ready.notified().await;
        !self.queue.is_closed()
    }
}

impl Drop for UploadPermit<'_> {
    fn drop(&mut self) {
        let mut state = self.queue.lock();
        if let Some(index) = state
            .waiting
            .iter()
            .position(|(_, ready)| Arc::ptr_eq(ready, &self.ready))
        {
            state.waiting.remove(index);
            return;
        }
        if let Some(count) = state.active.get_mut(&self.user) {
            *count -= 1;
            if *count == 0 {
                state.active.remove(&self.user);
            }
        }
        if state.closed {
            return;
        }
        let next = state.waiting.iter().position(|(user, _)| {
            state.active.get(user).copied().unwrap_or(0) < self.queue.transfers_per_user
        });
        if let Some(index) = next
            && let Some((user, ready)) = state.waiting.remove(index)
        {
            *state.active.entry(user).or_default() += 1;
            ready.notify_one();
        }
    }
}
