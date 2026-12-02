//! What each command does on the wire: the script of sends, pauses, requests and checks, built
//! when the command starts. Local effects (sweep start, reset) happen at build time.

use std::collections::VecDeque;

use serde_json::Value;

use super::{Failure, Session};
use crate::codec::{Command, LUA_MODE_TX};
use crate::wire::{CalStep, Cmd, SettingsWrite};

#[derive(Debug, Clone)]
pub(super) enum Expect {
    Settings(SettingsWrite),
    TrimsZero,
}

#[derive(Debug, Clone)]
pub(super) enum Detail {
    Version,
    Settings,
    Calibration,
    Note(&'static str),
}

#[derive(Debug, Clone)]
pub(super) enum Step {
    Send(Command),
    Pause(u64),
    Request {
        cmd: Command,
        tries: u8,
        timeout: u64,
    },
    Verify(Expect),
    Finish(Detail),
}

#[derive(Debug)]
pub(super) struct Wait {
    pub(super) expect: u8,
    pub(super) seq0: u64,
    pub(super) cmd: Command,
    pub(super) tries_left: u8,
    pub(super) timeout: u64,
    pub(super) until: u64,
}

#[derive(Debug)]
pub(super) struct Job {
    pub(super) id: Value,
    pub(super) name: &'static str,
    pub(super) steps: VecDeque<Step>,
    /// The whole script again, and how many times it may be replayed after a failed verify.
    pub(super) retry: Option<(Vec<Step>, u8)>,
    pub(super) wait: Option<Wait>,
}

pub(super) fn request(cmd: Command, tries: u8, timeout: u64) -> Step {
    Step::Request {
        cmd,
        tries,
        timeout,
    }
}

impl Session {
    /// Turn a command into its script. Local effects (sweep start, reset) happen here.
    pub(super) fn build_job(&mut self, id: Value, cmd: &Cmd) -> Result<Job, Failure> {
        let t = self.timing.clone();
        let read = |c, tries, timeout| request(c, tries, timeout);
        let mut retry = None;
        let (name, steps): (&'static str, Vec<Step>) = match cmd {
            Cmd::Version => (
                "version",
                vec![
                    read(Command::ReadDeviceInfo, t.info_tries, t.info_timeout),
                    Step::Finish(Detail::Version),
                ],
            ),
            Cmd::ReadSettings => (
                if id.is_null() {
                    "startup"
                } else {
                    "read_settings"
                },
                vec![
                    read(Command::ReadDeviceInfo, t.info_tries, t.info_timeout),
                    read(Command::ReadChannelMap, t.query_tries, t.query_timeout),
                    read(Command::ReadTrimCentre, t.query_tries, t.query_timeout),
                    Step::Finish(Detail::Settings),
                ],
            ),
            Cmd::WriteSettings(w) => {
                let frames = w
                    .commands()
                    .map_err(|e| ("invalid_argument", e.to_string()))?;
                let mut s: Vec<Step> = frames.into_iter().map(Step::Send).collect();
                s.push(Step::Pause(t.settle));
                s.push(read(Command::ReadDeviceInfo, t.info_tries, t.info_timeout));
                if w.needs_map() {
                    s.push(read(
                        Command::ReadChannelMap,
                        t.query_tries,
                        t.query_timeout,
                    ));
                }
                s.push(Step::Verify(Expect::Settings(w.clone())));
                s.push(Step::Finish(Detail::Settings));
                retry = Some((s.clone(), 2));
                ("write_settings", s)
            }
            Cmd::TrimReset => {
                let s = vec![
                    Step::Send(Command::WriteTrims([0; 4])),
                    Step::Pause(t.settle),
                    read(Command::ReadTrimCentre, t.query_tries, t.query_timeout),
                    Step::Verify(Expect::TrimsZero),
                    Step::Finish(Detail::Settings),
                ];
                retry = Some((s.clone(), 2));
                ("trim_reset", s)
            }
            Cmd::Bind { param_num } => {
                let lua = |value| Command::LuaParamWrite {
                    mode: LUA_MODE_TX,
                    param: *param_num,
                    value,
                };
                (
                    "bind",
                    vec![
                        Step::Send(lua(1)),
                        Step::Pause(t.bind_wait),
                        Step::Send(lua(6)),
                        Step::Finish(Detail::Note(
                            "bind start and end frames sent; the radio does not acknowledge them",
                        )),
                    ],
                )
            }
            Cmd::Calibrate(CalStep::Centre) => (
                "calibrate",
                vec![
                    read(Command::ReadCentreAdc, t.query_tries, t.query_timeout),
                    Step::Finish(Detail::Calibration),
                ],
            ),
            Cmd::Calibrate(CalStep::Sweep) => {
                self.tracker.start_sweep().map_err(|e| ("refused", e))?;
                self.next_poll = 0;
                ("calibrate", vec![Step::Finish(Detail::Calibration)])
            }
            Cmd::Calibrate(CalStep::Reset) => {
                self.tracker.reset();
                ("calibrate", vec![Step::Finish(Detail::Calibration)])
            }
            Cmd::Calibrate(CalStep::Done) => {
                let cal = self.tracker.build().map_err(|e| ("refused", e))?;
                self.tracker.sweeping = false;
                let mut s = Vec::new();
                for n in 0..t.calib_sends {
                    if n > 0 {
                        s.push(Step::Pause(t.calib_gap));
                    }
                    s.push(Step::Send(Command::WriteCalibration(cal)));
                }
                s.push(Step::Finish(Detail::Note(
                    "calibration written; the radio does not acknowledge it",
                )));
                ("calibrate", s)
            }
        };
        Ok(Job {
            id,
            name,
            steps: steps.into(),
            retry,
            wait: None,
        })
    }
}

impl Job {
    /// The job if it has more to do. A finished job leaves no steps and no wait.
    pub(super) fn into_live(self) -> Option<Job> {
        (!self.steps.is_empty() || self.wait.is_some()).then_some(self)
    }
}
