//! Red Pen's links, read into what they open.
//!
//! From outside, a web page or another app may open one, so each is something harmless to ask for: a
//! window, Settings, or a pull request by its address. The scheme is `redpen:`, which the browser extension hands pull
//! requests to; `redpen-native:`, the app's first, still works.
//!
//! Inside, the agent writes `redpen:note/12` and `redpen:diff/owner/repo/123/src/pool.rs:11-14` in what it says, as
//! Red Pen's prompt tells it to; those only move around the app, and come from the Agent panel alone.

use redpen_core::notes::{Side, lines_linked, linked};
use redpen_core::{link_target, pull_to_pick};

use crate::{Core, FfiError};

/// This app's scheme, registered in its Info.
pub const SCHEME: &str = "redpen";

/// What a link opens.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RedPenLink {
    /// The main window.
    Window,
    Settings,
    /// A pull request by its address or `owner/name#12`: `key` is it in the lists, if it's there.
    Pull {
        repo: String,
        number: u64,
        key: Option<String>,
    },
    /// A note, on the changes of `subject` (a pull request's key, or Local Changes'), at its lines now as written.
    Note {
        id: i64,
        subject: Option<String>,
        repo: String,
        path: String,
        line: Option<u32>,
        old_side: bool,
    },
    /// Lines of a pull request's diff, or with no line the whole file.
    Lines {
        repo: String,
        number: u64,
        key: Option<String>,
        path: String,
        start: Option<u32>,
        end: Option<u32>,
        old_side: bool,
    },
    /// Local Changes in a clone folder, opened from the CLI or an agent.
    Local {
        folder: String,
    },
    /// A Plan Review session, opened from the CLI or an agent.
    Plan {
        id: String,
    },
    /// Nothing this app opens, and why.
    Nothing {
        why: String,
    },
}

/// This app's scheme, for a link it makes itself.
#[uniffi::export]
pub fn link_scheme() -> String {
    SCHEME.to_string()
}

impl Core {
    /// The pull request in the lists that is `repo`#`number`, on `host` if that's known.
    fn listed(
        &self,
        host: Option<&str>,
        repo: &str,
        number: u64,
    ) -> Result<Option<String>, FfiError> {
        let database = self.database();
        let accounts = database.accounts()?;
        Ok(database
            .cached_pulls()?
            .into_iter()
            .find(|pull| {
                pull.number == number
                    && pull.repo.eq_ignore_ascii_case(repo)
                    && host.is_none_or(|host| {
                        accounts.iter().any(|account| {
                            account.id == pull.account && account.host.eq_ignore_ascii_case(host)
                        })
                    })
            })
            .map(|pull| pull.key()))
    }

    fn outside(&self, url: &str) -> Result<RedPenLink, FfiError> {
        let Some(target) = link_target(url, SCHEME).or_else(|| link_target(url, "redpen-native"))
        else {
            return Ok(RedPenLink::Nothing {
                why: format!("{url} isn't a {SCHEME}: link"),
            });
        };
        Ok(match target.as_str() {
            "new" => RedPenLink::Window,
            "settings" => RedPenLink::Settings,
            pull if pull.starts_with("pull/") => match pull_to_pick(&pull["pull/".len()..]) {
                Some((host, repo, number)) => RedPenLink::Pull {
                    key: self.listed(host.as_deref(), &repo, number)?,
                    repo,
                    number,
                },
                None => RedPenLink::Nothing {
                    why: format!("{} isn't a pull request", &pull["pull/".len()..]),
                },
            },
            local if local.starts_with("local/") => {
                let folder = percent_decode(&local["local/".len()..]);
                if folder.is_empty() {
                    RedPenLink::Nothing {
                        why: "no folder was named".into(),
                    }
                } else {
                    RedPenLink::Local { folder }
                }
            }
            plan if plan.starts_with("plan/") => {
                let id = percent_decode(&plan["plan/".len()..]);
                if id.is_empty() {
                    RedPenLink::Nothing {
                        why: "no plan was named".into(),
                    }
                } else {
                    RedPenLink::Plan { id }
                }
            }
            other => RedPenLink::Nothing {
                why: format!("there's no {other} to open"),
            },
        })
    }

