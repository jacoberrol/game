//! Makes the sound effects in code from filtered noise and small grains, like things made of wood
//! and paper. Nothing has a clear pitch, because repeated notes sound like a marimba.

use std::error::Error;
use std::f32::consts::{FRAC_1_SQRT_2, PI, TAU};
use std::path::Path;

use crate::random::Random;

/// Samples per second.
pub const RATE: u32 = 48_000;
const RATE_F: f32 = RATE as f32;
/// The highest value of a finished sound. The rest is room for sounds at the same time.
const PEAK: f32 = 0.7;
/// The loudness of a sound at 0 dB, as the average level of its loudest tenth of a second.
const LOUDNESS: f32 = 0.075;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Material {
    Earth,
    Stone,
    Wood,
    Metal,
    Glass,
    Cloth,
    Leaves,
}

impl Material {
    pub const ALL: [Self; 7] = [
        Self::Earth,
        Self::Stone,
        Self::Wood,
        Self::Metal,
        Self::Glass,
        Self::Cloth,
        Self::Leaves,
    ];

    /// Whether it rings when touched. Such a thing must keep its brightness from one sound to the
    /// next, because the ear hears a tune in every change.
    fn rings(self) -> bool {
        matches!(self, Self::Metal | Self::Glass)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    Hit(Material),
    Break(Material),
    Place(Material),
    Step(Material),
    PickUp,
    Jump,
    Land,
    Choose,
}

impl Sound {
    fn all() -> Vec<Self> {
        let of_blocks = [Self::Hit, Self::Break, Self::Place, Self::Step];
        let mut all: Vec<Self> = of_blocks
            .iter()
            .flat_map(|sound| Material::ALL.map(sound))
            .collect();
        all.extend([Self::PickUp, Self::Jump, Self::Land, Self::Choose]);
        all
    }

    fn file_name(self) -> String {
        match self {
            Self::Hit(material) => format!("hit-{material:?}"),
            Self::Break(material) => format!("break-{material:?}"),
            Self::Place(material) => format!("place-{material:?}"),
            Self::Step(material) => format!("step-{material:?}"),
            Self::PickUp => "pick-up".into(),
            other => format!("{other:?}"),
        }
        .to_lowercase()
    }

    /// How loud it is compared with a breaking block, in decibels.
    fn level(self) -> f32 {
        match self {
            Self::Break(_) => 0.0,
            Self::Place(_) => -1.0,
            Self::Hit(_) | Self::Land => -3.0,
            Self::PickUp => -4.0,
            Self::Step(_) => -6.0,
            Self::Jump | Self::Choose => -8.0,
        }
    }

    fn material(self) -> Option<Material> {
        match self {
            Self::Hit(material)
            | Self::Break(material)
            | Self::Place(material)
            | Self::Step(material) => Some(material),
            Self::PickUp | Self::Jump | Self::Land | Self::Choose => None,
        }
    }

