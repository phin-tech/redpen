//! Repository Copies: Red Pen's own copy of a pull request's repository, checked out at the pull request's head in
//! its caches, so an Agent can search and read the whole repository and not only the diff. Nothing in a copy is ever
//! changed, committed or pushed.
//!
//! Each repository has a store, a bare repository fetched into one commit deep, as only the head is ever read, and a
//! folder of files per pull request at its head, made once and never changed after:
//!
//! ```text
//! ~/Library/Caches/tech.phin.redpen/repos/github.com/owner/name/
//!     store.git/           shallow, holding the heads fetched
//!     heads/12/<commit>/   pull request 12's files at that commit
//!     lock
//! ```
//!
//! The app and `redpen mcp` are separate processes and may want the same copy at once, so fetching and making a head
//! folder happen under a lock on `lock`. A head folder is made under another name and renamed into place, so one
//! that's there is whole, and reading it takes no lock.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Where to fetch a repository from, and how to sign in to it.
pub struct Remote {
    /// `https://github.com/owner/name.git`, or in tests a `file://` address.
    pub url: String,
    /// An `Authorization` header's value for the fetch. It's handed to git in its environment, never as an argument
    /// another process could see or in a file, and never kept.
    pub authorization: Option<String>,
}

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Remote")
            .field("url", &self.url)
            .field("authorization", &self.authorization.as_ref().map(|_| "…"))
            .finish()
    }
}

/// A pull request's files at a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub folder: PathBuf,
    pub commit: String,
}

#[derive(Debug, thiserror::Error)]
pub enum CopyError {
    #[error("{0} can't name a folder in Red Pen's caches")]
    Name(String),
    #[error("git couldn't be run: {0}")]
    NoGit(#[source] io::Error),
    #[error("couldn't keep the copy of {repo}: {error}")]
    Disk {
        repo: String,
        #[source]
        error: io::Error,
    },
    #[error("couldn't fetch {repo}#{number} from {url}: {said}")]
    Fetch {
        repo: String,
        number: u64,
        url: String,
        said: String,
    },
    #[error("git {doing} failed: {said}")]
    Git { doing: String, said: String },
}

/// Where Red Pen keeps its Repository Copies: `~/Library/Caches/tech.phin.redpen/repos`.
pub fn folder() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Caches/tech.phin.redpen/repos"))
}

/// Pull request `number`'s files at `head`, if they've been made already: found without fetching or waiting for the
/// lock, so it can be asked as the app draws.
pub fn made(caches: &Path, host: &str, repo: &str, number: u64, head: &str) -> Option<Head> {
    let commit = commit_name(head)?;
    let folder = caches
        .join(safe(host).ok()?)
        .join(repo_folder(repo).ok()?)
        .join("heads")
        .join(number.to_string())
        .join(commit);
    folder.is_dir().then(|| Head {
        folder,
        commit: commit.to_string(),
    })
}

