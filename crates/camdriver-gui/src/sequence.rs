#![allow(dead_code)]
//! Deterministic sans-I/O runner for Focus Stack and Intervalometer capture sequences.

use std::time::{Duration, Instant};

use ptp_core::LensDriveDirection;

/// Destination for sequence shutter captures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureTarget {
    PcRam,
    Card,
}

/// Automated multi-shot capture sequence kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SequenceKind {
    FocusStack {
        shots: u16,
        step: u16,
        direction: LensDriveDirection,
    },
    Intervalometer {
        shots: u16,
        interval: Duration,
    },
}

/// Full specification passed to [`SequenceRunner::start`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceSpec {
    pub kind: SequenceKind,
    pub target: CaptureTarget,
}

/// Read-only status snapshot suitable for progress bars and HUD labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequenceProgress {
    pub completed: u16,
    pub total: u16,
    pub active: bool,
    pub label: String,
}

/// Next step emitted by [`SequenceRunner::next_action`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SequenceAction {
    DriveLens {
        direction: LensDriveDirection,
        step: u16,
    },
    Capture {
        target: CaptureTarget,
    },
    Wait,
    Completed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Capture,
    DriveLens,
    Wait { until: Instant },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ActiveState {
    spec: SequenceSpec,
    completed: u16,
    total: u16,
    phase: Phase,
}

/// Pure, sans-I/O state machine stepping Focus Stack and Intervalometer sequences
/// against caller-supplied [`Instant`] timestamps.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SequenceRunner {
    active: Option<ActiveState>,
}

impl SequenceRunner {
    /// Creates an idle runner.
    #[must_use]
    pub const fn new() -> Self {
        Self { active: None }
    }

    /// Starts a new sequence at `now`, replacing any previously active run.
    /// Zero-shot specs immediately remain idle/completed.
    pub fn start(&mut self, spec: SequenceSpec, _now: Instant) {
        let total = match spec.kind {
            SequenceKind::FocusStack { shots, .. } | SequenceKind::Intervalometer { shots, .. } => {
                shots
            }
        };
        if total == 0 {
            self.active = None;
            return;
        }
        self.active = Some(ActiveState {
            spec,
            completed: 0,
            total,
            phase: Phase::Capture,
        });
    }

    /// Returns the next action due at `now` without mutating completion counts.
    #[must_use]
    pub fn next_action(&self, now: Instant) -> SequenceAction {
        let Some(state) = self.active else {
            return SequenceAction::Completed;
        };
        match state.phase {
            Phase::Capture => SequenceAction::Capture {
                target: state.spec.target,
            },
            Phase::DriveLens => match state.spec.kind {
                SequenceKind::FocusStack {
                    step, direction, ..
                } => SequenceAction::DriveLens { direction, step },
                SequenceKind::Intervalometer { .. } => SequenceAction::Capture {
                    target: state.spec.target,
                },
            },
            Phase::Wait { until } => {
                if now >= until {
                    SequenceAction::Capture {
                        target: state.spec.target,
                    }
                } else {
                    SequenceAction::Wait
                }
            }
        }
    }

    /// Advances the state machine after the current action finishes at `now`.
    pub fn on_step_done(&mut self, now: Instant) {
        let Some(phase) = self.active.map(|state| state.phase) else {
            return;
        };
        match phase {
            Phase::Capture => {
                Self::finish_capture(&mut self.active, now);
            }
            Phase::DriveLens => {
                if let Some(state) = self.active.as_mut() {
                    state.phase = Phase::Capture;
                }
            }
            Phase::Wait { until } => {
                if now >= until {
                    Self::finish_capture(&mut self.active, now);
                }
            }
        }
    }

    fn finish_capture(slot: &mut Option<ActiveState>, now: Instant) {
        let Some(state) = slot.as_mut() else {
            return;
        };
        state.completed = state.completed.saturating_add(1);
        if state.completed >= state.total {
            *slot = None;
            return;
        }
        state.phase = match state.spec.kind {
            SequenceKind::FocusStack { .. } => Phase::DriveLens,
            SequenceKind::Intervalometer { interval, .. } => {
                if interval.is_zero() {
                    Phase::Capture
                } else {
                    Phase::Wait {
                        until: now.checked_add(interval).unwrap_or(now),
                    }
                }
            }
        };
    }

    /// Cancels any active sequence immediately.
    pub fn cancel(&mut self) {
        self.active = None;
    }

    /// Returns `true` while a sequence is active.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Returns the next timer deadline when waiting inside an intervalometer sequence.
    #[must_use]
    pub const fn next_due(&self) -> Option<Instant> {
        match self.active {
            Some(ActiveState {
                phase: Phase::Wait { until },
                ..
            }) => Some(until),
            _ => None,
        }
    }

