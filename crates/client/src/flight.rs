//! A camera that leaves the player, for looking at graphics in a solo game. It is not part of
//! how the game is played, and the server does not know about it.

use std::time::{Duration, Instant};

use game_core::movement::Input;
use glam::Vec3;
use winit::keyboard::KeyCode;

use crate::camera::Camera;
use crate::figure::Figure;
use crate::people::Look;
use crate::pose::Walk;
use crate::window::Controls;

/// Blocks per second.
const SPEED: f32 = 10.0;
const FAST_SPEED: f32 = 40.0;
/// Longest time to move in one frame, so that the camera does not jump after a pause.
const MAX_STEP: Duration = Duration::from_millis(100);

pub struct Flight {
    /// Only in a solo game, so that nobody can look around a shared world with it.
    allowed: bool,
    /// The view of the player while the camera is away, or `None` when not flying.
    player: Option<Camera>,
    /// How the player's body moves while the camera is away.
    walk: Walk,
    moved_at: Instant,
}

impl Flight {
    pub fn new(allowed: bool, now: Instant) -> Self {
        Self {
            allowed,
            player: None,
            walk: Walk::default(),
            moved_at: now,
        }
    }

    pub fn is_on(&self) -> bool {
        self.player.is_some()
    }

    /// Starts to fly, or returns to the player. Keys must be pressed again to count.
    pub fn toggle(&mut self, camera: &mut Camera, controls: &mut Controls) {
        if !self.allowed || !controls.captured {
            return;
        }
        controls.release_keys();
        match self.player.take() {
            Some(player) => *camera = player,
            None => {
                self.player = Some(*camera);
                self.walk = Walk::default();
            }
        }
    }

    /// What the player does in the next tick: nothing while flying.
    pub fn input(&self, camera: &Camera, controls: &Controls) -> Input {
        match &self.player {
            Some(player) => Controls::default().input(player),
            None => controls.input(camera),
        }
    }

    /// The player's own body, which only the flying camera sees.
    pub fn body(&mut self, look: Look, feet: Vec3, in_air: bool, now: Instant) -> Option<Figure> {
        let yaw = self.player?.yaw;
        self.walk.advance(now, feet, yaw, in_air);
        Some(Figure::new(look, feet, yaw, &self.walk))
    }

