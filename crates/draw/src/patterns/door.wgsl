// `a`, `b`: two colors of boards. `c`: the handle and hinges.

fn door(place: Place) -> Paint {
    // Along each board, and at another place in the grain for each.
    let along = (place.face - 0.5) * board_size(place) + board_random(place) * 17.0;
    return fitted_board(place, along);
}
