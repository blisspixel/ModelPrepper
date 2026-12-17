//! A bounded progress snapshot. The worker owns the transfer and consults
//! the pause request between segments. No network calls from the UI thread.
use crate::style::{bytes, card, note, row, title};
use eframe::egui::{ProgressBar, Ui};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct Progress(Arc<Mutex<State>>);

#[derive(Clone, Copy, Default)]
struct State {
    last: Option<(u64, u64)>,
    pause: bool,
    sealing: bool,
}

impl Progress {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn checkpoint(&self, done: u64, total: u64) -> bool {
        let mut state = self.lock();
        state.last = Some((done, total));
        if state.pause {
            return false;
        }
        state.sealing = done == total;
        true
    }

    pub(super) fn pause(&self) {
        let mut state = self.lock();
        if !state.sealing {
            state.pause = true;
        }
    }

    pub fn show(&self, ui: &mut Ui, model: &str) {
        let state = *self.lock();
        title(ui, model);
        card(ui, |ui| {
            if let Some((done, total)) = state.last {
                row(
                    ui,
                    "Staged files",
                    &format!("{} of {}", bytes(done), bytes(total)),
                );
                ui.add(ProgressBar::new(done as f32 / total.max(1) as f32).show_percentage());
            } else {
                note(ui, "Checking the grant, disk and any earlier progress.");
            }
            if state.sealing {
                note(
                    ui,
                    "Checking and publishing the copy. Wait for the receipt before disconnecting the disk.",
                );
            } else if state.pause {
                note(
                    ui,
                    "Pause requested. Wait for the next checkpoint. An operation already finishing may complete.",
                );
            } else {
                note(
                    ui,
                    "Progress updates at segment boundaries. Staged bytes still need verification.",
                );
                if ui.button("Pause at next checkpoint").clicked() {
                    self.pause();
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_survives_worker_handoff_and_prevents_publication() {
        let ui = Progress::default();
        let worker = ui.clone();
        assert!(worker.checkpoint(0, 100));
        ui.pause();
        assert!(!worker.checkpoint(100, 100));
        assert!(!ui.lock().sealing);
        assert_eq!(ui.lock().last, Some((100, 100)));
    }

    #[test]
    fn late_pause_does_not_claim_a_seal_can_be_stopped() {
        let ui = Progress::default();
        assert!(ui.checkpoint(20, 20));
        ui.pause();
        assert!(!ui.lock().pause);
    }
}