/// Pull request `number` of `repo` (`owner/name`) on `host`, as files at `head`, its head commit as Red Pen last saw
/// it, in a copy under `caches`. Fetched from `remote` only if that commit isn't there yet. If the pull request has
/// moved on since, the copy is at the commit the forge has now, as the diff the agent reads is.
pub fn at_head(
    caches: &Path,
    host: &str,
    repo: &str,
    number: u64,
    head: &str,
    remote: impl FnOnce() -> Remote,
) -> Result<Head, CopyError> {
    let top = caches.join(safe(host)?).join(repo_folder(repo)?);
    let heads = top.join("heads").join(number.to_string());
    let made = |commit: &str| {
        let folder = heads.join(commit);
        folder.is_dir().then(|| Head {
            folder,
            commit: commit.to_string(),
        })
    };
    let wanted = commit_name(head);
    if let Some(head) = wanted.and_then(made) {
        return Ok(head);
    }
    let disk = |error| CopyError::Disk {
        repo: repo.to_string(),
        error,
    };
    fs::create_dir_all(&heads).map_err(disk)?;
    let lock = File::create(top.join("lock")).map_err(disk)?;
    // Held until this returns: another process making the same copy waits, then finds it made.
    lock.lock().map_err(disk)?;
    if let Some(head) = wanted.and_then(made) {
        return Ok(head);
    }
    let store = top.join("store.git");
    if !store.join("HEAD").is_file() {
        fs::create_dir_all(&store).map_err(disk)?;
        git(&store, &["init", "--quiet", "--bare"], None)?;
        // Files are written as committed, whatever the repository's `.gitattributes` ask of a checkout: no line
        // endings change and no filter (Git LFS, say) runs, so nothing is fetched but the commit itself. The store's
        // own attributes come before the repository's.
        fs::create_dir_all(store.join("info")).map_err(disk)?;
        fs::write(
            store.join("info/attributes"),
            "* -text -eol -filter -ident -working-tree-encoding\n",
        )
        .map_err(disk)?;
    }
    let has = |commit: &str| {
        git(
            &store,
            &["cat-file", "-e", &format!("{commit}^{{commit}}")],
            None,
        )
        .is_ok()
    };
    let commit = match wanted.filter(|commit| has(commit)) {
        Some(commit) => commit.to_string(),
        None => {
            let remote = remote();
            let ref_name = format!("refs/pull/{number}/head");
            // GitHub, Forgejo and Gitea all keep a pull request's head under this name, so it's fetched even from a
            // fork, and one commit deep, as nothing but the head is read.
            let fetched = git(
                &store,
                &[
                    "fetch",
                    "--quiet",
                    "--depth=1",
                    "--no-tags",
                    "--no-write-fetch-head",
                    &remote.url,
                    &format!("+{ref_name}:{ref_name}"),
                ],
                remote.authorization.as_deref(),
            );
            if let Err(error) = fetched {
                return Err(CopyError::Fetch {
                    repo: repo.to_string(),
                    number,
                    url: remote.url,
                    said: match error {
                        CopyError::Git { said, .. } => said,
                        other => other.to_string(),
                    },
                });
            }
            match wanted.filter(|commit| has(commit)) {
                Some(commit) => commit.to_string(),
                None => git(&store, &["rev-parse", &ref_name], None)?
                    .trim()
                    .to_string(),
            }
        }
    };
    if let Some(head) = made(&commit) {
        return Ok(head);
    }
    let folder = heads.join(&commit);
    let making = heads.join(format!(".making-{commit}"));
    let index = top.join("index");
    let _ = fs::remove_dir_all(&making);
    let _ = fs::remove_file(&index);
    fs::create_dir_all(&making).map_err(disk)?;
    // An index of its own, outside the store, so writing the files touches nothing another reader of the store uses.
    let index_env = [("GIT_INDEX_FILE", index.as_os_str())];
    git_with(&store, &["read-tree", &commit], &index_env, None)?;
    let work_tree = making.to_string_lossy();
    git_with(
        &store,
        &[
            "--work-tree",
            &work_tree,
            "checkout-index",
            "--all",
            "--force",
        ],
        &index_env,
        None,
    )?;
    let _ = fs::remove_file(&index);
    fs::rename(&making, &folder).map_err(disk)?;
    // The pull request's older heads aren't read again: a new commit is a new head.
    if let Ok(entries) = fs::read_dir(&heads) {
        for entry in entries.flatten() {
            if entry.file_name() != commit.as_str() {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    Ok(Head { folder, commit })
}

/// `head`, if it looks like a commit's full name, which can go in a path.
fn commit_name(head: &str) -> Option<&str> {
    (matches!(head.len(), 40 | 64) && head.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then_some(head)
}

/// One part of a path from what a forge says, which mustn't climb out of the caches or hide.
fn safe(part: &str) -> Result<&str, CopyError> {
    let fine = !part.is_empty()
        && !part.starts_with('.')
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'));
    fine.then_some(part)
        .ok_or_else(|| CopyError::Name(part.to_string()))
}

fn repo_folder(repo: &str) -> Result<PathBuf, CopyError> {
    let (owner, name) = repo
        .split_once('/')
        .ok_or_else(|| CopyError::Name(repo.to_string()))?;
    Ok(Path::new(safe(owner)?).join(safe(name)?))
}

fn git(store: &Path, args: &[&str], authorization: Option<&str>) -> Result<String, CopyError> {
    git_with(store, args, &[], authorization)
}

/// Runs git on the store, with `authorization` given to it through its environment as an extra header.
fn git_with(
    store: &Path,
    args: &[&str],
    env: &[(&str, &std::ffi::OsStr)],
    authorization: Option<&str>,
) -> Result<String, CopyError> {
    let mut command = Command::new("git");
    command
        .arg("--git-dir")
        .arg(store)
        .args(args)
        .envs(env.iter().copied())
        .env("GIT_TERMINAL_PROMPT", "0")
        // Without a prompt, a fetch the forge refuses fails rather than waiting on a password nobody will type.
        .env("GIT_ASKPASS", "true");
    if let Some(authorization) = authorization {
        // `GIT_CONFIG_*` is configuration that lives only in this process's environment. No credential helper is
        // asked either, so the token is never stored in the Keychain or elsewhere.
        command
            .env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env(
                "GIT_CONFIG_VALUE_0",
                format!("Authorization: {authorization}"),
            )
            .env("GIT_CONFIG_KEY_1", "credential.helper")
            .env("GIT_CONFIG_VALUE_1", "");
    }
    let output = command.output().map_err(CopyError::NoGit)?;
    if !output.status.success() {
        return Err(failed(args.first().copied().unwrap_or("git"), &output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn failed(doing: &str, output: &Output) -> CopyError {
    CopyError::Git {
        doing: doing.to_string(),
        said: String::from_utf8_lossy(&output.stderr).trim().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::{CopyError, Remote, at_head};

    /// A repository standing in for the forge, with pull request 7's head under `refs/pull/7/head` as a forge keeps
    /// it, and its first head's commit.
    fn forge(name: &str) -> (PathBuf, String) {
        let root =
            std::env::temp_dir().join(format!("redpen-copies-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("forge")).unwrap();
        let forge = root.join("forge");
        git(&forge, &["init", "--quiet", "--initial-branch=main"]);
        fs::write(forge.join("pool.rs"), "fn run() {}\n").unwrap();
        fs::write(forge.join(".gitattributes"), "*.rs text eol=crlf\n").unwrap();
        git(&forge, &["add", "."]);
        git(&forge, &["commit", "--quiet", "-m", "Start"]);
        fs::write(forge.join("pool.rs"), "fn run() {\n    lease();\n}\n").unwrap();
        git(&forge, &["commit", "--quiet", "-am", "Lease"]);
        git(&forge, &["update-ref", "refs/pull/7/head", "HEAD"]);
        git(&forge, &["reset", "--quiet", "--hard", "HEAD~"]);
        let head = rev(&forge, "refs/pull/7/head");
        (root, head)
    }

    fn git(root: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            // The forge's `.gitattributes` asks for CRLF, which git would warn of at every commit.
            .args(["-c", "core.safecrlf=false"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn rev(root: &Path, name: &str) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["rev-parse", name])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn remote(root: &Path) -> Remote {
        Remote {
            url: format!("file://{}", root.join("forge").display()),
            authorization: Some("Basic c2VjcmV0".to_string()),
        }
    }

    #[test]
    fn a_pull_requests_head_is_fetched_once_and_its_files_kept_as_committed() {
        let (root, head) = forge("once");
        let caches = root.join("caches");
        let fetches = Cell::new(0);
        let fetch = || {
            fetches.set(fetches.get() + 1);
            remote(&root)
        };
        let copy = at_head(&caches, "github.com", "acme/pool", 7, &head, fetch).unwrap();
        assert_eq!(copy.commit, head);
        assert_eq!(
            copy.folder,
            caches.join("github.com/acme/pool/heads/7").join(&head)
        );
        // As committed, though `.gitattributes` asks a checkout for CRLF: the agent reads what the pull request holds.
        assert_eq!(
            fs::read_to_string(copy.folder.join("pool.rs")).unwrap(),
            "fn run() {\n    lease();\n}\n"
        );
        let again = at_head(&caches, "github.com", "acme/pool", 7, &head, || {
            fetches.set(fetches.get() + 1);
            remote(&root)
        })
        .unwrap();
        assert_eq!(again, copy);
        assert_eq!(
            fetches.get(),
            1,
            "the head was there, so nothing was fetched"
        );
        // The token went to git in its environment only.
        let config =
            fs::read_to_string(caches.join("github.com/acme/pool/store.git/config")).unwrap();
        assert!(!config.contains("c2VjcmV0"), "{config}");
    }

    #[test]
    fn a_new_head_replaces_the_pull_requests_old_one() {
        let (root, first) = forge("new");
        let caches = root.join("caches");
        at_head(&caches, "github.com", "acme/pool", 7, &first, || {
            remote(&root)
        })
        .unwrap();
        let forge = root.join("forge");
        git(
            &forge,
            &["switch", "--quiet", "--detach", "refs/pull/7/head"],
        );
        fs::write(
            forge.join("pool.rs"),
            "fn run() {\n    lease();\n    work();\n}\n",
        )
        .unwrap();
        git(&forge, &["commit", "--quiet", "-am", "Work"]);
        git(&forge, &["update-ref", "refs/pull/7/head", "HEAD"]);
        // Red Pen hasn't seen the new commit yet, so it asks for the old one, which is still there.
        let head = rev(&forge, "HEAD");
        let copy = at_head(&caches, "github.com", "acme/pool", 7, &head, || {
            remote(&root)
        })
        .unwrap();
        assert_eq!(copy.commit, head);
        assert!(
            fs::read_to_string(copy.folder.join("pool.rs"))
                .unwrap()
                .contains("work();")
        );
        let heads: Vec<_> = fs::read_dir(caches.join("github.com/acme/pool/heads/7"))
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(heads, [head.as_str()]);
    }

    #[test]
    fn a_head_red_pen_hasnt_seen_is_read_at_the_commit_the_forge_has_now() {
        let (root, head) = forge("moved");
        let caches = root.join("caches");
        let copy = at_head(&caches, "github.com", "acme/pool", 7, "h", || remote(&root)).unwrap();
        assert_eq!(copy.commit, head);
    }

    #[test]
    fn a_pull_request_the_forge_doesnt_have_says_so() {
        let (root, head) = forge("missing");
        let caches = root.join("caches");
        let error = at_head(&caches, "github.com", "acme/pool", 8, &head, || {
            remote(&root)
        })
        .unwrap_err();
        assert!(
            matches!(error, CopyError::Fetch { number: 8, .. }),
            "{error}"
        );
    }

    #[test]
    fn names_from_a_forge_cant_lead_out_of_the_caches() {
        let (root, head) = forge("names");
        let caches = root.join("caches");
        for (host, repo) in [
            ("..", "acme/pool"),
            ("github.com", "../pool"),
            ("github.com", "acme/../.."),
        ] {
            assert!(
                matches!(
                    at_head(&caches, host, repo, 7, &head, || remote(&root)),
                    Err(CopyError::Name(_))
                ),
                "{host} {repo}"
            );
        }
    }
}
