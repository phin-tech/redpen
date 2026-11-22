//! Prompts: messages to the agent kept under a name, to send with a key or a click instead of writing them each time.
//! Red Pen has its own, written for the tools it gives the agent, and you can add yours as `[[prompts]]` in the
//! settings file. Each is about the pull request you're looking at, or about the whole queue.

use serde::{Deserialize, Serialize};

/// What a prompt is about, which says which conversation it goes to.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum About {
    /// The pull request you're looking at, in its own conversation.
    #[default]
    Pull,
    /// All your pull requests, in the conversation about them all.
    Queue,
}

/// A prompt of your own, from the settings file:
///
/// ```toml
/// [[prompts]]
/// name = "Check the Migrations"
/// text = "Check this pull request's database migrations: …"
/// about = "pull"
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnPrompt {
    pub name: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "is_pull")]
    pub about: About,
}

fn is_pull(about: &About) -> bool {
    *about == About::Pull
}

/// A prompt, Red Pen's or yours, ready to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// The Command that sends it: `ask.review`, or `ask.own-1` for the first of yours.
    pub command: &'static str,
    /// What it's called in the menus, in English for Red Pen's own, which the app translates.
    pub name: String,
    pub about: About,
    /// What the agent is sent.
    pub text: String,
}

/// Red Pen's own prompts: the Command, its name, what it's about and what it says.
pub const BUILT_IN: [(&str, &str, About, &str); 9] = [
    ("ask.review", "Review It", About::Pull, REVIEW),
    ("ask.summary", "Summarize It", About::Pull, SUMMARY),
    ("ask.risks", "What Could It Break?", About::Pull, RISKS),
    ("ask.tests", "Check Its Tests", About::Pull, TESTS),
    (
        "ask.since",
        "What's New since I Looked?",
        About::Pull,
        SINCE,
    ),
    (
        "ask.house",
        "Check It against the House Notes",
        About::Pull,
        HOUSE,
    ),
    (
        "ask.answers",
        "Draft Answers to Its Review Comments",
        About::Pull,
        ANSWERS,
    ),
    ("ask.tour", "Give Me a Tour of It", About::Pull, TOUR),
    (
        "ask.triage",
        "What Should I Review First?",
        About::Queue,
        TRIAGE,
    ),
];

/// How many of your own prompts have a Command, as Saved Searches do.
pub const OWN_SLOTS: [&str; 9] = [
    "ask.own-1",
    "ask.own-2",
    "ask.own-3",
    "ask.own-4",
    "ask.own-5",
    "ask.own-6",
    "ask.own-7",
    "ask.own-8",
    "ask.own-9",
];

const REVIEW: &str = "Review this pull request. First read its notes, the team's House notes and what's been said on \
it, so you don't repeat them. Then go through the diff a file at a time. Put each problem that meets the bar on its \
lines as a wrong note, and each improvement worth making as a consider note; where you're sure of the fix, suggest the \
change instead. Then say here, in a few lines, whether it's ready and the one or \
two things that matter most.";

const SUMMARY: &str = "Summarize this pull request in a few short bullets: what it changes, why, from its description \
and conversation, and where a reviewer should look first. Write no notes.";

const RISKS: &str = "What could this pull request break? Look past the path it was written for: empty and unexpected \
input, errors and how they're reported, concurrency and ordering, data and migrations, callers and data saved by the \
version before, and security. Put each risk that meets the bar on its lines as a note, wrong if it's a bug and consider \
if it's worth guarding against, and list them here, the most serious first. If you find none, say so.";

const TESTS: &str = "Check this pull request's tests. Which of its changes do they cover, and what behaviour don't \
they? Put a consider note on each change that wants a test, saying what the test should check, and suggest the test \
where you can. Then say here whether the tests would fail if the change were wrong.";

const SINCE: &str = "What's changed in this pull request since I last looked? Use what Red Pen says is new and the \
diff, and tell me in a few bullets what the new commits do, whether they answer the notes and review comments made \
before them, and what's new that's worth a look. Resolve the notes the new code fixes.";

const HOUSE: &str = "Check this pull request against the team's House notes, which the notes tool gives. Where it goes \
against one, put a wrong note on its lines saying which. Then, if the change shows something lasting about this code \
that isn't written down, draft it as a house note on the lines it's about.";

const ANSWERS: &str = "Draft answers to the review comments on this pull request that are waiting on me. Read each \
comment and the code it's on, then draft an answer with draft_reply that agrees and says what will change, or says \
briefly why not. Skip comments already answered or resolved. List here the ones you answered, and any I need to \
decide.";

