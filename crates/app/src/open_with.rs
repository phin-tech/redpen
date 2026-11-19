//! Open With (`open.with-1`…`9`, Pull Request › Open With, `g 1`…): a command of yours from `[[open_with]]` in the
//! settings file (`redpen_core::open_with`), run on the pull request's folder or the open Local Changes' clone. A pull
//! request's folder is a clone of yours that has its head commit, found as the changes find one (`clones.rs`), or
//! else its Repository Copy, made if it's not there yet.

use std::path::PathBuf;

use anyhow::{Context as _, Result, anyhow};
use gpui_kit::*;
use redpen_core::local::Checkout;
use redpen_core::open_with::{self, Opening, Ran};
use redpen_core::{Account, Pull};
use rust_i18n::t;

use crate::{clones, database, settings};

/// A Command for each of the first nine commands in the settings file.
pub const SLOTS: [&str; 9] = [
    "open.with-1",
    "open.with-2",
    "open.with-3",
    "open.with-4",
    "open.with-5",
    "open.with-6",
    "open.with-7",
    "open.with-8",
    "open.with-9",
];

/// What to open, as the window knows it: Local Changes' clone, or a pull request, whose folder is found as it opens.
pub enum Source {
    Local(Checkout),
    Pull(Box<Pull>),
}

/// Runs the command in `slot` on `source` in the background, and says what happened, or why it didn't.
pub fn open(slot: &str, source: Source, cx: &mut App) -> Task<Result<String>> {
    let settings = settings::current(cx);
    let Some((at, command)) = SLOTS
        .iter()
        .position(|named| *named == slot)
        .and_then(|at| Some((at, settings.open_with.get(at).cloned()?)))
    else {
        return Task::ready(Err(anyhow!(
            t!("There's no command of yours there. Add one as [[open_with]] in the settings file.")
                .into_owned()
        )));
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    let finding = match source {
        Source::Local(checkout) => Finding::Ready(Opening::local(&checkout)),
        Source::Pull(pull) => {
            let account = database::accounts(cx)
                .into_iter()
                .find(|account| account.id == pull.account);
            // The clones found so far, or, while they're first looked for, the folders to look in here.
            let clones = match clones::of(&pull.repo, cx) {
                Some(found) => Clones::Found(found),
                None => Clones::Look(redpen_core::clones::folders(
                    &settings.clones,
                    home.as_deref(),
                )),
            };
            Finding::Pull {
                pull,
                account,
                clones,
            }
        }
    };
    cx.background_spawn(async move {
        // Your login shell's PATH, asked once, as the agent's is, with the agent's folder's `bin` first so `redpen` is
        // there too.
        let bin = home
            .as_deref()
            .map(|home| crate::agent::folder(home).join("bin"))
            .unwrap_or_default();
        let path = typecase_agent::path::search_path(&bin);
        let opening = finding.opening()?;
        let name = command.label(at);
        let ran = open_with::run(&command, &opening, &path, &shell)
            .map_err(anyhow::Error::from)
            .context(
                t!(
                    "%{command} couldn't open %{name}",
                    command = name,
                    name = opening.name()
                )
                .into_owned(),
            )?;
        Ok(match ran {
            Ran::Done => t!(
                "Opened %{name} with %{command}.",
                name = opening.name(),
                command = name
            ),
            Ran::Running => t!(
                "%{command} is running on %{name}.",
                command = name,
                name = opening.name()
            ),
        }
        .into_owned())
    })
}

enum Finding {
    Ready(Opening),
    Pull {
        pull: Box<Pull>,
        account: Option<Account>,
        clones: Clones,
    },
}

enum Clones {
    Found(Vec<PathBuf>),
    /// Not walked yet: the folders the settings name, to walk for this one pull request.
    Look(Vec<PathBuf>),
}

impl Finding {
    /// The folder to open, found off the main thread, since asking git and making a copy take a while.
    fn opening(self) -> Result<Opening> {
        let (pull, account, clones) = match self {
            Finding::Ready(opening) => return Ok(opening),
            Finding::Pull {
                pull,
                account,
                clones,
            } => (pull, account, clones),
        };
        let clones = match clones {
            Clones::Found(found) => found,
            Clones::Look(folders) => redpen_core::clones::index(&folders)
                .remove(&pull.repo.to_lowercase())
                .unwrap_or_default(),
        };
        let account = account.ok_or_else(|| {
            anyhow!(t!("The Account this pull request came from is gone.").into_owned())
        })?;
        let (folder, head) = open_with::folder_of(
            &pull,
            &account.host,
            clones,
            redpen_core::copies::folder().as_deref(),
            || redpen_forges::remote(&account, &pull.repo),
        )
        .map_err(anyhow::Error::from)
        .context(t!("No folder of %{repo} to open", repo = pull.repo).into_owned())?;
        Ok(Opening::pull(&pull, folder, head))
    }
}