    /// Makes the sound. It differs a little each time. `second` is another version to choose from:
    /// stone that is still lower when dug, and metal that rings for longer.
    pub fn make(self, random: &mut Random, second: bool) -> Vec<f32> {
        let vary = random.next() - 0.5;
        let weight = match self {
            Self::Hit(Material::Stone) | Self::Break(Material::Stone) if second => HEAVIER,
            Self::Hit(Material::Stone) | Self::Break(Material::Stone) => HEAVY,
            _ => 1.0,
        };
        let tune = if self.material().is_some_and(Material::rings) {
            1.0 + 0.02 * vary
        } else {
            2_f32.powf(vary * 0.2) / weight
        };
        let mut canvas = Canvas {
            samples: Vec::new(),
            tune,
            weight,
            ring: 1.0,
            random,
        };
        match self {
            Self::Hit(material) => canvas.touch(material, 0.0, 1.0, 1.0),
            Self::Break(material) => canvas.shatter(material),
            Self::Place(material) => {
                // It touches, then settles.
                canvas.touch(material, 0.0, 0.88, 1.0);
                canvas.touch(material, 0.055, 0.97, 0.35);
                if material == Material::Earth {
                    canvas.thump(0.0, 170.0, 0.035, 0.25);
                } else {
                    canvas.noise(0.0, 0.004, 0.02, [110.0, 420.0], 0.25);
                }
            }
            Self::Step(material) => canvas.step(material),
            Self::PickUp => {
                // A soft pop that opens upwards, and a rustle of paper.
                canvas.noise(0.0, 0.012, 0.012, [280.0, 1000.0], 0.7);
                canvas.noise(0.035, 0.012, 0.014, [600.0, 2100.0], 0.8);
                canvas.grains(0.04, 0.1, 8, [1500.0, 4200.0], 0.004, 0.4);
            }
            Self::Jump => {
                canvas.noise(0.0, 0.035, 0.035, [250.0, 900.0], 0.8);
                canvas.noise(0.03, 0.04, 0.04, [600.0, 2200.0], 0.45);
            }
            Self::Land => {
                canvas.noise(0.0, 0.006, 0.035, [100.0, 380.0], 0.6);
                canvas.noise(0.0, 0.006, 0.045, [220.0, 1100.0], 0.9);
                canvas.noise(0.03, 0.02, 0.05, [500.0, 2000.0], 0.2);
            }
            Self::Choose => {
                canvas.noise(0.0, 0.0015, 0.005, [1100.0, 3600.0], 0.6);
                canvas.noise(0.0, 0.002, 0.007, [350.0, 1100.0], 0.5);
                canvas.grains(0.008, 0.02, 3, [1500.0, 4000.0], 0.002, 0.4);
            }
        }
        if let Self::Hit(Material::Metal)
        | Self::Break(Material::Metal)
        | Self::Place(Material::Metal) = self
        {
            canvas.resound(if second { LONG_RING } else { SHORT_RING });
        }
        finish(canvas.samples, self.level())
    }
}

/// A sound while it is made. Times are in seconds and frequencies in hertz.
struct Canvas<'a> {
    samples: Vec<f32>,
    /// All frequencies are multiplied by this.
    tune: f32,
    /// More than 1 gives stone more body and less grit.
    weight: f32,
    /// How strongly metal and glass ring, where 1 is freely.
    ring: f32,
    random: &'a mut Random,
}

