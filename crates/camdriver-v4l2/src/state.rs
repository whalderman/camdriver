//! Pure sans-I/O on-demand lifecycle controller for the `V4L2` webcam daemon.

use std::time::{Duration, Instant};

/// Timing policy for opening and closing the camera in response to consumer demand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DemandPolicy {
    /// Minimum time at least one consumer must remain attached before opening the camera.
    pub activate_debounce: Duration,
    /// Grace period after the last consumer detaches before closing the camera.
    pub deactivate_grace: Duration,
}

impl Default for DemandPolicy {
    fn default() -> Self {
        Self {
            activate_debounce: Duration::from_millis(200),
            deactivate_grace: Duration::from_millis(3000),
        }
    }
}

/// Action emitted by [`DemandController::update`] for the daemon event loop to execute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemandAction {
    /// No camera lifecycle change is required.
    None,
    /// Open the USB camera and start streaming frames into `v4l2loopback`.
    OpenCamera,
    /// Stop streaming and release the USB camera handle.
    CloseCamera,
}

/// Current state of the on-demand lifecycle state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemandPhase {
    /// Camera is closed and no consumers are attached. `next_deadline()` is `None`.
    Sleeping,
    /// Consumer appeared; waiting for debounce deadline before opening the camera.
    PendingOpen(Instant),
    /// Camera is open and actively streaming frames. `next_deadline()` is `None`.
    Active,
    /// Last consumer detached; waiting for grace deadline before closing the camera.
    PendingClose(Instant),
    /// GUI has claimed USB access; daemon must keep the camera closed until released.
    YieldedToGui,
}

/// Sans-I/O state machine deciding when to open or close the physical USB camera.
#[derive(Debug, Clone, Copy)]
pub struct DemandController {
    policy: DemandPolicy,
    phase: DemandPhase,
    active_consumers: u32,
    gui_claimed: bool,
}

impl DemandController {
    /// Creates a new controller starting in [`DemandPhase::Sleeping`].
    #[must_use]
    pub const fn new(policy: DemandPolicy) -> Self {
        Self {
            policy,
            phase: DemandPhase::Sleeping,
            active_consumers: 0,
            gui_claimed: false,
        }
    }

    /// Returns the current lifecycle phase.
    #[must_use]
    pub const fn phase(&self) -> DemandPhase {
        self.phase
    }

    /// Returns the last observed number of active capture consumers.
    #[must_use]
    pub const fn active_consumers(&self) -> u32 {
        self.active_consumers
    }

    /// Returns whether the GUI currently holds the USB claim.
    #[must_use]
    pub const fn gui_claimed(&self) -> bool {
        self.gui_claimed
    }

    /// Returns the next timer deadline required by the state machine, or `None` when settled.
    ///
    /// When `None`, the daemon event loop can sleep in `poll()` with timeout `-1` (`0.0%` CPU).
    #[must_use]
    pub const fn next_deadline(&self) -> Option<Instant> {
        match self.phase {
            DemandPhase::PendingOpen(deadline) | DemandPhase::PendingClose(deadline) => {
                Some(deadline)
            }
            DemandPhase::Sleeping | DemandPhase::Active | DemandPhase::YieldedToGui => None,
        }
    }

    /// Advances the state machine using the latest consumer count, GUI claim state, and clock.
    ///
    /// When `gui_claimed` transitions from `true` back to `false` while consumers are still
    /// present, the controller enters [`DemandPhase::PendingOpen`] (rather than opening
    /// immediately) to avoid USB flapping during rapid GUI reopen/teardown cycles.
    pub fn update(&mut self, consumers: u32, gui_claimed: bool, now: Instant) -> DemandAction {
        self.active_consumers = consumers;
        self.gui_claimed = gui_claimed;

        if gui_claimed {
            let should_close = matches!(
                self.phase,
                DemandPhase::Active | DemandPhase::PendingClose(_)
            );
            self.phase = DemandPhase::YieldedToGui;
            return if should_close {
                DemandAction::CloseCamera
            } else {
                DemandAction::None
            };
        }

        match self.phase {
            DemandPhase::YieldedToGui | DemandPhase::Sleeping => {
                if consumers >= 1 {
                    self.enter_open_or_pending(now)
                } else {
                    self.phase = DemandPhase::Sleeping;
                    DemandAction::None
                }
            }
            DemandPhase::PendingOpen(deadline) => {
                if consumers == 0 {
                    self.phase = DemandPhase::Sleeping;
                    DemandAction::None
                } else if now >= deadline {
                    self.phase = DemandPhase::Active;
                    DemandAction::OpenCamera
                } else {
                    DemandAction::None
                }
            }
            DemandPhase::Active => {
                if consumers == 0 {
                    self.enter_close_or_pending(now)
                } else {
                    DemandAction::None
                }
            }
            DemandPhase::PendingClose(deadline) => {
                if consumers >= 1 {
                    self.phase = DemandPhase::Active;
                    DemandAction::None
                } else if now >= deadline {
                    self.phase = DemandPhase::Sleeping;
                    DemandAction::CloseCamera
                } else {
                    DemandAction::None
                }
            }
        }
    }

