//! The animals of herds: where they walk, and how players shear them.

use std::collections::HashMap;

use game_core::block::Facing;
use game_core::herds::{MAX_ANIMALS, Meadow, Settings, Stand, Walk};
use game_core::movement::{Space, Spaces};
use game_core::position::{BlockPos, PlotPos};
use game_core::random::Random;
use game_core::{PLOT_SIZE, TICKS_PER_SECOND};
use game_proto::{Animals, Refusal, server_message};

use super::player::{Digging, Work};
use super::{STEPS_PER_MINUTE, Simulation, position};
use crate::encode;
use crate::saving::{AnimalKey, Unsaved};
use crate::world::{ColumnPos, World};

/// How far a changed block can matter to an animal, in blocks: the shape of slopes depends on others
/// near them, and an animal looks into the block ahead.
const NEAR: i32 = 5;
/// How far around an animal the look of a player can be who shears it. For the player, it is where it
/// was a moment ago.
const MARGIN: f64 = 0.5;

struct Animal {
    walk: Walk,
    /// The step when it left the first place.
    started: u64,
    /// The step when it chooses where to go next.
    next: u64,
}

impl Animal {
    /// How many blocks of its way it has gone.
    fn way(&self, settings: &Settings, now: u64) -> f64 {
        let seconds = now.saturating_sub(self.started) as f64 / f64::from(TICKS_PER_SECOND);
        seconds * settings.walk_speed
    }
}

/// All herds of a world. An animal has the number of its herd times [`MAX_ANIMALS`] and its number
/// there as its ID.
pub(super) struct Herds {
    settings: Settings,
    /// By plot, for the herds whose land was loaded at least once. Only those near players move.
    animals: HashMap<PlotPos, Herd>,
    /// The step when each shorn animal has its wool back.
    shorn: HashMap<AnimalKey, u64>,
    /// The animals in `shorn` that differ from the file.
    pub(super) unsaved: Unsaved<AnimalKey>,
    random: Random,
}

struct Herd {
    /// The ID of its first animal.
    first: u32,
    animals: Vec<Animal>,
}

impl Herds {
    pub(super) fn new(settings: Settings, seed: u64, shorn: HashMap<AnimalKey, u64>) -> Self {
        Self {
            settings,
            animals: HashMap::new(),
            shorn,
            unsaved: Unsaved::default(),
            random: Random::from_text(&format!("herds {seed}")),
        }
    }

    #[cfg(test)]
    pub(super) fn keep_still(&mut self) {
        let animals = self.animals.values_mut().flat_map(|herd| &mut herd.animals);
        animals.for_each(|animal| animal.next = u64::MAX);
    }

    pub(super) fn is_any_shorn(&self) -> bool {
        !self.shorn.is_empty()
    }

    pub(super) fn start_writing(&mut self) -> Vec<(AnimalKey, Option<u64>)> {
        let changed = self.unsaved.start_writing();
        changed
            .map(|key| (*key, self.shorn.get(key).copied()))
            .collect()
    }

    /// The IDs of the animals in a column, which is the plot of at most one herd.
    pub(super) fn in_column(&self, ColumnPos { x, z }: ColumnPos) -> impl Iterator<Item = u32> {
        let herd = PlotPos::new(x, z).and_then(|plot| self.animals.get(&plot));
        herd.into_iter()
            .flat_map(|herd| (herd.first..).take(herd.animals.len()))
    }
}

fn meadow(
    plot: PlotPos,
    spaces: &Spaces,
    world: &World,
) -> Meadow<impl Fn(BlockPos) -> Space + Copy> {
    Meadow {
        plot,
        space: |pos| spaces.space(pos, |pos| world.block(pos)),
    }
}

/// The last places of all animals of a herd but one.
fn others(animals: &[Animal], but: usize) -> Vec<BlockPos> {
    let others = animals
        .iter()
        .enumerate()
        .filter(|(number, _)| *number != but);
    others.map(|(_, other)| other.walk.end()).collect()
}

impl Simulation {
    /// The plot of the herd of an animal, and its number there.
    fn find_animal(&self, id: u32) -> Option<AnimalKey> {
        let herds = self.world.generator.herds();
        let plot = *herds.get((id / MAX_ANIMALS) as usize)?;
        let number = id % MAX_ANIMALS;
        let herd = self.herds.animals.get(&plot)?;
        (number < herd.animals.len() as u32).then_some((plot, number))
    }

