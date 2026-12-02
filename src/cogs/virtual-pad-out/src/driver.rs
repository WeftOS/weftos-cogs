//! The safety logic: a frame refreshes the pad; a stall, a run of refused frames or the end
//! of an input neutralises it. Time is passed in as the elapsed time since a host-chosen
//! origin, so the logic is tested without sleeping and builds for wasm, where
//! `std::time::Instant` is unavailable at run time.

use crate::pad::VirtualPad;
use crate::report::{Mapped, XusbReport};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// No valid frame arrived within the timeout.
    Stale,
    /// An input (stdin) ended.
    InputEnded,
    /// The cog is shutting down.
    Shutdown,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stale => "stale",
            Self::InputEnded => "input_ended",
            Self::Shutdown => "shutdown",
        }
    }
}

/// What the main loop should tell the operator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Started,
    Neutralised(Reason),
    PadError(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub frames: u64,
    pub refused: u64,
    pub neutralised: u64,
    pub pad_errors: u64,
}

pub struct Driver {
    pad: Box<dyn VirtualPad>,
    timeout: Duration,
    last_valid: Option<Duration>,
    /// A non-neutral report may be held on the pad.
    live: bool,
    neutral_failed: bool,
    pub stats: Stats,
}

impl Driver {
    pub fn new(pad: Box<dyn VirtualPad>, timeout: Duration) -> Self {
        Self {
            pad,
            timeout,
            last_valid: None,
            live: false,
            neutral_failed: false,
            stats: Stats::default(),
        }
    }

