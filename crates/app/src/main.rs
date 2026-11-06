//! The GPUI front end. What the app does lives in `redpen_core`.

mod about;
mod agent;
mod changes;
mod commands;
mod crash;
mod database;
mod hooks;
mod language;
mod leader;
mod logging;
mod login_item;
mod marks;
mod menu_bar;
mod menus;
mod opened;
mod palette;
mod queue;
mod restore;
#[cfg(feature = "screenshot")]
mod screenshot;
mod searches;
mod settings;
mod shortcuts;
mod theme;
mod update;
mod view;
mod welcome;
mod when;

use gpui_kit::assets::AllAssets;

// What the app shows in other languages, keyed by its English text: locales/app.toml.
rust_i18n::i18n!("locales", fallback = "en");

fn main() {
    // `"Red Pen" mcp`: the lists for agents, on stdin and stdout, with no window.
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        std::process::exit(mcp());
    }
    // `redpen queue`, `redpen diff owner/repo#1` and the rest: the same, as commands, for the Agent panel's agent.
    let words: Vec<String> = std::env::args().skip(1).collect();
    // Only its own words, so whatever else the app is launched with still opens it.
    if let Some(first) = words.first()
        && redpen_mcp::COMMANDS.contains(&first.as_str())
    {
        std::process::exit(command(&words));
    }
    let _log = logging::init();
    crash::install();
    language::choose();
    let app = gpui_kit::application().with_assets(AllAssets);
    let mut asked = opened::listen(&app);
    // The Dock icon, clicked with no window open, opens one.
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            view::open(true, cx);
        }
    });
    app.run(move |cx| {
        gpui_kit::init(cx);
        theme::init(cx);
        settings::init(cx);
        restore::init(cx);
        database::init(cx);
        queue::init(cx);
        cx.bind_keys(shortcuts::bindings());
        // The element inspector (⌥⌘I), in `just inspect` builds only.
        #[cfg(feature = "devtools")]
        gpui_devtools::init(cx);
        // After the keys are bound, since the menus show them.
        cx.set_menus(menus::menus(&settings::current(cx).searches));
        // Not while capturing frames, which must leave nothing behind.
        if !cfg!(feature = "screenshot") {
            menu_bar::start(cx);
        }
        // Not while capturing frames, which must leave nothing behind and open nothing of their own.
        if !cfg!(feature = "screenshot") {
            update::start();
        }
        // What Finder or a link asked for at launch opens instead of an empty window.
        let first = if opened::open_pending(&mut asked, cx) {
            cx.windows().first().copied()
        } else {
            view::open(true, cx)
        };
        opened::keep_opening(asked, cx);
        // Over the main window, at a first launch.
        welcome::open_if_new(cx);
        // Closing the window leaves Red Pen in the menu bar, counting.
        #[cfg(not(feature = "screenshot"))]
        cx.activate(true);
        if let Some(first) = first {
            let _ = first.update(cx, |_, window, cx| crash::tell_if_crashed(window, cx));
        }
        #[cfg(feature = "screenshot")]
        screenshot::capture(cx);
    });
}

/// Red Pen's database, for the MCP server and the commands, or why it can't be opened, said on stderr.
fn open_database() -> Option<redpen_core::database::Database> {
    let Some(path) = settings::file("data.sqlite") else {
        eprintln!("Red Pen: no home folder to find the data in");
        return None;
    };
    match redpen_core::database::Database::open(&path) {
        Ok(database) => Some(database),
        Err(error) => {
            eprintln!("Red Pen: {error}");
            None
        }
    }
}

/// Answers one of `redpen_mcp`'s commands on stdout, or says why it couldn't on stderr.
fn command(words: &[String]) -> i32 {
    let Some(database) = open_database() else {
        return 1;
    };
    match redpen_mcp::command(&database, words) {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(why) => {
            eprintln!("{why}");
            1
        }
    }
}

/// Serves Red Pen's lists to an agent from its database, until the agent hangs up.
fn mcp() -> i32 {
    let Some(database) = open_database() else {
        return 1;
    };
    match redpen_mcp::serve(&database, std::io::stdin().lock(), std::io::stdout().lock()) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("Red Pen: {error}");
            1
        }
    }
}
