//! The keys and the mouse: what the player holds and presses, as input for the next tick.

pub mod keys;

use std::collections::HashSet;

use game_core::movement::{Flight, Input};
use game_core::position::BlockPos;
use game_draw::Camera;
use game_proto::TurnDoor;
use winit::event::{MouseButton, MouseScrollDelta};
use winit::keyboard::KeyCode;

use crate::game::session::{Game, Hands, StorageUse};
use crate::screens::page::Page;

/// How far to move two fingers for one place in the bar, in points.
const SWIPE: f64 = 30.0;

/// Whether the game has the mouse, and the keys and buttons held since it got it.
#[derive(Default)]
pub struct Controls {
    pub captured: bool,
    /// Stays on until the player ends it, also while a page is open.
    pub flying: bool,
    held: HashSet<KeyCode>,
    /// Keys pressed since the last tick, so that a short press between two ticks counts.
    tapped: HashSet<KeyCode>,
    digging: bool,
    /// The same as `tapped` for the buttons that dig and place.
    dig_tapped: bool,
    place_tapped: bool,
    /// What the player chose in a page since the last tick, or the storage to open.
    pub chosen: Hands,
    /// The door to open or close in the next tick.
    pub door: Option<TurnDoor>,
    /// What the wheel turned that is not a whole place yet.
    turned: f64,
}

impl Controls {
    /// Gives the mouse back, and forgets the pressed keys.
    pub fn release(&mut self) {
        *self = Self {
            flying: self.flying,
            ..Self::default()
        };
    }

    /// Starts or stops to fly, which only a `solo` game allows. Keys must be pressed again to
    /// count.
    pub fn toggle_flight(&mut self, solo: bool) {
        if solo && self.captured {
            *self = Self {
                captured: true,
                flying: !self.flying,
                ..Self::default()
            };
        }
    }

    /// Turns the door or opens the storage that the camera looks at in the next tick. Returns
    /// whether there is one. The page of a storage opens once the server has sent the contents.
    pub fn use_target(&mut self, game: &Game, camera: &Camera) -> bool {
        let eye = camera.position.as_dvec3();
        let (yaw, pitch) = (camera.yaw.into(), camera.pitch.into());
        if let Some(door) = game.target_door(eye, yaw, pitch) {
            self.door = Some(door);
        } else if let Some(block) = game.target_storage(eye, yaw, pitch) {
            self.open_storage(block);
        } else {
            return false;
        }
        true
    }

    /// Opens a storage in the next tick.
    pub fn open_storage(&mut self, block: BlockPos) {
        self.chosen.storage = Some(StorageUse::Open(block));
    }

    /// Takes over what the player chose in the open page.
    pub fn choose(&mut self, page: Option<&mut Page>) {
        if let Some(page) = page {
            page.choose(&mut self.chosen);
        }
    }

    /// Presses since the last tick no longer count.
    pub fn forget_taps(&mut self) {
        self.tapped.clear();
        (self.dig_tapped, self.place_tapped) = (false, false);
        (self.chosen, self.door) = (Hands::default(), None);
    }

    pub fn mouse(&mut self, button: MouseButton, pressed: bool) {
        let pressed = pressed && self.captured;
        match button {
            MouseButton::Left => {
                self.digging = pressed;
                self.dig_tapped |= pressed;
            }
            MouseButton::Right => self.place_tapped |= pressed,
            _ => {}
        }
    }

    /// How many places in the bar to go on. `scale` is the number of pixels in a point.
    pub fn wheel(&mut self, delta: MouseScrollDelta, scale: f64) -> i32 {
        self.turned -= match delta {
            MouseScrollDelta::LineDelta(_, lines) => f64::from(lines),
            MouseScrollDelta::PixelDelta(pixels) => pixels.y / scale / SWIPE,
        };
        let places = self.turned.trunc();
        self.turned -= places;
        places as i32
    }

    /// What the player does in the next tick with the chosen item.
    pub fn hands(&self, item: Option<u16>) -> Hands {
        Hands {
            dig: self.digging || self.dig_tapped,
            place: item.filter(|_| self.place_tapped),
            door: self.door,
            ..self.chosen
        }
    }

    pub fn key(&mut self, key: KeyCode, pressed: bool) {
        if !pressed {
            self.held.remove(&key);
        } else if self.captured {
            self.held.insert(key);
            self.tapped.insert(key);
        }
    }

