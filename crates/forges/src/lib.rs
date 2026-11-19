//! Asks each Forge for the open pull requests that concern you, and turns its answer into `redpen_core::Pull`s. Every
//! call blocks, so the app makes them off its main thread.

mod actions;
mod checks;
mod gitea;
mod github;
mod house;
pub mod token;

use std::time::Duration;

use anyhow::Context as _;

use redpen_core::{Account, Comment, Forge, Pull};

pub use actions::{Action, MergeMethod, act};
pub use checks::{Check, checks, log as check_log, trimmed as trimmed_log};
pub use github::viewer as github_viewer;
pub use house::{house_notes, propose_house_note};

/// Who `token` signs in as on `host`: how a token pasted into Settings is checked before it's kept.
pub fn viewer(forge: Forge, host: &str, token: &str) -> anyhow::Result<String> {
    match forge {
        Forge::GitHub => github::viewer(host, token),
        Forge::Forgejo | Forge::Gitea => gitea::viewer(host, token),
    }
}

/// Which of a fetch's searches a [`Step`] is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Search {
    AskedOfYou,
    Reviewed,
    Yours,
    Followed,
}

/// What a fetch is doing, said as it goes, so the app can show more than a spinner while it waits, and the log says
/// how far a slow one got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Asking for a search's pull requests, with how many it's found so far.
    Searching { search: Search, found: usize },
    /// The Forge was too slow with a page, so it's asked again for this many.
    Fewer(u32),
    /// Asking about each pull request in turn, as Forgejo and Gitea take a call apiece.
    Checking { done: usize, of: usize },
    /// Asking which pull requests are in stacks GitHub keeps.
    Stacks,
}

/// Every open pull request that might concern you on `account`: asked of you or a team, reviewed by you, or yours.
/// Which list each goes in is `Pull::place`'s to say. `known` is what was fetched last time, which a Forge that
/// takes a call per pull request uses in place of asking again about one that hasn't changed. `say` hears each
/// [`Step`] as it's taken.
pub fn fetch(account: &Account, known: &[Pull], say: &dyn Fn(Step)) -> anyhow::Result<Vec<Pull>> {
    let token = token::get(account)?;
    let mut pulls = match account.forge {
        Forge::GitHub => github::fetch(account, &token, say)?,
        Forge::Forgejo | Forge::Gitea => gitea::fetch(account, &token, known, say)?,
    };
    // Picked pull requests the searches didn't find, one at a time: they ask nothing of you, so only their number
    // finds them. One that's closed, gone or can't be seen is left out, and the app puts it back.
    for (repo, number) in &account.picks {
        let found = pulls
            .iter()
            .any(|pull| pull.repo.eq_ignore_ascii_case(repo) && pull.number == *number);
        if found {
            continue;
        }
        match fetch_one(account, &token, repo, *number, false) {
            Ok(Some(pull)) => pulls.push(pull),
            Ok(None) => {}
            Err(error) => tracing::warn!("{repo}#{number}: {error:#}"),
        }
    }
    // However a pull request was found, it's in a followed repository if its repository is followed.
    for pull in &mut pulls {
        pull.picked = account
            .picks
            .iter()
            .any(|(repo, number)| repo.eq_ignore_ascii_case(&pull.repo) && *number == pull.number);
        pull.followed = account
            .follows
            .iter()
            .any(|repo| repo.eq_ignore_ascii_case(&pull.repo));
    }
    // Only the organizations named, for a Forge whose searches can't be narrowed to them, but whatever's followed or
    // picked.
    pulls.retain(|pull| pull.followed || pull.picked || account.brings(&pull.repo));
    Ok(pulls)
}

/// Pull request `number` of `repo` (`owner/name`) on `account`, picked to review, if it's open: none once it's merged
/// or closed. An address that names nothing you can see is an error saying so, for when it's picked.
pub fn fetch_pick(account: &Account, repo: &str, number: u64) -> anyhow::Result<Option<Pull>> {
    pick_one(account, repo, number, false)
}

/// The same, merged or closed too, as `redpen track` brings one to review after the fact. The refresh that keeps the
/// others up to date still lets go of it, as it does of any picked pull request once it's closed.
pub fn fetch_pick_closed(
    account: &Account,
    repo: &str,
    number: u64,
) -> anyhow::Result<Option<Pull>> {
    pick_one(account, repo, number, true)
}

fn pick_one(
    account: &Account,
    repo: &str,
    number: u64,
    closed: bool,
) -> anyhow::Result<Option<Pull>> {
    let token = token::get(account)?;
    let mut pull = fetch_one(account, &token, repo, number, closed)?;
    if let Some(pull) = &mut pull {
        pull.picked = true;
    }
    Ok(pull)
}

