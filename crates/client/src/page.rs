//! What is open over the view: the crafting menu, the inventory or a storage.

use egui::{Context, Rect, Ui};

use crate::bar::Bar;
use crate::icons::Icons;
use crate::inventory::{self, InventoryPage};
use crate::menu::{self, Menu};
use crate::session::Game;
use crate::storage::{self, StoragePage};
use crate::window::Controls;

pub enum Page {
    Crafting(Menu),
    Inventory(Box<InventoryPage>),
    Storage(StoragePage),
}

/// What the keys are for while a page is open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PageKeys {
    /// They write into a field.
    Typing,
    Inventory,
    Other,
}

/// What [`follow`] did. The mouse has to follow that.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Nothing,
    Opened,
    Closed,
}

impl Page {
    pub fn keys(&self, context: &Context) -> PageKeys {
        match self {
            Self::Storage(_) => PageKeys::Other,
            _ if menu::is_typing(context) => PageKeys::Typing,
            Self::Inventory(_) => PageKeys::Inventory,
            Self::Crafting(_) => PageKeys::Other,
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, screen: Rect) {
        match self {
            Self::Crafting(menu) => menu::draw(ui, screen, menu),
            Self::Inventory(page) => inventory::draw(ui, screen, page),
            Self::Storage(page) => storage::draw(ui, screen, page),
        }
    }
}

/// Opens a page. The player stops, because the keys are for the page now.
pub fn open(page: &mut Option<Page>, new: Page, controls: &mut Controls) {
    *page = Some(new);
    controls.release();
}

/// Shows what the player carries now, does to the bar what the player chose, and opens and closes the page of a storage when the
/// server says so.
pub fn follow(
    page: &mut Option<Page>,
    game: &mut Game,
    icons: &Icons,
    bar: &mut Bar,
    controls: &mut Controls,
) -> Change {
    if let Some(open @ (Page::Crafting(_) | Page::Inventory(_))) = page {
        match open {
            Page::Crafting(menu) => menu.follow(icons, &game.catalog, &game.inventory),
            Page::Inventory(page) => {
                page.change(bar);
                page.follow(icons, &game.catalog, &game.inventory, bar);
            }
            Page::Storage(_) => {}
        }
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
