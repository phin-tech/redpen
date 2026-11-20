//! Your clones, found under the folders the settings name (`redpen_core::clones`), so a pull request's changes can show
//! whole files read from one that has its head commit, with nothing fetched. The folders are walked once, in the
//! background, and again when the settings name others or, for a repository with no clone yet, after a while, in case
//! you've cloned it since.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;

use crate::settings;

/// How long a walk is trusted to have found every clone before a repository missing from it is looked for again.
const LOOK_AGAIN_AFTER: Duration = Duration::from_secs(10 * 60);

type Index = Arc<HashMap<String, Vec<PathBuf>>>;

#[derive(Default)]
struct Clones {
    /// The last walk's clones by repository, the folders it walked, and when it ended.
    index: Option<(Index, Vec<PathBuf>, Instant)>,
    walking: bool,
}

impl Global for Clones {}

/// The clones of `repo` (`owner/name`) found so far, or None while the folders are first walked, which this starts.
/// Called as the changes draw, so it does no more than look in the index when there's nothing to do.
pub fn of(repo: &str, cx: &mut App) -> Option<Vec<PathBuf>> {
    let folders = redpen_core::clones::folders(
        &settings::current(cx).clones,
        std::env::var_os("HOME").map(PathBuf::from).as_deref(),
    );
    let clones = cx.default_global::<Clones>();
    let found = clones
        .index
        .as_ref()
        .filter(|(_, walked, _)| *walked == folders)
        .map(|(index, _, at)| (index.get(&repo.to_lowercase()).cloned(), *at));
    let stale = match &found {
        None => true,
        Some((None, at)) => at.elapsed() > LOOK_AGAIN_AFTER,
        Some((Some(_), _)) => false,
    };
    if stale && !clones.walking {
        clones.walking = true;
        let walking = folders.clone();
        let walk = cx
            .background_executor()
            .spawn(async move { redpen_core::clones::index(&walking) });
        cx.spawn(async move |cx| {
            let index = walk.await;
            cx.update(|cx| {
                let clones = cx.global_mut::<Clones>();
                clones.walking = false;
                clones.index = Some((Arc::new(index), folders, Instant::now()));
                // The changes open can show whole files now.
                cx.refresh_windows();
            })
        })
        .detach();
    }
    found.map(|(clones, _)| clones.unwrap_or_default())
}

/// Records a newly created clone of `repo` in the in-memory index so it is immediately available
/// without waiting for the next background folder walk.
pub fn record(repo: &str, path: PathBuf, cx: &mut App) {
    let clones = cx.default_global::<Clones>();
    let Some((index, walked, _)) = clones.index.take() else {
        return;
    };
    let mut updated = (*index).clone();
    let entry = updated.entry(repo.to_lowercase()).or_default();
    if !entry.contains(&path) {
        entry.push(path);
    }
    clones.index = Some((Arc::new(updated), walked, Instant::now()));
}
