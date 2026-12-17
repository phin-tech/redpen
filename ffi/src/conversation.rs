//! What was said on a pull request, as Red Pen last kept it.

use jiff::Timestamp;
use redpen_core::{CommentKind, Verdict};

use crate::{Core, FfiError};

#[derive(Debug, uniffi::Enum)]
pub enum SaidKind {
    Reply,
    /// A review, with its verdict in words: Approved, Changes requested, Commented.
    Review {
        verdict: String,
    },
    /// A comment on a line of a file.
    Inline {
        path: String,
        line: Option<u32>,
    },
}

#[derive(Debug, uniffi::Record)]
pub struct Said {
    pub author: String,
    /// Seconds since 1970.
    pub at: i64,
    pub body: String,
    pub kind: SaidKind,
    pub bot: bool,
}

pub(crate) fn said(comments: Vec<redpen_core::Comment>) -> Vec<Said> {
    redpen_core::conversation(comments)
        .into_iter()
        .map(|comment| Said {
            author: comment.author,
            at: comment.at.as_second(),
            body: comment.body,
            bot: comment.bot,
            kind: match comment.kind {
                CommentKind::Reply => SaidKind::Reply,
                CommentKind::Review(verdict) => SaidKind::Review {
                    verdict: match verdict {
                        Verdict::Approved => "Approved",
                        Verdict::ChangesRequested => "Changes requested",
                        Verdict::Commented => "Commented",
                    }
                    .to_string(),
                },
                CommentKind::Inline { path, line, .. } => SaidKind::Inline { path, line },
            },
        })
        .collect()
}

#[uniffi::export]
impl Core {
    /// What was said on the pull request `key` names, as kept at `activity`; none if it wasn't kept then.
    pub fn load_conversation(
        &self,
        key: String,
        activity: i64,
    ) -> Result<Option<Vec<Said>>, FfiError> {
        let Ok(activity) = Timestamp::from_second(activity) else {
            return Ok(None);
        };
        Ok(self.database().conversation(&key, activity)?.map(said))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conversation_never_kept_is_none() {
        assert!(
            Core::in_memory()
                .load_conversation("1:o/r#2".into(), 1_700_000_000)
                .unwrap()
                .is_none()
        );
    }
}