    /// Lets wool grow, and animals walk whose land is loaded.
    pub(super) fn move_animals(&mut self) {
        let now = self.steps;
        let grown = self.herds.shorn.extract_if(|_, due| *due <= now);
        let grown: Vec<_> = grown.map(|(key, _)| key).collect();
        for (plot, number) in grown {
            self.herds.unsaved.add((plot, number));
            if let Some(herd) = self.herds.animals.get(&plot) {
                self.tell_about(plot, herd.first + number);
            }
        }

        let world = &self.world;
        let mut started = Vec::new();
        let mut players = None;
        for (first, &plot) in (0..)
            .step_by(MAX_ANIMALS as usize)
            .zip(world.generator.herds())
        {
            let corner = [plot.x(), plot.z()].map(|plot| (plot * PLOT_SIZE) as i32);
            let corner = BlockPos::new(corner[0], 0, corner[1]);
            if corner.is_none_or(|corner| world.block(corner).is_none()) {
                continue;
            }
            let meadow = meadow(plot, &self.spaces, world);
            let Herds {
                settings,
                random,
                animals,
                ..
            } = &mut self.herds;
            let herd = animals.entry(plot).or_insert_with(|| Herd {
                first,
                animals: gather(&meadow, settings, random, world, now),
            });
            for number in 0..herd.animals.len() {
                if herd.animals[number].next > now {
                    continue;
                }
                let players = players.get_or_insert_with(|| {
                    let feet = self.players.iter().filter_map(|player| {
                        let [x, y, z] = player.body.position.map(|at| at.floor() as i32);
                        BlockPos::new(x, y, z)
                    });
                    feet.collect::<Vec<_>>()
                });
                let taken = others(&herd.animals, number);
                let animal = &mut herd.animals[number];
                let walk = meadow.walk(animal.walk.end(), &taken, players, random);
                animal.next = now + settings.rest_steps(random);
                if let Some(walk) = walk {
                    let seconds = walk.length() / settings.walk_speed;
                    animal.next += (seconds * f64::from(TICKS_PER_SECOND)) as u64;
                    (animal.walk, animal.started) = (walk, now);
                    started.push((plot, first + number as u32));
                }
            }
        }
        for (plot, id) in started {
            self.tell_about(plot, id);
        }
    }

    /// Everyone who has its column hears of the animal soon. Those who get the column later also get
    /// the animal.
    fn tell_about(&mut self, plot: PlotPos, id: u32) {
        let column = ColumnPos {
            x: plot.x() as i32,
            z: plot.z() as i32,
        };
        for player in &mut self.players {
            if player.columns.contains(&column) {
                player.animals.insert(id);
            }
        }
    }

    /// Sends the animals that changed, unless the queue is full.
    pub(super) fn send_animals(&mut self, index: usize) {
        let player = &self.players[index];
        if player.animals.is_empty() {
            return;
        }
        let animals = player.animals.iter().filter_map(|&id| {
            let (plot, number) = self.find_animal(id)?;
            let animal = &self.herds.animals[&plot].animals[number as usize];
            let column = ColumnPos {
                x: plot.x() as i32,
                z: plot.z() as i32,
            };
            let elapsed = (self.steps - animal.started) * 1000 / u64::from(TICKS_PER_SECOND);
            player
                .columns
                .contains(&column)
                .then(|| game_proto::Animal {
                    id,
                    regrows: self.herds.shorn.get(&(plot, number)).map_or(0, |due| {
                        let left = due.saturating_sub(self.steps).max(1) * 1000
                            / u64::from(TICKS_PER_SECOND);
                        u32::try_from(left).unwrap_or(u32::MAX)
                    }),
                    places: animal.walk.places().iter().copied().map(position).collect(),
                    facing: animal.walk.facing() as u32,
                    elapsed: u32::try_from(elapsed).unwrap_or(u32::MAX),
                })
        });
        let animals: Vec<_> = animals.collect();
        let player = &mut self.players[index];
        if !animals.is_empty() {
            let message = encode(server_message::Message::Animals(Animals { animals }));
            if player.outbound.try_send(message).is_err() {
                return;
            }
        }
        player.animals.clear();
    }

    /// After a block changed: whoever can no longer stand or walk there goes to the nearest free place
    /// of the plot, on top of what is built if there is no other.
    pub(super) fn make_room_for_animals(&mut self, changed: BlockPos) {
        let [x, y, z] = [changed.x(), changed.y(), changed.z()].map(|at| at as i32);
        let corners = [(-NEAR, -NEAR), (-NEAR, NEAR), (NEAR, -NEAR), (NEAR, NEAR)];
        let plots = corners.map(|(by_x, by_z)| BlockPos::new(x + by_x, y, z + by_z));
        let mut plots: Vec<_> = plots.into_iter().flatten().map(BlockPos::plot).collect();
        plots.sort_unstable();
        plots.dedup();
        let now = self.steps;
        for plot in plots {
            let meadow = meadow(plot, &self.spaces, &self.world);
            let settings = &self.herds.settings;
            let Some(herd) = self.herds.animals.get_mut(&plot) else {
                continue;
            };
            let mut moved = Vec::new();
            for number in 0..herd.animals.len() {
                let animal = &herd.animals[number];
                let way = animal.way(settings, now);
                let is_near = |place: &BlockPos| {
                    let away = |at: u32, changed: i32| (at as i32 - changed).abs() <= NEAR;
                    away(place.x(), x) && away(place.y(), y) && away(place.z(), z)
                };
                if !animal.walk.places().iter().any(is_near) || meadow.allows(&animal.walk, way) {
                    continue;
                }
                let stand = animal.walk.at(way);
                let [here_x, here_y, here_z] = stand.position.map(|at| at.floor() as i32);
                let here = BlockPos::new(here_x, here_y, here_z).unwrap_or(animal.walk.end());
                let taken = others(&herd.animals, number);
                // Without any, it stays until something changes again.
                let Some(place) = meadow.nearest(here, &taken) else {
                    continue;
                };
                let walk = Walk::standing(place, meadow.turned(place, stand.facing));
                let animal = &mut herd.animals[number];
                if animal.walk != walk {
                    (animal.walk, animal.started) = (walk, now);
                    animal.next = animal.next.max(now + u64::from(TICKS_PER_SECOND));
                    moved.push(herd.first + number as u32);
                }
            }
            for id in moved {
                self.tell_about(plot, id);
            }
        }
    }