    fn inside(&self, url: &str) -> Result<RedPenLink, FfiError> {
        if let Some(id) = linked(url) {
            let Some(note) = self.database().note(id)? else {
                return Ok(RedPenLink::Nothing {
                    why: format!("note {id} has been deleted"),
                });
            };
            return Ok(RedPenLink::Note {
                id,
                subject: note.pull,
                repo: note.repo,
                path: note.path,
                line: note.lines.map(|lines| lines.start),
                old_side: note.lines.is_some_and(|lines| lines.side == Side::Old),
            });
        }
        if let Some(lines) = lines_linked(url) {
            return Ok(RedPenLink::Lines {
                key: self.listed(None, &lines.repo, lines.number)?,
                repo: lines.repo,
                number: lines.number,
                path: lines.path,
                start: lines.lines.map(|lines| lines.start),
                end: lines.lines.map(|lines| lines.end),
                old_side: lines.lines.is_some_and(|lines| lines.side == Side::Old),
            });
        }
        Ok(RedPenLink::Nothing {
            why: format!("{url} isn't a link to a note or to lines of a diff"),
        })
    }
}

#[uniffi::export]
impl Core {
    /// What `url` opens: with `outside`, a `redpen:` link macOS handed the app; else one the agent wrote in
    /// the Agent panel.
    pub fn read_link(&self, url: String, outside: bool) -> Result<RedPenLink, FfiError> {
        if outside {
            self.outside(&url)
        } else {
            self.inside(&url)
        }
    }
}

/// Decodes `%XX` UTF-8 escapes in a URL path segment.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::tests::{account, pull};

    fn core() -> Core {
        let core = Core::in_memory();
        let id = account(&core);
        core.database().cache_pulls(id, &[pull(id, 12)]).unwrap();
        core
    }

    #[test]
    fn a_page_may_ask_only_for_a_window_settings_or_a_pull_request() {
        let core = core();
        let read = |url: &str| core.read_link(url.into(), true).unwrap();
        assert_eq!(read("redpen:new"), RedPenLink::Window);
        // The scheme it had at first, which links already written keep.
        assert_eq!(read("redpen-native:new"), RedPenLink::Window);
        assert_eq!(read("redpen://settings/"), RedPenLink::Settings);
        assert_eq!(
            read("redpen:pull/https%3A%2F%2Fgithub.com%2Facme%2Fapi%2Fpull%2F12%2Ffiles"),
            RedPenLink::Pull {
                repo: "acme/api".into(),
                number: 12,
                key: Some(pull(1, 12).key()),
            }
        );
        assert_eq!(
            read("redpen:pull/acme/api%2399"),
            RedPenLink::Pull {
                repo: "acme/api".into(),
                number: 99,
                key: None,
            }
        );
        assert_eq!(
            read("redpen:local/%2Ftmp%2Fmy%20repo"),
            RedPenLink::Local {
                folder: "/tmp/my repo".into(),
            }
        );
        assert_eq!(
            read("redpen:plan/auth-redesign"),
            RedPenLink::Plan {
                id: "auth-redesign".into(),
            }
        );
        assert_eq!(read("redpen:new"), RedPenLink::Window);
        // The scheme it had at first, which links already written keep.
        assert_eq!(read("redpen-native:new"), RedPenLink::Window);
        assert_eq!(read("redpen://settings/"), RedPenLink::Settings);
        for refused in [
            "redpen:note/1",
            "redpen:diff/acme/api/12/a.rs:1",
            "https://example.com",
            "redpen:pull/nonsense",
        ] {
            assert!(
                matches!(read(refused), RedPenLink::Nothing { .. }),
                "{refused}"
            );
        }
    }

    #[test]
    fn the_agents_links_open_lines_of_a_diff_and_notes() {
        let core = core();
        let read = |url: &str| core.read_link(url.into(), false).unwrap();
        assert_eq!(
            read("redpen:diff/acme/api/12/src/pool.rs:14-11@old"),
            RedPenLink::Lines {
                repo: "acme/api".into(),
                number: 12,
                key: Some(pull(1, 12).key()),
                path: "src/pool.rs".into(),
                start: Some(11),
                end: Some(14),
                old_side: true,
            }
        );
        let id = core
            .add_note(
                pull(1, 12).key(),
                "acme/api".into(),
                "abc123".into(),
                "src/pool.rs".into(),
                7,
                false,
                "let pool = Pool::new();".into(),
                "Why a new pool?".into(),
            )
            .unwrap();
        assert_eq!(
            read(&format!("redpen:note/{id}")),
            RedPenLink::Note {
                id,
                subject: Some(pull(1, 12).key()),
                repo: "acme/api".into(),
                path: "src/pool.rs".into(),
                line: Some(7),
                old_side: false,
            }
        );
        assert!(matches!(
            read("redpen:note/404"),
            RedPenLink::Nothing { .. }
        ));
        assert!(matches!(
            read("redpen:settings"),
            RedPenLink::Nothing { .. }
        ));
        assert!(matches!(
            read("https://example.com"),
            RedPenLink::Nothing { .. }
        ));
        assert_eq!(link_scheme(), "redpen");
    }
}
