use game_core::plots::{Estate, PlotError, Plots, Settings};
use game_core::position::{BlockPos, PlotPos};

const TEXT: &str = include_str!("../../../data/plots.toml");
/// Far from the claims in these tests.
const SPAWN: (i32, i32) = (32, 31);

fn plot((x, z): (i32, i32)) -> PlotPos {
    PlotPos::new(x, z).unwrap()
}

fn settings(plots: u32, people: u32) -> Settings {
    let text =
        format!("spawn_distance = 1\nplots_per_player = {plots}\nallowed_per_player = {people}");
    Settings::parse(&text).unwrap()
}

/// Claims without anyone else near.
fn claim(plots: &mut Plots, player: &str, at: (i32, i32)) -> Result<(), PlotError> {
    plots.claim(&settings(4, 2), plot(SPAWN), player, plot(at), &[])
}

#[test]
fn rejects_bad_settings() {
    Settings::parse(TEXT).unwrap();
    for (from, to) in [
        ("spawn_distance = 1", "spawn_distance = 17"),
        ("spawn_distance = 1", "spawn_distance = -1"),
        ("plots_per_player = 9", "plots_per_player = 1001"),
        ("allowed_per_player = 50", "allowed_per_player = 101"),
        ("allowed_per_player = 50", ""),
        (
            "allowed_per_player = 50",
            "allowed_per_player = 50\nprice = 3",
        ),
    ] {
        assert!(TEXT.contains(from));
        assert!(Settings::parse(&TEXT.replace(from, to)).is_err(), "{to}");
    }
}

#[test]
fn only_the_owner_and_the_allowed_may_change_a_plot_up_to_its_edges() {
    let mut plots = Plots::default();
    claim(&mut plots, "Ann", (0, 5)).unwrap();
    plots.allow(&settings(4, 2), "Ann", "Ben", true).unwrap();
    // Only one way.
    claim(&mut plots, "Ben", (1, 5)).unwrap();

    let may = |player, x, y, z| plots.may_change(player, BlockPos::new(x, y, z).unwrap());
    for (x, y, z) in [(0, 0, 160), (31, 127, 160), (0, 64, 191), (31, 0, 191)] {
        assert!(may("Ann", x, y, z) && may("Ben", x, y, z));
        // Names count exactly.
        for other in ["Cid", "ann", "Ann ", ""] {
            assert!(!may(other, x, y, z), "{other} {x} {y} {z}");
        }
    }
    assert!(!may("Ann", 32, 0, 160) && may("Ben", 32, 0, 160));
    for (x, z) in [(0, 159), (0, 192), (31, 159)] {
        assert!(may("Cid", x, 50, z) && may("Ann", x, 50, z));
    }
}

#[test]
fn more_land_touches_a_side_of_the_own_until_the_limit() {
    let mut plots = Plots::default();
    claim(&mut plots, "Ann", (0, 0)).unwrap();
    claim(&mut plots, "Ben", (0, 1)).unwrap();
    // Taken by herself or by someone else, a corner, further away, and touching only Ben.
    for (at, why) in [
        ((0, 0), PlotError::Taken),
        ((0, 1), PlotError::Taken),
        ((1, 1), PlotError::Apart),
        ((2, 0), PlotError::Apart),
        ((63, 0), PlotError::Apart),
        ((0, 2), PlotError::Apart),
    ] {
        assert_eq!(claim(&mut plots, "Ann", at), Err(why), "{at:?}");
    }
    for at in [(1, 0), (1, 1), (2, 1)] {
        claim(&mut plots, "Ann", at).unwrap();
    }
    assert_eq!(
        claim(&mut plots, "Ann", (3, 1)),
        Err(PlotError::TooManyPlots)
    );
    let all = [(0, 0), (1, 0), (1, 1), (2, 1)].map(plot);
    assert_eq!(plots.estate("Ann").unwrap().plots, all);
    assert_eq!(plots.estate("Ben").unwrap().plots, [plot((0, 1))]);
}

#[test]
fn land_around_spawn_and_under_others_cannot_be_claimed() {
    let mut plots = Plots::default();
    for x in -1..=1 {
        for z in -1..=1 {
            let at = (SPAWN.0 + x, SPAWN.1 + z);
            assert_eq!(claim(&mut plots, "Ann", at), Err(PlotError::NearSpawn));
        }
    }
    claim(&mut plots, "Ann", (SPAWN.0 + 2, SPAWN.1 + 1)).unwrap();

    let mut claim_near = |others: &[[f64; 3]]| {
        plots.claim(&settings(4, 2), plot(SPAWN), "Ben", plot((5, 5)), others)
    };
    // On its first block, on its last, and high above.
    for on_it in [
        [160.0, 9.0, 160.0],
        [191.99, 9.0, 191.99],
        [170.0, 500.0, 170.0],
    ] {
        let others = [[0.0; 3], on_it];
        assert_eq!(claim_near(&others), Err(PlotError::Occupied), "{on_it:?}");
    }
    let beside = [
        [159.99, 9.0, 170.0],
        [170.0, 9.0, 192.0],
        [-5.0, 9.0, 1e300],
    ];
    claim_near(&beside).unwrap();
}

#[test]
fn the_home_plot_is_given_up_last_and_the_next_claim_is_a_new_home() {
    let mut plots = Plots::default();
    for at in [(5, 5), (5, 6), (5, 7)] {
        claim(&mut plots, "Ann", at).unwrap();
    }
    assert_eq!(plots.give_up("Ann", plot((5, 5))), Err(PlotError::Home));
    for (player, at) in [("Ann", (9, 9)), ("Ben", (5, 6)), ("Ben", (5, 5))] {
        assert_eq!(plots.give_up(player, plot(at)), Err(PlotError::NotOwned));
    }
    // Also the one between two others.
    for at in [(5, 6), (5, 7), (5, 5)] {
        plots.give_up("Ann", plot(at)).unwrap();
        assert_eq!(plots.owner(plot(at)), None);
    }
    assert_eq!(plots, Plots::default());
    claim(&mut plots, "Ann", (20, 20)).unwrap();
    claim(&mut plots, "Ben", (5, 5)).unwrap();
}

#[test]
fn people_are_allowed_up_to_a_limit_and_stay_without_land() {
    let mut plots = Plots::default();
    let mut allow = |name, allowed| plots.allow(&settings(4, 2), "Ann", name, allowed);
    // Nothing to do.
    assert_eq!(allow("Ann", true), Ok(false));
    assert_eq!(allow("Ben", false), Ok(false));
    assert_eq!(allow("Ben", true), Ok(true));
    assert_eq!(allow("Ben", true), Ok(false));
    assert_eq!(allow("Cid", true), Ok(true));
    assert_eq!(allow("Dan", true), Err(PlotError::TooManyPeople));
    assert_eq!(allow("Ben", true), Ok(false));
    assert_eq!(allow("Ben", false), Ok(true));
    assert_eq!(allow("Dan", true), Ok(true));

    claim(&mut plots, "Ann", (5, 5)).unwrap();
    plots.give_up("Ann", plot((5, 5))).unwrap();
    let kept = Estate {
        plots: Vec::new(),
        allowed: ["Cid", "Dan"].map(str::to_owned).into(),
    };
    assert_eq!(plots.estate("Ann"), Some(&kept));
}
