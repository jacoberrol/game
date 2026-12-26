//! Plays over connections as players have them on the internet, with others around.

use std::f64::consts::TAU;

use super::*;

/// The added round trip is 100 ms, and up to 150 ms with the variation.
const HOME: Line = Line {
    delay: Duration::from_millis(50),
    variation: Duration::from_millis(25),
    bytes_per_second: Some(5_000_000 / 8),
};
const TOO_SLOW: Line = Line {
    bytes_per_second: Some(256_000 / 8),
    ..HOME
};

/// Everyone on the server besides the player behind the line.
const WALKERS: u32 = 9;
const BUILDERS: u32 = 10;

/// Lets others join `server` directly, who walk and build until the task ends.
fn start_crowd(server: SocketAddr) -> JoinSet<()> {
    let mut crowd = JoinSet::new();
    for number in 0..WALKERS {
        crowd.spawn(walk_in_circles(server, number));
    }
    for number in 0..BUILDERS {
        crowd.spawn(build(server, number));
    }
    crowd
}

/// Walks away, so that nobody stands where the player builds, and then in circles.
async fn walk_in_circles(server: SocketAddr, number: u32) {
    let url = format!("ws://{server}/play");
    let name = format!("walker {number}");
    let (mut connection, _) = network::connect(&url, &name, &Login::None).await.unwrap();
    let mut steps = tokio::time::interval(Duration::from_millis(50));
    let mut last_number = 0_u32;
    loop {
        tokio::select! {
            message = network::next_message(&mut connection) => drop(message.unwrap()),
            _ = steps.tick() => {
                last_number += 1;
                // Away for 4 seconds.
                let turned = f64::from(last_number.max(80) - 80) / 30.0;
                let input = client_message::Message::Input(game_proto::Input {
                    number: last_number.into(),
                    forward: 1.0,
                    jump: true,
                    yaw: f64::from(number) * TAU / f64::from(WALKERS) + turned,
                    ..Default::default()
                });
                network::send(&mut connection, input).await.unwrap();
            }
        }
    }
}

/// Walks away, so that the ground under the player stays, and then digs and places the same block
/// again and again.
async fn build(server: SocketAddr, number: u32) {
    let mut session = join(server, &format!("builder {number}"));
    play_until(&mut session, "land for a builder", can_walk).await;
    let ahead = Input {
        yaw: f64::from(number) * TAU / f64::from(BUILDERS),
        pitch: -0.7,
        ..Input::default()
    };
    let away = Input {
        forward: 1.0,
        jump: true,
        ..ahead
    };
    let start = Instant::now();
    loop {
        session.receive();
        let now = Instant::now();
        if now - start < Duration::from_secs(4) {
            session.tick(now, away, Hands::default());
        } else {
            let game = session.game.as_ref().unwrap();
            let item = game.inventory.counts().next();
            let place = item.and_then(|(item, _)| game.numbers.number(item));
            let dig = place.is_none();
            let hands = Hands {
                dig,
                place,
                ..Hands::default()
            };
            session.tick(now, ahead, hands);
        }
        sleep(Duration::from_millis(5)).await;
    }
}

/// What a player behind the line notices.
#[derive(Debug, Default)]
struct Measured {
    /// The longest time between two positions.
    gap: Duration,
    /// The most inputs that waited for an answer at once.
    waiting: usize,
    /// The largest correction, in blocks.
    correction: f64,
    /// The land that the player has at the end.
    columns: usize,
}

impl Measured {
    /// Walks back and forth for a while.
    async fn walking(session: &mut Session, time: Duration) -> Self {
        let mut measured = Self::default();
        let start = Instant::now();
        let mut last = start;
        session.game.as_mut().unwrap().corrections.clear();
        while start.elapsed() < time {
            session.receive();
            assert_eq!(session.message(Instant::now()), None);
            let now = Instant::now();
            let game = session.game.as_mut().unwrap();
            measured.waiting = measured.waiting.max(game.prediction.waiting());
            if !game.corrections.is_empty() {
                let largest = game.corrections.drain(..).fold(0.0, f64::max);
                measured.correction = measured.correction.max(largest);
                measured.gap = measured.gap.max(now - last);
                last = now;
            }
            let input = Input {
                forward: 1.0,
                yaw: start.elapsed().as_secs() as f64 * TAU / 2.0,
                ..Input::default()
            };
            session.tick(now, input, Hands::default());
            sleep(Duration::from_millis(5)).await;
        }
        measured.gap = measured.gap.max(last.elapsed());
        measured.columns = session.game.as_ref().unwrap().terrain.columns();
        measured
    }
}

