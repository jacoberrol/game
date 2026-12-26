//! Who owns which land, and who may change it.
//!
//! Players are known by name, as everywhere in a world.

use std::collections::{BTreeSet, HashMap};

use serde::Deserialize;

use crate::PLOT_SIZE;
use crate::position::{BlockPos, PlotPos};

/// The numbers in `data/plots.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    spawn_distance: u32,
    plots_per_player: usize,
    allowed_per_player: usize,
}

impl Settings {
    /// Parses and checks the text of `plots.toml`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let settings: Self =
            toml::from_str(text).map_err(|error| format!("invalid plot settings: {error}"))?;
        for (name, value, most) in [
            ("spawn_distance", settings.spawn_distance as usize, 16),
            ("plots_per_player", settings.plots_per_player, 1000),
            ("allowed_per_player", settings.allowed_per_player, 100),
        ] {
            if value > most {
                return Err(format!(
                    "invalid plot settings: {name} must be at most {most}"
                ));
            }
        }
        Ok(settings)
    }
}

/// What belongs to one player.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Estate {
    /// The first is the home plot.
    pub plots: Vec<PlotPos>,
    /// Who else may change these plots, by name. Kept also without any plot.
    pub allowed: BTreeSet<String>,
}

/// Why nothing about a player's land changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlotError {
    /// The plot already belongs to someone.
    Taken,
    NearSpawn,
    /// Someone else stands on it.
    Occupied,
    /// The player has as many plots as allowed.
    TooManyPlots,
    /// No plot of the player has a side in common with it.
    Apart,
    NotOwned,
    /// The home plot is given up last.
    Home,
    /// The player allows as many people as possible.
    TooManyPeople,
}

/// The land of everyone in a world.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plots {
    /// By the name of the owner, without empty ones.
    estates: HashMap<String, Estate>,
}

impl Plots {
    /// Replaces everything that belongs to a player.
    pub fn set(&mut self, owner: String, estate: Estate) {
        if estate == Estate::default() {
            self.estates.remove(&owner);
        } else {
            self.estates.insert(owner, estate);
        }
    }

    pub fn estate(&self, owner: &str) -> Option<&Estate> {
        self.estates.get(owner)
    }

    /// Everyone who has an estate.
    pub fn owners(&self) -> impl Iterator<Item = &str> {
        self.estates.keys().map(String::as_str)
    }

    /// Who owns a plot, and what else belongs to them. `None` if it is open to all.
    pub fn owner(&self, plot: PlotPos) -> Option<(&str, &Estate)> {
        let mut estates = self.estates.iter();
        let (owner, estate) = estates.find(|(_, estate)| estate.plots.contains(&plot))?;
        Some((owner, estate))
    }

    /// Whether a player may dig or place a block here, open a door or use a storage. For a block
    /// that is placed, this is about its own place, and not about the block it is placed on.
    pub fn may_change(&self, player: &str, block: BlockPos) -> bool {
        self.owner(block.plot())
            .is_none_or(|(owner, estate)| owner == player || estate.allowed.contains(player))
    }

    /// Gives a plot to a player. `spawn` is the plot where new players start, and `others` has the
    /// positions of all players but this one.
    pub fn claim(
        &mut self,
        settings: &Settings,
        spawn: PlotPos,
        player: &str,
        plot: PlotPos,
        others: &[[f64; 3]],
    ) -> Result<(), PlotError> {
        let away = |other: PlotPos| (plot.x().abs_diff(other.x()), plot.z().abs_diff(other.z()));
        let (x, z) = away(spawn);
        let is_on_plot = |[x, _, z]: &[f64; 3]| {
            let along = |value: f64| (value / f64::from(PLOT_SIZE)).floor() as i32;
            PlotPos::new(along(*x), along(*z)) == Some(plot)
        };
        let own = self.estate(player).map_or(&[][..], |own| &own.plots);
        if self.owner(plot).is_some() {
            Err(PlotError::Taken)
        } else if x.max(z) <= settings.spawn_distance {
            Err(PlotError::NearSpawn)
        } else if others.iter().any(is_on_plot) {
            Err(PlotError::Occupied)
        } else if own.len() >= settings.plots_per_player {
            Err(PlotError::TooManyPlots)
        } else if !own.is_empty() && !own.iter().any(|&own| matches!(away(own), (0, 1) | (1, 0))) {
            Err(PlotError::Apart)
        } else {
            let estate = self.estates.entry(player.to_owned()).or_default();
            estate.plots.push(plot);
            Ok(())
        }
    }

    /// Opens a plot to all again, with everything that stands on it.
    pub fn give_up(&mut self, player: &str, plot: PlotPos) -> Result<(), PlotError> {
        let mut estate = self.estate(player).cloned().unwrap_or_default();
        let index = (estate.plots.iter()).position(|&own| own == plot);
        let index = index.ok_or(PlotError::NotOwned)?;
        if index == 0 && estate.plots.len() > 1 {
            return Err(PlotError::Home);
        }
        estate.plots.remove(index);
        self.set(player.to_owned(), estate);
        Ok(())
    }

    /// Lets someone change all land of a player, or no longer. Returns whether that is new. Players
    /// never have to allow themselves.
    pub fn allow(
        &mut self,
        settings: &Settings,
        player: &str,
        name: &str,
        allowed: bool,
    ) -> Result<bool, PlotError> {
        let mut estate = self.estate(player).cloned().unwrap_or_default();
        if name == player || estate.allowed.contains(name) == allowed {
            return Ok(false);
        }
        if !allowed {
            estate.allowed.remove(name);
        } else if estate.allowed.len() < settings.allowed_per_player {
            estate.allowed.insert(name.to_owned());
        } else {
            return Err(PlotError::TooManyPeople);
        }
        self.set(player.to_owned(), estate);
        Ok(true)
    }
}