const TOUR: &str = "Give me a guided tour of this pull request using start_tour, designed to help me understand \
what it does, how it changes things, and what to look out for when reviewing.\n\n\
Before building the tour:\n\
1. Read the pull request description, conversation, existing notes and House notes, and the full diff.\n\
2. Use definitions, search and read_file to inspect callers, interfaces and surrounding code whenever the diff alone \
doesn't show the full impact.\n\n\
Then call start_tour with:\n\
- summary: 2-4 sentences explaining the goal and approach in plain language (not a list of files).\n\
- changes: 2-4 short bullets describing concrete before -> after behavioral or architectural shifts.\n\
- watch_out: 0-3 cross-cutting risks, assumptions or missing tests not tied to a single line.\n\
- skipped: a short note naming any mechanical, generated or boilerplate files you intentionally left out.\n\
- diagram: include a lightweight flow or architecture diagram (3-8 concise nodes with `id`, `label`, optional `detail`, \
`kind`: context|added|changed|removed, 1-based `stop` links on every added/changed/removed node and any context node \
that corresponds to a stop so clicking nodes jumps straight to code, and labeled `edges` with `dashed` for removed or \
indirect paths) whenever the pull request touches multiple files or components, changes data/control flow, or shifts \
architecture; omit it only for single-line or trivial edits.\n\
- stops: 4-10 stops for a typical change (up to 20 only for genuinely large changes), ordered by narrative flow, never \
alphabetically. Start at the center of gravity (the core type, entry point or behavioral shift that makes the rest \
click) and follow cause -> effect (core change -> wiring and callers -> edge cases or migrations -> tests). Group \
stops into 2-4 short chapters if there are 6 or more.\n\n\
For each stop:\n\
- Anchor on the tightest meaningful line range (usually 1-15 lines). Don't start with Cargo.toml, imports or lockfiles \
unless that is the change.\n\
- In body, explain why and how behavior changes; never paraphrase syntax the reader can already see.\n\
- Add watch_out only on the 2-5 stops where a reviewer should slow down and verify something concrete (caller impact, \
error handling, concurrency or cancellation, data or migration safety, implicit assumptions or subtle edge cases). Name \
the specific scenario or caller to check.\n\n\
Do not write review notes with add_note during a tour; keep findings and judgment calls in watch_out. In the \
conversation, say only that the tour is ready (and to open the changes with c if not looking at them).";

const TOUR_DIAGRAM: &str = "Add a lightweight flow or architecture diagram to the current tour of this pull request \
using set_tour_diagram. Include 3-8 concise nodes (`id`, `label`, optional `detail`, `kind`: context|added|changed|removed, \
and 1-based `stop` links on every added/changed/removed node and any context node that maps to an existing tour stop so \
clicking a node jumps straight to that stop) and labeled `edges` (`from`, `to`, optional `label`, optional `dashed` for \
removed or indirect paths) showing what this pull request changes and how the pieces connect. Keep all existing stops \
intact. In the conversation, say only that the diagram is ready.";

const TRIAGE: &str = "Look at the pull requests waiting on my review and tell me which to review first, and why, in \
a short ordered list: what's holding someone up, what's small and quick, what's risky or failing, and what can wait. \
Name each as owner/repo#number.";

/// The tour Red Pen asks for from the Tour button, the same as `ask.tour` sends.
pub fn tour() -> &'static str {
    TOUR
}

/// The tour prompt tailored to the user's diagram preference, standing Settings instructions, and any per-run focus.
pub fn tour_for(diagrams: crate::TourDiagrams, extra_instructions: &str, focus: &str) -> String {
    let mut prompt = match diagrams {
        crate::TourDiagrams::WhenHelpful => TOUR.to_string(),
        crate::TourDiagrams::Always => format!(
            "{TOUR}\n\nImportant: always include a `diagram` (3-8 concise nodes linked to 1-based stops, with labeled edges)."
        ),
        crate::TourDiagrams::Off => {
            format!("{TOUR}\n\nDo not include a `diagram` in this tour.")
        }
    };
    let extra = extra_instructions.trim();
    if !extra.is_empty() {
        prompt.push_str("\n\nAdditional standing instructions from the reviewer:\n");
        prompt.push_str(extra);
    }
    let focus = focus.trim();
    if !focus.is_empty() {
        prompt.push_str("\n\nFor this specific tour, pay special attention to:\n");
        prompt.push_str(focus);
    }
    prompt
}

/// Asks the agent to attach a diagram to the pull request's existing tour without rebuilding its stops.
pub fn tour_diagram() -> &'static str {
    TOUR_DIAGRAM
}

/// Every prompt, Red Pen's first and then the first nine of `own`, each with its Command.
pub fn all(own: &[OwnPrompt]) -> Vec<Prompt> {
    let built_in = BUILT_IN.iter().map(|(command, name, about, text)| Prompt {
        command,
        name: name.to_string(),
        about: *about,
        text: text.to_string(),
    });
    let own = own.iter().zip(OWN_SLOTS).map(|(prompt, command)| Prompt {
        command,
        name: prompt.name.clone(),
        about: prompt.about,
        text: prompt.text.clone(),
    });
    built_in.chain(own).collect()
}