    /// Whether a player may see an animal here. `look` is the yaw and the pitch.
    fn sees_animal(&self, eye: [f64; 3], [yaw, pitch]: [f64; 2], animal: &Stand) -> bool {
        // Without a margin first, as the client does, because the place of the animal that is nearest
        // to a look with one can be hidden although the look meets the animal.
        [0.0, MARGIN].into_iter().any(|margin| {
            let block_at = |pos| self.world.block(pos);
            let sees = (self.rules).sees_animal(eye, yaw, pitch, animal, margin, block_at);
            sees.is_some()
        })
    }

    /// Shears for one step. `last` is what the player's last input did.
    pub(super) fn shear(&mut self, index: usize, id: u32, last: Option<Digging>) {
        let Some((plot, number)) = self.find_animal(id) else {
            return;
        };
        let now = self.steps;
        let player = &self.players[index];
        let herd = &self.herds.animals[&plot];
        let animal = &herd.animals[number as usize];
        let way = animal.way(&self.herds.settings, now);
        let eye = self.movement.eye(player.body.position);
        let look = [player.look.yaw, player.look.pitch];
        let sees = self.sees_animal(eye, look, &animal.walk.at(way));
        let place = animal.walk.end();
        if !sees || self.herds.shorn.contains_key(&(plot, number)) || !self.may_change(index, place)
        {
            return;
        }

        // It waits until the player is done.
        if let Some(herd) = self.herds.animals.get_mut(&plot) {
            let animal = &mut herd.animals[number as usize];
            let meadow = meadow(plot, &self.spaces, &self.world);
            let stopped = meadow.stopped(&animal.walk, way);
            animal.next = animal.next.max(now + u64::from(TICKS_PER_SECOND));
            if stopped != animal.walk {
                animal.walk = stopped;
                self.tell_about(plot, id);
            }
        }
        let work = Work::Shear(id);
        let steps = Digging::count(last, work);
        let settings = &self.herds.settings;
        let player = &mut self.players[index];
        if steps < settings.shear_steps() {
            player.digging = Some(Digging { work, steps });
        } else if player.inventory.add(&settings.gives).is_err() {
            player.refuse(Refusal::InventoryFull);
        } else {
            player.inventory_changed();
            let due = now + u64::from(settings.regrow_minutes) * STEPS_PER_MINUTE;
            self.herds.shorn.insert((plot, number), due);
            self.herds.unsaved.add((plot, number));
            self.tell_about(plot, id);
        }
    }
}

