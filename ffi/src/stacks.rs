//! Stacks: pull requests whose bases are one another's branches, or that GitHub keeps as a stack made with `gh stack`.
//! Which are stacked is the core's (`stacks`), and each row carries its own (`PullStack`); this is the `gh stack`
//! commands the GPUI app copies for one.

use redpen_core::{Pull, Stack, stacks};

use crate::{Core, FfiError};

/// The `gh stack` command for `pull`'s stack: `link` to have GitHub keep the stack its branches make, or with `merge`,
/// to merge GitHub's stack up to `pull`. Copied rather than run, since it wants a clone to run in.
fn command(pull: &Pull, stack: &Stack, merge: bool) -> Result<String, String> {
    if merge {
        if stack.github.is_none() {
            return Err(
                "GitHub keeps no stack for this one: copy its gh stack link command first.".into(),
            );
        }
        return Ok(format!("gh stack merge {}", pull.number));
    }
    let base = pull
        .url
        .rsplit_once("/pull/")
        .map_or(pull.url.as_str(), |(base, _)| base);
    let urls: Vec<String> = stack
        .numbers
        .iter()
        .filter(|number| !stack.merged.contains(number))
        .map(|number| format!("{base}/pull/{number}"))
        .collect();
    Ok(format!("gh stack link {}", urls.join(" ")))
}

#[uniffi::export]
impl Core {
    /// The `gh stack` command for the stack the pull request `key` names is in: `gh stack link …` for every one still
    /// open in it, or with `merge`, `gh stack merge` up to it, which only a stack GitHub keeps can do.
    pub fn stack_command(&self, key: String, merge: bool) -> Result<String, FfiError> {
        let pulls = self.database().cached_pulls()?;
        let pull = pulls
            .iter()
            .find(|pull| pull.key() == key)
            .ok_or_else(|| FfiError::Other(format!("{key} isn't in the lists any more.")))?;
        let stack = stacks(&pulls)
            .remove(&key)
            .ok_or_else(|| FfiError::Other("This one isn’t in a stack.".into()))?;
        command(pull, &stack, merge).map_err(FfiError::Other)
    }
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use redpen_core::{Checks, Forge, GithubStack, Merge, TokenSource};

    use super::*;

    /// Pull request `number` of `o/r`, on the branch `b{number}` over `base`.
    fn pull(number: u64, base: &str) -> Pull {
        let at: Timestamp = "2026-11-04T09:00:00Z".parse().unwrap();
        Pull {
            account: 1,
            viewer: "me".into(),
            repo: "o/r".into(),
            number,
            title: format!("Part {number}"),
            body: String::new(),
            branch: format!("b{number}"),
            base: base.into(),
            url: format!("https://github.com/o/r/pull/{number}"),
            author: "me".into(),
            draft: false,
            opened: at,
            activity: at,
            head: "h".into(),
            last_commit_at: Some(at),
            last_reply: None,
            requested: vec![],
            reviews: vec![],
            checks: Checks::Passing,
            conflicts: false,
            followed: false,
            picked: false,
            labels: vec![],
            topics: vec![],
            comments: 0,
            bot: false,
            github_stack: None,
            merge: Merge::Unknown,
        }
    }

    fn core_with(pulls: &[Pull]) -> Core {
        let core = Core::in_memory();
        let account = core
            .database()
            .add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        core.database().cache_pulls(account, pulls).unwrap();
        core
    }

    #[test]
    fn a_stack_of_branches_is_linked_with_every_pull_request_in_it_from_the_bottom() {
        let core = core_with(&[pull(1, "main"), pull(2, "b1"), pull(3, "b2")]);
        assert_eq!(
            core.stack_command("1:o/r#2".into(), false).unwrap(),
            "gh stack link https://github.com/o/r/pull/1 https://github.com/o/r/pull/2 \
             https://github.com/o/r/pull/3"
        );
    }

    #[test]
    fn only_a_stack_github_keeps_can_be_merged_up_to_one() {
        let core = core_with(&[pull(1, "main"), pull(2, "b1")]);
        let error = core.stack_command("1:o/r#2".into(), true).unwrap_err();
        assert!(error.to_string().contains("GitHub keeps no stack"));

        let mut kept = pull(2, "main");
        kept.github_stack = Some(GithubStack {
            number: 7,
            url: "https://github.com/o/r/stack/7".into(),
            numbers: vec![1, 2],
            merged: vec![1],
        });
        let core = core_with(&[kept]);
        assert_eq!(
            core.stack_command("1:o/r#2".into(), true).unwrap(),
            "gh stack merge 2"
        );
        assert_eq!(
            core.stack_command("1:o/r#2".into(), false).unwrap(),
            "gh stack link https://github.com/o/r/pull/2",
            "the merged one is left out"
        );
    }

    #[test]
    fn a_pull_request_on_its_own_has_no_stack_command() {
        let core = core_with(&[pull(1, "main")]);
        let error = core.stack_command("1:o/r#1".into(), false).unwrap_err();
        assert!(error.to_string().contains("isn’t in a stack"));
    }

    #[test]
    fn a_row_in_a_stack_says_where_it_is_and_what_it_is_on() {
        let core = core_with(&[pull(1, "main"), pull(2, "b1")]);
        // Your own, so they're listed under Your Pulls.
        let rows: Vec<_> = core
            .load_queue()
            .unwrap()
            .into_iter()
            .flat_map(|section| section.pulls)
            .collect();
        let two = rows.iter().find(|row| row.number == 2).unwrap();
        let stack = two.stack.as_ref().unwrap();
        assert_eq!(stack.said, "2 of 2 in a stack, on #1");
        assert_eq!(stack.keys, ["1:o/r#1", "1:o/r#2"]);
        assert_eq!(stack.position, 2);
    }
}
