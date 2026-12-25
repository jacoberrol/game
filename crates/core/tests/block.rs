use game_core::block::{BlockState, Facing, MAX_ITEM_NUMBER};

/// These values are saved in worlds, so they can never change.
#[test]
fn values_are_stable() {
    for (value, number, facing, open) in [
        (0, 0, Facing::South, false),
        (7, 7, Facing::South, false),
        (8190, 8190, Facing::South, false),
        (0x2007, 7, Facing::East, false),
        (0x4007, 7, Facing::North, false),
        (0x6007, 7, Facing::West, false),
        (0x8007, 7, Facing::South, true),
        (0xffff, 8191, Facing::West, true),
    ] {
        let state = BlockState {
            number,
            facing,
            open,
        };
        assert_eq!(BlockState::of(value), state);
        assert_eq!(state.value(), value);
    }
}

#[test]
fn every_value_survives_being_split() {
    for value in 0..=u16::MAX {
        assert_eq!(BlockState::of(value).value(), value);
    }
}

/// So a world without doors and turned blocks means the same as before there were any.
#[test]
fn a_plain_item_number_is_that_block() {
    for number in 0..=MAX_ITEM_NUMBER {
        let state = BlockState::of(number);
        assert_eq!((state.number, state.open), (number, false));
        assert_eq!(state.facing, Facing::South);
    }
    assert!(BlockState::of(u16::MAX).number > MAX_ITEM_NUMBER);
}
