//! Validate: a second agent, chosen when it's asked for (its harness, model and effort), checks what a note or a
//! review comment on the diff says against the code, and its verdict is kept as a note of yours under it, which stays
//! in Red Pen unless you promote it.

use typecase_agent::{AgentKind, Chosen};

/// What's being checked: a note and its replies, or a review comment on the Forge and its replies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    /// Where it is: `src/pool.rs:11-14`, or the file alone for one on a whole file.
    pub at: String,
    /// The lines it's on, as the diff had them when it was written; empty for one on a whole file.
    pub code: String,
    /// What was said, first the comment and then each reply, by whom.
    pub said: Vec<(String, String)>,
}

/// What the validator is told to do. The comment itself is given after, as data (`context`).
pub const RULES: &str = "Someone left the comment below on this pull request's diff. Your job is to check whether \
it's right, not to review the pull request. Start with diff, read the lines it's on, and read whatever else decides it \
with read_file, search and definitions: the callers, the types, the tests. Don't write notes or report findings; your \
answer is kept for you. Answer with one word on the first line, alone: Confirmed if the code does what the comment says \
and it matters as it says; Wrong if the code contradicts it, or the problem can't happen the way it's called; Doubtful \
if it's partly right, or one fact you couldn't read would decide it. Then, in a few sentences, say why, quoting the \
lines you read that show it, with their file and line. If it's Doubtful, name the fact that would settle it.";

/// A validator's verdict on a comment, from the first word of its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Confirmed,
    Doubtful,
    Wrong,
}

impl Verdict {
    pub fn word(self) -> &'static str {
        match self {
            Verdict::Confirmed => "Confirmed",
            Verdict::Doubtful => "Doubtful",
            Verdict::Wrong => "Wrong",
        }
    }
}

/// The comment as the validator is given it, after `RULES`: where it is, the code, and what was said, quoted.
pub fn context(claim: &Claim) -> String {
    let code = match claim.code.trim_end() {
        "" => String::new(),
        code => format!("```\n{code}\n```\n"),
    };
    let said: String = claim
        .said
        .iter()
        .map(|(by, body)| format!("{by} said:\n> {}\n", body.trim().replace('\n', "\n> ")))
        .collect();
    format!("The comment, on {}:\n{code}\n{said}", claim.at)
}

/// The verdict the answer starts with, if it starts with one: its first word, with any Markdown around it.
pub fn verdict(answer: &str) -> Option<Verdict> {
    let first = answer.split_whitespace().next()?;
    let word = first.trim_matches(|c: char| !c.is_alphabetic());
    [Verdict::Confirmed, Verdict::Doubtful, Verdict::Wrong]
        .into_iter()
        .find(|verdict| verdict.word().eq_ignore_ascii_case(word))
}

/// Who validated, as the note under the comment says: `claude · opus · high`, or the agent alone for its own model.
pub fn by(agent: AgentKind, chosen: &Chosen) -> String {
    [
        Some(crate::settings::agent_key(agent)),
        chosen.model.clone(),
        chosen.effort.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

/// The note kept for an answer: the verdict in bold where it starts, and what it said after. An answer that doesn't
/// start with a verdict is kept as it is, as Doubtful, since nothing was decided.
pub fn reply(answer: &str) -> String {
    let answer = answer.trim();
    match verdict(answer) {
        Some(verdict) => {
            let rest = answer
                .split_once(char::is_whitespace)
                .map_or("", |(_, rest)| rest)
                .trim_start_matches(|c: char| c.is_whitespace() || "*_:.—-".contains(c));
            format!("**{}** {rest}", verdict.word())
                .trim_end()
                .to_string()
        }
        None => format!("**{}** {answer}", Verdict::Doubtful.word()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Claim, Verdict, by, context, reply, verdict};
    use typecase_agent::{AgentKind, Chosen};

    #[test]
    fn the_verdict_is_read_from_the_first_word_whatever_markdown_is_around_it() {
        assert_eq!(verdict("Confirmed\n\nIt does."), Some(Verdict::Confirmed));
        assert_eq!(verdict("**Wrong** — it can't."), Some(Verdict::Wrong));
        assert_eq!(verdict("doubtful: maybe"), Some(Verdict::Doubtful));
        assert_eq!(verdict("I think it's right."), None);
    }

    #[test]
    fn the_note_kept_says_the_verdict_first_in_bold() {
        assert_eq!(
            reply("Confirmed\n\n`pool.rs:12` drops the lock first."),
            "**Confirmed** `pool.rs:12` drops the lock first."
        );
        assert_eq!(
            reply("**Wrong**: it's never None."),
            "**Wrong** it's never None."
        );
        assert_eq!(reply("It might be."), "**Doubtful** It might be.");
    }

    #[test]
    fn the_validator_is_named_by_its_agent_model_and_effort() {
        let chosen = Chosen::new(Some("opus".into()), Some("high".into()));
        assert_eq!(by(AgentKind::Claude, &chosen), "claude · opus · high");
        assert_eq!(by(AgentKind::Pi, &Chosen::default()), "pi");
    }

    #[test]
    fn the_comment_is_given_with_its_lines_and_each_thing_said() {
        let claim = Claim {
            at: "src/pool.rs:11-12".to_string(),
            code: "let a = 1;\nlet b = 2;\n".to_string(),
            said: vec![
                ("claude".to_string(), "This races.\nTwice.".to_string()),
                ("you".to_string(), "Does it?".to_string()),
            ],
        };
        insta::assert_snapshot!(context(&claim));
    }
}