impl Canvas<'_> {
    /// Something soft but firm touches the material.
    fn touch(&mut self, material: Material, at: f32, pitch: f32, gain: f32) {
        let tune = self.tune;
        if !material.rings() {
            self.tune *= pitch;
        }
        match material {
            Material::Earth => {
                self.thump(at, 175.0, 0.026, 0.5 * gain);
                self.noise(at, 0.004, 0.028, [260.0, 1300.0], gain);
                self.grains(at + 0.01, 0.07, 10, [800.0, 2600.0], 0.005, 0.55 * gain);
            }
            Material::Stone => {
                // Two rough faces touch more than once.
                self.body(
                    at,
                    0.005,
                    &[(650.0, 0.8), (1250.0, 0.8), (2300.0, 0.6)],
                    gain,
                );
                let again = at + self.between([0.006, 0.014]);
                self.body(again, 0.004, &[(900.0, 0.8), (1800.0, 0.8)], 0.5 * gain);
                self.noise(at, 0.002, 0.012, [180.0, 600.0], 0.45 * gain * self.weight);
                self.grains(
                    at + 0.008,
                    0.07,
                    12,
                    [1200.0, 4200.0],
                    0.003,
                    0.55 * gain / self.weight,
                );
            }
            Material::Wood => {
                self.body(
                    at,
                    0.014,
                    &[(270.0, 1.0), (460.0, 0.8), (980.0, 0.35)],
                    gain,
                );
                self.noise(at, 0.002, 0.007, [400.0, 2200.0], 0.5 * gain);
                self.grains(at + 0.004, 0.05, 6, [900.0, 3000.0], 0.002, 0.5 * gain);
            }
            Material::Metal => {
                // The plate gives a little under a heavy tool, clanks and is quiet again.
                self.noise(at, 0.004, 0.016, [170.0, 620.0], 0.4 * gain);
                self.same_noise(at, 0.0015, 0.009, [330.0, 1500.0], 0.8 * gain);
                self.same_noise(at, 0.0015, 0.005, [1100.0, 2700.0], 0.4 * gain);
                self.partials(at, 90, [400.0, 2700.0], 0.026, 0.65 * gain);
                self.grains(at + 0.004, 0.03, 4, [900.0, 2400.0], 0.003, 0.25 * gain);
            }
            Material::Glass => {
                // A thick pane, whose low middle is heard as well as its hard face.
                self.noise(at, 0.003, 0.012, [260.0, 900.0], 0.35 * gain);
                self.same_noise(at, 0.001, 0.005, [900.0, 3000.0], 0.7 * gain);
                self.same_noise(at, 0.001, 0.003, [2200.0, 5000.0], 0.4 * gain);
                self.partials(at, 90, [1100.0, 4800.0], 0.016, 0.5 * gain);
                self.grains(at + 0.003, 0.025, 4, [1800.0, 4400.0], 0.002, 0.25 * gain);
            }
            Material::Cloth => {
                self.noise(at, 0.016, 0.03, [110.0, 480.0], gain);
                self.noise(at + 0.02, 0.035, 0.03, [1000.0, 3200.0], 0.3 * gain);
                self.grains(at + 0.02, 0.1, 5, [1000.0, 3000.0], 0.01, 0.2 * gain);
            }
            Material::Leaves => {
                self.noise(at, 0.012, 0.025, [1000.0, 3600.0], 0.13 * gain);
                self.grains(at, 0.13, 10, [1300.0, 5500.0], 0.003, gain);
            }
        }
        self.tune = tune;
    }

    /// A block comes apart: a firm touch, then its pieces.
    fn shatter(&mut self, material: Material) {
        self.touch(material, 0.0, 0.85, 1.0);
        match material {
            Material::Earth => {
                self.noise(0.02, 0.02, 0.06, [260.0, 1200.0], 0.5);
                self.grains(0.03, 0.24, 40, [600.0, 2600.0], 0.006, 0.7);
            }
            Material::Stone => {
                self.noise(0.0, 0.005, 0.03, [120.0, 450.0], 0.6);
                // Mostly clacks. More of this dull noise would sound like earth.
                self.noise(0.005, 0.01, 0.06, [350.0, 2200.0], 0.3);
                self.tumble(material, 6, 0.26, [0.8, 1.5], 0.75);
                self.grains(0.03, 0.26, 30, [900.0, 3800.0], 0.005, 0.5 / self.weight);
            }
            Material::Wood => {
                // A short crack of fibres, then pieces that fall.
                self.grains(0.0, 0.08, 18, [700.0, 3200.0], 0.003, 0.8);
                self.noise(0.0, 0.004, 0.03, [180.0, 900.0], 0.5);
                self.tumble(material, 4, 0.22, [0.9, 1.6], 0.55);
            }
            Material::Metal => {
                self.noise(0.0, 0.005, 0.03, [130.0, 600.0], 0.5);
                self.noise(0.005, 0.01, 0.045, [350.0, 1700.0], 0.4);
                self.scatter(material, 5, 0.22, 0.5);
                self.grains(0.02, 0.24, 18, [700.0, 2400.0], 0.005, 0.4);
            }
            Material::Glass => {
                self.noise(0.0, 0.004, 0.02, [250.0, 900.0], 0.4);
                self.noise(0.0, 0.003, 0.035, [900.0, 3800.0], 0.45);
                self.scatter(material, 9, 0.28, 0.5);
                self.grains(0.02, 0.3, 26, [1500.0, 4600.0], 0.003, 0.45);
            }
            Material::Cloth => {
                // It tears softly, then drops.
                self.grains(0.01, 0.12, 40, [800.0, 2800.0], 0.005, 0.45);
                self.noise(0.1, 0.03, 0.05, [110.0, 500.0], 0.8);
            }
            Material::Leaves => {
                self.noise(0.02, 0.05, 0.07, [900.0, 3400.0], 0.14);
                self.grains(0.02, 0.32, 26, [1200.0, 5500.0], 0.0035, 1.0);
            }
        }
    }

    /// A foot in a soft shoe: the heel, then the ball of the foot.
    fn step(&mut self, material: Material) {
        // The shoe dampens what it touches.
        self.ring *= 0.7;
        self.noise(0.0, 0.007, 0.018, [170.0, 650.0], 0.3);
        // Other things sound duller under a shoe. Metal and glass are dull enough already.
        match material {
            Material::Metal => self.tune *= 1.2,
            Material::Glass => self.tune *= 1.35,
            _ => {}
        }
        self.touch(material, 0.0, 0.8, 0.55);
        let ball = self.between([0.06, 0.075]);
        self.touch(material, ball, 0.92, 0.2);
        match material {
            Material::Earth => self.grains(0.02, 0.11, 14, [600.0, 2600.0], 0.005, 0.35),
            Material::Stone => self.noise(0.03, 0.02, 0.025, [900.0, 2800.0], 0.16),
            Material::Leaves => self.grains(0.02, 0.15, 8, [1300.0, 5200.0], 0.003, 0.5),
            _ => {}
        }
    }

    /// Pieces that touch the ground, one after another and ever softer.
    fn tumble(&mut self, material: Material, count: u32, over: f32, pitches: [f32; 2], gain: f32) {
        for piece in 0..count {
            let part = (piece as f32 + 0.3 + 0.7 * self.random.next()) / count as f32;
            let pitch = self.between(pitches);
            self.touch(
                material,
                0.03 + over * part,
                pitch,
                gain * (1.0 - 0.7 * part),
            );
        }
    }

    /// Pieces that differ in loudness and timing only, so that they do not play a tune.
    fn scatter(&mut self, material: Material, count: u32, over: f32, gain: f32) {
        for piece in 0..count {
            let part = (piece as f32 + self.random.next()) / count as f32;
            let gain = gain * (1.0 - 0.7 * part) * self.between([0.3, 1.0]);
            self.touch(material, 0.025 + over * part, 1.0, gain);
        }
    }

    /// The body of a firm thing: a burst of noise that it dampens strongly. Each resonance has its
    /// frequency and share, and is too broad to be heard as a note.
    fn body(&mut self, at: f32, decay: f32, resonances: &[(f32, f32)], gain: f32) {
        for &(middle, share) in resonances {
            let middle = middle * self.between([0.85, 1.18]);
            let decay = decay * self.between([0.8, 1.25]);
            let band = [middle * 0.72, middle * 1.4];
            self.noise(at, 0.0012, decay, band, share * gain);
        }
    }

    /// The short ring of metal or glass: many weak tones, so that none stands out. They are the
    /// same each time, as for one real thing.
    fn partials(&mut self, at: f32, count: u32, band: [f32; 2], decay: f32, gain: f32) {
        let [low, high] = band.map(|edge| edge * self.tune);
        let mut same = Random::from_text("ring");
        let gain = gain * self.ring * (2.0 / count as f32).sqrt();
        for part in 0..count {
            // Spread over the whole band, but unevenly.
            let place = (part as f32 + same.next()) / count as f32;
            let frequency = low * (high / low).powf(place);
            let decay = decay * (0.9 + 0.2 * same.next()) * (1.15 - 0.3 * place);
            let share = gain * (0.6 + 0.4 * same.next());
            let phase = TAU * same.next();
            self.add(at, decay * 8.0, |time| {
                let swell = 1.0 - (-time / 0.0012).exp();
                share * swell * (-time / decay).exp() * (TAU * frequency * time + phase).sin()
            });
        }
    }

    /// A thick plate rings on after a heavy tool. The many tones lie so close together that they
    /// beat and none stands out, and the higher ones die first. It is the same each time.
    fn resound(&mut self, decay: f32) {
        const COUNT: u32 = 150;
        const LOWEST: f32 = 280.0;
        const HIGHEST: f32 = 1900.0;
        let mut same = Random::from_text("plate");
        for part in 0..COUNT {
            let place = (part as f32 + same.next()) / COUNT as f32;
            let frequency = LOWEST * (HIGHEST / LOWEST).powf(place);
            let decay = decay * (LOWEST / frequency).powf(0.5);
            let share = RING_GAIN * (0.7 + 0.3 * same.next()) * (2.0 / COUNT as f32).sqrt();
            let phase = TAU * same.next();
            self.add(0.0, decay * 8.0, |time| {
                let swell = 1.0 - (-time / 0.003).exp();
                share * swell * (-time / decay).exp() * (TAU * frequency * time + phase).sin()
            });
        }
    }

    /// A low, dull tone that falls a little, as if something heavy lands.
    fn thump(&mut self, at: f32, frequency: f32, decay: f32, gain: f32) {
        let frequency = frequency * self.tune;
        self.add(at, decay * 8.0, |time| {
            let swell = 1.0 - (-time / 0.004).exp();
            let turns = frequency * (time + 0.012 * (1.0 - (-time / 0.02).exp()));
            gain * swell * (-time / decay).exp() * (TAU * turns).sin()
        });
    }

    /// Noise between two frequencies that swells within `attack` and dies away.
    fn noise(&mut self, at: f32, attack: f32, decay: f32, band: [f32; 2], gain: f32) {
        let noise = Random::from_text(&self.random.next().to_string());
        self.burst(noise, at, attack, decay, band, gain);
    }

    /// Like `noise`, but the same each time. Short noise has a colour of its own, and a new one
    /// for each hit would sound like another note.
    fn same_noise(&mut self, at: f32, attack: f32, decay: f32, band: [f32; 2], gain: f32) {
        self.burst(Random::from_text("clank"), at, attack, decay, band, gain);
    }

    fn burst(
        &mut self,
        mut noise: Random,
        at: f32,
        attack: f32,
        decay: f32,
        band: [f32; 2],
        gain: f32,
    ) {
        let [low, high] = band.map(|edge| edge * self.tune);
        let mut filters = [
            Filter::high_pass(low),
            Filter::low_pass(high),
            Filter::low_pass(high),
        ];
        // As loud for a narrow band as for a wide one.
        let gain = gain * 0.5 * (RATE_F / 2.0 / (high - low)).sqrt();
        self.add(at, attack + decay * 8.0, |time| {
            let white = noise.next() * 2.0 - 1.0;
            let swell = if time < attack {
                0.5 - 0.5 * (PI * time / attack).cos()
            } else {
                (-(time - attack) / decay).exp()
            };
            gain * swell
                * filters
                    .iter_mut()
                    .fold(white, |value, filter| filter.next(value))
        });
    }

    /// Many tiny noises, close together at first and then ever fewer and softer.
    fn grains(&mut self, at: f32, over: f32, count: u32, band: [f32; 2], decay: f32, gain: f32) {
        for _ in 0..count {
            let part = self.random.next().powf(1.6);
            let middle = self.between(band);
            let decay = decay * self.between([0.5, 1.5]);
            let gain = gain * (1.0 - 0.8 * part) * self.between([0.3, 1.0]);
            let band = [middle * 0.75, middle * 1.35];
            self.noise(at + over * part, decay * 0.4, decay, band, gain);
        }
    }

    fn add(&mut self, at: f32, length: f32, mut wave: impl FnMut(f32) -> f32) {
        let start = (at * RATE_F) as usize;
        let length = (length * RATE_F) as usize;
        if self.samples.len() < start + length {
            self.samples.resize(start + length, 0.0);
        }
        for (index, sample) in self.samples[start..start + length].iter_mut().enumerate() {
            *sample += wave(index as f32 / RATE_F);
        }
    }

    fn between(&mut self, [low, high]: [f32; 2]) -> f32 {
        low + (high - low) * self.random.next()
    }
}