/// The prompt the Command `command` sends, if there is one: an `ask.own-…` past the last of `own` has none.
pub fn find(command: &str, own: &[OwnPrompt]) -> Option<Prompt> {
    all(own)
        .into_iter()
        .find(|prompt| prompt.command == command)
}

/// What a prompt is called in the Agent panel's `/` menu: Red Pen's by their Command (`review`), and yours by their
/// name, in lowercase with a dash for each space (`check-the-migrations`).
pub fn slash(prompt: &Prompt) -> String {
    match prompt.command.strip_prefix("ask.") {
        Some(name) if !name.starts_with("own-") => name.to_string(),
        _ => prompt
            .name
            .split_whitespace()
            .map(|word| {
                word.chars()
                    .filter(|c| c.is_alphanumeric() || *c == '-')
                    .collect::<String>()
                    .to_lowercase()
            })
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join("-"),
    }
}

/// The prompt the `/` menu calls `name`.
pub fn by_slash(name: &str, own: &[OwnPrompt]) -> Option<Prompt> {
    all(own).into_iter().find(|prompt| slash(prompt) == name)
}

#[cfg(test)]
mod tests {
    use super::{About, OwnPrompt, all, by_slash, find, slash};

    fn own(name: &str, about: About) -> OwnPrompt {
        OwnPrompt {
            name: name.to_string(),
            text: format!("{name}, please."),
            about,
        }
    }

    #[test]
    fn your_own_prompts_follow_red_pens_each_with_a_command_of_its_own() {
        let prompts = all(&[
            own("Check the Migrations", About::Pull),
            own("Morning", About::Queue),
        ]);
        let commands: Vec<&str> = prompts.iter().map(|prompt| prompt.command).collect();
        assert_eq!(commands.first(), Some(&"ask.review"));
        assert_eq!(&commands[commands.len() - 2..], ["ask.own-1", "ask.own-2"]);
        assert_eq!(
            find(
                "ask.own-2",
                &[
                    own("Check the Migrations", About::Pull),
                    own("Morning", About::Queue)
                ]
            )
            .map(|prompt| (prompt.text, prompt.about)),
            Some(("Morning, please.".to_string(), About::Queue))
        );
    }

    #[test]
    fn the_slash_menu_names_red_pens_prompts_by_their_command_and_yours_by_their_name() {
        let mine = [own("Check the Migrations, please!", About::Pull)];
        let names: Vec<String> = all(&mine).iter().map(slash).collect();
        assert_eq!(names[0], "review");
        assert_eq!(
            names.last().map(String::as_str),
            Some("check-the-migrations-please")
        );
        assert_eq!(
            by_slash("check-the-migrations-please", &mine).map(|prompt| prompt.command),
            Some("ask.own-1")
        );
        assert_eq!(by_slash("nothing", &mine), None);
    }

    #[test]
    fn a_command_past_your_last_prompt_sends_nothing() {
        assert_eq!(find("ask.own-1", &[]), None);
        assert_eq!(find("ask.nothing", &[]), None);
    }

    #[test]
    fn only_the_first_nine_of_your_prompts_have_a_command() {
        let many: Vec<OwnPrompt> = (1..=12)
            .map(|n| own(&format!("Prompt {n}"), About::Pull))
            .collect();
        assert_eq!(all(&many).len(), super::BUILT_IN.len() + 9);
    }

    #[test]
    fn a_prompt_of_your_own_is_about_a_pull_request_unless_it_says_otherwise() {
        let read: OwnPrompt = toml::from_str("name = \"Mine\"\ntext = \"Look.\"").unwrap();
        assert_eq!(read.about, About::Pull);
        let read: OwnPrompt =
            toml::from_str("name = \"Mine\"\ntext = \"Look.\"\nabout = \"queue\"").unwrap();
        assert_eq!(read.about, About::Queue);
    }

    #[test]
    fn tour_for_composes_diagram_mode_standing_instructions_and_per_run_focus() {
        let prompt = super::tour_for(
            crate::TourDiagrams::Always,
            "Check SQL migrations.",
            "Focus on auth and retry backoff.",
        );
        assert!(prompt.contains("always include a `diagram`"));
        assert!(prompt.contains(
            "Additional standing instructions from the reviewer:\nCheck SQL migrations."
        ));
        assert!(prompt.contains(
            "For this specific tour, pay special attention to:\nFocus on auth and retry backoff."
        ));
        let plain = super::tour_for(crate::TourDiagrams::Off, "  ", "");
        assert!(plain.contains("Do not include a `diagram`"));
        assert!(!plain.contains("Additional standing instructions"));
        assert!(!plain.contains("For this specific tour"));
    }
}
