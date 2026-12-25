//! Flying in a solo game, for looking at graphics and for getting to another place quickly. The
//! camera leaves the player, but needs as much room. The server is asked to bring the player along
//! now and then, so that land loads around the camera, and at the end to where the camera is.

use std::time::{Duration, Instant};

use game_core::movement::Input;
use glam::Vec3;
use winit::keyboard::KeyCode;

use crate::camera::Camera;
use crate::figure::Figure;
use crate::people::Look;
use crate::pose::Walk;
use crate::session::MoveResult;
use crate::window::Controls;

/// Blocks per second.
const SPEED: f32 = 10.0;
const FAST_SPEED: f32 = 40.0;
/// Longest time to move in one frame, so that the camera does not jump after a pause.
const MAX_STEP: Duration = Duration::from_millis(100);
/// How far the camera gets ahead of the player before the player comes along, in blocks. Land
/// loads much farther around them.
const LEAD: f32 = 16.0;
/// How long to show why the player stays behind.
const NOTICE_TIME: Duration = Duration::from_secs(3);

pub struct Flight {
    /// Only in a solo game, so that nobody can look around a shared world with it.
    allowed: bool,
    /// The view of the player while the camera is away, or `None` when not flying.
    player: Option<Camera>,
    /// The player was brought along, and is no longer where the flight started.
    away: bool,
    /// The server was asked to put the player here, and the camera waits for the answer.
    leaving: bool,
    /// Why the player stayed behind, and since when that is known.
    notice: Option<(&'static str, Instant)>,
    /// How the player's body moves while the camera is away.
    walk: Walk,
    moved_at: Instant,
}

impl Flight {
    pub fn new(allowed: bool, now: Instant) -> Self {
        Self {
            allowed,
            player: None,
            away: false,
            leaving: false,
            notice: None,
            walk: Walk::default(),
            moved_at: now,
        }
    }

    /// Also true while waiting for the server at the end.
    pub fn is_on(&self) -> bool {
        self.player.is_some()
    }

    /// Starts to fly, or stops where the camera is. Then this returns true, and the player has to
    /// be moved there and [`finish`](Self::finish) called. Keys must be pressed again to count.
    pub fn toggle(&mut self, camera: &Camera, controls: &mut Controls) -> bool {
        if !self.allowed || !controls.captured || self.leaving {
            return false;
        }
        controls.release_keys();
        self.leaving = self.is_on();
        if !self.leaving {
            self.player = Some(*camera);
            self.away = false;
            self.walk = Walk::default();
            self.notice = None;
        }
        self.leaving
    }

    /// Whether to bring the player along, whose eyes are here.
    pub fn is_ahead(&self, camera: &Camera, eyes: Vec3) -> bool {
        let ahead = (camera.position - eyes).with_y(0.0).length();
        self.is_on() && !self.leaving && ahead > LEAD
    }

    /// The server has answered. This ends the flight if it was for that, and if the player was
    /// not moved, the view goes back to them.
    pub fn finish(&mut self, moved: MoveResult, camera: &mut Camera, now: Instant) {
        if !self.leaving {
            self.away |= moved.is_ok();
            return;
        }
        if let Err(reason) = moved {
            self.go_back(camera);
            self.notice = Some((reason, now));
        }
        self.player = None;
        self.leaving = false;
    }

    /// Ends the flight, if there is one, and looks as the player does.
    pub fn go_back(&mut self, camera: &mut Camera) {
        if let Some(player) = self.player.take() {
            *camera = player;
        }
        self.leaving = false;
    }

    /// Why the player stayed behind, for a short time.
    pub fn notice(&self, now: Instant) -> Option<String> {
        let (reason, since) = self.notice?;
        let is_new = now.saturating_duration_since(since) < NOTICE_TIME;
        is_new.then(|| format!("You stay where you were: {reason}"))
    }

    /// What the player does in the next tick: nothing while flying.
    pub fn input(&self, camera: &Camera, controls: &Controls) -> Input {
        match &self.player {
            Some(player) => Controls::default().input(player),
            None => controls.input(camera),
        }
    }

    /// The player's own body, which only the flying camera sees, and only until the player comes
    /// along. Then they would keep falling into the view.
    pub fn body(&mut self, look: Look, feet: Vec3, in_air: bool, now: Instant) -> Option<Figure> {
        let yaw = self.player.filter(|_| !self.away)?.yaw;
        self.walk.advance(now, feet, yaw, in_air);
        Some(Figure::new(look, feet, yaw, &self.walk))
    }

