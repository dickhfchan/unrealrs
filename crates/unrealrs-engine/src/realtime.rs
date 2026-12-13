//! Running a world in real time with a fixed step.
//!
//! The world only ever advances by whole steps of one fixed length, so a run
//! is as deterministic as a scripted one: wall-clock time decides only how
//! many steps run and when. Time left over carries to the next call, and at
//! most `max_steps` run per call: when the simulation cannot keep up (a slow
//! machine, a debugger pause) the time it cannot catch up on is dropped
//! instead of piling up into ever longer catch-up bursts (the "spiral of
//! death").

use std::time::{Duration, Instant};

use crate::world::World;

/// A fixed-step accumulator driven by elapsed wall-clock time.
///
/// ```
/// use unrealrs_engine::{FixedStepClock, World};
/// let mut world = World::new();
/// let mut clock = FixedStepClock::new(1.0 / 60.0, 5);
/// // 50 ms of wall-clock time: three steps of 1/60 s, with 0 ms left over.
/// assert_eq!(clock.advance(&mut world, 0.05), 3);
/// assert_eq!(world.frame(), 3);
/// ```
#[derive(Clone, Debug)]
pub struct FixedStepClock {
    step: f64,
    max_steps: u32,
    accumulator: f64,
    last: Option<Instant>,
    /// Seconds of wall-clock time dropped because more than `max_steps` were due.
    pub dropped: f64,
}

impl FixedStepClock {
    /// A clock stepping `step` seconds (positive) at a time, running at most
    /// `max_steps` (at least 1) per call.
    pub fn new(step: f64, max_steps: u32) -> Self {
        assert!(step > 0.0 && step.is_finite(), "step must be positive");
        Self {
            step,
            max_steps: max_steps.max(1),
            accumulator: 0.0,
            last: None,
            dropped: 0.0,
        }
    }

    /// The fixed step, seconds.
    pub fn step(&self) -> f64 {
        self.step
    }

    /// How far the time carried over is into the next step, 0..1, for
    /// interpolating what is shown between two steps.
    pub fn alpha(&self) -> f64 {
        (self.accumulator / self.step).clamp(0.0, 1.0)
    }

    /// Adds `elapsed` seconds and returns how many steps are now due, at most
    /// `max_steps`; the remainder carries over, and anything beyond
    /// `max_steps` is dropped.
    pub fn accumulate(&mut self, elapsed: f64) -> u32 {
        if elapsed.is_finite() && elapsed > 0.0 {
            self.accumulator += elapsed;
        }
        // A whisker of tolerance so 1/60 s of wall time is exactly one step.
        let due = ((self.accumulator + 1e-9) / self.step).floor();
        let steps = due.min(f64::from(self.max_steps)) as u32;
        self.accumulator = (self.accumulator - f64::from(steps) * self.step).max(0.0);
        if due > f64::from(self.max_steps) {
            self.dropped += self.accumulator;
            self.accumulator = 0.0;
        }
        steps
    }

    /// Adds `elapsed` seconds and ticks the world the steps now due. Returns
    /// how many ran.
    pub fn advance(&mut self, world: &mut World, elapsed: f64) -> u32 {
        self.advance_with(elapsed, |dt| world.tick(dt))
    }

    /// Like `advance`, but calls `step(dt)` for each step due, so an embedder
    /// can feed input or record frames between steps.
    pub fn advance_with(&mut self, elapsed: f64, mut step: impl FnMut(f64)) -> u32 {
        let steps = self.accumulate(elapsed);
        for _ in 0..steps {
            step(self.step);
        }
        steps
    }

    /// Measures the wall-clock time since the last call (none on the first)
    /// and returns the steps due for it, as `accumulate`.
    pub fn accumulate_now(&mut self) -> u32 {
        let now = Instant::now();
        let elapsed = self
            .last
            .map_or(Duration::ZERO, |last| now.duration_since(last));
        self.last = Some(now);
        self.accumulate(elapsed.as_secs_f64())
    }

    /// Ticks the world for the wall-clock time since the last call.
    pub fn advance_now(&mut self, world: &mut World) -> u32 {
        let steps = self.accumulate_now();
        for _ in 0..steps {
            world.tick(self.step);
        }
        steps
    }

    /// How long until the next step is due, for sleeping between calls.
    pub fn until_next_step(&self) -> Duration {
        Duration::from_secs_f64((self.step - self.accumulator).max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carries_the_remainder_over() {
        let mut c = FixedStepClock::new(0.01, 10);
        assert_eq!(c.accumulate(0.025), 2);
        assert_eq!(c.accumulate(0.004), 0);
        assert_eq!(c.accumulate(0.001), 1);
        assert!(c.alpha() < 1e-6);
    }

    #[test]
    fn caps_the_steps_and_drops_the_backlog() {
        let mut c = FixedStepClock::new(0.01, 4);
        assert_eq!(c.accumulate(1.0), 4);
        assert!((c.dropped - 0.96).abs() < 1e-9);
        assert_eq!(c.accumulate(0.0), 0);
    }

    #[test]
    fn same_steps_however_the_time_is_sliced() {
        let mut a = FixedStepClock::new(1.0 / 60.0, 100);
        let mut b = FixedStepClock::new(1.0 / 60.0, 100);
        let n: u32 = (0..100).map(|_| a.accumulate(0.007)).sum();
        let m = b.accumulate(0.7);
        assert_eq!(n, m);
    }

    #[test]
    fn ignores_bad_elapsed_times() {
        let mut c = FixedStepClock::new(0.01, 4);
        assert_eq!(c.accumulate(f64::NAN), 0);
        assert_eq!(c.accumulate(-1.0), 0);
    }
}