/// A second-order filter, from the well-known audio cookbook by Robert Bristow-Johnson.
#[derive(Clone, Copy)]
struct Filter {
    /// For the last three inputs.
    inputs: [f32; 3],
    /// For the last two outputs.
    outputs: [f32; 2],
    before: [f32; 4],
}

impl Filter {
    fn low_pass(frequency: f32) -> Self {
        let (cos, alpha) = Self::angle(frequency);
        let side = (1.0 - cos) / 2.0;
        Self::new([side, 2.0 * side, side], cos, alpha)
    }

    fn high_pass(frequency: f32) -> Self {
        let (cos, alpha) = Self::angle(frequency);
        let side = (1.0 + cos) / 2.0;
        Self::new([side, -2.0 * side, side], cos, alpha)
    }

    fn angle(frequency: f32) -> (f32, f32) {
        let (sin, cos) = (TAU * frequency.min(RATE_F * 0.45) / RATE_F).sin_cos();
        (cos, sin * FRAC_1_SQRT_2)
    }

    fn new(inputs: [f32; 3], cos: f32, alpha: f32) -> Self {
        let scale = 1.0 / (1.0 + alpha);
        Self {
            inputs: inputs.map(|part| part * scale),
            outputs: [-2.0 * cos * scale, (1.0 - alpha) * scale],
            before: [0.0; 4],
        }
    }

