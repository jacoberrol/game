//! Lets a bot claim land, until the client can.

use game_core::PLOT_SIZE;
use game_proto::input::Action;
use game_proto::{Estates, Input, PlotPosition, Positions, Refused};

/// Claims each plot that the bot comes to, and prints what the server says.
pub struct Claimer {
    /// Of the bot.
    name: String,
    here: PlotPosition,
    tried: PlotPosition,
}

impl Claimer {
    pub fn new(name: String) -> Self {
        Self {
            name,
            here: PlotPosition::default(),
            tried: PlotPosition::default(),
        }
    }

    pub fn update(&mut self, positions: &Positions) {
        if let Some(position) = positions.position {
            let along = |value: f64| (value / f64::from(PLOT_SIZE)).floor() as i32;
            self.here = PlotPosition {
                x: along(position.x),
                z: along(position.z),
            };
        }
    }

    /// Adds a claim to an input that does nothing yet.
    pub fn act(&mut self, input: &mut Input) {
        if input.action.is_none() && self.here != self.tried {
            self.tried = self.here;
            let PlotPosition { x, z } = self.here;
            println!("{} claims plot {x}, {z}", self.name);
            input.action = Some(Action::ClaimPlot(self.here));
        }
    }

    pub fn estates(&self, message: &Estates) {
        for estate in message.estates.iter().filter(|e| e.owner == self.name) {
            let plots = estate.plots.iter();
            let plots: Vec<_> = plots.map(|plot| (plot.x, plot.z)).collect();
            println!(
                "{} owns the plots {plots:?} and allows {:?}",
                self.name, estate.allowed
            );
        }
    }

    pub fn refused(&self, refused: &Refused) {
        println!(
            "{} was refused: {}",
            self.name,
            refused.reason().as_str_name()
        );
    }
}