    fn enter_open_or_pending(&mut self, now: Instant) -> DemandAction {
        if self.policy.activate_debounce.is_zero() {
            self.phase = DemandPhase::Active;
            DemandAction::OpenCamera
        } else {
            let deadline = now.checked_add(self.policy.activate_debounce).unwrap_or(now);
            self.phase = DemandPhase::PendingOpen(deadline);
            DemandAction::None
        }
    }

    fn enter_close_or_pending(&mut self, now: Instant) -> DemandAction {
        if self.policy.deactivate_grace.is_zero() {
            self.phase = DemandPhase::Sleeping;
            DemandAction::CloseCamera
        } else {
            let deadline = now.checked_add(self.policy.deactivate_grace).unwrap_or(now);
            self.phase = DemandPhase::PendingClose(deadline);
            DemandAction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_and_initial_state() {
        let policy = DemandPolicy::default();
        assert_eq!(policy.activate_debounce, Duration::from_millis(200));
        assert_eq!(policy.deactivate_grace, Duration::from_millis(3000));

        let ctrl = DemandController::new(policy);
        assert_eq!(ctrl.phase(), DemandPhase::Sleeping);
        assert_eq!(ctrl.active_consumers(), 0);
        assert!(!ctrl.gui_claimed());
        assert_eq!(ctrl.next_deadline(), None);
    }

    #[test]
    fn opens_after_debounce_and_preserves_deadline() {
        let t0 = Instant::now();
        let mut ctrl = DemandController::new(DemandPolicy::default());

        assert_eq!(ctrl.update(1, false, t0), DemandAction::None);
        let expected_deadline = t0 + Duration::from_millis(200);
        assert_eq!(ctrl.phase(), DemandPhase::PendingOpen(expected_deadline));
        assert_eq!(ctrl.next_deadline(), Some(expected_deadline));
        assert_eq!(ctrl.active_consumers(), 1);

        // Additional poll before deadline does not push deadline forward.
        let t1 = t0 + Duration::from_millis(120);
        assert_eq!(ctrl.update(2, false, t1), DemandAction::None);
        assert_eq!(ctrl.phase(), DemandPhase::PendingOpen(expected_deadline));
        assert_eq!(ctrl.active_consumers(), 2);

        // Exactly at deadline opens camera and settles with no timer.
        assert_eq!(
            ctrl.update(2, false, expected_deadline),
            DemandAction::OpenCamera
        );
        assert_eq!(ctrl.phase(), DemandPhase::Active);
        assert_eq!(ctrl.next_deadline(), None);
    }

    #[test]
    fn cancels_pending_open_if_consumer_leaves_early() {
        let t0 = Instant::now();
        let mut ctrl = DemandController::new(DemandPolicy::default());

        assert_eq!(ctrl.update(1, false, t0), DemandAction::None);
        assert_eq!(
            ctrl.update(0, false, t0 + Duration::from_millis(50)),
            DemandAction::None
        );
        assert_eq!(ctrl.phase(), DemandPhase::Sleeping);
        assert_eq!(ctrl.next_deadline(), None);
    }

    #[test]
    fn closes_after_grace_and_cancels_on_reattach() {
        let t0 = Instant::now();
        let mut ctrl = DemandController::new(DemandPolicy::default());

        ctrl.update(1, false, t0);
        let t_open = t0 + Duration::from_millis(200);
        assert_eq!(ctrl.update(1, false, t_open), DemandAction::OpenCamera);

        // Consumer drops -> enters PendingClose.
        let t_drop = t_open + Duration::from_secs(5);
        assert_eq!(ctrl.update(0, false, t_drop), DemandAction::None);
        let close_deadline = t_drop + Duration::from_millis(3000);
        assert_eq!(ctrl.phase(), DemandPhase::PendingClose(close_deadline));
        assert_eq!(ctrl.next_deadline(), Some(close_deadline));

        // Consumer reattaches before grace expires -> cancels close.
        assert_eq!(
            ctrl.update(1, false, t_drop + Duration::from_millis(1000)),
            DemandAction::None
        );
        assert_eq!(ctrl.phase(), DemandPhase::Active);
        assert_eq!(ctrl.next_deadline(), None);

        // Consumer drops again and stays gone past deadline -> closes camera.
        let t_drop2 = t_drop + Duration::from_secs(2);
        assert_eq!(ctrl.update(0, false, t_drop2), DemandAction::None);
        let close_deadline2 = t_drop2 + Duration::from_millis(3000);
        assert_eq!(
            ctrl.update(0, false, close_deadline2),
            DemandAction::CloseCamera
        );
        assert_eq!(ctrl.phase(), DemandPhase::Sleeping);
        assert_eq!(ctrl.next_deadline(), None);
    }

    #[test]
    fn gui_claim_yields_immediately_from_every_phase() {
        let t0 = Instant::now();

        // From Sleeping -> YieldedToGui without CloseCamera.
        let mut ctrl = DemandController::new(DemandPolicy::default());
        assert_eq!(ctrl.update(0, true, t0), DemandAction::None);
        assert_eq!(ctrl.phase(), DemandPhase::YieldedToGui);
        assert!(ctrl.gui_claimed());
        assert_eq!(ctrl.next_deadline(), None);

        // From PendingOpen -> YieldedToGui without CloseCamera.
        let mut ctrl = DemandController::new(DemandPolicy::default());
        ctrl.update(1, false, t0);
        assert_eq!(
            ctrl.update(1, true, t0 + Duration::from_millis(50)),
            DemandAction::None
        );
        assert_eq!(ctrl.phase(), DemandPhase::YieldedToGui);
        assert_eq!(ctrl.next_deadline(), None);

        // From Active -> immediate CloseCamera.
        let mut ctrl = DemandController::new(DemandPolicy::default());
        ctrl.update(1, false, t0);
        ctrl.update(1, false, t0 + Duration::from_millis(200));
        assert_eq!(
            ctrl.update(1, true, t0 + Duration::from_millis(300)),
            DemandAction::CloseCamera
        );
        assert_eq!(ctrl.phase(), DemandPhase::YieldedToGui);
        assert_eq!(ctrl.next_deadline(), None);

        // From PendingClose -> immediate CloseCamera.
        let mut ctrl = DemandController::new(DemandPolicy::default());
        ctrl.update(1, false, t0);
        ctrl.update(1, false, t0 + Duration::from_millis(200));
        ctrl.update(0, false, t0 + Duration::from_millis(300));
        assert_eq!(
            ctrl.update(0, true, t0 + Duration::from_millis(400)),
            DemandAction::CloseCamera
        );
        assert_eq!(ctrl.phase(), DemandPhase::YieldedToGui);
        assert_eq!(ctrl.next_deadline(), None);
    }

    #[test]
    fn gui_release_returns_to_sleeping_or_pending_open() {
        let t0 = Instant::now();
        let mut ctrl = DemandController::new(DemandPolicy::default());

        // Release with no consumers -> Sleeping.
        ctrl.update(0, true, t0);
        assert_eq!(
            ctrl.update(0, false, t0 + Duration::from_secs(1)),
            DemandAction::None
        );
        assert_eq!(ctrl.phase(), DemandPhase::Sleeping);
        assert!(!ctrl.gui_claimed());
        assert_eq!(ctrl.next_deadline(), None);

        // Release with consumers still attached -> PendingOpen (prevents flapping).
        ctrl.update(1, true, t0 + Duration::from_secs(2));
        let t_release = t0 + Duration::from_secs(3);
        assert_eq!(ctrl.update(1, false, t_release), DemandAction::None);
        let expected_deadline = t_release + Duration::from_millis(200);
        assert_eq!(ctrl.phase(), DemandPhase::PendingOpen(expected_deadline));
        assert_eq!(ctrl.next_deadline(), Some(expected_deadline));
        assert_eq!(
            ctrl.update(1, false, expected_deadline),
            DemandAction::OpenCamera
        );
        assert_eq!(ctrl.phase(), DemandPhase::Active);
    }

    #[test]
    fn zero_debounce_and_grace_transition_immediately() {
        let t0 = Instant::now();
        let mut ctrl = DemandController::new(DemandPolicy {
            activate_debounce: Duration::ZERO,
            deactivate_grace: Duration::ZERO,
        });
        assert_eq!(ctrl.update(1, false, t0), DemandAction::OpenCamera);
        assert_eq!(ctrl.phase(), DemandPhase::Active);
        assert_eq!(ctrl.update(0, false, t0), DemandAction::CloseCamera);
        assert_eq!(ctrl.phase(), DemandPhase::Sleeping);
    }
}
