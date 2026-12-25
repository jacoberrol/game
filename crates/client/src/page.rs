//! What is open over the view: the crafting menu or a storage.

use egui::{Context, Rect, Ui};

use crate::icons::Icons;
use crate::menu::{self, Menu};
use crate::session::Game;
use crate::storage::{self, StoragePage};
use crate::window::Controls;

pub enum Page {
    Crafting(Menu),
    Storage(StoragePage),
}

/// What [`follow`] did. The mouse has to follow that.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Nothing,
    Opened,
    Closed,
}

impl Page {
    /// Whether keys write into a field.
    pub fn is_typing(&self, context: &Context) -> bool {
        matches!(self, Self::Crafting(_)) && Menu::is_typing(context)
    }

    pub fn draw(&mut self, ui: &mut Ui, screen: Rect) {
        match self {
            Self::Crafting(menu) => menu::draw(ui, screen, menu),
            Self::Storage(page) => storage::draw(ui, screen, page),
        }
    }
}

/// Opens a page. The player stops, because the keys are for the page now.
pub fn open(page: &mut Option<Page>, new: Page, controls: &mut Controls) {
    *page = Some(new);
    controls.release();
}

/// Shows what the player carries now, and opens and closes the page of a storage when the
/// server says so.
pub fn follow(
    page: &mut Option<Page>,
    game: &mut Game,
    icons: &Icons,
    controls: &mut Controls,
) -> Change {
    if let Some(Page::Crafting(menu)) = page {
        menu.follow(icons, &game.catalog, &game.inventory);
        // The player no longer waits for it.
        game.close_storage();
        return Change::Nothing;
    }
    let Some((block, name, contents)) = game.storage() else {
        // Only a storage is left.
        return match page.take() {
            Some(_) => Change::Closed,
            None => Change::Nothing,
        };
    };
    let (catalog, numbers) = (&game.catalog, &game.numbers);
    let mut new = StoragePage::new(
        icons,
        catalog,
        numbers,
        block,
        name,
        &game.inventory,
        contents,
    );
    if let Some(Page::Storage(old)) = page {
        new.keep_choice(old);
        *old = new;
        return Change::Nothing;
    }
    open(page, Page::Storage(new), controls);
    Change::Opened
}
