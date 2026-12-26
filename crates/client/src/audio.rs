//! Plays what there is to hear, on a thread of its own, so that neither the sound device nor
//! making the sounds can delay a frame.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use game_core::random::Random;
use game_draw::Camera;
use glam::Vec3;
use kira::backend::Backend;
use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle, StaticSoundSettings};
use kira::track::MainTrackBuilder;
use kira::{AudioManager, AudioManagerSettings, Decibels, DefaultBackend, Frame, Tween};

use crate::game::noise::Noise;
use crate::limiter::Limiter;
use crate::sound::{RATE, Sound};

/// How many of each sound are made, so that it differs from one time to the next.
const VARIANTS: usize = 6;

/// Within this distance a sound is as loud as it gets, in blocks. As far as players can reach.
const NEAR: f32 = 5.0;
/// From here on, nothing is heard.
const FAR: f32 = 32.0;

/// The most sounds at the same time.
const MOST: usize = 24;

/// Leaves room for many sounds at the same time.
const VOLUME: Decibels = Decibels(-6.0);

/// What waited longer than this is not played, such as while the sounds are still made.
const TOO_LATE: Duration = Duration::from_millis(200);

/// What the window has of the sound. Nothing here waits for anything.
pub struct Audio {
    on: bool,
    queue: Sender<Batch>,
}

/// What there is to hear at one moment.
struct Batch {
    noises: Vec<Noise>,
    listener: Listener,
    since: Instant,
}

#[derive(Clone, Copy)]
struct Listener {
    position: Vec3,
    /// The direction to the right.
    right: Vec3,
}

impl Audio {
    /// Opens the sound device of the computer. Without one, the game is silent.
    pub fn start() -> Self {
        let (queue, batches) = channel();
        let started =
            thread::Builder::new().name("sound".into()).spawn(move || {
                match AudioManager::<DefaultBackend>::new(settings(Default::default())) {
                    Ok(manager) => play_all(&mut Player::new(manager, Shelf::new()), &batches),
                    Err(error) => eprintln!("there is no sound: {error}"),
                }
            });
        if let Err(error) = started {
            eprintln!("there is no sound: {error}");
        }
        Self { on: true, queue }
    }

    pub fn toggle(&mut self) {
        self.on = !self.on;
    }

    pub fn status(&self) -> Option<String> {
        (!self.on).then(|| "Sound is off: press N".to_owned())
    }

    /// Plays these as heard from the camera.
    pub fn play(&self, noises: Vec<Noise>, camera: &Camera) {
        if !self.on || noises.is_empty() {
            return;
        }
        let listener = Listener {
            position: camera.position,
            right: camera.right(),
        };
        // Without a sound device, nobody takes it.
        let _ = self.queue.send(Batch {
            noises,
            listener,
            since: Instant::now(),
        });
    }
}

fn settings<B: Backend>(backend_settings: B::Settings) -> AudioManagerSettings<B> {
    AudioManagerSettings {
        capacities: Default::default(),
        main_track_builder: MainTrackBuilder::new().with_effect(Limiter::new(VOLUME)),
        internal_buffer_size: 128,
        backend_settings,
    }
}

/// Runs until the window is gone.
fn play_all<B: Backend>(player: &mut Player<B>, batches: &Receiver<Batch>) {
    for batch in batches {
        if batch.since.elapsed() < TOO_LATE {
            player.play(&batch.noises, &batch.listener, Instant::now());
        }
    }
}

struct Player<B: Backend> {
    manager: AudioManager<B>,
    shelf: Shelf,
    playing: Vec<Playing<StaticSoundHandle>>,
    random: Random,
}

impl<B: Backend> Player<B> {
    fn new(manager: AudioManager<B>, shelf: Shelf) -> Self {
        Self {
            manager,
            shelf,
            playing: Vec::new(),
            random: Random::from_text("playing"),
        }
    }

