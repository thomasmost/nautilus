//! Whether Chromium's GPU process can be trusted with a view's pixels.
//!
//! A view made with shared textures (`accel.rs`) can be painted by a
//! working GPU process and by nothing else. Where that process cannot
//! start (a virtual machine, a broken driver) Chromium launches it again
//! in lesser modes, the last of which cannot serve such a view, and then
//! ends the browser: "GPU process isn't usable. Goodbye." A view painted
//! through memory survives all of it.
//!
//! Nothing says a GPU process is good before a view is made: the first
//! one is launched at start-up, and that it failed shows only when
//! Chromium launches a second, which it does once a view asks for one. So
//! the rule is to trust what was seen: a window's views are made with
//! shared textures only once a frame has been painted, in this run or an
//! earlier one, by the first GPU process launched (`Health`). The proof is
//! kept as a file beside Chromium's data (`MARK`), and a second launch of
//! the GPU process takes it away, for this run and the next.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// The file, in Chromium's root directory, that says an earlier run
/// painted a frame with the first GPU process it launched.
const MARK: &str = "gpu-proven";

/// What is known of the GPU process.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Health {
    /// GPU processes launched in this run.
    launches: u32,
    /// The proof stands: a frame painted with one GPU process launched,
    /// in this run or (the file) an earlier one.
    proven: bool,
}

/// What a note changes on disk.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mark {
    Write,
    Remove,
}

impl Health {
    /// A run that found the proof of an earlier one, or did not.
    pub(crate) fn starting(proven: bool) -> Health {
        Health {
            launches: 0,
            proven,
        }
    }

    /// Chromium is launching a GPU process. The second one of a run
    /// takes the proof away.
    pub(crate) fn launched(&mut self) -> Option<Mark> {
        self.launches += 1;
        (self.launches == 2).then(|| {
            self.proven = false;
            Mark::Remove
        })
    }

    /// A view's frame arrived, which only a working GPU process sends.
    pub(crate) fn painted(&mut self) -> Option<Mark> {
        (self.launches == 1 && !self.proven).then(|| {
            self.proven = true;
            Mark::Write
        })
    }

    /// Whether a window's views may be made with shared textures.
    pub(crate) fn trusted(&self) -> bool {
        self.proven && self.launches <= 1
    }
}

struct Known {
    health: Health,
    mark: PathBuf,
}

/// The process's one record. Chromium launches its helpers from a thread
/// of its own, so it is behind a lock.
static KNOWN: OnceLock<Mutex<Known>> = OnceLock::new();

/// Read the proof from Chromium's root directory. Called once, before
/// Chromium starts; a later call changes nothing.
pub(crate) fn begin(root: &Path) {
    let mark = root.join(MARK);
    let proven = mark.exists();
    let _ = KNOWN.set(Mutex::new(Known {
        health: Health::starting(proven),
        mark,
    }));
}

fn note(change: impl FnOnce(&mut Health) -> Option<Mark>) {
    let Some(known) = KNOWN.get() else { return };
    let Ok(mut known) = known.lock() else { return };
    match change(&mut known.health) {
        Some(Mark::Write) => {
            log::info!(
                "the GPU process painted a frame: later windows keep their pixels on the GPU"
            );
            if let Err(e) = std::fs::write(&known.mark, b"") {
                log::warn!("the GPU's proof could not be kept: {e}");
            }
        }
        Some(Mark::Remove) => {
            log::warn!(
                "Chromium launched its GPU process again: windows opened from now on, and the next run's, are painted through memory"
            );
            let _ = std::fs::remove_file(&known.mark);
        }
        None => {}
    }
}

/// Chromium is launching a GPU process (any thread).
pub(crate) fn launched() {
    note(Health::launched);
}

/// A view's frame arrived.
pub(crate) fn painted() {
    note(Health::painted);
}

/// Whether a window's views may be made with shared textures now.
pub(crate) fn trusted() -> bool {
    KNOWN
        .get()
        .and_then(|known| known.lock().ok().map(|known| known.health.trusted()))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::{Health, Mark};

    #[test]
    fn a_first_run_proves_the_gpu_with_its_first_frame_and_not_before() {
        let mut health = Health::starting(false);
        assert_eq!(health.launched(), None);
        assert!(!health.trusted());
        assert_eq!(health.painted(), Some(Mark::Write));
        assert!(health.trusted());
        assert_eq!(health.painted(), None);
    }

    #[test]
    fn an_earlier_runs_proof_is_trusted_from_the_start() {
        let mut health = Health::starting(true);
        assert!(health.trusted());
        assert_eq!(health.launched(), None);
        assert!(health.trusted());
        assert_eq!(health.painted(), None);
    }

    #[test]
    fn a_second_launch_takes_the_proof_away_for_good() {
        let mut health = Health::starting(true);
        health.launched();
        assert_eq!(health.launched(), Some(Mark::Remove));
        assert!(!health.trusted());
        // The lesser mode's frames prove nothing.
        assert_eq!(health.painted(), None);
        assert_eq!(health.launched(), None);
        assert!(!health.trusted());
    }

    #[test]
    fn a_frame_after_a_failed_first_launch_proves_nothing() {
        let mut health = Health::starting(false);
        health.launched();
        health.launched();
        health.launched();
        assert_eq!(health.painted(), None);
        assert!(!health.trusted());
    }
}