    fn next(&mut self, input: f32) -> f32 {
        let [input1, input2, output1, output2] = self.before;
        let output = self.inputs[0] * input + self.inputs[1] * input1 + self.inputs[2] * input2
            - self.outputs[0] * output1
            - self.outputs[1] * output2;
        self.before = [input, input1, output, output1];
        output
    }
}

/// Sets the loudness, rounds off high peaks and gives the sound a clean end.
fn finish(mut samples: Vec<f32>, level: f32) -> Vec<f32> {
    let mut filter = Filter::high_pass(60.0);
    for sample in &mut samples {
        *sample = filter.next(*sample);
    }
    let gain = LOUDNESS * 10_f32.powf(level / 20.0) / loudness(&samples).max(1e-6);
    for sample in &mut samples {
        *sample = PEAK * (*sample * gain / PEAK).tanh();
    }
    let audible = samples.iter().rposition(|sample| sample.abs() > 0.0005);
    let fade = RATE as usize / 100;
    samples.truncate(audible.map_or(0, |last| last + fade));
    let length = samples.len();
    for (index, sample) in samples.iter_mut().rev().take(fade.min(length)).enumerate() {
        *sample *= index as f32 / fade as f32;
    }
    samples
}

/// The average level of the loudest tenth of a second. Low tones count less, because ears and
/// small loudspeakers hardly notice them.
fn loudness(samples: &[f32]) -> f32 {
    let window = RATE as usize / 10;
    let share = 1.0 - (-TAU * 740.0 / RATE_F).exp();
    let mut low = 0.0;
    let heard: Vec<f32> = samples
        .iter()
        .map(|sample| {
            low += share * (sample - low);
            (sample - low).powi(2)
        })
        .collect();
    let loudest = (0..heard.len())
        .step_by(window / 20)
        .map(|start| {
            heard[start..heard.len().min(start + window)]
                .iter()
                .sum::<f32>()
        })
        .fold(0.0, f32::max);
    (loudest / window as f32).sqrt()
}

