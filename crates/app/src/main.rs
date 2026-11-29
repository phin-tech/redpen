//! The GPUI front end. What the app does lives in `redpen_core`.

mod about;
mod agent;
mod annotate;
mod apps;
mod base_compare;
mod changes;
mod cli;
mod clones;
mod commands;
mod confirm;
mod conflicts;
mod copies;
mod crash;
mod database;
mod diagram;
mod form;
mod guides;
mod history;
mod hooks;
mod language;
mod leader;
mod logging;
mod login_item;
mod marks;
mod menu_bar;
mod menus;
mod open_with;
mod opened;
mod overview;
mod palette;
mod picks;
mod pull_actions;
mod queue;
mod restore;
mod searches;
mod settings;
mod shortcuts;
mod sidebar;
mod specialists;
mod theme;
mod tour_dialog;
mod update;
mod validate;
mod view;
mod welcome;
mod when;

use gpui_kit::assets::AllAssets;

// What the app shows in other languages, keyed by its English text: locales/app.toml.
rust_i18n::i18n!("locales", fallback = "en");

fn main() {
    // Where `redpen mcp` and the commands find your Open With commands, and the PATH they're run with.
    if let (Some(file), Some(home)) = (
        settings::file("settings.toml"),
        std::env::var_os("HOME").map(std::path::PathBuf::from),
    ) {
        redpen_mcp::configure_open_with(file, agent::folder(&home).join("bin"));
    }
    // `"Red Pen" mcp`: the lists for agents, on stdin and stdout, with no window.
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        std::process::exit(mcp());
    }
    // `redpen queue`, `redpen diff owner/repo#1` and the rest: the same, as commands, for the Agent panel's agent.
    let words: Vec<String> = std::env::args().skip(1).collect();
    // Only its own words, so whatever else the app is launched with still opens it.
    // The skill needs no database, so it's there before Red Pen has ever run.
    if words.first().map(String::as_str) == Some("skill") {
        std::process::exit(answered(
            redpen_mcp::skill_command(&words).map(|text| (text, 0)),
        ));
    }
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
        apps::init(cx);
        specialists::init(cx);
        validate::init(cx);
        cx.bind_keys(shortcuts::bindings());
        // Closing the last window leaves Red Pen in the menu bar; handle Commands like ⌘Q and ⌘N with no window open.
        cx.on_action(|action: &shortcuts::RunAction, cx| {
            commands::run_without_window(action.name, cx);
        });
        // The element inspector (⌥⌘I), in `just inspect` builds only.
        #[cfg(feature = "devtools")]
        gpui_devtools::init(cx);
        // After the keys are bound, since the menus show them.
        cx.set_menus(menus::menus(&settings::current(cx)));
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
        // Or, after that, the other apps found, if there are any you haven't answered about.
        if let Some(first) = first {
            apps::ask_at_launch(first, cx);
        }
        // Closing the window leaves Red Pen in the menu bar, counting.
        #[cfg(not(feature = "screenshot"))]
        cx.activate(true);
        if let Some(first) = first {
            let _ = first.update(cx, |_, window, cx| crash::tell_if_crashed(window, cx));
        }
        // The capture build is driven from outside, by `scripts/drive` (`just shot`, `just record`).
        #[cfg(feature = "screenshot")]
        {
            let socket = std::env::var("REDPEN_DRIVER").expect(
                "REDPEN_DRIVER is not set: a capture build is run by `just shot` or `just record`",
            );
            typecase::driver::serve(socket, cx).expect("could not start the driver");
        }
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
    // Polling waits, and says how it ended in its exit status.
    if words.first().map(String::as_str) == Some("poll") {
        return answered(redpen_mcp::poll_command(&database, words));
    }
    // Tracking picks a pull request that asks nothing of you, so it can be reviewed.
    if words.first().map(String::as_str) == Some("track") {
        return answered(redpen_mcp::track_command(&database, words));
    }
    // Reviewing runs the agent chosen in Settings as the Agent panel does, and says which pull request it's on.
    if words.first().map(String::as_str) == Some("review") {
        let Some(reviewer) = reviewer() else {
            eprintln!("Red Pen: no home folder for the agent to work in");
            return 1;
        };
        return answered(redpen_mcp::review_command(
            &database,
            &reviewer,
            words,
            |doing| eprintln!("{doing}"),
        ));
    }
    answered(redpen_mcp::command(&database, words).map(|text| (text, 0)))
}

/// What `redpen review` needs: the settings, this binary, and the Agent panel's folders (`agent::setup`'s).
fn reviewer() -> Option<redpen_mcp::Reviewer> {
    let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
    Some(redpen_mcp::Reviewer {
        settings: redpen_core::Settings::load(&settings::file("settings.toml")?),
        binary: std::env::current_exe().ok()?,
        folder: agent::folder(&home),
        conversations: settings::file("conversations"),
        stop: std::sync::Arc::default(),
    })
}

/// Prints what a command said on stdout and gives its status, or says why it failed on stderr.
fn answered(answer: Result<(String, i32), String>) -> i32 {
    match answer {
        Ok((text, status)) => {
            println!("{text}");
            status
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