    fn play(&mut self, noises: &[Noise], listener: &Listener, now: Instant) {
        for (sound, heard) in choose(noises, listener) {
            let Some(quieter) = make_room(&mut self.playing, &heard, now) else {
                continue;
            };
            if let Some(mut quieter) = quieter {
                quieter.stop(Tween::default());
            }
            let volume = heard.volume * self.random.between(0.84, 1.19);
            let delay = delay(sound, &mut self.random);
            let data = self.shelf.take(sound, &mut self.random);
            let until = now + delay + data.duration();
            let data = data
                .volume(Decibels(20.0 * volume.log10()))
                .panning(heard.panning)
                .start_time(delay);
            if let Ok(handle) = self.manager.play(data) {
                self.playing.push(Playing {
                    until,
                    heard,
                    handle,
                });
            }
        }
    }
}

/// Hits come at uneven times, so that digging does not sound like a machine. What a player
/// picks up comes just after the block breaks.
fn delay(sound: Sound, random: &mut Random) -> Duration {
    match sound {
        Sound::Hit(_) => Duration::from_secs_f32(random.between(0.0, 0.03)),
        Sound::PickUp => Duration::from_millis(120),
        _ => Duration::ZERO,
    }
}

/// How a sound arrives at the player's ears.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Heard {
    /// In blocks, and 0 for the player's own body.
    distance: f32,
    /// Above 0 and at most 1.
    volume: f32,
    /// From -1 for the left to 1 for the right.
    panning: f32,
}

/// How a sound is heard, or `None` if it is too far away.
fn hear(noise: &Noise, listener: &Listener) -> Option<Heard> {
    let Some(at) = noise.at else {
        return Some(Heard {
            distance: 0.0,
            volume: noise.volume,
            panning: 0.0,
        });
    };
    let way = at - listener.position;
    let distance = way.length();
    if distance >= FAR {
        return None;
    }
    let beyond = (distance - NEAR).max(0.0);
    let volume = noise.volume * NEAR / (NEAR + beyond) * (1.0 - beyond / (FAR - NEAR));
    Some(Heard {
        distance,
        volume,
        // Never only in one ear, which is unpleasant with headphones.
        panning: 0.8 * way.dot(listener.right) / distance.max(1.0),
    })
}

/// What to play of all this: the nearest, and the same thing only once.
fn choose(noises: &[Noise], listener: &Listener) -> Vec<(Sound, Heard)> {
    let mut all: Vec<_> = (noises.iter())
        .filter_map(|noise| Some((noise, hear(noise, listener)?)))
        .collect();
    all.sort_by(|(_, a), (_, b)| a.distance.total_cmp(&b.distance));
    let mut chosen: Vec<(&Noise, Heard)> = Vec::new();
    for (noise, heard) in all {
        if chosen.len() == MOST {
            break;
        }
        if !chosen.iter().any(|(other, _)| *other == noise) {
            chosen.push((noise, heard));
        }
    }
    (chosen.into_iter())
        .map(|(noise, heard)| (noise.sound, heard))
        .collect()
}

struct Playing<H> {
    /// When it ends.
    until: Instant,
    heard: Heard,
    handle: H,
}

/// Decides whether there is room for a new sound. If one farther away has to stop for it,
/// that is taken out and returned.
fn make_room<H>(playing: &mut Vec<Playing<H>>, new: &Heard, now: Instant) -> Option<Option<H>> {
    playing.retain(|sound| sound.until > now);
    if playing.len() < MOST {
        return Some(None);
    }
    let distance = |index: &usize| playing[*index].heard.distance;
    let farthest = (0..playing.len()).max_by(|a, b| distance(a).total_cmp(&distance(b)))?;
    if distance(&farthest) <= new.distance {
        return None;
    }
    Some(Some(playing.swap_remove(farthest).handle))
}

/// All sounds, ready to play.
#[derive(Clone)]
struct Shelf {
    /// The variants of each, and which of them was played last.
    sounds: HashMap<Sound, (Vec<StaticSoundData>, usize)>,
}

impl Shelf {
    /// Makes all sounds, which takes a moment.
    fn new() -> Self {
        let make = |sound: Sound| {
            let variant = |number| {
                let mut random = Random::from_text(&format!("{} {number}", sound.file_name()));
                let samples = sound.make(&mut random);
                StaticSoundData {
                    sample_rate: RATE,
                    frames: samples.into_iter().map(Frame::from_mono).collect(),
                    settings: StaticSoundSettings::default(),
                    slice: None,
                }
            };
            (sound, ((0..VARIANTS).map(variant).collect(), 0))
        };
        Self {
            sounds: Sound::all().into_iter().map(make).collect(),
        }
    }

