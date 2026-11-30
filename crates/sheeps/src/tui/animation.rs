//! TUI animation clock.
//!
//! The goal is discrete motion with predictable cost: no frame is
//! drawn without the drawing changing, lost focus pauses everything and states
//! critical (failure/unknown) states stay still. The durations are generous
//! on purpose — the TUI is not a game and must not compete with the embedded terminal.

use std::time::{Duration, Instant};

use super::state::BotStatus;

pub(crate) fn intro_position(seconds: f32, index: usize, left: f32, right: f32) -> f32 {
    let lane = index as f32 - 1.5;
    let target = (left + right) * 0.5 + lane * 10.0 - 4.0;
    let from = if index % 2 == 0 {
        left - 12.0
    } else {
        right + 2.0
    };
    let p = (seconds / 1.55).clamp(0.0, 1.0);
    let eased = p * p * (3.0 - 2.0 * p);
    from + (target - from) * eased
}

pub(crate) fn intro_pose(seconds: f32, index: usize) -> Pose {
    Pose {
        hop: u8::from(
            (seconds < 2.0 && (seconds * 7.0 + index as f32).sin() > 0.0)
                || (index == 1 && (2.15..2.65).contains(&seconds)),
        ),
        blink: index == 1 && (2.45..2.85).contains(&seconds),
        fx: if index == 1 {
            Fx::Sparkle((seconds * 4.0) as u8)
        } else {
            Fx::Working((seconds * 4.0 + index as f32) as u8)
        },
    }
}

#[cfg(test)]
mod intro_motion_tests {
    use super::*;
    #[test]
    fn intro_positions_and_poses_are_deterministic() {
        let a = intro_position(1.1, 2, 0.0, 80.0);
        assert_eq!(a, intro_position(1.1, 2, 0.0, 80.0));
        let pose = intro_pose(2.5, 1);
        assert_eq!(pose, intro_pose(2.5, 1));
        assert!(pose.hop == 1 && pose.blink);
        assert!(intro_position(0.0, 0, 0.0, 80.0) < 0.0);
    }

    #[test]
    fn intro_flock_of_four_is_symmetrically_centered() {
        for (left, right) in [(0.0_f32, 80.0_f32), (0.0, 120.0), (10.0, 90.0)] {
            let xs: Vec<f32> = (0..4)
                .map(|i| intro_position(2.0, i, left, right))
                .collect();
            let flock_left = xs[0];
            let flock_right = xs[3] + 8.0;
            let mid = (left + right) * 0.5;
            assert!(
                ((flock_left + flock_right) * 0.5 - mid).abs() < 1e-4,
                "flock [{flock_left}, {flock_right}] is not centered at {mid}"
            );
            for pair in xs.windows(2) {
                assert!(((pair[1] - pair[0]) - 10.0).abs() < 1e-4);
            }
        }
    }
}

const STEP_BURST: Duration = Duration::from_millis(110);
const STEP_WORKING: Duration = Duration::from_millis(240);
const STEP_PREPARING: Duration = Duration::from_millis(360);
const STEP_WAITING: Duration = Duration::from_millis(520);
const STEP_MASCOT: Duration = Duration::from_millis(640);
const STEP_BLINK: Duration = Duration::from_millis(120);
const BLINK_EVERY: Duration = Duration::from_secs(4);

const HOP_STEPS: u8 = 6;
const SPARKLE_STEPS: u8 = 8;

/// Effect drawn next to the face. The badge text remains the
/// authoritative indication of the state; this is only visual company.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fx {
    #[default]
    None,
    Working(u8),
    Alert(u8),
    Sparkle(u8),
}

/// Pose of one frame. `hop` rises at most one line, `blink` closes the eyes
/// and `fx` chooses the glyph next to the sheep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pose {
    pub hop: u8,
    pub blink: bool,
    pub fx: Fx,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Burst {
    Hop,
    Sparkle,
}

#[derive(Debug, Clone)]
pub struct Animation {
    enabled: bool,
    focused: bool,
    frame: u64,
    last_step: Instant,
    burst: Option<Burst>,
    burst_left: u8,
    blink_left: u8,
    next_blink: Instant,
    context: Option<BotStatus>,
}