fn fetch_one(
    account: &Account,
    token: &str,
    repo: &str,
    number: u64,
    closed: bool,
) -> anyhow::Result<Option<Pull>> {
    match account.forge {
        Forge::GitHub => github::fetch_one(account, token, repo, number, closed),
        Forge::Forgejo | Forge::Gitea => gitea::fetch_one(account, token, repo, number, closed),
    }
}

/// Everything said on `pull`, oldest first: replies, reviews and comments on lines.
pub fn conversation(account: &Account, pull: &Pull) -> anyhow::Result<Vec<Comment>> {
    let token = token::get(account)?;
    let comments = match account.forge {
        Forge::GitHub => github::conversation(account, &token, pull)?,
        Forge::Forgejo | Forge::Gitea => gitea::conversation(account, &token, pull)?,
    };
    Ok(redpen_core::conversation(comments))
}

/// What `pull` changes, as a unified diff, from the Forge as it is now.
pub fn diff(account: &Account, pull: &Pull) -> anyhow::Result<String> {
    let token = token::get(account)?;
    match account.forge {
        Forge::GitHub => github::diff(&account.host, &token, pull),
        Forge::Forgejo | Forge::Gitea => gitea::diff(account, &token, pull),
    }
}

/// Where git fetches `repo` (`owner/name`) from on the Account's Forge, signed in as the Account if its token can be
/// had; a public repository needs none. Every Forge serves a repository over HTTPS at the same address as its page.
pub fn remote(account: &Account, repo: &str) -> redpen_core::copies::Remote {
    let authorization = match token::get(account) {
        Ok(token) => {
            // GitHub takes any user name beside a token, and this one works for every kind; Forgejo and Gitea want
            // the token's own user.
            let user = match account.forge {
                Forge::GitHub => "x-access-token",
                Forge::Forgejo | Forge::Gitea => account.login.as_str(),
            };
            Some(format!(
                "Basic {}",
                base64(format!("{user}:{token}").as_bytes())
            ))
        }
        Err(error) => {
            tracing::info!("fetching {repo} without signing in: {error:#}");
            None
        }
    };
    redpen_core::copies::Remote {
        url: format!("https://{}/{repo}.git", account.host),
        authorization,
    }
}

/// Standard Base64, padded, as a Basic `Authorization` header wants it.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, byte)| n | u32::from(*byte) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                text.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                text.push('=');
            }
        }
    }
    text
}

/// What changed in `pull`'s repository from commit `base` to `head`, as a unified diff: what's new in a pull request
/// since it was last looked at. A force-push can leave `base` gone, and then there's nothing to compare with.
pub fn compare(account: &Account, pull: &Pull, base: &str, head: &str) -> anyhow::Result<String> {
    let token = token::get(account)?;
    let (url, auth, accept) = match account.forge {
        Forge::GitHub => (
            format!(
                "{}/repos/{}/compare/{base}...{head}",
                github::rest(&account.host),
                pull.repo
            ),
            format!("bearer {token}"),
            "application/vnd.github.diff",
        ),
        // Forgejo's and Gitea's API compares only as JSON, without the patch; the web page gives it as a file.
        Forge::Forgejo | Forge::Gitea => (
            format!(
                "https://{}/{}/compare/{base}...{head}.diff",
                account.host, pull.repo
            ),
            format!("token {token}"),
            "text/plain",
        ),
    };
    agent()
        .get(&url)
        .header("Authorization", &auth)
        .header("Accept", accept)
        .call()
        .with_context(|| {
            format!(
                "{} didn't compare {} with {} in {}; a force-push may have replaced the commits you saw",
                account.host,
                short(base),
                short(head),
                pull.repo
            )
        })?
        .body_mut()
        .with_config()
        .limit(github::DIFF_LIMIT)
        .read_to_string()
        .context("the comparison didn't arrive whole")
}

/// A commit's id as it's usually shown: its first seven characters.
pub fn short(commit: &str) -> &str {
    &commit[..commit.len().min(7)]
}

/// Posts `review` on `pull` as the Account's user, and says where it is. The token has to be able to write.
pub fn post_review(
    account: &Account,
    pull: &Pull,
    review: &redpen_core::notes::Review,
) -> anyhow::Result<String> {
    let token = token::get(account)?;
    let (url, auth, body) = match account.forge {
        Forge::GitHub => (
            format!(
                "{}/repos/{}/pulls/{}/reviews",
                github::rest(&account.host),
                pull.repo,
                pull.number
            ),
            format!("bearer {token}"),
            github::review_json(pull, review),
        ),
        Forge::Forgejo | Forge::Gitea => (
            format!(
                "https://{}/api/v1/repos/{}/pulls/{}/reviews",
                account.host, pull.repo, pull.number
            ),
            format!("token {token}"),
            gitea::review_json(pull, review),
        ),
    };
    let answer = post_json(&url, &auth, &body)
        .with_context(|| format!("the review on {}#{} wasn't posted", pull.repo, pull.number))?;
    Ok(answer
        .get("html_url")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(&pull.url)
        .to_string())
}

