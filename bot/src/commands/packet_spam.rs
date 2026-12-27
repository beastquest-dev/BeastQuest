//! The repeating packet of a `CmdPacketlist2` step: one sender per run, on its own thread.
//!
//! The run owns it (`BotVars::packet_spam`), so it ends when a step turns it off, when another
//! one replaces it, and when the run ends for any reason. It sends the packet to the server
//! every `asked` milliseconds and never faster than [`crate::gbot::MIN_PACKET_SPAM_GAP_MS`].

use crate::Bot;
use crate::gbot::spam_gap_ms;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(Default)]
pub(crate) struct PacketSpam {
    worker: Option<(mpsc::Sender<()>, JoinHandle<()>)>,
    running: Arc<AtomicBool>,
}

impl PacketSpam {
    pub(crate) fn for_run(running: Arc<AtomicBool>) -> Self {
        Self {
            running,
            worker: None,
        }
    }

    pub(super) fn update(&mut self, bot: &Bot, mode: i32, packet: String, asked_ms: u64) {
        let active = self
            .worker
            .as_ref()
            .is_some_and(|(_, thread)| !thread.is_finished());
        self.stop();
        if mode == 0 || (mode != 1 && active) || packet.trim().is_empty() {
            return;
        }
        if let Err(why) = crate::control::guard::check_packet(packet.trim().as_bytes()) {
            bot.logs
                .push_script(format!("Did not start the repeating packet: {why}"));
            return;
        }

        let (stop, cancelled) = mpsc::channel();
        let gap = Duration::from_millis(spam_gap_ms(asked_ms));
        let capture = bot.capture.clone();
        let runner = bot.runner.clone();
        let running = self.running.clone();
        let logs = bot.logs.clone();
        let spawned = crate::clock::Builder::new()
            .name("grimlite-packet-spam".into())
            .spawn(move || {
                let mut told = false;
                let mut interval = Duration::from_millis(crate::gbot::MIN_PACKET_SPAM_GAP_MS);
                while running.load(Ordering::Acquire) {
                    // Keep the last send on the tab so toggling or restarting a run cannot
                    // reset the 500 ms floor. Never hold the lock while sleeping.
                    let mut last = runner.last_repeating_packet.lock();
                    let wait =
                        last.map_or(Duration::ZERO, |at| interval.saturating_sub(crate::clock::since(at)));
                    if !wait.is_zero() || runner.is_paused() {
                        drop(last);
                        let wait = if wait.is_zero() {
                            Duration::from_millis(50)
                        } else {
                            wait
                        };
                        if crate::clock::recv_timeout(&cancelled, wait).is_ok() {
                            break;
                        }
                        continue;
                    }
                    if !running.load(Ordering::Acquire) || cancelled.try_recv().is_ok() {
                        break;
                    }
                    *last = Some(crate::clock::now());
                    drop(last);
                    if !running.load(Ordering::Acquire) || cancelled.try_recv().is_ok() {
                        break;
                    }
                    if let Err(e) = capture.send_to_server(&packet)
                        && !told
                    {
                        told = true;
                        logs.push_debug(format!("[Packet Spam] {e}"));
                    }
                    interval = gap;
                }
            });
        match spawned {
            Ok(thread) => self.worker = Some((stop, thread)),
            Err(e) => bot
                .logs
                .push_script(format!("Could not start the repeating packet: {e}")),
        }
    }

    pub(crate) fn stop(&mut self) {
        if let Some((stop, thread)) = self.worker.take() {
            let _ = stop.send(());
            let _ = crate::clock::join(thread);
        }
    }
}

impl Drop for PacketSpam {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeating_send_can_read_its_reserved_time_without_blocking() {
        struct Sink(std::sync::Weak<Bot>, mpsc::Sender<Option<std::time::Instant>>);
        impl crate::capture::PacketSink for Sink {
            fn send_to_server(&self, _: Vec<u8>) -> Result<(), String> {
                let bot = self.0.upgrade().unwrap();
                let at = bot.runner.last_repeating_packet.try_lock().and_then(|last| *last);
                self.1.send(at).unwrap();
                Ok(())
            }
            fn send_to_client(&self, _: Vec<u8>) -> Result<(), String> {
                unreachable!()
            }
        }
        let bot = Bot::new();
        let (tx, rx) = mpsc::channel();
        bot.capture.set_sink(Arc::new(Sink(Arc::downgrade(&bot), tx)));
        let mut previous = None;
        for _ in 0..2 {
            let mut spam = PacketSpam::for_run(Arc::new(AtomicBool::new(true)));
            spam.update(&bot, 1, "ping".into(), 1);
            let at = rx.recv_timeout(Duration::from_secs(3)).unwrap().expect("reserved before send");
            spam.stop();
            if let Some(last) = previous {
                assert!(at.duration_since(last) >= Duration::from_millis(500));
            }
            previous = Some(at);
        }
    }
}
