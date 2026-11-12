//! The Agent panel's agent reads a pull request's Repository Copy with its own tools (Typecase's `AgentSetup::reads`),
//! beside Red Pen's. The panel asks for the folder as each message is sent, on the main thread, so it's only ever
//! given a copy that's made already; the copy is made in the background as the panel looks at a pull request, and the
//! panel starts the agent again with it at the next message.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui_kit::*;
use redpen_core::Pull;

use crate::database;

/// The copies made, by conversation (`owner/repo#12`), with the head they're at; those being made; and the heads that
/// couldn't be, not tried again until the pull request has another, so a fetch that fails isn't tried at every frame.
#[derive(Default)]
struct Copies {
    made: HashMap<String, (String, PathBuf)>,
    making: HashSet<String>,
    failed: HashSet<(String, String)>,
}

impl Global for Copies {}

/// What a conversation about `pull` is called, as the panel names it.
fn topic(pull: &Pull) -> String {
    format!("{}#{}", pull.repo, pull.number)
}

/// The folder the agent may read in the conversation about `topic`: its pull request's copy at the head it was made
/// at, if it's been made.
pub fn reads(cx: &App, topic: Option<&str>) -> Option<PathBuf> {
    let copies = cx.try_global::<Copies>()?;
    copies.made.get(topic?).map(|(_, folder)| folder.clone())
}

/// Makes sure `pull` has a copy at its head, finding the one made already or making it in the background. Asked as
/// the panel looks at a pull request, so it does nothing more than look on the disk when there's nothing to do.
pub fn prepare(pull: &Pull, cx: &mut App) {
    let topic = topic(pull);
    let copies = cx.default_global::<Copies>();
    let current = copies
        .made
        .get(&topic)
        .is_some_and(|(head, _)| *head == pull.head);
    let failed = copies.failed.contains(&(topic.clone(), pull.head.clone()));
    if current || failed || copies.making.contains(&topic) {
        return;
    }
    let caches = redpen_core::copies::folder();
    let account = database::accounts(cx)
        .into_iter()
        .find(|account| account.id == pull.account);
    let (Some(caches), Some(account)) = (caches, account) else {
        // Nowhere to keep it, or no Account to fetch it with: not asked again until the head moves.
        cx.global_mut::<Copies>()
            .failed
            .insert((topic, pull.head.clone()));
        return;
    };
    if let Some(made) =
        redpen_core::copies::made(&caches, &account.host, &pull.repo, pull.number, &pull.head)
    {
        cx.global_mut::<Copies>()
            .made
            .insert(topic, (pull.head.clone(), made.folder));
        return;
    }
    cx.global_mut::<Copies>().making.insert(topic.clone());
    let pull = pull.clone();
    let head = pull.head.clone();
    let making = cx.background_executor().spawn(async move {
        redpen_core::copies::at_head(
            &caches,
            &account.host,
            &pull.repo,
            pull.number,
            &pull.head,
            || redpen_forges::remote(&account, &pull.repo),
        )
        .map(|head| (pull.head, head.folder))
    });
    cx.spawn(async move |cx| {
        let made = making.await;
        cx.update(|cx| {
            let copies = cx.global_mut::<Copies>();
            copies.making.remove(&topic);
            match made {
                Ok(made) => {
                    copies.made.insert(topic, made);
                }
                // The agent still has Red Pen's own tools, which make the copy as they're asked.
                Err(error) => {
                    tracing::info!("no copy of {topic} for the agent to read: {error}");
                    copies.failed.insert((topic, head));
                }
            }
        })
    })
    .detach();
}