    /// One of the variants, but never the same twice in a row.
    fn take(&mut self, sound: Sound, random: &mut Random) -> StaticSoundData {
        let (variants, last) = self.sounds.get_mut(&sound).expect("all sounds are made");
        let others = variants.len() - 1;
        *last = (*last + 1 + (random.fraction() * others as f32) as usize) % variants.len();
        variants[*last].clone()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, LazyLock, Mutex};

    use game_core::catalog::Material;
    use kira::backend::Renderer;

    use super::*;
    use crate::game::noise::tests::walk_over_hills;
    use crate::limiter::{HIGHEST, START};
    use crate::sound::tests::{Levels, levels};

    const HIT: Sound = Sound::Hit(Material::Stone);
    const STEP: Sound = Sound::Step(Material::Stone);

    /// At the origin, and looks north.
    const LISTENER: Listener = Listener {
        position: Vec3::ZERO,
        right: Vec3::X,
    };

    fn at(sound: Sound, x: f32) -> Noise {
        Noise {
            at: Some(Vec3::new(x, 0.0, 0.0)),
            ..Noise::own(sound)
        }
    }

    #[test]
    fn sounds_fade_with_distance() {
        let volume = |x| hear(&at(HIT, x), &LISTENER).unwrap().volume;
        assert_eq!([volume(1.0), volume(NEAR)], [1.0, 1.0]);
        let all: Vec<_> = (5..32).map(|x| volume(x as f32)).collect();
        assert!(all.is_sorted_by(|a, b| a > b), "{all:?}");
        assert!((0.3..0.6).contains(&volume(10.0)));
        // Nothing stops suddenly at the farthest distance.
        assert!(volume(31.0) < 0.01);
        assert_eq!(hear(&at(HIT, FAR), &LISTENER), None);

        // The player's own steps have no place.
        let own = hear(&Noise::own(STEP), &LISTENER).unwrap();
        assert_eq!((own.volume, own.panning), (1.0, 0.0));
    }

    #[test]
    fn sounds_come_from_their_side() {
        let panning = |x: f32, y: f32, z: f32| {
            let at = Some(Vec3::new(x, y, z));
            let noise = Noise {
                at,
                ..Noise::own(HIT)
            };
            hear(&noise, &LISTENER).unwrap().panning
        };
        assert!((0.7..0.9).contains(&panning(8.0, 0.0, 0.0)));
        assert!((-0.9..-0.7).contains(&panning(-8.0, 0.0, 0.0)));
        assert_eq!(panning(0.0, 0.0, 8.0), 0.0);
        let ahead_right = panning(4.0, 0.0, -4.0);
        assert!((0.4..0.7).contains(&ahead_right), "{ahead_right}");
        // Next to a sound, it does not jump from one side to the other.
        assert!(panning(0.1, 0.0, 0.0) < 0.1);
        assert_eq!(panning(0.0, 0.0, 0.0), 0.0);
    }

    #[test]
    fn the_nearest_are_played_and_each_only_once() {
        // Farthest first, and all twice.
        let noises: Vec<_> = (0..40)
            .rev()
            .flat_map(|x| [at(HIT, x as f32 * 0.5); 2])
            .chain([Noise::own(STEP)])
            .collect();
        let chosen = choose(&noises, &LISTENER);
        let distances: Vec<_> = chosen.iter().map(|(_, heard)| heard.distance).collect();
        assert_eq!(chosen.len(), MOST);
        // Two are at 0: the player's own step and a hit.
        assert_eq!(distances[..4], [0.0, 0.0, 0.5, 1.0]);
        assert_eq!(distances[MOST - 1], (MOST - 2) as f32 * 0.5);
    }

    fn heard(distance: f32) -> Heard {
        Heard {
            distance,
            volume: 1.0,
            panning: 0.0,
        }
    }

    const SECOND: Duration = Duration::from_secs(1);

    /// Plays all of these for a second, if there is room. The handles are their distances.
    fn fill(sounds: impl IntoIterator<Item = Heard>, now: Instant) -> Vec<Playing<f32>> {
        let mut playing = Vec::new();
        for heard in sounds {
            if make_room(&mut playing, &heard, now).is_some() {
                playing.push(Playing {
                    until: now + SECOND,
                    heard,
                    handle: heard.distance,
                });
            }
        }
        playing
    }