    /// What the player wants to do in the next tick.
    pub fn input(&self, camera: &Camera) -> Input {
        let pressed = |key| self.held.contains(&key) || self.tapped.contains(&key);
        let axis = |positive, negative| f64::from(pressed(positive)) - f64::from(pressed(negative));
        let either = |keys: [KeyCode; 2]| keys.into_iter().any(pressed);
        let down = either([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        let flight = Flight {
            up: f64::from(pressed(KeyCode::Space)) - f64::from(down),
            fast: either([KeyCode::ControlLeft, KeyCode::ControlRight]),
        };
        Input {
            right: axis(KeyCode::KeyD, KeyCode::KeyA),
            forward: axis(KeyCode::KeyW, KeyCode::KeyS),
            jump: pressed(KeyCode::Space),
            yaw: camera.yaw.into(),
            pitch: camera.pitch.into(),
            fly: self.flying.then_some(flight),
        }
    }
}

#[cfg(test)]
mod tests {
    use game_core::catalog::{Catalog, ITEMS};
    use game_core::inventory::Inventory;
    use game_proto::Craft;
    use glam::Vec3;

    use super::*;
    use crate::screens::icons::Icons;
    use crate::screens::menu::Menu;
    use crate::screens::page;

    #[test]
    fn keys_move_only_while_the_mouse_is_captured() {
        let camera = Camera::new(Vec3::ZERO, 1.0, 0.5);
        let looking = Input {
            yaw: 1.0,
            pitch: 0.5,
            ..Default::default()
        };
        let mut controls = Controls::default();
        controls.key(KeyCode::KeyW, true);
        assert_eq!(controls.input(&camera), looking);

        controls.captured = true;
        controls.key(KeyCode::KeyW, true);
        controls.key(KeyCode::KeyA, true);
        controls.key(KeyCode::Space, true);
        let expected = Input {
            right: -1.0,
            forward: 1.0,
            jump: true,
            ..looking
        };
        assert_eq!(controls.input(&camera), expected);

        // A short press counts until the next tick.
        controls.key(KeyCode::Space, false);
        assert_eq!(controls.input(&camera), expected);
        controls.tapped.clear();
        let expected = Input {
            jump: false,
            ..expected
        };
        assert_eq!(controls.input(&camera), expected);
    }

    #[test]
    fn a_player_stops_walking_and_digging_when_a_page_opens() {
        let catalog = Catalog::parse(&ITEMS).unwrap();
        let icons = Icons::not_drawn(&catalog);
        let menu = Menu::new(&icons, &catalog, &Inventory::new(9), String::new());
        let camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let mut controls = Controls {
            captured: true,
            ..Controls::default()
        };
        controls.key(KeyCode::KeyW, true);
        controls.mouse(MouseButton::Left, true);
        controls.forget_taps();
        assert_eq!(controls.input(&camera).forward, 1.0);
        assert!(controls.hands(None).dig);
        controls.key(KeyCode::Space, true);

        let mut page = None;
        page::open(&mut page, Page::Crafting(menu), &mut controls);

        assert!(page.is_some());
        assert!(!controls.captured);
        // Although the key is still down.
        assert_eq!(controls.input(&camera), Input::default());
        assert_eq!(controls.hands(None), Hands::default());
        // Also after closing the page, until it is pressed again.
        controls.captured = true;
        assert_eq!(controls.input(&camera), Input::default());
    }

    #[test]
    fn a_flight_goes_on_until_it_is_ended_and_never_starts_on_a_shared_server() {
        let camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let mut controls = Controls {
            captured: true,
            ..Controls::default()
        };
        controls.key(KeyCode::KeyW, true);
        let walking = controls.input(&camera);
        controls.toggle_flight(false);
        assert_eq!(controls.input(&camera), walking);

        controls.toggle_flight(true);
        let stays = Input {
            fly: Some(Flight::default()),
            ..Input::default()
        };
        // The keys from before no longer count.
        assert_eq!(controls.input(&camera), stays);
        for (key, up, fast) in [
            (KeyCode::Space, 1.0, false),
            (KeyCode::ShiftLeft, -1.0, false),
            (KeyCode::ControlRight, 0.0, true),
        ] {
            controls.key(key, true);
            let input = controls.input(&camera);
            assert_eq!(input.fly, Some(Flight { up, fast }), "{key:?}");
            // As when a page opens.
            controls.release();
            assert_eq!(controls.input(&camera), stays);
            controls.toggle_flight(true);
            assert_eq!(controls.input(&camera), stays, "the page has the keys");
            controls.captured = true;
        }

        controls.toggle_flight(true);
        assert_eq!(controls.input(&camera), Input::default());
        assert!(controls.captured);
    }

    #[test]
    fn a_choice_in_the_menu_is_made_once_and_also_after_closing_it() {
        let craft = Craft {
            recipe: 2,
            times: 3,
        };
        let mut controls = Controls {
            chosen: Hands {
                craft: Some(craft),
                ..Hands::default()
            },
            ..Controls::default()
        };
        // Closing the menu gives the mouse back to the game.
        controls.captured = true;
        assert_eq!(controls.hands(None).craft, Some(craft));
        controls.forget_taps();
        assert_eq!(controls.hands(None), Hands::default());
    }

    #[test]
    fn buttons_dig_and_place_only_while_the_mouse_is_captured() {
        let mut controls = Controls::default();
        controls.mouse(MouseButton::Left, true);
        controls.mouse(MouseButton::Right, true);
        assert_eq!(controls.hands(Some(3)), Hands::default());

        controls.captured = true;
        controls.mouse(MouseButton::Left, true);
        controls.mouse(MouseButton::Right, true);
        let both = Hands {
            dig: true,
            place: Some(3),
            ..Hands::default()
        };
        assert_eq!(controls.hands(Some(3)), both);
        assert_eq!(controls.hands(None).place, None);
        // Digging goes on, and placing happens once for each click.
        controls.forget_taps();
        let digs = Hands {
            place: None,
            ..both
        };
        assert_eq!(controls.hands(Some(3)), digs);
        controls.mouse(MouseButton::Left, false);
        assert_eq!(controls.hands(Some(3)), Hands::default());

        // A short click between two ticks counts.
        controls.mouse(MouseButton::Left, true);
        controls.mouse(MouseButton::Left, false);
        assert_eq!(controls.hands(Some(3)), digs);
    }

    #[test]
    fn the_wheel_adds_up_small_turns() {
        let mut controls = Controls::default();
        assert_eq!(
            controls.wheel(MouseScrollDelta::LineDelta(0.0, -1.0), 2.0),
            1
        );
        assert_eq!(
            controls.wheel(MouseScrollDelta::LineDelta(0.0, 2.0), 2.0),
            -2
        );
        // Two fingers on a screen with small pixels.
        let mut swipe = |y| {
            let delta = winit::dpi::PhysicalPosition::new(0.0, y);
            controls.wheel(MouseScrollDelta::PixelDelta(delta), 2.0)
        };
        assert_eq!([swipe(-45.0), swipe(-45.0), swipe(-45.0)], [0, 1, 1]);
    }
}
