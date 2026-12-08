use std::time::{Duration, Instant};

/// The engine's single time source, in monotonic seconds from its epoch.
pub struct FrameClock {
    epoch: Instant,
    now: f64,
    script: Option<Vec<f64>>,
    cursor: usize,
}

impl Default for FrameClock {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            now: 0.0,
            script: None,
            cursor: 0,
        }
    }
}

impl FrameClock {
    /// A clock that hands out `times` in order, so a test controls every frame.
    pub fn scripted(times: Vec<f64>) -> Self {
        Self {
            epoch: Instant::now(),
            now: times.first().copied().unwrap_or(0.0),
            script: Some(times),
            cursor: 0,
        }
    }

    /// Advance to this frame's timestamp. Called exactly once per frame.
    pub fn tick(&mut self) -> f64 {
        if let Some(times) = &self.script {
            self.now = times.get(self.cursor).copied().unwrap_or(self.now);
            self.cursor += 1;
        } else {
            self.now = self.epoch.elapsed().as_secs_f64();
        }
        self.now
    }

    /// This frame's timestamp, without advancing.
    pub fn now(&self) -> f64 {
        self.now
    }

    /// Current input time, without advancing the frame's timestamp.
    pub fn live(&self) -> f64 {
        if self.script.is_some() {
            self.now
        } else {
            self.epoch.elapsed().as_secs_f64()
        }
    }

    /// Push the timestamp forward by `dt` seconds for explicit-step frames.
    pub fn advance_by(&mut self, dt: f64) {
        self.now += dt;
        let wall = Instant::now();
        self.epoch = wall
            .checked_sub(Duration::from_secs_f64(self.now.max(0.0)))
            .unwrap_or(wall);
    }
}