    #[test]
    fn a_new_sound_replaces_a_less_important_one() {
        let now = Instant::now();
        let mut playing = fill((1..=MOST).map(|n| heard(n as f32)), now);
        assert_eq!(playing.len(), MOST);
        let new = heard(10.0);
        let farthest = MOST as f32;
        assert_eq!(make_room(&mut playing, &new, now), Some(Some(farthest)));
        assert_eq!(playing.len(), MOST - 1);

        let mut playing = fill((0..MOST).map(|_| heard(3.0)), now);
        let new = heard(3.5);
        assert_eq!(make_room(&mut playing, &new, now), None);
        // There is room again once they have ended.
        assert_eq!(make_room(&mut playing, &new, now + SECOND), Some(None));
        assert!(playing.is_empty());
    }

    type Shared = Arc<Mutex<Option<Renderer>>>;

    /// Stands for a sound device, and gives what would be played to the test.
    struct Tape(Shared);

    impl Backend for Tape {
        type Settings = Shared;
        type Error = ();

        fn setup(shared: Shared, _: usize) -> Result<(Self, u32), ()> {
            Ok((Self(shared), RATE))
        }

        fn start(&mut self, renderer: Renderer) -> Result<(), ()> {
            *self.0.lock().unwrap() = Some(renderer);
            Ok(())
        }
    }

    /// Made once for all tests.
    static SHELF: LazyLock<Shelf> = LazyLock::new(Shelf::new);

    struct Recorder {
        player: Player<Tape>,
        renderer: Shared,
    }

    impl Recorder {
        fn new() -> Self {
            let renderer = Shared::default();
            let manager =
                AudioManager::new(settings(renderer.clone())).unwrap_or_else(|()| panic!());
            Self {
                player: Player::new(manager, SHELF.clone()),
                renderer,
            }
        }

        /// What comes out of the left and the right side.
        fn record(&mut self, time: Duration) -> [Vec<f32>; 2] {
            let mut renderer = self.renderer.lock().unwrap();
            let renderer = renderer.as_mut().unwrap();
            let mut sides = [Vec::new(), Vec::new()];
            for _ in 0..time.as_millis() / 10 {
                let mut both = [0.0; 2 * RATE as usize / 100];
                renderer.on_start_processing();
                renderer.process(&mut both, 2);
                for (index, sample) in both.into_iter().enumerate() {
                    sides[index % 2].push(sample);
                }
            }
            sides
        }

        fn play(&mut self, noises: &[Noise]) -> [Vec<f32>; 2] {
            self.player.play(noises, &LISTENER, Instant::now());
            self.record(Duration::from_millis(1200))
        }
    }

    fn energy(samples: &[f32]) -> f32 {
        samples.iter().map(|sample| sample * sample).sum()
    }

    #[test]
    fn noises_are_played_as_they_are_heard() {
        let mut recorder = Recorder::new();
        let mut energies = |noises: &[Noise]| recorder.play(noises).map(|side| energy(&side));
        assert_eq!(energies(&[]), [0.0, 0.0]);

        let [left, right] = energies(&[at(HIT, -4.0)]);
        assert!(left > 5.0 * right && right > 0.0, "{left} {right}");
        let near = left;
        let [left, right] = energies(&[at(HIT, 4.0)]);
        assert!(right > 5.0 * left, "{left} {right}");

        let [far, _] = energies(&[at(HIT, -20.0)]);
        assert!((0.0001..0.1).contains(&(far / near)), "{far} {near}");
        assert_eq!(energies(&[at(HIT, -40.0)]), [0.0, 0.0]);
    }

