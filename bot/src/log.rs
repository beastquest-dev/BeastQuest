//! Thread-safe log buffers for Debug, Script, and Chat messages.

use chrono::Local;
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_LINES: usize = 500;

/// Cheap-to-clone snapshot of a log channel: the `Arc` shares the line strings, so UI code can
/// cache a snapshot across frames and only refresh when `version()` changes.
#[derive(Clone, Default)]
pub struct LogSnapshot {
    pub lines: Vec<Arc<str>>,
    pub version: u64,
}

#[derive(Default)]
struct Channel {
    lines: Mutex<VecDeque<Arc<str>>>,
    version: AtomicU64,
}

impl Channel {
    fn push(&self, message: &str) {
        let line: Arc<str> = format!("[{}] {}", Local::now().format("%H:%M:%S"), message).into();
        let mut buf = self.lines.lock();
        if buf.len() >= MAX_LINES {
            buf.pop_front();
        }
        buf.push_back(line);
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    fn snapshot(&self) -> LogSnapshot {
        let lines = self.lines.lock();
        LogSnapshot {
            lines: lines.iter().cloned().collect(),
            version: self.version.load(Ordering::Acquire),
        }
    }

    fn clone_lines(&self) -> Vec<String> {
        self.lines.lock().iter().map(|s| s.to_string()).collect()
    }

    fn clear(&self) {
        self.lines.lock().clear();
        self.version.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct LogBuffer {
    debug: Channel,
    script: Channel,
    chat: Channel,
}

impl LogBuffer {
    pub fn push_debug(&self, message: impl AsRef<str>) {
        self.debug.push(message.as_ref());
    }

    pub fn push_script(&self, message: impl AsRef<str>) {
        self.script.push(message.as_ref());
    }

    pub fn push_chat(&self, message: impl AsRef<str>) {
        self.chat.push(message.as_ref());
    }

    pub fn debug_lines(&self) -> Vec<String> {
        self.debug.clone_lines()
    }

    pub fn script_lines(&self) -> Vec<String> {
        self.script.clone_lines()
    }

    pub fn chat_lines(&self) -> Vec<String> {
        self.chat.clone_lines()
    }

    pub fn debug_snapshot(&self) -> LogSnapshot {
        self.debug.snapshot()
    }

    pub fn script_snapshot(&self) -> LogSnapshot {
        self.script.snapshot()
    }

    pub fn chat_snapshot(&self) -> LogSnapshot {
        self.chat.snapshot()
    }

    pub fn clear_debug(&self) {
        self.debug.clear();
    }

    pub fn clear_script(&self) {
        self.script.clear();
    }

    pub fn clear_chat(&self) {
        self.chat.clear();
    }
}
