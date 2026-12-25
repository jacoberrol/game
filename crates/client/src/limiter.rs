//! Keeps many sounds at the same time from being cut off at the highest value of the sound
//! device, which would crackle.

use kira::effect::{Effect, EffectBuilder};
use kira::info::Info;
use kira::{Decibels, Frame};

/// Up to here nothing changes. No single sound gets this high.
pub const START: f32 = 0.6;
/// The output stays below this, where 1 is the highest value of the sound device.
pub const HIGHEST: f32 = 0.95;
/// How long it takes to become louder again, in seconds. Much shorter would distort low tones,
/// and much longer would be heard as pumping.
const RECOVERY: f32 = 0.1;

/// Sets the volume and turns everything down for a moment while the sum is too high. It works
/// at once and does not delay the sound.
pub struct Limiter {
    volume: f32,
    /// The highest recent value, which slowly falls.
    peak: f32,
}

impl Limiter {
    pub fn new(volume: Decibels) -> Self {
        Self {
            volume: volume.as_amplitude(),
            peak: 0.0,
        }
    }
}

impl EffectBuilder for Limiter {
    type Handle = ();

    fn build(self) -> (Box<dyn Effect>, ()) {
        (Box::new(self), ())
    }
}

impl Effect for Limiter {
    fn process(&mut self, input: &mut [Frame], seconds: f64, _: &Info) {
        let keep = (-seconds as f32 / RECOVERY).exp();
        for frame in input {
            *frame *= self.volume;
            let now = frame.left.abs().max(frame.right.abs());
            self.peak = now.max(self.peak * keep);
            if self.peak > START {
                // The same for both sides, so that sounds stay where they are.
                *frame *= limit(self.peak) / self.peak;
            }
        }
    }
}

/// Bends smoothly from `START` towards `HIGHEST`.
fn limit(peak: f32) -> f32 {
    let room = HIGHEST - START;
    START + room * ((peak - START) / room).tanh()
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use kira::info::MockInfoBuilder;

    use super::*;

    const RATE: f32 = 48_000.0;

    /// Plays this at full volume, in pieces as the sound device does.
    fn play(input: &[Frame]) -> Vec<Frame> {
        let mut limiter = Limiter::new(Decibels(0.0));
        let info = MockInfoBuilder::new().build();
        let mut output = input.to_vec();
        for piece in output.chunks_mut(128) {
            limiter.process(piece, 1.0 / f64::from(RATE), &info);
        }
        output
    }

    /// A low tone, which is louder on the left.
    fn tone(gain: f32, seconds: f32) -> Vec<Frame> {
        (0..(seconds * RATE) as usize)
            .map(|index| gain * (TAU * 200.0 * index as f32 / RATE).sin())
            .map(|sample| Frame::new(sample, 0.5 * sample))
            .collect()
    }

    #[test]
    fn what_is_not_too_loud_stays_exactly_the_same() {
        let input = tone(START, 0.2);
        assert_eq!(play(&input), input);
    }

    #[test]
    fn what_is_too_loud_keeps_its_shape() {
        for gain in [0.8, 1.5, 5.0] {
            let input = tone(gain, 0.5);
            let output = play(&input);
            assert!(output.iter().all(|frame| frame.left.abs() < HIGHEST + 1e-5));
            // It is not turned down more than needed.
            let highest = output.iter().fold(0.0_f32, |high, f| high.max(f.left));
            assert!(highest > 0.7, "{gain}: {highest}");
            for frame in &output {
                assert!((frame.right - 0.5 * frame.left).abs() < 1e-6);
            }
            // After the first wave it is the same tone, only quieter.
            let pairs = || {
                input
                    .iter()
                    .zip(&output)
                    .skip(480)
                    .map(|(i, o)| (i.left, o.left))
            };
            let power: f32 = pairs().map(|(i, _)| i * i).sum();
            let scale = pairs().map(|(i, o)| i * o).sum::<f32>() / power;
            let rest: f32 = pairs().map(|(i, o)| (o - scale * i).powi(2)).sum();
            let distortion = (rest / (scale * scale * power)).sqrt();
            assert!(distortion < 0.02, "{gain}: {distortion}");
        }
    }

    #[test]
    fn it_recovers_smoothly_and_soon() {
        let loud = tone(2.0, 0.1);
        let quiet = vec![Frame::from_mono(0.1); RATE as usize / 4];
        let output = play(&[loud.clone(), quiet].concat());
        let gains: Vec<_> = (output[loud.len()..].iter())
            .map(|f| f.left / 0.1)
            .collect();
        assert!(gains[0] < 0.6, "{}", gains[0]);
        for pair in gains.windows(2) {
            assert!((0.0..0.001).contains(&(pair[1] - pair[0])), "{pair:?}");
        }
        assert_eq!(gains[gains.len() - 1], 1.0);
    }
}