    /// Moves the camera for a new frame: to the player's eyes, or through the air. `fly` says
    /// where someone gets who wants to go from a place along a way.
    pub fn move_camera(
        &mut self,
        camera: &mut Camera,
        controls: &Controls,
        eyes: Vec3,
        now: Instant,
        fly: impl FnOnce(Vec3, Vec3) -> Vec3,
    ) {
        let elapsed = now.saturating_duration_since(self.moved_at).min(MAX_STEP);
        self.moved_at = now;
        if !self.is_on() {
            camera.position = eyes;
            return;
        }
        if self.leaving {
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
        let way = direction.normalize_or_zero() * speed * elapsed.as_secs_f32();
        if way != Vec3::ZERO {
            camera.position = fly(camera.position, way);
        }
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

        fn toggle(&mut self) -> bool {
            self.flight.toggle(&self.camera, &mut self.controls)
        }

        fn finish(&mut self, moved: MoveResult) {
            self.flight.finish(moved, &mut self.camera, self.now);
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
                let fly = |place, way| place + way;
                (self.flight).move_camera(&mut self.camera, &self.controls, EYES, self.now, fly);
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
        assert!(!game.toggle());
        assert!(body(&mut game).is_some());
        assert!(game.toggle());
        assert!(body(&mut game).is_some());
        game.finish(Ok(()));
        assert!(body(&mut game).is_none());
    }

    /// Flies away, looks somewhere else, and stops there. Returns the camera at that moment.
    fn stop_somewhere_else(game: &mut Game) -> Camera {
        let still = Input {
            forward: 0.0,
            ..game.input()
        };
        assert!(!game.toggle());
        assert!(game.flight.is_on());
        assert!(game.fly(&[KeyCode::KeyW]).length() > 0.5);
        game.camera.look(300.0, 200.0);
        // The player does not move or turn.
        assert_eq!(game.input(), still);

        assert!(game.toggle());
        let there = game.camera;
        // Everything waits for the server, and the key does nothing more.
        assert!(game.flight.is_on());
        assert!(!game.toggle());
        assert_eq!(game.fly(&[KeyCode::KeyW]), Vec3::ZERO);
        assert_eq!(game.input(), still);
        there
    }

    #[test]
    fn a_moved_player_looks_on_where_the_camera_did() {
        let mut game = Game::new(true);
        let there = stop_somewhere_else(&mut game);

        game.finish(Ok(()));

        assert!(!game.flight.is_on());
        assert_eq!(game.flight.notice(game.now), None);
        let looks = (game.camera.yaw, game.camera.pitch);
        assert_eq!(looks, (there.yaw, there.pitch));
        assert_ne!(looks, (1.0, 0.5));
        assert_eq!(game.input().yaw, f64::from(there.yaw));
        // The camera follows the player again, and the next flight works like the first.
        game.fly(&[]);
        assert_eq!(game.camera.position, EYES);
        stop_somewhere_else(&mut game);
    }

    #[test]
    fn a_player_who_stays_behind_looks_as_before_and_sees_why() {
        let mut game = Game::new(true);
        stop_somewhere_else(&mut game);

        game.finish(Err("inside a block"));

        assert!(!game.flight.is_on());
        assert_eq!((game.camera.yaw, game.camera.pitch), (1.0, 0.5));
        assert_eq!(game.camera.position, EYES);
        let after = |time| game.flight.notice(game.now + time);
        let expected = "You stay where you were: inside a block";
        assert_eq!(after(Duration::ZERO).as_deref(), Some(expected));
        assert_eq!(
            after(Duration::from_millis(2900)).as_deref(),
            Some(expected)
        );
        assert_eq!(after(Duration::from_millis(3100)), None);

        game.toggle();
        assert_eq!(game.flight.notice(game.now), None, "it is outdated");
    }

    #[test]
    fn a_new_connection_ends_the_flight_at_any_moment() {
        for leaving in [false, true] {
            let mut game = Game::new(true);
            game.toggle();
            game.fly(&[KeyCode::KeyW]);
            game.camera.look(300.0, 200.0);
            if leaving {
                assert!(game.toggle());
            }

            game.flight.go_back(&mut game.camera);

            assert!(!game.flight.is_on());
            assert_eq!((game.camera.yaw, game.camera.pitch), (1.0, 0.5));
            assert_eq!(game.camera.position, EYES);
            stop_somewhere_else(&mut game);
        }

        // Without a flight, the player looks on where they do.
        let mut game = Game::new(true);
        game.camera.look(300.0, 200.0);
        let yaw = game.camera.yaw;
        game.flight.go_back(&mut game.camera);
        assert_eq!(game.camera.yaw, yaw);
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
    fn the_player_comes_along_while_the_camera_flies_on() {
        let mut game = Game::new(true);
        let far = EYES + Vec3::new(12.0, 0.0, 12.0);
        game.camera.position = far;
        assert!(!game.flight.is_ahead(&game.camera, EYES), "not flying");
        game.toggle();
        assert!(game.flight.is_ahead(&game.camera, EYES));
        // Land loads the same at all heights.
        assert!(!(game.flight).is_ahead(&game.camera, far + Vec3::Y * 90.0));

        // Whether that worked or not, the flight goes on from where it is.
        for moved in [Err("no answer"), Ok(())] {
            game.finish(moved);
            assert!(game.flight.is_on());
            assert_eq!(game.camera.position, far);
            assert_eq!(game.flight.notice(game.now), None);
        }
        let look = PEOPLE.look_of("Fern");
        assert!(game.flight.body(look, far, true, game.now).is_none());

        assert!(game.toggle());
        assert!(!game.flight.is_ahead(&game.camera, EYES));
        game.finish(Ok(()));
        assert!(!game.flight.is_on());
    }

    #[test]
    fn switching_releases_the_keys() {
        let mut game = Game::new(true);
        game.toggle();
        assert_eq!(game.controls.input(&game.camera).forward, 0.0);
        assert!(game.controls.captured);

        game.controls.key(KeyCode::KeyW, true);
        game.toggle();
        game.finish(Ok(()));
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