/// Several sounds one after another, to hear how they work together.
struct Demo {
    samples: Vec<f32>,
    second: bool,
    random: Random,
}

impl Demo {
    fn new(name: &str, second: bool) -> Self {
        Self {
            samples: Vec::new(),
            second,
            random: Random::from_text(name),
        }
    }

    fn play(&mut self, at: f32, sound: Sound) {
        let sound = sound.make(&mut self.random, self.second);
        // Loudness varies by up to 1.5 dB each way.
        let volume = 10_f32.powf((self.random.next() - 0.5) * 3.0 / 20.0);
        let start = (at * RATE_F) as usize;
        let end = start + sound.len();
        self.samples.resize(self.samples.len().max(end), 0.0);
        for (sample, value) in self.samples[start..end].iter_mut().zip(sound) {
            *sample += value * volume;
        }
    }

    /// Digs for some seconds, with four hits a second, until the block breaks.
    fn dig(&mut self, at: f32, seconds: f32, material: Material) {
        for hit in 0..(seconds * 4.0).ceil() as u32 {
            self.play(at + hit as f32 * 0.25, Sound::Hit(material));
        }
        self.play(at + seconds, Sound::Break(material));
        self.play(at + seconds + 0.12, Sound::PickUp);
    }
}

fn demos() -> Vec<(&'static str, Vec<f32>)> {
    let mut walking = Demo::new("walking", false);
    for (part, material) in [Material::Earth, Material::Stone, Material::Wood]
        .into_iter()
        .enumerate()
    {
        for step in 0..8 {
            let uneven = 0.02 * walking.random.next();
            let at = part as f32 * 2.7 + step as f32 * STEP_TIME + uneven;
            walking.play(at, Sound::Step(material));
        }
    }

    let mut rock = Demo::new("rock", false);
    rock.dig(0.0, 2.5, Material::Stone);

    let mut dirt = Demo::new("dirt", false);
    for block in 0..3 {
        dirt.dig(block as f32 * 0.9, 0.5, Material::Earth);
    }

    let mut planks = Demo::new("planks", false);
    for plank in 0..5 {
        planks.play(plank as f32 * 0.4, Sound::Place(Material::Wood));
    }

    // Two steps, two hits, the break and the placing of each material.
    let mut materials = Demo::new("materials", false);
    for (part, material) in Material::ALL.into_iter().enumerate() {
        let at = part as f32 * 3.4;
        materials.play(at, Sound::Step(material));
        materials.play(at + STEP_TIME, Sound::Step(material));
        materials.play(at + 1.0, Sound::Hit(material));
        materials.play(at + 1.25, Sound::Hit(material));
        materials.play(at + 1.5, Sound::Break(material));
        materials.play(at + 2.3, Sound::Place(material));
    }

    vec![
        ("demo-a-walking", walking.samples),
        ("demo-b-digging-rock", rock.samples),
        ("demo-c-digging-dirt", dirt.samples),
        ("demo-d-placing-planks", planks.samples),
        ("demo-e-all-materials", materials.samples),
    ]
}