    #[test]
    fn repeated_sounds_differ_in_loudness_and_hits_also_in_time() {
        let mut recorder = Recorder::new();
        // When it starts, in seconds, and how loud it is.
        let mut play = |sound| {
            let [left, _] = recorder.play(&[Noise::own(sound)]);
            let first = left.iter().position(|sample| *sample != 0.0).unwrap();
            (first as f32 / RATE as f32, energy(&left))
        };
        let range = |values: Vec<f32>| {
            let lowest = values.iter().copied().fold(f32::MAX, f32::min);
            (lowest, values.into_iter().fold(0.0, f32::max))
        };
        let (starts, energies): (Vec<_>, Vec<_>) = (0..20).map(|_| play(HIT)).unzip();
        let (first, last) = range(starts);
        assert!(last < 0.035 && last - first > 0.01, "{first} to {last}");
        let (quietest, loudest) = range(energies);
        assert!(loudest > 1.3 * quietest, "{quietest} to {loudest}");

        // The pick up comes just after the block breaks.
        assert!(play(Sound::Break(Material::Stone)).0 < 0.01);
        assert!((0.11..0.14).contains(&play(Sound::PickUp).0));
    }

    /// The highest value when this many blocks break around the player at the same moment.
    fn highest_of(recorder: &mut Recorder, material: Material, count: usize) -> f32 {
        let place = |n| 0.5 + 0.1 * (n / 2) as f32;
        let side = |n| if n % 2 == 0 { -1.0 } else { 1.0 };
        let blocks: Vec<_> = (0..count)
            .map(|n| at(Sound::Break(material), side(n) * place(n)))
            .collect();
        recorder.player.playing.clear();
        recorder.player.play(&blocks, &LISTENER, Instant::now());
        let sides = recorder.record(Duration::from_millis(500));
        (sides.iter().flatten()).fold(0.0, |high, sample| high.max(sample.abs()))
    }

    #[test]
    fn blocks_that_break_at_once_are_never_cut_off() {
        for material in Material::ALL {
            let mut recorder = Recorder::new();
            for count in [2, 3, 4, 8, MOST] {
                for _ in 0..25 {
                    let highest = highest_of(&mut recorder, material, count);
                    assert!(highest < HIGHEST + 1e-5, "{count} {material:?}: {highest}");
                    assert!(highest > 0.02, "{count} {material:?}: {highest}");
                }
            }
        }
    }

    #[test]
    fn one_block_is_not_changed_by_the_limit() {
        for material in Material::ALL {
            let mut recorder = Recorder::new();
            for _ in 0..50 {
                let highest = highest_of(&mut recorder, material, 1);
                assert!(highest <= START, "{material:?}: {highest}");
            }
        }
    }

    #[test]
    fn normal_play_is_hardly_turned_down() {
        // Someone digs and builds while walking. All of it falls together
        // more often than in the game.
        for material in Material::ALL {
            let mut recorder = Recorder::new();
            let start = Instant::now();
            let pause = Duration::from_millis(250);
            let mut highest = 0.0_f32;
            for round in 0..240 {
                let mut noises = vec![at(Sound::Hit(material), 2.0)];
                if round % 2 == 0 {
                    noises.push(Noise::own(Sound::Step(material)));
                }
                match round % 4 {
                    0 => {
                        noises.extend([at(Sound::Break(material), 2.0), Noise::own(Sound::PickUp)])
                    }
                    2 => noises.push(at(Sound::Place(material), -2.0)),
                    _ => {}
                }
                let now = start + pause * round;
                recorder.player.play(&noises, &LISTENER, now);
                let sides = recorder.record(pause);
                highest = (sides.iter().flatten()).fold(highest, |high, s| high.max(s.abs()));
            }
            // How high it was before the limit.
            let room = HIGHEST - START;
            let before = START + room * ((highest - START).max(0.0) / room).atanh();
            let turned_down = 20.0 * (before / highest.max(START)).log10();
            assert!(turned_down < 2.0, "{material:?}: {turned_down} dB");
        }
    }

    #[test]
    fn no_variant_is_played_twice_in_a_row() {
        let mut shelf = SHELF.clone();
        let mut random = Random::from_text("test");
        let mut counts = [0; VARIANTS];
        let mut last = None;
        for _ in 0..200 {
            let taken = shelf.take(HIT, &mut random).frames;
            let (variants, _) = &shelf.sounds[&HIT];
            let which = variants.iter().position(|variant| variant.frames == taken);
            assert_ne!(which, last);
            counts[which.unwrap()] += 1;
            last = which;
        }
        assert!(counts.iter().all(|count| *count > 10), "{counts:?}");
    }

    fn camera() -> Camera {
        Camera::new(Vec3::new(1.0, 2.0, 3.0), 0.5, 0.0)
    }

