//! Pure time math for the canvas. Everything here is integer arithmetic over
//! elapsed milliseconds: no floats (so no NaN), no allocation, and the same
//! inputs always produce the same cell.

use crate::tui::animation::{Fx, Pose};
use crate::tui::state::BotStatus;

/// Duration of one message pulse travelling along its route.
pub const PULSE_MS: u64 = 900;

/// Length of one pose step for working sheep (matches the animation clock).
const STEP_MS: u64 = 240;

/// Pose of one sheep on the canvas. `seed` offsets the phase per sheep so the
/// flock never moves in lockstep. With motion disabled the pose is static.
pub fn pose_for(status: BotStatus, seed: u64, elapsed_ms: u64, motion: bool) -> Pose {
    if !motion {
        return Pose::default();
    }
    let frame = elapsed_ms.saturating_add(seed.wrapping_mul(37)) / STEP_MS;
    match status {
        BotStatus::Working => Pose {
            hop: u8::from(matches!(frame % 8, 2 | 3)),
            blink: false,
            fx: Fx::Working((frame % 4) as u8),
        },
        BotStatus::Preparing => Pose {
            hop: u8::from(frame % 6 == 2),
            blink: false,
            fx: Fx::Working(((frame % 6) / 2) as u8),
        },
        // Gates pulse a little; the text badge stays the authoritative signal.
        BotStatus::Blocked => Pose {
            hop: 0,
            blink: false,
            fx: Fx::Alert((frame % 2) as u8),
        },
        // Ready for review keeps a steady sparkle, never an animated loop.
        BotStatus::Done => Pose {
            hop: 0,
            blink: false,
            fx: Fx::Sparkle(1),
        },
        BotStatus::Idle | BotStatus::Failed | BotStatus::Unknown => Pose::default(),
    }
}

/// Whether this status has a moving pose (used to decide if the canvas must
/// keep a frame clock running).
pub fn is_moving(status: BotStatus) -> bool {
    matches!(
        status,
        BotStatus::Working | BotStatus::Preparing | BotStatus::Blocked
    )
}

/// Manhattan length of the route between two anchors: horizontal leg first,
/// then vertical leg.
pub fn route_len(from: (u16, u16), to: (u16, u16)) -> u32 {
    u32::from(from.0.abs_diff(to.0)) + u32::from(from.1.abs_diff(to.1))
}

/// Index along the route for a pulse that started `elapsed_ms` ago. Clamped
/// to `[0, length]`, so a late frame parks the particle on the receiver.
pub fn particle_index(elapsed_ms: u64, length: u32) -> u32 {
    let clamped = elapsed_ms.min(PULSE_MS);
    let index = clamped.saturating_mul(u64::from(length)) / PULSE_MS;
    u32::try_from(index).unwrap_or(length).min(length)
}

/// Cell at `index` on the route `from -> to` (horizontal leg, then vertical).
/// `index` past the end resolves to `to`; the result never leaves the box
/// spanned by the two anchors.
pub fn route_cell(from: (u16, u16), to: (u16, u16), index: u32) -> (u16, u16) {
    let horizontal = u32::from(from.0.abs_diff(to.0));
    let vertical_total = u32::from(from.1.abs_diff(to.1));
    if index <= horizontal {
        let step = u16::try_from(index).unwrap_or(u16::MAX);
        let x = if to.0 >= from.0 {
            from.0.saturating_add(step)
        } else {
            from.0.saturating_sub(step)
        };
        return (x, from.1);
    }
    let vertical = (index - horizontal).min(vertical_total);
    let step = u16::try_from(vertical).unwrap_or(u16::MAX);
    let y = if to.1 >= from.1 {
        from.1.saturating_add(step)
    } else {
        from.1.saturating_sub(step)
    };
    (to.0, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particle_stays_inside_the_route_for_any_elapsed_time() {
        let length = route_len((2, 3), (40, 11));
        for elapsed in [0, 1, PULSE_MS - 1, PULSE_MS, PULSE_MS + 1, u64::MAX] {
            let index = particle_index(elapsed, length);
            assert!(index <= length, "elapsed {elapsed} overflowed the route");
            let (x, y) = route_cell((2, 3), (40, 11), index);
            assert!((2..=40).contains(&x), "x {x} left the route box");
            assert!((3..=11).contains(&y), "y {y} left the route box");
        }
        assert_eq!(route_cell((2, 3), (40, 11), length), (40, 11));
        assert_eq!(route_cell((2, 3), (40, 11), 0), (2, 3));
    }

    #[test]
    fn route_walks_horizontal_then_vertical_both_ways() {
        assert_eq!(route_cell((10, 5), (13, 5), 2), (12, 5));
        assert_eq!(route_cell((10, 5), (13, 9), 5), (13, 7));
        assert_eq!(route_cell((10, 5), (7, 2), 1), (9, 5));
        assert_eq!(route_cell((10, 5), (7, 2), 6), (7, 2));
    }

    #[test]
    fn route_of_zero_length_is_a_single_cell() {
        assert_eq!(route_len((4, 4), (4, 4)), 0);
        assert_eq!(particle_index(500, 0), 0);
        assert_eq!(route_cell((4, 4), (4, 4), 0), (4, 4));
    }

    #[test]
    fn poses_are_deterministic_and_static_without_motion() {
        assert_eq!(
            pose_for(BotStatus::Working, 3, 1_000, true),
            pose_for(BotStatus::Working, 3, 1_000, true)
        );
        assert_eq!(
            pose_for(BotStatus::Working, 3, 1_000, false),
            Pose::default()
        );
        assert_eq!(pose_for(BotStatus::Failed, 0, 9_999, true), Pose::default());
        assert!(!is_moving(BotStatus::Failed));
        assert!(is_moving(BotStatus::Blocked));
    }
}