    pub fn backend(&self) -> &'static str {
        self.pad.backend()
    }

    pub fn is_live(&self) -> bool {
        self.live
    }

    /// A valid frame: send it and restart the stall clock.
    pub fn frame(&mut self, m: &Mapped, now: Duration) -> Option<Notice> {
        let report = m.to_report();
        match self.pad.update(&report) {
            Ok(()) => {
                self.stats.frames += 1;
                let first = self.last_valid.is_none();
                self.last_valid = Some(now);
                self.live = report != XusbReport::NEUTRAL;
                self.neutral_failed = false;
                first.then_some(Notice::Started)
            }
            Err(e) => {
                self.stats.pad_errors += 1;
                // The state of the pad is unknown, so treat it as held.
                self.live = true;
                Some(Notice::PadError(e.to_string()))
            }
        }
    }

    /// A refused frame. It does not refresh the stall clock, so a pipe of garbage still
    /// neutralises the pad.
    pub fn refused(&mut self) {
        self.stats.refused += 1;
    }

    /// Called on every loop wake-up.
    pub fn tick(&mut self, now: Duration) -> Option<Notice> {
        if !self.live {
            return None;
        }
        let stale = self
            .last_valid
            .is_none_or(|t| now.saturating_sub(t) > self.timeout);
        if stale {
            self.neutralise(Reason::Stale)
        } else {
            None
        }
    }

    /// Release everything now.
    pub fn neutralise(&mut self, why: Reason) -> Option<Notice> {
        if !self.live {
            return None;
        }
        match self.pad.update(&XusbReport::NEUTRAL) {
            Ok(()) => {
                self.live = false;
                self.neutral_failed = false;
                self.stats.neutralised += 1;
                Some(Notice::Neutralised(why))
            }
            Err(e) => {
                // Stay live so the next tick retries; report the failure once.
                if self.neutral_failed {
                    return None;
                }
                self.neutral_failed = true;
                self.stats.pad_errors += 1;
                Some(Notice::PadError(format!("could not neutralise: {e}")))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pad::PadError;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Shared {
        sent: Vec<XusbReport>,
        fail: bool,
    }

    struct Rec(Arc<Mutex<Shared>>);

    impl VirtualPad for Rec {
        fn backend(&self) -> &'static str {
            "rec"
        }
        fn update(&mut self, r: &XusbReport) -> Result<(), PadError> {
            let mut s = self.0.lock().unwrap();
            if s.fail {
                return Err(PadError::Rejected("boom".into()));
            }
            s.sent.push(*r);
            Ok(())
        }
    }

    fn setup(ms: u64) -> (Driver, Arc<Mutex<Shared>>, Duration) {
        let sh = Arc::new(Mutex::new(Shared::default()));
        (
            Driver::new(Box::new(Rec(sh.clone())), Duration::from_millis(ms)),
            sh,
            Duration::from_secs(10),
        )
    }

    fn held() -> Mapped {
        Mapped {
            lx: 1.0,
            ly: 0.0,
            rx: 0.0,
            ry: 0.0,
            lt: 1.0,
            rt: 0.0,
            buttons: 0x1000,
            profile: None,
            t_ns: None,
        }
    }

    #[test]
    fn first_frame_starts_and_is_sent() {
        let (mut d, sh, t0) = setup(100);
        assert_eq!(d.frame(&held(), t0), Some(Notice::Started));
        assert_eq!(d.frame(&held(), t0), None);
        assert_eq!(sh.lock().unwrap().sent.len(), 2);
        assert!(d.is_live());
    }

    #[test]
    fn stall_releases_buttons_and_centres_sticks() {
        let (mut d, sh, t0) = setup(100);
        d.frame(&held(), t0);
        assert_eq!(d.tick(t0 + Duration::from_millis(100)), None);
        let n = d.tick(t0 + Duration::from_millis(101));
        assert_eq!(n, Some(Notice::Neutralised(Reason::Stale)));
        assert_eq!(
            *sh.lock().unwrap().sent.last().unwrap(),
            XusbReport::NEUTRAL
        );
        assert!(!d.is_live());
        // Only once.
        assert_eq!(d.tick(t0 + Duration::from_secs(5)), None);
        assert_eq!(sh.lock().unwrap().sent.len(), 2);
    }

    #[test]
    fn a_frame_after_a_stall_resumes() {
        let (mut d, sh, t0) = setup(100);
        d.frame(&held(), t0);
        d.tick(t0 + Duration::from_millis(500));
        d.frame(&held(), t0 + Duration::from_millis(600));
        assert!(d.is_live());
        assert_eq!(sh.lock().unwrap().sent.last().unwrap().buttons, 0x1000);
    }

    #[test]
    fn end_of_input_neutralises_at_once() {
        let (mut d, sh, t0) = setup(100);
        d.frame(&held(), t0);
        assert_eq!(
            d.neutralise(Reason::InputEnded),
            Some(Notice::Neutralised(Reason::InputEnded))
        );
        assert_eq!(
            *sh.lock().unwrap().sent.last().unwrap(),
            XusbReport::NEUTRAL
        );
    }

    #[test]
    fn neutralising_an_idle_pad_sends_nothing() {
        let (mut d, sh, _) = setup(100);
        assert_eq!(d.neutralise(Reason::Shutdown), None);
        assert!(sh.lock().unwrap().sent.is_empty());
    }

    /// Refused frames do not refresh the stall clock. The loop that runs the stall check
    /// after every event is tested in `main.rs` (`garbage_faster_than_the_tick_...`), where
    /// the real loop is driven; here only the driver's own bookkeeping is pinned.
    #[test]
    fn a_refused_frame_is_counted_and_does_not_refresh_the_stall_clock() {
        let (mut d, _, t0) = setup(100);
        d.frame(&held(), t0);
        d.refused();
        assert_eq!(d.stats.refused, 1);
        assert_eq!(d.tick(t0 + Duration::from_millis(100)), None);
        assert_eq!(
            d.tick(t0 + Duration::from_millis(101)),
            Some(Notice::Neutralised(Reason::Stale)),
            "the refused frame at t0 must not have restarted the 100 ms clock"
        );
    }

    #[test]
    fn failed_neutralise_is_retried_and_reported_once() {
        let (mut d, sh, t0) = setup(100);
        d.frame(&held(), t0);
        sh.lock().unwrap().fail = true;
        let late = t0 + Duration::from_secs(1);
        assert!(matches!(d.tick(late), Some(Notice::PadError(_))));
        assert_eq!(d.tick(late), None);
        assert!(d.is_live(), "still considered held");
        sh.lock().unwrap().fail = false;
        assert_eq!(d.tick(late), Some(Notice::Neutralised(Reason::Stale)));
        assert!(!d.is_live());
    }

    #[test]
    fn failed_update_counts_and_marks_state_unknown() {
        let (mut d, sh, t0) = setup(100);
        sh.lock().unwrap().fail = true;
        assert!(matches!(d.frame(&held(), t0), Some(Notice::PadError(_))));
        assert_eq!(d.stats.pad_errors, 1);
        assert!(d.is_live());
    }
}