    #[test]
    fn nothing_is_played_while_the_sound_is_off() {
        let (queue, batches) = channel();
        let mut audio = Audio { on: true, queue };
        let play = |audio: &Audio| audio.play(vec![Noise::own(HIT)], &camera());
        assert_eq!(audio.status(), None);
        play(&audio);
        let batch = batches.try_recv().unwrap();
        assert_eq!(batch.noises, [Noise::own(HIT)]);
        assert_eq!(batch.listener.position, camera().position);
        assert_eq!(batch.listener.right, camera().right());

        audio.toggle();
        assert!(audio.status().unwrap().contains("press N"));
        play(&audio);
        assert!(batches.try_recv().is_err());

        audio.toggle();
        assert_eq!(audio.status(), None);
        play(&audio);
        assert!(batches.try_recv().is_ok());
        // Without a sound device, nobody takes it.
        drop(batches);
        play(&audio);
    }

    #[test]
    fn what_waited_too_long_is_not_played() {
        let mut recorder = Recorder::new();
        let mut is_heard = |since| {
            let (queue, batches) = channel();
            let batch = Batch {
                noises: vec![Noise::own(HIT)],
                listener: LISTENER,
                since,
            };
            queue.send(batch).unwrap();
            // The window is gone, so this ends.
            drop(queue);
            play_all(&mut recorder.player, &batches);
            let [left, _] = recorder.record(SECOND);
            energy(&left) > 0.0
        };
        assert!(is_heard(Instant::now()));
        assert!(!is_heard(Instant::now() - SECOND));
    }

    /// The average of what comes out for each of these.
    fn average_levels(recorder: &mut Recorder, noise: Noise) -> Levels {
        const COUNT: usize = 24;
        let mut sum = Levels::default();
        for _ in 0..COUNT {
            recorder.player.playing.clear();
            let [left, _] = recorder.play(&[noise]);
            let one = levels(&left);
            sum.heard += one.heard / COUNT as f32;
            sum.power += one.power / COUNT as f32;
            sum.sharp += one.sharp / COUNT as f32;
        }
        sum
    }

    #[test]
    fn nothing_on_a_walk_over_hills_is_louder_than_a_step() {
        /// So little is hardly noticed, in decibels.
        const MARGIN: f32 = 2.0;
        let mut recorder = Recorder::new();
        let mut heard: Vec<(Noise, usize)> = Vec::new();
        for yaw in [0.4, 2.0, 3.6, 5.2] {
            for noise in walk_over_hills(1, yaw, 30) {
                match heard.iter_mut().find(|(other, _)| *other == noise) {
                    Some((_, count)) => *count += 1,
                    None => heard.push((noise, 1)),
                }
            }
        }
        let is_step = |noise: &Noise| matches!(noise.sound, Sound::Step(_));
        let steps = heard.iter().filter(|(noise, _)| is_step(noise));
        let steps: usize = steps.map(|(_, count)| count).sum();
        assert!(steps > 300, "{heard:?}");
        let step = average_levels(&mut recorder, Noise::own(Sound::Step(Material::Earth)));
        for (noise, count) in heard {
            let one = average_levels(&mut recorder, noise);
            println!("{count} in 2 minutes: {noise:?} {one:.1?}");
            assert!(one.heard < step.heard + MARGIN, "{noise:?}: {one:?}");
            assert!(one.power < step.power + MARGIN, "{noise:?}: {one:?}");
        }
    }

    #[test]
    fn steps_are_dull_and_stay_far_behind_digging_and_placing() {
        let mut recorder = Recorder::new();
        for material in Material::ALL {
            let mut of = |sound| average_levels(&mut recorder, Noise::own(sound));
            let step = of(Sound::Step(material));
            for sound in [Sound::Hit(material), Sound::Place(material)] {
                let other = of(sound);
                println!("{sound:?} {other:.1?}, step {step:.1?}");
                assert!(
                    step.heard < other.heard - 15.0,
                    "{sound:?}: {other:?} {step:?}"
                );
                assert!(
                    step.power < other.power - 12.0,
                    "{sound:?}: {other:?} {step:?}"
                );
            }
            // Little of it is above 1 kHz.
            assert!(step.sharp < step.power - 12.0, "{material:?}: {step:?}");
        }
    }
}
