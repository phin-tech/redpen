//! The URLs macOS hands the app: files opened from Finder or the Dock (`file:///…`), and links to the app's own scheme.

use std::path::PathBuf;

/// The path a `file://` URL names, with its percent-escapes undone.
pub fn path_from_file_url(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    // `file://localhost/…` is the same as `file:///…`.
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    Some(PathBuf::from(percent_decode(rest)?))
}

/// What a link to `scheme` asks for: `myapp://new` and `myapp:new` are both `new`.
pub fn link_target(url: &str, scheme: &str) -> Option<String> {
    let rest = url.strip_prefix(scheme)?.strip_prefix(':')?;
    let rest = rest.trim_start_matches('/').trim_end_matches('/');
    (!rest.is_empty()).then(|| percent_decode(rest)).flatten()
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A repository as it's typed to follow: `owner/name`, or its web address, which says the host too.
pub fn repo_to_follow(text: &str) -> Option<(Option<String>, String)> {
    let text = text.trim().trim_end_matches('/').trim_end_matches(".git");
    let (host, path) = match text.split_once("://") {
        Some((_, rest)) => {
            let (host, path) = rest.split_once('/')?;
            (Some(host.to_lowercase()), path)
        }
        None => (None, text),
    };
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let (owner, name) = (parts.next()?, parts.next()?);
    let fine = |part: &str| {
        part.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    // A bare `owner/name` is only that; an address can go on to a pull request or a file.
    if (host.is_none() && parts.next().is_some()) || !fine(owner) || !fine(name) {
        return None;
    }
    Some((host, format!("{owner}/{name}")))
}

/// Repositories as they're typed to Exclude or Limit to: `owner/name`, `owner/*` (or just `owner`) for all of an
/// owner's, or the address of either. Unlike `repo_to_follow`, it can name more than one, so it's kept apart from
/// what's fetched.
pub fn repos_to_match(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches('/');
    let bare = !text.contains("://");
    let owner = if bare {
        text.strip_suffix("/*").unwrap_or(text)
    } else {
        let path = text.split_once("://")?.1.split_once('/')?.1;
        path.strip_suffix("/*").unwrap_or(path)
    };
    let fine = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    if fine(owner) {
        return Some(format!("{owner}/*"));
    }
    repo_to_follow(text).map(|(_, repo)| repo)
}

/// The pull request `text` names, to pick to review: `owner/name#12`, or its address on a Forge, which says the host
/// too: `https://github.com/owner/name/pull/12`, or Forgejo's and Gitea's `…/owner/name/pulls/12`. Anything after the
/// number, such as `/files` or `#discussion…`, is left out.
pub fn pull_to_pick(text: &str) -> Option<(Option<String>, String, u64)> {
    let text = text.trim();
    if !text.contains("://") {
        let (repo, number) = text.split_once('#')?;
        let (host, repo) = repo_to_follow(repo)?;
        return Some((host, repo, number.trim().parse().ok().filter(|n| *n > 0)?));
    }
    let (_, rest) = text.split_once("://")?;
    let (host, path) = rest.split_once('/')?;
    let path = path.split(['#', '?']).next().unwrap_or_default();
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let (owner, name) = (parts.next()?, parts.next()?);
    if !matches!(parts.next()?, "pull" | "pulls") {
        return None;
    }
    let number: u64 = parts.next()?.parse().ok().filter(|n| *n > 0)?;
    let (_, repo) = repo_to_follow(&format!("{owner}/{name}"))?;
    Some((Some(host.to_lowercase()), repo, number))
}

#[cfg(test)]
mod tests {
    use super::{link_target, path_from_file_url};
    use super::{pull_to_pick, repo_to_follow, repos_to_match};
    use std::path::PathBuf;

    #[test]
    fn repositories_to_match_are_one_or_all_of_an_owners() {
        assert_eq!(repos_to_match(" phin-tech/* "), Some("phin-tech/*".into()));
        assert_eq!(repos_to_match("sam-phinizy"), Some("sam-phinizy/*".into()));
        assert_eq!(
            repos_to_match("https://github.com/phin-tech/"),
            Some("phin-tech/*".into())
        );
        assert_eq!(
            repos_to_match("phin-tech/redpen"),
            Some("phin-tech/redpen".into())
        );
        assert_eq!(
            repos_to_match("https://github.com/phin-tech/redpen/pull/3"),
            Some("phin-tech/redpen".into())
        );
        assert_eq!(repos_to_match("*"), None);
        assert_eq!(repos_to_match("*/redpen"), None);
        assert_eq!(repos_to_match("phin tech/*"), None);
    }

    #[test]
    fn a_pull_request_to_pick_is_named_by_its_number_or_its_address() {
        assert_eq!(
            pull_to_pick("phin-tech/redpen#12"),
            Some((None, "phin-tech/redpen".into(), 12))
        );
        assert_eq!(
            pull_to_pick("https://github.com/phin-tech/redpen/pull/12/files#diff-1"),
            Some((Some("github.com".into()), "phin-tech/redpen".into(), 12))
        );
        assert_eq!(
            pull_to_pick("https://git.phin.tech/sam/typecase/pulls/3"),
            Some((Some("git.phin.tech".into()), "sam/typecase".into(), 3))
        );
        assert_eq!(pull_to_pick("phin-tech/redpen"), None, "no number");
        assert_eq!(pull_to_pick("phin-tech/redpen#0"), None);
        assert_eq!(
            pull_to_pick("https://github.com/phin-tech/redpen/issues/12"),
            None
        );
    }

    #[test]
    fn a_file_url_becomes_its_path() {
        assert_eq!(
            path_from_file_url("file:///Users/sam/My%20Notes/caf%C3%A9.txt"),
            Some(PathBuf::from("/Users/sam/My Notes/café.txt"))
        );
        assert_eq!(
            path_from_file_url("file://localhost/tmp/a"),
            Some(PathBuf::from("/tmp/a"))
        );
        assert_eq!(path_from_file_url("https://example.com/a"), None);
        assert_eq!(path_from_file_url("file:///bad%zz"), None);
    }

    #[test]
    fn a_link_says_what_it_asks_for() {
        assert_eq!(link_target("myapp://new", "myapp").as_deref(), Some("new"));
        assert_eq!(
            link_target("myapp:settings/", "myapp").as_deref(),
            Some("settings")
        );
        assert_eq!(link_target("myapp://", "myapp"), None);
        assert_eq!(link_target("other://new", "myapp"), None);
        assert_eq!(link_target("myappx://new", "myapp"), None);
    }

    #[test]
    fn a_repository_to_follow_is_owner_and_name_or_its_address() {
        assert_eq!(
            repo_to_follow(" zed-industries/zed "),
            Some((None, "zed-industries/zed".to_string()))
        );
        assert_eq!(
            repo_to_follow("https://git.phin.tech/sam/gpu-template/pulls/3"),
            Some((
                Some("git.phin.tech".to_string()),
                "sam/gpu-template".to_string()
            ))
        );
        assert_eq!(
            repo_to_follow("https://github.com/phin-tech/redpen.git"),
            Some((
                Some("github.com".to_string()),
                "phin-tech/redpen".to_string()
            ))
        );
        assert_eq!(repo_to_follow("redpen"), None);
        assert_eq!(repo_to_follow("a/b/c"), None);
        assert_eq!(repo_to_follow("a b/c"), None);
    }
}