    /// Returns a progress snapshot suitable for GUI status displays.
    #[must_use]
    pub fn progress(&self) -> SequenceProgress {
        let Some(state) = self.active else {
            return SequenceProgress {
                completed: 0,
                total: 0,
                active: false,
                label: "Idle".to_owned(),
            };
        };
        let label = match state.spec.kind {
            SequenceKind::FocusStack { .. } => {
                format!("Focus Stack {}/{}", state.completed, state.total)
            }
            SequenceKind::Intervalometer { .. } => {
                format!("Interval {}/{}", state.completed, state.total)
            }
        };
        SequenceProgress {
            completed: state.completed,
            total: state.total,
            active: true,
            label,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_stack_alternates_capture_and_drive_without_trailing_drive() {
        let t0 = Instant::now();
        let mut runner = SequenceRunner::new();
        assert_eq!(runner.next_action(t0), SequenceAction::Completed);

        runner.start(
            SequenceSpec {
                kind: SequenceKind::FocusStack {
                    shots: 3,
                    step: 40,
                    direction: LensDriveDirection::Farther,
                },
                target: CaptureTarget::PcRam,
            },
            t0,
        );
        assert!(runner.is_active());
        assert_eq!(runner.progress().label, "Focus Stack 0/3");

        assert_eq!(
            runner.next_action(t0),
            SequenceAction::Capture {
                target: CaptureTarget::PcRam
            }
        );
        runner.on_step_done(t0);
        assert_eq!(runner.progress().completed, 1);

        assert_eq!(
            runner.next_action(t0),
            SequenceAction::DriveLens {
                direction: LensDriveDirection::Farther,
                step: 40
            }
        );
        runner.on_step_done(t0);

        assert_eq!(
            runner.next_action(t0),
            SequenceAction::Capture {
                target: CaptureTarget::PcRam
            }
        );
        runner.on_step_done(t0);
        assert_eq!(runner.progress().completed, 2);

        assert_eq!(
            runner.next_action(t0),
            SequenceAction::DriveLens {
                direction: LensDriveDirection::Farther,
                step: 40
            }
        );
        runner.on_step_done(t0);

        assert_eq!(
            runner.next_action(t0),
            SequenceAction::Capture {
                target: CaptureTarget::PcRam
            }
        );
        runner.on_step_done(t0);

        assert!(!runner.is_active());
        assert_eq!(runner.next_action(t0), SequenceAction::Completed);
        assert_eq!(runner.progress().label, "Idle");
    }

    #[test]
    fn intervalometer_waits_for_explicit_deadline_and_handles_cancel() {
        let t0 = Instant::now();
        let interval = Duration::from_secs(5);
        let mut runner = SequenceRunner::new();

        runner.start(
            SequenceSpec {
                kind: SequenceKind::Intervalometer { shots: 3, interval },
                target: CaptureTarget::Card,
            },
            t0,
        );
        assert_eq!(runner.progress().label, "Interval 0/3");
        assert_eq!(
            runner.next_action(t0),
            SequenceAction::Capture {
                target: CaptureTarget::Card
            }
        );

        runner.on_step_done(t0);
        assert_eq!(runner.next_due(), Some(t0 + interval));
        assert_eq!(runner.next_action(t0 + Duration::from_secs(4)), SequenceAction::Wait);

        // Premature on_step_done while waiting keeps waiting.
        runner.on_step_done(t0 + Duration::from_secs(4));
        assert_eq!(runner.next_action(t0 + Duration::from_secs(4)), SequenceAction::Wait);

        // At deadline, Capture becomes due.
        let t1 = t0 + interval;
        assert_eq!(
            runner.next_action(t1),
            SequenceAction::Capture {
                target: CaptureTarget::Card
            }
        );
        runner.on_step_done(t1);
        assert_eq!(runner.progress().completed, 2);

        // Cancel stops immediately.
        runner.cancel();
        assert!(!runner.is_active());
        assert_eq!(runner.next_due(), None);
        assert_eq!(runner.next_action(t1), SequenceAction::Completed);
    }

    #[test]
    fn zero_shot_spec_completes_immediately() {
        let now = Instant::now();
        let mut runner = SequenceRunner::new();
        runner.start(
            SequenceSpec {
                kind: SequenceKind::FocusStack {
                    shots: 0,
                    step: 10,
                    direction: LensDriveDirection::Closer,
                },
                target: CaptureTarget::PcRam,
            },
            now,
        );
        assert!(!runner.is_active());
        assert_eq!(runner.next_action(now), SequenceAction::Completed);
    }
}