/// What a player does with one material, as it sounds in the game.
fn actions(material: Material, second: bool) -> [(&'static str, Vec<f32>); 3] {
    let mut walking = Demo::new("walking", second);
    for step in 0..10 {
        let uneven = 0.02 * walking.random.next();
        walking.play(step as f32 * STEP_TIME + uneven, Sound::Step(material));
    }
    let mut digging = Demo::new("digging", second);
    for block in 0..2 {
        digging.dig(block as f32 * 2.3, 1.5, material);
    }
    let mut placing = Demo::new("placing", second);
    for block in 0..5 {
        placing.play(block as f32 * 0.5, Sound::Place(material));
    }
    [
        ("walking", walking.samples),
        ("digging", digging.samples),
        ("placing", placing.samples),
    ]
}

/// How much lower and heavier stone is when dug than when walked on, in two versions.
const HEAVY: f32 = 1.34;
const HEAVIER: f32 = 1.72;

/// How strong the ring of metal is, and the seconds until its lowest tone is down to a third.
const RING_GAIN: f32 = 0.4;
const SHORT_RING: f32 = 0.15;
const LONG_RING: f32 = 0.33;

/// Seconds from one step to the next at full speed.
const STEP_TIME: f32 = 0.267;

/// Saves all sounds and some demos as WAV files in a folder.
pub fn save(folder: &Path) -> Result<(), Box<dyn Error>> {
    std::fs::create_dir_all(folder)?;
    for sound in Sound::all() {
        let name = sound.file_name();
        let samples = sound.make(&mut Random::from_text(&name), false);
        std::fs::write(folder.join(name + ".wav"), wav(&samples))?;
    }
    for (name, samples) in demos() {
        std::fs::write(folder.join(name).with_extension("wav"), wav(&samples))?;
    }
    let second = [Material::Metal, Material::Stone].map(|material| (material, true));
    for (material, second) in Material::ALL
        .map(|material| (material, false))
        .into_iter()
        .chain(second)
    {
        let ending = match (material, second) {
            (Material::Metal, false) => "-ring-short",
            (Material::Metal, true) => "-ring-long",
            (_, false) => "",
            (_, true) => "-lower",
        };
        let folder = folder.join(format!("{material:?}{ending}").to_lowercase());
        std::fs::create_dir_all(&folder)?;
        for (name, samples) in actions(material, second) {
            std::fs::write(folder.join(name).with_extension("wav"), wav(&samples))?;
        }
    }
    Ok(())
}

/// A WAV file with one channel of 16-bit samples.
fn wav(samples: &[f32]) -> Vec<u8> {
    let size = samples.len() as u32 * 2;
    let mut file = Vec::with_capacity(44 + size as usize);
    file.extend(b"RIFF");
    file.extend((36 + size).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16_u32.to_le_bytes());
    file.extend(1_u16.to_le_bytes()); // PCM
    file.extend(1_u16.to_le_bytes()); // Channels
    file.extend(RATE.to_le_bytes());
    file.extend((RATE * 2).to_le_bytes()); // Bytes per second
    file.extend(2_u16.to_le_bytes()); // Bytes per sample
    file.extend(16_u16.to_le_bytes()); // Bits per sample
    file.extend(b"data");
    file.extend(size.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        file.extend(value.to_le_bytes());
    }
    file
}