/// Joins `server` behind a line, once the crowd is there, and waits until the player can walk.
async fn join_behind(line: Line, server: SocketAddr) -> Session {
    sleep(Duration::from_secs(2)).await;
    let (listener, address) = listen().await;
    start_line(listener, server, line);
    let start = Instant::now();
    let mut session = join(address, "Ann");
    play_until(&mut session, "land", can_walk).await;
    println!("can walk after {:.1?}", start.elapsed());
    session
}

#[tokio::test(flavor = "multi_thread")]
async fn walking_digging_placing_and_crafting_work_from_home() {
    let folder = tempfile::TempDir::new().unwrap();
    let world = folder.path().join("test.world");
    let (address, stop) = start_saving_server(&world).await;
    let mut session = join(address, "Ann");
    play_until(&mut session, "the welcome", |session| {
        session.game.is_some()
    })
    .await;
    drop(session);
    stop().await;
    let file = rusqlite::Connection::open(&world).unwrap();
    let give = "INSERT INTO inventories SELECT 'Ann', number, 5 FROM items WHERE id = 'wood'";
    assert_eq!(file.execute(give, []).unwrap(), 1);
    file.close().unwrap();
    let (server, stop) = start_saving_server(&world).await;
    let crowd = start_crowd(server);
    let mut session = join_behind(HOME, server).await;
    let everyone = (1 + WALKERS + BUILDERS) as usize;
    assert_eq!(everyone, 20);
    play_until(&mut session, "everyone", |session| {
        session.game.as_ref().unwrap().names.len() == everyone
    })
    .await;

    let walk = Walk::around(&mut session).await;
    println!("walking: off by {}", walk.largest_correction());
    assert!(walk.largest_correction() < 0.001, "{walk:?}");
    Walk::settle(&mut session).await;

    // Each of these happens once, and after it is told, nothing more comes.
    session.game.as_mut().unwrap().corrections.clear();
    let counts = |session: &Session| -> HashMap<String, u32> {
        let counts = session.game.as_ref().unwrap().inventory.counts();
        counts
            .map(|(item, count)| (item.to_owned(), count))
            .collect()
    };
    let ahead = Input {
        pitch: -0.7,
        ..Input::default()
    };
    let game = session.game.as_ref().unwrap();
    let eye = game.movement.eye(game.prediction.body().position);
    let target = game.target(eye.into(), ahead.yaw, ahead.pitch).unwrap();
    let kind = game.terrain.block(target.block);
    let planks = (game.catalog.recipes().iter()).position(|recipe| recipe.output.item == "planks");
    let number = game.numbers.number("planks");
    let block = |session: &Session, pos| session.game.as_ref().unwrap().terrain.block(pos);

    let craft = Hands {
        craft: Some(Craft {
            recipe: planks.unwrap() as u32,
            times: 1,
        }),
        ..Hands::default()
    };
    let start = Instant::now();
    hold(&mut session, ahead, craft, |session| {
        counts(session).contains_key("planks")
    })
    .await;
    println!("crafting: {:.0?}", start.elapsed());
    let place = Hands {
        place: number,
        ..Hands::default()
    };
    let front = target.in_front().unwrap();
    let start = Instant::now();
    let is_placed = |session: &Session| block(session, front) == number;
    hold(&mut session, ahead, place, is_placed).await;
    println!("placing: {:.0?}", start.elapsed());
    Walk::go(
        &mut Walk::default(),
        &mut session,
        ahead,
        Duration::from_millis(500),
    )
    .await;
    let expected =
        |wood, planks| HashMap::from([("wood".to_owned(), wood), ("planks".to_owned(), planks)]);
    assert_eq!(counts(&session), expected(4, 3));

    let is_gone = |session: &Session| block(session, front) == Some(AIR);
    let steps = (session.game.as_ref().unwrap().dig_steps(front)).unwrap();
    let (time, _) = hold(&mut session, ahead, DIG, is_gone).await;
    let late = time.as_secs_f64() - f64::from(steps) * 0.05;
    println!("digging: {late:.2} s later than without a delay");
    assert!((0.0..0.6).contains(&late), "{late}");
    let mut after = Walk::default();
    after
        .go(&mut session, ahead, Duration::from_millis(500))
        .await;
    assert_eq!(counts(&session), expected(4, 4));
    // The one behind it is still there.
    assert_eq!(block(&session, target.block), kind);
    assert!(after.largest_correction() < 0.001, "{after:?}");
    drop((session, crowd));
    stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn over_a_slow_connection_land_is_late_and_positions_are_not() {
    let server = start_server().await;
    let _crowd = start_crowd(server);
    let mut session = join_behind(TOO_SLOW, server).await;
    let columns = session.game.as_ref().unwrap().terrain.columns();

    let measured = Measured::walking(&mut session, Duration::from_secs(5)).await;

    println!("{measured:?}");
    assert!(measured.gap < Duration::from_secs(1), "{measured:?}");
    // Steps of 50 ms.
    assert!(measured.waiting < 25, "{measured:?}");
    assert!(measured.correction < 0.001, "{measured:?}");
    // It was still arriving, all the time.
    let arrived = measured.columns - columns;
    assert!((20..200).contains(&arrived), "{arrived}");
}

/// Prints what a player notices until all land is there and for some time after that. Each of
/// these tests takes over a minute:
/// `cargo test -p game-client for_long -- --ignored --nocapture --test-threads 1`
async fn play_for_long(line: Line) {
    let server = start_server().await;
    let _crowd = start_crowd(server);
    let mut session = join_behind(line, server).await;
    for part in 1..=10 {
        // Even, so that the player ends where they started and never gets to where others build.
        // Someone who changes a block right there does cause a correction.
        let measured = Measured::walking(&mut session, Duration::from_secs(6)).await;
        println!("{:3} s: {measured:?}", part * 6);
        assert!(measured.gap < Duration::from_secs(1), "{measured:?}");
        assert!(measured.correction < 0.001, "{measured:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute"]
async fn from_home_for_long() {
    play_for_long(HOME).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute"]
async fn from_far_away_for_long() {
    let delay = Duration::from_millis(150);
    play_for_long(Line { delay, ..HOME }).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute"]
async fn over_one_megabit_for_long() {
    let bytes_per_second = Some(1_000_000 / 8);
    let line = Line {
        bytes_per_second,
        ..HOME
    };
    play_for_long(line).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute"]
async fn over_a_slow_connection_for_long() {
    play_for_long(TOO_SLOW).await;
}

/// Passes everything on until `silence`. From then on, the connections so far stay open and
/// carry nothing, and new ones work.
fn start_fading_relay(listener: TcpListener, server: SocketAddr, silence: watch::Receiver<bool>) {
    tokio::spawn(async move {
        let mut connections = JoinSet::new();
        while let Ok((mut player, _)) = listener.accept().await {
            let mut server = TcpStream::connect(server).await.unwrap();
            let mut silence = silence.clone();
            silence.mark_unchanged();
            connections.spawn(async move {
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut player, &mut server) => {}
                    _ = silence.changed() => std::future::pending().await,
                }
            });
        }
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_that_goes_silent_is_noticed_and_joined_again() {
    let server = start_server().await;
    let (listener, address) = listen().await;
    let (silence, silent) = watch::channel(false);
    start_fading_relay(listener, server, silent);
    let mut ben = join(server, "Ben");
    let mut ann = join(address, "Ann");
    play_until(&mut ann, "land", can_walk).await;

    silence.send_replace(true);
    let start = Instant::now();
    let lost = |session: &Session| title(session) == "Connection lost";
    play_until(&mut ann, "losing the connection", lost).await;

    let waited = start.elapsed().as_secs_f64();
    assert!((4.0..8.0).contains(&waited), "{waited}");
    let lines = ann.message(Instant::now()).unwrap().lines.join("\n");
    assert!(lines.contains("nothing from the server for 5s"), "{lines}");
    assert!(lines.contains("Trying again in 1 s"), "{lines}");
    // The server does not know yet that the first connection is dead, and lets Ann in anyway.
    play_until(&mut ann, "joining again", can_walk).await;
    play_until(&mut ben, "Ann once", |ben| {
        let names = ben.game.iter().flat_map(|game| game.names.values());
        names.filter(|name| *name == "Ann").count() == 1
    })
    .await;
    let mut names = ann.game.as_ref().unwrap().names.iter();
    let own_id = *names.find(|(_, name)| *name == "Ann").unwrap().0;
    play_until(&mut ben, "the new Ann", |ben| {
        ben.game.as_ref().unwrap().names.contains_key(&own_id)
    })
    .await;
}
