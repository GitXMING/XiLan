#[derive(Clone, Copy)]
pub struct Spring {
    pub value: f32,
    pub target: f32,
    velocity: f32,
}

impl Spring {
    pub fn new(value: f32) -> Self {
        Self {
            value,
            target: value,
            velocity: 0.0,
        }
    }

    pub fn animating(&self) -> bool {
        self.value != self.target || self.velocity != 0.0
    }

    pub fn step(&mut self, elapsed: f32) {
        if !self.animating() {
            return;
        }
        const STIFFNESS: f32 = 300.0;
        const DECAY: f32 = 14.0; // damping / 2
        let frequency = (STIFFNESS - DECAY * DECAY).sqrt();
        let displacement = self.value - self.target;
        let phase = (self.velocity + DECAY * displacement) / frequency;
        let (sin, cos) = (frequency * elapsed).sin_cos();
        let decay = (-DECAY * elapsed).exp();
        let remaining = decay * (displacement * cos + phase * sin);
        self.velocity = decay * frequency * (phase * cos - displacement * sin) - DECAY * remaining;
        self.value = self.target + remaining;
        if remaining.abs() < 0.15 && self.velocity.abs() < 0.5 {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_converges_at_different_refresh_rates() {
        let settle = |hz| {
            let mut spring = Spring::new(35.0);
            spring.target = 192.0;
            for frame in 1..=hz * 2 {
                spring.step(1.0 / hz as f32);
                if !spring.animating() {
                    assert_eq!(spring.value, 192.0);
                    return frame as f32 / hz as f32;
                }
            }
            panic!("spring did not settle");
        };
        let sixty = settle(60);
        assert!((settle(120) - sixty).abs() < 0.03);
        assert!((settle(144) - sixty).abs() < 0.03);
    }
}