/// Puts the animals of a herd around the middle of their plot.
fn gather(
    meadow: &Meadow<impl Fn(BlockPos) -> Space>,
    settings: &Settings,
    random: &mut Random,
    world: &World,
    now: u64,
) -> Vec<Animal> {
    let half = PLOT_SIZE as f32 / 2.0;
    let mut animals: Vec<Animal> = Vec::new();
    for _ in 0..settings.animals {
        let [x, z] = [meadow.plot.x(), meadow.plot.z()]
            .map(|plot| plot * PLOT_SIZE + (half + random.between(-half, half) * 0.5) as u32);
        let above = world.generator.ground(x, z) + 1;
        let Some(place) = BlockPos::new(x as i32, above as i32, z as i32) else {
            continue;
        };
        let taken: Vec<_> = animals.iter().map(|other| other.walk.end()).collect();
        // Only on land that is built up to the top of the world everywhere is there no place.
        let place = meadow.nearest(place, &taken).unwrap_or(place);
        let facing = meadow.turned(place, random.pick(&Facing::ALL));
        animals.push(Animal {
            walk: Walk::standing(place, facing),
            started: now,
            next: now + settings.rest_steps(random),
        });
    }
    animals
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use game_core::WORLD_HEIGHT;
    use game_core::catalog::AIR;
    use game_core::plots::Estate;
    use game_proto::Input;
    use game_proto::input::Action;
    use tempfile::TempDir;

    use super::*;
    use crate::simulation::STEPS_PER_TIME_SAVE;
    use crate::simulation::tests::game::*;

    const REGROW: u64 = 20 * STEPS_PER_MINUTE;

    /// The plot of a herd that is so far from the edge that all land in view is in the world.
    fn herd_plot(game: &Game) -> PlotPos {
        let herds = game.simulation.world.generator.herds();
        let is_inside =
            |plot: &&PlotPos| (12..52).contains(&plot.x()) && (12..52).contains(&plot.z());
        *herds.iter().find(is_inside).unwrap()
    }

    fn stand_at(game: &mut Game, client: &Client, position: [f64; 3]) {
        let player = game.player(client);
        player.body.position = position;
        player.body.velocity = [0.0; 3];
    }

    /// Joins, goes to the middle of the plot of a herd, and waits for the land.
    fn join_at_herd(game: &mut Game, name: &str) -> (Client, PlotPos) {
        let mut client = game.join(name);
        let plot = herd_plot(game);
        let [x, z] = [plot.x(), plot.z()].map(|at| at * PLOT_SIZE + PLOT_SIZE / 2);
        let ground = game.simulation.world.generator.ground(x, z);
        let position = [x, ground + 1, z].map(f64::from);
        stand_at(game, &client, position);
        game.load(&mut client);
        game.simulation.step();
        client.read();
        (client, plot)
    }

    /// Lets clients hear everything, also if their queues were full.
    fn catch_up(game: &mut Game, clients: &mut [&mut Client]) {
        for _ in 0..2 {
            clients.iter_mut().for_each(|client| client.read());
            game.simulation.step();
        }
        clients.iter_mut().for_each(|client| client.read());
    }

    fn herd(game: &mut Game, plot: PlotPos) -> &mut Vec<Animal> {
        &mut game
            .simulation
            .herds
            .animals
            .get_mut(&plot)
            .unwrap()
            .animals
    }

    fn first_id(game: &Game, plot: PlotPos) -> u32 {
        game.simulation.herds.animals[&plot].first
    }

    /// Goes to the side of an animal and looks at it. Returns the input that shears it.
    fn aim(game: &mut Game, client: &Client, plot: PlotPos, number: usize) -> Input {
        let id = first_id(game, plot) + number as u32;
        let (now, settings) = (
            game.simulation.steps,
            game.simulation.herds.settings.clone(),
        );
        let animal = &herd(game, plot)[number];
        let stand = animal.walk.at(animal.way(&settings, now));
        let [x, y, z] = stand.position;
        // Diagonally above it, so that hills are not in the way, and where no tree is.
        let sides = [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)];
        let sides = sides.map(|(by_x, by_z): (f64, f64)| {
            let input = Input {
                action: Some(Action::Shear(id)),
                yaw: (-by_x).atan2(by_z),
                pitch: -0.9,
                ..DOWN
            };
            ([x + by_x, y + 1.0, z + by_z], input)
        });
        let is_open = |(position, input): &([f64; 3], Input)| {
            let simulation = &game.simulation;
            let eye = simulation.movement.eye(*position);
            let block_at = |pos| simulation.world.block(pos);
            let rules = &simulation.rules;
            (rules.sees_animal(eye, input.yaw, input.pitch, &stand, 0.0, block_at)).is_some()
        };
        let open = sides.iter().find(|side| is_open(side));
        let (position, input) = *open.unwrap_or(&sides[0]);
        stand_at(game, client, position);
        input
    }

    /// Shears until the animal is shorn, and returns how many inputs that took.
    fn shear(game: &mut Game, client: &mut Client, plot: PlotPos, number: usize) -> Option<u32> {
        let key = (plot, number as u32);
        (1..=100).find(|_| {
            let input = aim(game, client, plot, number);
            client.send(input);
            game.simulation.step();
            client.read();
            game.simulation.herds.shorn.contains_key(&key)
        })
    }

    #[test]
    fn everyone_near_sees_the_same_animals_walk_in_their_plot() {
        let mut game = Game::start();
        let mut far = game.join("far");
        game.load(&mut far);
        let spawn = game.player(&far).body.position;
        let (mut ann, plot) = join_at_herd(&mut game, "Ann");
        let first = first_id(&game, plot);
        assert_eq!(herd(&mut game, plot).len(), 6);

        let mut walks = HashSet::new();
        for _ in 0..60 * TICKS_PER_SECOND {
            game.simulation.step();
            ann.read();
            for number in 0..6 {
                let known = &ann.animals[&(first + number)];
                let animal = &herd(&mut game, plot)[number as usize];
                let places: Vec<_> = animal.walk.places().iter().copied().map(position).collect();
                assert_eq!(known.places, places);
                assert_eq!(known.facing, animal.walk.facing() as u32);
                assert_eq!(known.regrows, 0);
                walks.insert(places);
                for place in animal.walk.places() {
                    assert_eq!(place.plot(), plot);
                }
            }
        }
        // It is told once for each walk, and most of the time nothing.
        assert!((12..100).contains(&walks.len()), "{}", walks.len());

        // Someone who comes later sees them in the middle of what they do.
        let (mut ben, _) = join_at_herd(&mut game, "Ben");
        catch_up(&mut game, &mut [&mut ann, &mut ben]);
        for id in first..first + 6 {
            assert_eq!(ben.animals[&id].places, ann.animals[&id].places);
        }
        assert!((first..first + 6).any(|id| ben.animals[&id].elapsed > 1000));

        // Nobody hears of a herd whose land they do not have.
        far.read();
        for animal in far.animals.values() {
            let feet = feet(animal);
            let away = [feet.x(), feet.z()].map(f64::from);
            assert!((away[0] - spawn[0]).hypot(away[1] - spawn[2]) < 400.0);
        }
    }

    #[test]
    fn shearing_takes_a_moment_and_gives_fiber_until_the_wool_is_back() {
        let mut game = Game::start();
        let (mut ann, plot) = join_at_herd(&mut game, "Ann");
        let (mut ben, _) = join_at_herd(&mut game, "Ben");
        let id = first_id(&game, plot) + 2;

        // It stays while someone shears it.
        assert_eq!(shear(&mut game, &mut ann, plot, 2), Some(40));
        assert_eq!(game.carried(&ann), [("fiber".to_owned(), 4)]);
        let due = game.simulation.herds.shorn[&(plot, 2)];
        assert_eq!(due, game.simulation.steps + REGROW);
        catch_up(&mut game, &mut [&mut ann, &mut ben]);
        for client in [&ann, &ben] {
            assert!((1..=20 * 60 * 1000).contains(&client.animals[&id].regrows));
            assert_eq!(
                client
                    .animals
                    .values()
                    .filter(|animal| animal.regrows > 0)
                    .count(),
                1
            );
        }

        // Nothing more to get from this one, but from the next.
        for _ in 0..100 {
            let input = aim(&mut game, &ann, plot, 2);
            game.act(&mut ann, input, ground_of(plot));
        }
        assert_eq!(game.carried(&ann), [("fiber".to_owned(), 4)]);
        assert_eq!(shear(&mut game, &mut ann, plot, 3), Some(40));
        assert_eq!(game.carried(&ann), [("fiber".to_owned(), 8)]);

        game.simulation.steps = due - 1;
        game.simulation.step();
        game.simulation.step();
        ann.read();
        assert_eq!(ann.animals[&id].regrows, 0);
        assert!(ann.animals[&(id + 1)].regrows > 0);
        assert_eq!(shear(&mut game, &mut ann, plot, 2), Some(40));
    }

    #[test]
    fn only_who_looks_at_an_animal_in_reach_shears_it() {
        let mut game = Game::start();
        let (mut ann, plot) = join_at_herd(&mut game, "Ann");
        let is_shorn = |game: &Game| !game.simulation.herds.shorn.is_empty();
        let mut try_with = |game: &mut Game, change: &dyn Fn(&mut Game, &Client, &mut Input)| {
            for _ in 0..60 {
                let mut input = aim(game, &ann, plot, 0);
                change(game, &ann, &mut input);
                ann.send(input);
                game.simulation.step();
                ann.read();
            }
            is_shorn(game)
        };
        // Away from it, from too far, another one, and one that does not exist.
        assert!(!try_with(&mut game, &|_, _, input| input.pitch = 0.9));
        assert!(!try_with(&mut game, &|game, ann, _| {
            for axis in 0..3 {
                game.player(ann).body.position[axis] += 3.0;
            }
        }));
        for id in [first_id(&game, plot) + 6, u32::MAX] {
            assert!(!try_with(&mut game, &|_, _, input| {
                input.action = Some(Action::Shear(id));
            }));
        }
        // Not in a row.
        for step in 0..100 {
            let mut input = aim(&mut game, &ann, plot, 0);
            if step % 39 == 38 {
                input.action = None;
            }
            ann.send(input);
            game.simulation.step();
            ann.read();
        }
        assert!(!is_shorn(&game));

        ann.send(DOWN);

        // Nor with full hands.
        game.give(&ann, &[("stone", 999)]);
        assert_eq!(shear(&mut game, &mut ann, plot, 0), None);
        assert_eq!(ann.refusal.take(), Some(Refusal::InventoryFull));
        game.give(&ann, &[("stone", 996)]);
        ann.send(DOWN);
        assert_eq!(shear(&mut game, &mut ann, plot, 0), Some(40));
    }

    /// A floor high above the plot, with a wall one block thick 2 blocks to the east of this place.
    fn build_wall(game: &mut Game, plot: PlotPos) -> (BlockPos, Vec<BlockPos>) {
        let stone = game.number("stone");
        let place = beside(ground_of(plot), 16, 99, 16);
        let floor = (-8..8).flat_map(|x| (-8..8).map(move |z| (x, z)));
        for (x, z) in floor {
            let floor = beside(place, x, -1, z);
            game.simulation.world.set_block(floor, stone);
        }
        let wall = (-3..4).flat_map(|z| (0..4).map(move |y| beside(place, 2, y, z)));
        let wall: Vec<_> = wall.collect();
        for block in &wall {
            game.simulation.world.set_block(*block, stone);
        }
        (place, wall)
    }

    /// Lets one animal walk now, and the others stay.
    fn start_walk(game: &mut Game, plot: PlotPos, walk: Walk) {
        let now = game.simulation.steps;
        game.simulation.herds.keep_still();
        let animals = herd(game, plot);
        (animals[0].walk, animals[0].started) = (walk, now);
    }

    #[test]
    fn nobody_shears_through_a_wall() {
        let mut game = Game::start();
        let (mut ann, plot) = join_at_herd(&mut game, "Ann");
        let (place, wall) = build_wall(&mut game, plot);
        let id = first_id(&game, plot);
        let behind_wall = [4.0, 0.0, 0.5];
        let mut shear_west = |game: &mut Game, count: u32| {
            let position = [place.x(), place.y(), place.z()].map(f64::from);
            for _ in 0..count {
                let position = [0, 1, 2].map(|axis| position[axis] + behind_wall[axis]);
                stand_at(game, &ann, position);
                ann.send(Input {
                    action: Some(Action::Shear(id)),
                    yaw: -std::f64::consts::FRAC_PI_2,
                    pitch: -0.25,
                    ..DOWN
                });
                game.simulation.step();
                ann.read();
            }
            game.simulation.herds.is_any_shorn()
        };
        // It comes to the wall and turns there, and then stands with its side to it.
        let turning = [(0, 0), (1, 0), (1, 1), (1, 2)].map(|(x, z)| beside(place, x, 0, z));
        let turning = Walk::new(turning.into(), Facing::South).unwrap();
        start_walk(&mut game, plot, turning);
        assert!(!shear_west(&mut game, 100));
        let standing = Walk::standing(beside(place, 1, 0, 0), Facing::South);
        start_walk(&mut game, plot, standing);
        assert!(!shear_west(&mut game, 60));
        // It is the wall that is in the way.
        for block in wall {
            game.simulation.world.set_block(block, AIR);
        }
        assert!(shear_west(&mut game, 40));

        // Not even if it looked into the wall, where its head reaches far.
        build_wall(&mut game, plot);
        let into_wall = Walk::standing(beside(place, 1, 0, 0), Facing::East).at(0.0);
        let eye = [4.0, 0.6, 0.5];
        let from = [place.x(), place.y(), place.z()].map(f64::from);
        let eye = [0, 1, 2].map(|axis| from[axis] + eye[axis]);
        let sees = |game: &Game| {
            let west = -std::f64::consts::FRAC_PI_2;
            game.simulation.sees_animal(eye, [west, 0.0], &into_wall)
        };
        assert!(!sees(&game));
        for (y, z) in (0..4).flat_map(|y| (-3..4).map(move |z| (y, z))) {
            (game.simulation.world).set_block(beside(place, 2, y, z), AIR);
        }
        assert!(sees(&game));
    }

    #[test]
    fn whoever_sees_an_animal_in_the_client_can_shear_it() {
        let mut game = Game::start();
        let (_, plot) = join_at_herd(&mut game, "Ann");
        let stone = game.number("stone");
        let middle = beside(ground_of(plot), 16, 99, 16);
        let mut random = Random::from_text("sight");
        // First at the edge of a ledge 2 blocks high, and then among random blocks.
        for scene in 0..100 {
            let columns = (-6..=6).flat_map(|x| (-6..=6).map(move |z| (x, z)));
            for (x, z) in columns {
                let height = match scene {
                    0 if x <= 0 => 2,
                    0 => 0,
                    _ if (x, z) == (0, 0) => 0,
                    _ => random.pick(&[0, 0, 0, 1, 2, 3]),
                };
                for y in -1..4 {
                    let block = if y < height { stone } else { AIR };
                    (game.simulation.world).set_block(beside(middle, x, y, z), block);
                }
            }
            let place = beside(middle, 0, if scene == 0 { 2 } else { 0 }, 0);
            let mut seen = 0;
            for _ in 0..2000 {
                let animal = Walk::standing(place, random.pick(&Facing::ALL)).at(0.0);
                let mut near = |at: f64, reach: f32| at + f64::from(random.between(-reach, reach));
                let [x, y, z] = animal.position;
                let eye = [near(x, 4.0), near(y + 0.5, 2.0), near(z, 4.0)];
                let to = [near(x, 1.0), near(y + 0.5, 0.6), near(z, 1.0)];
                let [east, up, south] = [0, 1, 2].map(|axis| to[axis] - eye[axis]);
                let look = [east.atan2(-south), up.atan2(east.hypot(south))];
                let simulation = &game.simulation;
                let block_at = |pos| simulation.world.block(pos);
                let rules = &simulation.rules;
                let client = rules.sees_animal(eye, look[0], look[1], &animal, 0.0, block_at);
                if client.is_some() {
                    seen += 1;
                    let server = simulation.sees_animal(eye, look, &animal);
                    assert!(
                        server,
                        "scene {scene}: from {eye:?} along {look:?} {animal:?}"
                    );
                }
            }
            assert!(scene > 0 || seen > 100, "{seen}");
        }
    }

    #[test]
    fn an_animal_that_is_shorn_at_a_wall_does_not_look_into_it() {
        let mut game = Game::start();
        let (mut ann, plot) = join_at_herd(&mut game, "Ann");
        let (mut ben, _) = join_at_herd(&mut game, "Ben");
        let (place, _) = build_wall(&mut game, plot);
        let turning = [(0, 0), (1, 0), (1, 1), (1, 2)].map(|(x, z)| beside(place, x, 0, z));
        let turning = Walk::new(turning.into(), Facing::South).unwrap();
        start_walk(&mut game, plot, turning);
        // On its way to the wall.
        (0..8).for_each(|_| game.simulation.step());
        for _ in 0..40 {
            assert!(!game.simulation.herds.is_any_shorn());
            // From a side without the wall.
            let input = aim(&mut game, &ann, plot, 0);
            ann.send(input);
            game.simulation.step();
            ann.read();
        }
        assert!(game.simulation.herds.is_any_shorn());

        let walk = herd(&mut game, plot)[0].walk.clone();
        assert_eq!(walk.end(), beside(place, 1, 0, 0));
        assert_ne!(walk.facing(), Facing::East);
        catch_up(&mut game, &mut [&mut ann, &mut ben]);
        let id = first_id(&game, plot);
        for client in [&ann, &ben] {
            assert_eq!(client.animals[&id].facing, walk.facing() as u32);
            assert_eq!(feet(&client.animals[&id]), walk.end());
        }
    }

    #[test]
    fn only_who_may_change_the_land_shears_its_animals() {
        let mut game = Game::start();
        let (mut ann, plot) = join_at_herd(&mut game, "Ann");
        let (mut ben, _) = join_at_herd(&mut game, "Ben");
        let mut estate = Estate {
            plots: vec![plot],
            ..Estate::default()
        };
        game.simulation.plots.set("Ann".to_owned(), estate.clone());

        assert_eq!(shear(&mut game, &mut ben, plot, 0), None);
        assert_eq!(ben.refusal.take(), Some(Refusal::NotYourLand));
        assert!(game.carried(&ben).is_empty());
        assert_eq!(shear(&mut game, &mut ann, plot, 0), Some(40));
        estate.allowed.insert("Ben".to_owned());
        game.simulation.plots.set("Ann".to_owned(), estate);
        assert_eq!(shear(&mut game, &mut ben, plot, 1), Some(40));
    }

    fn ground_of(plot: PlotPos) -> BlockPos {
        BlockPos::new(
            (plot.x() * PLOT_SIZE) as i32,
            1,
            (plot.z() * PLOT_SIZE) as i32,
        )
        .unwrap()
    }

    /// Checks that every animal stands on something, not in a block, and in its plot.
    fn assert_all_have_room(game: &mut Game, client: &mut Client, plot: PlotPos) {
        game.simulation.step();
        client.read();
        let first = first_id(game, plot);
        for number in 0..6 {
            let place = herd(game, plot)[number as usize].walk.end();
            assert_eq!(place.plot(), plot);
            assert_eq!(feet(&client.animals[&(first + number)]), place);
            let is_solid = |by: i32| {
                let block = Some(game.block(beside(place, 0, by, 0)));
                game.simulation.spaces.is_solid(block)
            };
            assert!(is_solid(-1) && !is_solid(0) && !is_solid(1), "{place:?}");
        }
    }

    #[test]
    fn animals_make_room_for_what_is_built_and_dug() {
        let mut game = Game::start();
        let (mut ann, plot) = join_at_herd(&mut game, "Ann");
        let stone = game.number("stone");
        // In the feet, in the head, and out from under an animal.
        for (by, block) in [(0, stone), (1, stone), (-1, AIR)] {
            for number in 0..6 {
                let place = herd(&mut game, plot)[number].walk.end();
                game.simulation.change_block(beside(place, 0, by, 0), block);
                let moved = herd(&mut game, plot)[number].walk.end();
                assert_ne!(moved, place);
                let away = moved.x().abs_diff(place.x()) + moved.z().abs_diff(place.z());
                assert!(away <= 8, "{place:?} to {moved:?}");
                assert_all_have_room(&mut game, &mut ann, plot);
            }
        }

        // Walls on all sides, with the animal in the one free place.
        let place = herd(&mut game, plot)[0].walk.end();
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for y in 0..3 {
                game.simulation.change_block(beside(place, x, y, z), stone);
            }
        }
        assert_ne!(herd(&mut game, plot)[0].walk.end(), place);
        assert_all_have_room(&mut game, &mut ann, plot);

        // All of the plot is full.
        let start = ground_of(plot);
        let ground = |game: &Game, x: u32, z: u32| game.simulation.world.generator.ground(x, z);
        let highest = (0..32 * 32).map(|i| ground(&game, start.x() + i % 32, start.z() + i / 32));
        let top = highest.max().unwrap() as i32 + 4;
        for y in 1..=top {
            for i in 0..32 * 32 {
                let pos = beside(start, i % 32, y - 1, i / 32);
                if game.block(pos) == AIR {
                    game.simulation.change_block(pos, stone);
                }
            }
        }
        assert_all_have_room(&mut game, &mut ann, plot);
        assert!((0..6).all(|n| herd(&mut game, plot)[n].walk.end().y() as i32 > top));
        assert!(top < WORLD_HEIGHT as i32);
        // They still walk, up there.
        let before: Vec<_> = (0..6)
            .map(|n| herd(&mut game, plot)[n].walk.end())
            .collect();
        (0..30 * TICKS_PER_SECOND).for_each(|_| {
            game.simulation.step();
            ann.read();
        });
        catch_up(&mut game, &mut [&mut ann]);
        let after: Vec<_> = (0..6)
            .map(|n| herd(&mut game, plot)[n].walk.end())
            .collect();
        assert_ne!(before, after);
        assert_all_have_room(&mut game, &mut ann, plot);
    }

    #[test]
    fn shorn_animals_and_the_time_are_saved() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("world.db");
        let mut game = Game::open(&path);
        let (mut ann, plot) = join_at_herd(&mut game, "Ann");
        assert_eq!(shear(&mut game, &mut ann, plot, 4), Some(40));
        let due = game.simulation.herds.shorn[&(plot, 4)];
        // What is carried and what is shorn are written together.
        game.wait_until_saved();
        game.kill();

        let mut game = Game::open(&path);
        assert_eq!(game.simulation.herds.shorn[&(plot, 4)], due);
        let (mut ann, _) = join_at_herd(&mut game, "Ann");
        assert_eq!(game.carried(&ann), [("fiber".to_owned(), 4)]);
        assert!(ann.animals[&(first_id(&game, plot) + 4)].regrows > 0);
        // While an animal waits, time is saved also if nothing else happens.
        ann.read();
        let start = game.simulation.steps;
        for _ in 0..2 * STEPS_PER_TIME_SAVE {
            game.simulation.step();
            ann.read();
        }
        game.kill();
        let mut game = Game::open(&path);
        assert!(game.simulation.steps > start);

        // The wool comes back also when nobody is there.
        game.simulation.steps = due - 1;
        game.simulation.step();
        assert!(!game.simulation.herds.is_any_shorn());
        game.wait_until_saved();
        game.kill();
        assert!(!Game::open(&path).simulation.herds.is_any_shorn());
    }

    /// Only meaningful in a release build:
    /// `cargo test -p game-server --release --lib herds -- --ignored --nocapture`
    #[test]
    #[ignore = "measures speed, so it needs a release build and an idle machine"]
    fn all_herds_move_fast() {
        let mut game = Game::start();
        let plots = game.simulation.world.generator.herds().to_vec();
        let mut idle = game.join("idle");
        game.load(&mut idle);
        let mut clients: Vec<_> = plots
            .iter()
            .map(|plot| {
                let mut client = game.join(&format!("at {} {}", plot.x(), plot.z()));
                let [x, z] = [plot.x(), plot.z()].map(|at| at * PLOT_SIZE + PLOT_SIZE / 2);
                let y = game.simulation.world.generator.ground(x, z) + 1;
                stand_at(&mut game, &client, [x, y, z].map(f64::from));
                let land = plot.x() as i32;
                game.wait_until("the land", |_| {
                    client.read();
                    client.columns.contains(&(land, plot.z() as i32))
                });
                client
            })
            .collect();
        // Until nothing but the animals changes.
        for _ in 0..400 {
            game.simulation.step();
            clients.iter_mut().for_each(Client::read);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(game.simulation.herds.animals.len(), plots.len());
        let mut measure = |what: &str, act: &mut dyn FnMut(&mut Game)| {
            let mut times = Vec::new();
            for _ in 0..4000 {
                let start = std::time::Instant::now();
                act(&mut game);
                times.push(start.elapsed());
                clients.iter_mut().for_each(Client::read);
            }
            times.sort_unstable();
            let [median, late, worst] = [2000, 3960, 3999].map(|at| times[at]);
            println!("{what}: median {median:?}, 99% {late:?}, worst {worst:?}");
        };
        measure("a step with 13 players and all herds", &mut |game| {
            game.simulation.step()
        });
        measure("the animals alone", &mut |game| {
            game.simulation.steps += 1;
            game.simulation.move_animals();
        });
        measure(
            "the animals alone, all choosing a way at once",
            &mut |game| {
                for herd in game.simulation.herds.animals.values_mut() {
                    herd.animals.iter_mut().for_each(|animal| animal.next = 0);
                }
                game.simulation.steps += 1;
                game.simulation.move_animals();
            },
        );
    }
}