    /// Moves the camera for a new frame: to the player's eyes, or through the air.
    pub fn move_camera(
        &mut self,
        camera: &mut Camera,
        controls: &Controls,
        eyes: Vec3,
        now: Instant,
    ) {
        let elapsed = now.saturating_duration_since(self.moved_at).min(MAX_STEP);
        self.moved_at = now;
        if !self.is_on() {
            camera.position = eyes;
            return;
        }
        let held = |keys: [KeyCode; 2]| keys.iter().any(|key| controls.held.contains(key));
        let up = f32::from(controls.held.contains(&KeyCode::Space))
            - f32::from(held([KeyCode::ShiftLeft, KeyCode::ShiftRight]));
        let speed = if held([KeyCode::ControlLeft, KeyCode::ControlRight]) {
            FAST_SPEED
        } else {
            SPEED
        };
        let input = controls.input(camera);
        let direction = camera.right() * input.right as f32
            + camera.direction() * input.forward as f32
            + Vec3::Y * up;
        camera.position += direction.normalize_or_zero() * speed * elapsed.as_secs_f32();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::people::PEOPLE;

    const EYES: Vec3 = Vec3::new(5.0, 6.0, 7.0);

    /// A player who looks up and to the right, and holds W.
    struct Game {
        flight: Flight,
        camera: Camera,
        controls: Controls,
        now: Instant,
    }

    impl Game {
        fn new(solo: bool) -> Self {
            let now = Instant::now();
            let mut controls = Controls::default();
            controls.captured = true;
            controls.key(KeyCode::KeyW, true);
            Self {
                flight: Flight::new(solo, now),
                camera: Camera::new(EYES, 1.0, 0.5),
                controls,
                now,
            }
        }

        fn toggle(&mut self) {
            self.flight.toggle(&mut self.camera, &mut self.controls);
        }

        fn input(&self) -> Input {
            self.flight.input(&self.camera, &self.controls)
        }

        /// Draws frames for a tenth of a second and returns how far the camera moved.
        fn fly(&mut self, keys: &[KeyCode]) -> Vec3 {
            self.controls.release_keys();
            for &key in keys {
                self.controls.key(key, true);
            }
            let start = self.camera.position;
            for _ in 0..10 {
                self.now += Duration::from_millis(10);
                (self.flight).move_camera(&mut self.camera, &self.controls, EYES, self.now);
            }
            self.camera.position - start
        }
    }

    #[track_caller]
    fn assert_close(actual: Vec3, expected: Vec3) {
        assert!(
            actual.abs_diff_eq(expected, 1e-3),
            "{actual} is not {expected}"
        );
    }

    #[test]
    fn only_the_flying_camera_sees_the_player() {
        let mut game = Game::new(true);
        let body = |game: &mut Game| {
            let look = PEOPLE.look_of("Fern");
            let feet = Vec3::new(5.0, 4.4, 7.0);
            game.flight.body(look, feet, false, game.now)
        };

        assert!(body(&mut game).is_none());
        game.toggle();
        assert!(body(&mut game).is_some());
        game.toggle();
        assert!(body(&mut game).is_none());
    }

    #[test]
    fn the_camera_leaves_the_player_and_returns() {
        let mut game = Game::new(true);
        let still = Input {
            forward: 0.0,
            ..game.input()
        };
        game.toggle();
        assert!(game.flight.is_on());

        assert!(game.fly(&[KeyCode::KeyW]).length() > 0.5);
        game.camera.look(300.0, 200.0);
        // The player does not move or turn.
        assert_eq!(game.input(), still);

        game.toggle();
        assert!(!game.flight.is_on());
        game.fly(&[]);
        assert_eq!(game.camera.position, EYES);
        assert_eq!(game.input(), still);
    }

    #[test]
    fn a_joined_game_ignores_the_toggle() {
        let mut game = Game::new(false);
        let walking = game.input();
        assert_eq!(walking.forward, 1.0);

        game.toggle();

        assert!(!game.flight.is_on());
        assert_eq!(game.input(), walking);
        assert_eq!(game.fly(&[KeyCode::KeyW]), Vec3::ZERO);
    }

    #[test]
    fn switching_releases_the_keys() {
        let mut game = Game::new(true);
        game.toggle();
        assert_eq!(game.controls.input(&game.camera).forward, 0.0);
        assert!(game.controls.captured);

        game.controls.key(KeyCode::KeyW, true);
        game.toggle();
        assert_eq!(game.input().forward, 0.0);
    }

    #[test]
    fn flies_where_it_looks_and_straight_up_and_down() {
        let mut game = Game::new(true);
        game.toggle();
        let ahead = Vec3::new(
            1.0_f32.sin() * 0.5_f32.cos(),
            0.5_f32.sin(),
            -1.0_f32.cos() * 0.5_f32.cos(),
        );
        let right = Vec3::new(1.0_f32.cos(), 0.0, 1.0_f32.sin());

        for (keys, expected) in [
            (vec![], Vec3::ZERO),
            (vec![KeyCode::KeyW], ahead),
            (vec![KeyCode::KeyS], -ahead),
            (vec![KeyCode::KeyD], right),
            (vec![KeyCode::KeyA], -right),
            (vec![KeyCode::Space], Vec3::Y),
            (vec![KeyCode::ShiftLeft], Vec3::NEG_Y),
            (vec![KeyCode::KeyW, KeyCode::ControlLeft], ahead * 4.0),
        ] {
            assert_close(game.fly(&keys), expected);
        }
    }
}
