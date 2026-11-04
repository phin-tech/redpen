//! The app's database (`redpen_core::database`), opened once at launch: `data.sqlite` beside the settings,
//! or in memory for captures, so a frame never touches anyone's data.

use gpui_kit::*;
use jiff::Timestamp;
use redpen_core::database::Database;

use crate::settings;

struct Data(Option<Database>);

impl Global for Data {}

pub fn init(cx: &mut App) {
    let opened = match settings::file("data.sqlite") {
        Some(path) => Database::open(&path),
        None => Database::in_memory(),
    };
    let database = opened
        .inspect_err(|error| tracing::error!("no database: {error}"))
        .ok();
    cx.set_global(Data(database));
}

/// Notes what the tally is now.
pub fn record(count: u32, cx: &App) {
    let Some(Data(Some(database))) = cx.try_global::<Data>() else {
        return;
    };
    if let Err(error) = database.record(count, Timestamp::now()) {
        tracing::warn!("not recorded: {error}");
    }
}