/// Posts `answer` to a review comment on `pull` as the Account's user, and says where it is. GitHub answers in the
/// comment's thread. Forgejo and Gitea have no such call, so it goes as a comment of its own on the same line, which
/// they show in that line's conversation.
pub fn post_answer(
    account: &Account,
    pull: &Pull,
    answer: &redpen_core::notes::Answer,
) -> anyhow::Result<String> {
    let token = token::get(account)?;
    let refused = || format!("the answer on {}#{} wasn't posted", pull.repo, pull.number);
    match account.forge {
        Forge::GitHub => {
            let url = format!(
                "{}/repos/{}/pulls/{}/comments/{}/replies",
                github::rest(&account.host),
                pull.repo,
                pull.number,
                answer.comment
            );
            let said = post_json(
                &url,
                &format!("bearer {token}"),
                &serde_json::json!({ "body": answer.body }),
            )
            .with_context(refused)?;
            Ok(said
                .get("html_url")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&pull.url)
                .to_string())
        }
        Forge::Forgejo | Forge::Gitea => {
            let lines = answer
                .lines
                .context("this forge answers on a line, and Red Pen doesn't know the comment's")?;
            let review = redpen_core::notes::Review {
                body: String::new(),
                verdict: redpen_core::Verdict::Commented,
                comments: vec![redpen_core::notes::LineComment {
                    path: answer.path.clone(),
                    lines,
                    body: answer.body.clone(),
                }],
            };
            post_review(account, pull, &review).with_context(refused)
        }
    }
}

/// Sends `body` to `url`, and the answer, or what the Forge said was wrong.
fn post_json(url: &str, auth: &str, body: &serde_json::Value) -> anyhow::Result<serde_json::Value> {
    call_json("POST", url, auth, Some(body))
}

/// Asks `url` with `method`, sending `body` if there is one, for an answer in JSON; an error says what the Forge said
/// was wrong.
pub(crate) fn call_json(
    method: &str,
    url: &str,
    auth: &str,
    body: Option<&serde_json::Value>,
) -> anyhow::Result<serde_json::Value> {
    let (status, text) = call(method, url, auth, "application/json", body)?;
    if !(200..300).contains(&status) {
        let said = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|json| {
                let message = json.get("message")?.as_str()?.to_string();
                // GitHub says which part was refused in `errors`.
                Some(match json.get("errors") {
                    Some(errors) => format!("{message}: {errors}"),
                    None => message,
                })
            })
            .unwrap_or(text);
        anyhow::bail!("{status}: {said}");
    }
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

/// Asks `url` with `method`, and says its status and what it answered, whatever the status, since a refusal's own
/// words say why and a missing file is an answer too.
pub(crate) fn call(
    method: &str,
    url: &str,
    auth: &str,
    accept: &str,
    body: Option<&serde_json::Value>,
) -> anyhow::Result<(u16, String)> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent(concat!("Red Pen/", env!("CARGO_PKG_VERSION")))
        .http_status_as_error(false)
        .build()
        .into();
    let mut answer = match (method, body) {
        ("GET", _) => agent
            .get(url)
            .header("Authorization", auth)
            .header("Accept", accept)
            .call()?,
        ("PUT", Some(body)) => agent
            .put(url)
            .header("Authorization", auth)
            .header("Accept", accept)
            .send_json(body)?,
        ("PATCH", Some(body)) => agent
            .patch(url)
            .header("Authorization", auth)
            .header("Accept", accept)
            .send_json(body)?,
        (_, body) => agent
            .post(url)
            .header("Authorization", auth)
            .header("Accept", accept)
            .send_json(body.cloned().unwrap_or_default())?,
    };
    let status = answer.status().as_u16();
    let text = answer
        .body_mut()
        .with_config()
        .limit(github::DIFF_LIMIT)
        .read_to_string()
        .unwrap_or_default();
    Ok((status, text))
}

/// An agent that gives up rather than hang the refresh.
fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent(concat!("Red Pen/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// The later of two times, either of which may be missing.
fn latest(times: impl IntoIterator<Item = jiff::Timestamp>) -> Option<jiff::Timestamp> {
    times.into_iter().max()
}

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn a_sign_in_is_written_in_base64_as_a_basic_header_wants_it() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"me:gho_x?"), "bWU6Z2hvX3g/");
    }
}