impl Animation {
    pub fn new(enabled: bool, now: Instant) -> Self {
        Self {
            enabled,
            focused: true,
            frame: 0,
            last_step: now,
            burst: None,
            burst_left: 0,
            blink_left: 0,
            next_blink: now + BLINK_EVERY,
            context: None,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    fn active(&self) -> bool {
        self.enabled && self.focused
    }

    /// Changes the observed state. Entering `Done` triggers a short glow;
    /// no other state gains new continuous animation.
    pub fn set_context(&mut self, status: Option<BotStatus>, now: Instant) {
        if self.context == status {
            return;
        }
        self.context = status;
        self.blink_left = 0;
        self.next_blink = now + BLINK_EVERY;
        self.last_step = now;
        if matches!(status, Some(BotStatus::Failed) | Some(BotStatus::Unknown)) {
            self.burst = None;
            self.burst_left = 0;
        }
        if status == Some(BotStatus::Done) {
            self.start_burst(Burst::Sparkle, now);
        }
    }

    /// Explicit request for a small hop (selection, panel opening).
    pub fn request_hop(&mut self, now: Instant) {
        self.start_burst(Burst::Hop, now);
    }

    pub fn set_focused(&mut self, focused: bool, now: Instant) {
        if self.focused == focused {
            return;
        }
        self.focused = focused;
        if focused {
            self.last_step = now;
            self.next_blink = now + BLINK_EVERY;
        }
    }

    fn start_burst(&mut self, burst: Burst, now: Instant) {
        if !self.active() {
            return;
        }
        let total = match burst {
            Burst::Hop => HOP_STEPS,
            Burst::Sparkle => SPARKLE_STEPS,
        };
        self.burst = Some(burst);
        // The first frame already shows the effect, instead of spending a frame
        // identical to rest.
        self.burst_left = total.saturating_sub(1);
        self.frame = self.frame.wrapping_add(1);
        self.blink_left = 0;
        self.last_step = now;
    }

    fn interval(&self) -> Option<Duration> {
        if !self.active() {
            return None;
        }
        if self.burst.is_some() {
            return Some(STEP_BURST);
        }
        if self.blink_left > 0 {
            return Some(STEP_BLINK);
        }
        match self.context {
            Some(BotStatus::Working) => Some(STEP_WORKING),
            Some(BotStatus::Preparing) => Some(STEP_PREPARING),
            Some(BotStatus::Blocked) => Some(STEP_WAITING),
            None => Some(STEP_MASCOT),
            _ => None,
        }
    }

    fn can_blink(&self) -> bool {
        !matches!(
            self.context,
            Some(BotStatus::Failed) | Some(BotStatus::Unknown)
        )
    }

    /// Next instant when the drawing actually changes. `None` means that
    /// the loop may sleep for the normal timeout without animation cost.
    pub fn next_deadline(&self) -> Option<Instant> {
        if let Some(interval) = self.interval() {
            return Some(self.last_step + interval);
        }
        if self.active()
            && self.can_blink()
            && matches!(self.context, Some(BotStatus::Idle) | Some(BotStatus::Done))
        {
            return Some(self.next_blink);
        }
        None
    }

    /// Advances the clock. Returns `true` only when the visual content changes.
    pub fn advance(&mut self, now: Instant) -> bool {
        if !self.active() {
            return false;
        }
        let Some(interval) = self.interval() else {
            if self.can_blink() && now >= self.next_blink {
                self.frame = self.frame.wrapping_add(1);
                self.last_step = now;
                self.blink_left = 1;
                self.next_blink = now + BLINK_EVERY;
                return true;
            }
            return false;
        };
        if now.duration_since(self.last_step) < interval {
            return false;
        }
        self.frame = self.frame.wrapping_add(1);
        self.last_step = now;
        if self.burst.is_some() {
            self.burst_left = self.burst_left.saturating_sub(1);
            if self.burst_left == 0 {
                self.burst = None;
                self.next_blink = now + BLINK_EVERY;
            }
        } else if self.blink_left > 0 {
            self.blink_left -= 1;
        } else if self.can_blink() && now >= self.next_blink {
            self.blink_left = 1;
            self.next_blink = now + BLINK_EVERY;
        }
        true
    }

    /// Pose of the selected bot (or `None` for the empty-state mascot).
    pub fn pose(&self, status: Option<BotStatus>) -> Pose {
        if !self.active() {
            return Pose::default();
        }
        let mut pose = Pose {
            blink: self.blink_left > 0,
            ..Pose::default()
        };
        if let Some(burst) = self.burst {
            let total = match burst {
                Burst::Hop => HOP_STEPS,
                Burst::Sparkle => SPARKLE_STEPS,
            };
            let progress = total.saturating_sub(self.burst_left);
            match burst {
                Burst::Hop => {
                    pose.hop = u8::from(matches!(progress, 1 | 2 | 4));
                }
                Burst::Sparkle => {
                    pose.fx = Fx::Sparkle(progress % 4);
                }
            }
            return pose;
        }
        match status {
            Some(BotStatus::Working) => {
                let phase = (self.frame % 8) as u8;
                pose.hop = u8::from(matches!(phase, 2 | 3));
                pose.fx = Fx::Working((self.frame % 4) as u8);
            }
            Some(BotStatus::Preparing) => {
                let phase = (self.frame % 6) as u8;
                pose.hop = u8::from(phase == 2);
                pose.fx = Fx::Working(phase / 2);
            }
            // Waiting asks for attention, but without blinking or hiding the badge.
            Some(BotStatus::Blocked) => {
                pose.fx = Fx::Alert((self.frame % 2) as u8);
            }
            Some(BotStatus::Done) => {
                pose.fx = Fx::Sparkle(1);
            }
            None => {
                let phase = (self.frame % 4) as u8;
                pose.hop = u8::from(matches!(phase, 1 | 2));
                pose.fx = Fx::Sparkle((self.frame % 4) as u8);
            }
            Some(BotStatus::Idle | BotStatus::Failed | BotStatus::Unknown) => {}
        }
        pose
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, millis: u64) -> Instant {
        base + Duration::from_millis(millis)
    }

    #[test]
    fn disabled_does_not_schedule_or_advance() {
        let base = Instant::now();
        let mut animation = Animation::new(false, base);
        assert!(!animation.is_enabled());
        animation.set_context(Some(BotStatus::Working), base);
        animation.request_hop(base);
        assert!(animation.next_deadline().is_none());
        assert!(!animation.advance(at(base, 10_000)));
        assert_eq!(animation.pose(Some(BotStatus::Working)), Pose::default());
    }

    #[test]
    fn lost_focus_pauses_and_resume_reschedules() {
        let base = Instant::now();
        let mut animation = Animation::new(true, base);
        animation.set_context(Some(BotStatus::Working), base);
        assert!(animation.next_deadline().is_some());
        animation.set_focused(false, base);
        assert!(animation.next_deadline().is_none());
        assert!(!animation.advance(at(base, 1_000)));
        animation.set_focused(true, at(base, 1_000));
        assert_eq!(
            animation.next_deadline(),
            Some(at(base, 1_000) + STEP_WORKING)
        );
    }

    #[test]
    fn working_advances_at_rhythm_and_shows_motion() {
        let base = Instant::now();
        let mut animation = Animation::new(true, base);
        animation.set_context(Some(BotStatus::Working), base);
        assert!(!animation.advance(at(base, 100)));
        assert!(animation.advance(at(base, 240)));
        let pose = animation.pose(Some(BotStatus::Working));
        assert!(matches!(pose.fx, Fx::Working(_)));
    }

    #[test]
    fn done_triggers_limited_glow_then_stops() {
        let base = Instant::now();
        let mut animation = Animation::new(true, base);
        animation.set_context(Some(BotStatus::Done), base);
        let mut frames = 0;
        for step in 1..=SPARKLE_STEPS as u64 {
            if animation.advance(at(base, step * STEP_BURST.as_millis() as u64)) {
                frames += 1;
            }
        }
        assert!(frames >= SPARKLE_STEPS as usize - 1);
        assert!(animation.burst.is_none());
        // After the glow, only an occasional blink remains.
        let deadline = animation.next_deadline().expect("blink scheduled");
        assert!(deadline >= at(base, 3_000));
    }

    #[test]
    fn idle_blinks_once_per_cycle() {
        let base = Instant::now();
        let mut animation = Animation::new(true, base);
        animation.set_context(Some(BotStatus::Idle), base);
        assert_eq!(animation.next_deadline(), Some(base + BLINK_EVERY));
        assert!(animation.advance(base + BLINK_EVERY));
        assert!(animation.pose(Some(BotStatus::Idle)).blink);
        assert!(animation.advance(base + BLINK_EVERY + STEP_BLINK));
        assert!(!animation.pose(Some(BotStatus::Idle)).blink);
        assert_eq!(
            animation.next_deadline(),
            Some(base + BLINK_EVERY + BLINK_EVERY)
        );
    }

    #[test]
    fn failure_and_unknown_do_not_animate() {
        let base = Instant::now();
        for status in [BotStatus::Failed, BotStatus::Unknown] {
            let mut animation = Animation::new(true, base);
            animation.set_context(Some(status), base);
            assert!(animation.next_deadline().is_none());
            assert!(!animation.advance(at(base, 5_000)));
            assert_eq!(animation.pose(Some(status)), Pose::default());
        }
    }

    #[test]
    fn selection_hop_has_limited_frames() {
        let base = Instant::now();
        let mut animation = Animation::new(true, base);
        animation.request_hop(base);
        assert_eq!(animation.pose(None).hop, 1);
        let mut hops = 0;
        for step in 1..=HOP_STEPS as u64 {
            animation.advance(at(base, step * 110));
            hops += u32::from(animation.pose(None).hop);
        }
        assert!(hops > 0);
        assert!(animation.burst.is_none());
    }
}
