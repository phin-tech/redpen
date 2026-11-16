//! Specialists: the agents a review by several asks at once, each about one kind of problem, in a copy of Red Pen's
//! data of its own. Red Pen has its own ([`BUILT_IN`]). The settings file turns them off, changes the agent, model
//! or instructions of one, and adds more:
//!
//! ```toml
//! [specialists]
//! at_once = 3
//! timeout_minutes = 30
//! max_tool_calls = 30
//! off = ["removed"]
//!
//! [[specialist]]
//! name = "migrations"
//! looks_for = "Database migrations: …"
//! agent = "pi"
//!
//! [[specialist]]
//! name = "tests"
//! model = "haiku"
//! ```
//!
//! What's in the file is read as words and plain numbers, so a mistyped agent or a negative number can't stop the
//! whole settings file from being read (which would bring back every default). It's checked here instead, by
//! [`plan`], and what's wrong is said in sentences: in Settings, and by a review that can't start.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::agent::{AgentKind, Chosen};
use crate::settings::Settings;

/// Red Pen's own specialists: each one's name, which `--specialists` and the settings file take, and what it looks
/// for. All but `general`, which overlaps the rest, are asked unless the settings file says otherwise.
pub const BUILT_IN: [(&str, &str); 6] = [
    (
        "concurrency",
        "Concurrency and state: two callers at once, a second call, a cancel, a step that fails halfway, shared or \
         global state, lifetimes and ordering. Name the interleaving or order of events that breaks it.",
    ),
    (
        "contracts",
        "Contracts and callers: what other code, other files, docs, clients or proxies depend on what changed. Find the \
         other side of every promise (a returned shape, a header, an error, a text another file parses) and read it.",
    ),
    (
        "tests",
        "The tests and docs: would the new or changed tests fail if the behavior broke? Does one still assert the old \
         behavior? Does a doc line promise something the code doesn't do? Use the failing checks if there are any.",
    ),
    (
        "security",
        "Security and trust: input that crosses a trust boundary, identity or permission taken from the wrong place, \
         secrets, injection, unsafe memory or resource handling, and what an attacker or a malformed input does.",
    ),
    (
        "removed",
        "Removed and changed behavior: what the code used to do that it no longer does, callers that relied on it, and \
         anything deleted or renamed that something else still uses.",
    ),
    (
        "general",
        "Whatever you judge most likely to be wrong, in the change as a whole.",
    ),
];

/// What every specialist is told after what it looks for, Red Pen's or yours.
pub const RULES: &str = "Your tools are Red Pen's: diff, search, files, read_file, definitions, checks, \
notes and report_finding, which your harness may list under another name, such as mcp__redpen__diff. Start with diff. \
Look only for this. Hold what you find to the bar you were given for notes, except \
for a fact you couldn't read, below. You can't write notes. Report each problem you find with the report_finding \
tool: the file and line, a priority, the input or state that breaks it, what goes wrong where, and the lines you read \
that show it, quoted. Report a problem you think is real even when one fact you couldn't read would decide it: give it \
confidence 0.6 and end its failure with `Not shown: <that fact>`. The collector checks every report against the code, \
so you're not the last word, and a real problem you don't report is lost. A collector reads every specialist's reports, \
merges what's the same, and posts the notes. Say nothing about anything outside your specialty, and no problem found \
is a fine answer.";

/// How a review by specialists runs, as `[specialists]` in the settings file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Specialists {
    /// How many are asked at once. Each is an agent of its own, with its model's rate limit and a laptop's memory to
    /// share.
    pub at_once: i64,
    /// The longest each is given to answer, in minutes.
    pub timeout_minutes: i64,
    /// The most tool calls each makes before it's told to answer with what it has.
    pub max_tool_calls: i64,
    /// Red Pen's own specialists not to ask, by name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub off: Vec<String>,
}

impl Default for Specialists {
    fn default() -> Self {
        Self {
            at_once: 3,
            timeout_minutes: 30,
            max_tool_calls: 30,
            off: vec![],
        }
    }
}

impl Specialists {
    /// Nothing's been changed, so the settings file needn't say anything.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// A specialist of yours, or a change to one of Red Pen's, as `[[specialist]]` in the settings file. What's left out
/// is Red Pen's: its instructions for one of its own, and the agent and model chosen in Settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OwnSpecialist {
    /// Its name, in lowercase letters, digits and dashes: one of Red Pen's to change it, any other to add one.
    pub name: String,
    /// What it looks for, said to it as Red Pen's say theirs. A new one needs it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub looks_for: Option<String>,
    /// The agent that's asked, by its name in the settings file: `claude`, `pi`, `omp`, `pig` or `acp`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// A specialist as it's asked: what it looks for, by which agent and model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Specialist {
    pub name: String,
    pub looks_for: String,
    pub agent: AgentKind,
    pub chosen: Chosen,
    /// Asked when none are named: on, unless it's turned off, or it's `general`, which is off unless it's listed.
    pub on: bool,
    /// Added or changed in the settings file, rather than Red Pen's own as it is.
    pub own: bool,
}

impl Specialist {
    /// Which agent and model ask it, as the settings file names them: `claude · haiku`, or `pi` for its own model.
    pub fn asked_by(&self) -> String {
        let agent = crate::settings::agent_key(self.agent);
        match &self.chosen.model {
            Some(model) => format!("{agent} · {model}"),
            None => agent,
        }
    }

    /// What it's told in place of a prompt: what it looks for, and the rules every specialist has.
    pub fn message(&self) -> String {
        format!(
            "Review this pull request for one thing, your specialty. {}\n\n{RULES}",
            self.looks_for
        )
    }
}

/// Every specialist there is, and how a review by them runs: what [`plan`] makes of the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Red Pen's in their order, then yours in the file's.
    pub specialists: Vec<Specialist>,
    pub at_once: usize,
    pub timeout: Duration,
    pub max_tool_calls: usize,
}

impl Plan {
    /// The specialists named, or with none, every one that's on. A name turned off is still asked when it's named.
    pub fn choose(&self, names: Option<&[String]>) -> Result<Vec<&Specialist>, String> {
        let Some(names) = names else {
            return Ok(self.specialists.iter().filter(|one| one.on).collect());
        };
        names
            .iter()
            .map(|name| {
                self.specialists
                    .iter()
                    .find(|one| one.name == *name)
                    .ok_or_else(|| {
                        format!(
                            "There's no specialist called {name}. There are: {}.",
                            self.names().join(", ")
                        )
                    })
            })
            .collect()
    }

    fn names(&self) -> Vec<&str> {
        self.specialists
            .iter()
            .map(|one| one.name.as_str())
            .collect()
    }
}

/// The most at once, the longest timeout in minutes and the most tool calls the settings file may ask for.
const MOST_AT_ONCE: i64 = 8;
const LONGEST_MINUTES: i64 = 240;
const MOST_TOOL_CALLS: i64 = 500;

/// What the settings make of the specialists, or every way they're wrong, each a sentence.
pub fn plan(settings: &Settings) -> Result<Plan, Vec<String>> {
    let mut wrong = vec![];
    let table = &settings.specialists;
    let within = |value: i64, most: i64, key: &str, wrong: &mut Vec<String>| {
        if (1..=most).contains(&value) {
            usize::try_from(value).unwrap_or(1)
        } else {
            wrong.push(format!(
                "[specialists] {key} is {value}; it can be from 1 to {most}."
            ));
            1
        }
    };
    let at_once = within(table.at_once, MOST_AT_ONCE, "at_once", &mut wrong);
    let minutes = within(
        table.timeout_minutes,
        LONGEST_MINUTES,
        "timeout_minutes",
        &mut wrong,
    );
    let max_tool_calls = within(
        table.max_tool_calls,
        MOST_TOOL_CALLS,
        "max_tool_calls",
        &mut wrong,
    );
    let mut specialists: Vec<Specialist> = BUILT_IN
        .iter()
        .map(|(name, looks_for)| Specialist {
            name: (*name).to_string(),
            looks_for: (*looks_for).to_string(),
            agent: settings.agent,
            chosen: settings.chosen(settings.agent),
            on: *name != "general",
            own: false,
        })
        .collect();
    let mut seen: Vec<&str> = vec![];
    for own in &settings.specialist {
        let name = own.name.as_str();
        if let Err(why) = check_name(name) {
            wrong.push(why);
            continue;
        }
        if seen.contains(&name) {
            wrong.push(format!(
                "There are two [[specialist]] called {name}; put what they say in one."
            ));
            continue;
        }
        seen.push(name);
        let looks_for = own
            .looks_for
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        let agent = match own.agent.as_deref().map(str::trim) {
            None => settings.agent,
            Some(word) => match agent_named(word) {
                Some(agent) => agent,
                None => {
                    wrong.push(format!(
                        "The specialist {name} has agent = \"{word}\", which isn't one. The agents are claude, pi, \
                         omp, pig and acp."
                    ));
                    continue;
                }
            },
        };
        if agent == AgentKind::Acp && settings.acp.is_none() {
            wrong.push(format!(
                "The specialist {name} is asked by an ACP agent, but none is chosen in Settings › Agent."
            ));
            continue;
        }
        // A model belongs to its agent, so one that changes only the agent takes what's chosen for that agent.
        let base = settings.chosen(agent);
        let chosen = Chosen::new(
            own.model.clone().or(base.model),
            own.effort.clone().or(base.effort),
        );
        match specialists.iter_mut().find(|one| one.name == name) {
            Some(one) => {
                if let Some(text) = looks_for {
                    one.looks_for = text.to_string();
                }
                one.agent = agent;
                one.chosen = chosen;
                // Listing `general` is how it's asked.
                one.on = true;
                one.own = true;
            }
            None => match looks_for {
                Some(text) => specialists.push(Specialist {
                    name: name.to_string(),
                    looks_for: text.to_string(),
                    agent,
                    chosen,
                    on: true,
                    own: true,
                }),
                None => wrong.push(format!(
                    "The specialist {name} isn't one of Red Pen's, so it needs looks_for, saying what it looks for."
                )),
            },
        }
    }
    for name in &table.off {
        match specialists.iter_mut().find(|one| one.name == *name) {
            Some(one) => one.on = false,
            None => wrong.push(format!(
                "[specialists] off names {name}, but there's no specialist called that."
            )),
        }
    }
    if wrong.is_empty() && !specialists.iter().any(|one| one.on) {
        wrong.push("Every specialist is turned off, so there's no one to ask.".to_string());
    }
    if !wrong.is_empty() {
        return Err(wrong);
    }
    Ok(Plan {
        specialists,
        at_once,
        timeout: Duration::from_secs(minutes as u64 * 60),
        max_tool_calls,
    })
}

/// A name that's safe as a folder, in a comma-separated list, and on a note: lowercase letters, digits and dashes.
fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("A [[specialist]] has no name.".to_string());
    }
    let fine = name.len() <= 40
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-');
    if fine {
        Ok(())
    } else {
        Err(format!(
            "The specialist \"{name}\" needs a name of lowercase letters, digits and dashes, 40 at most."
        ))
    }
}

/// The agent the settings file calls `word`.
fn agent_named(word: &str) -> Option<AgentKind> {
    serde_json::from_value(serde_json::Value::String(word.to_lowercase())).ok()
}

#[cfg(test)]
mod tests {
    use super::{OwnSpecialist, Specialists, plan};
    use crate::agent::{AgentKind, Chosen};
    use crate::settings::Settings;

    fn names(settings: &Settings) -> Vec<String> {
        plan(settings)
            .unwrap()
            .choose(None)
            .unwrap()
            .iter()
            .map(|one| one.name.clone())
            .collect()
    }

    #[test]
    fn with_nothing_set_red_pens_five_are_asked_three_at_a_time() {
        let settings = Settings::default();
        assert_eq!(
            names(&settings),
            ["concurrency", "contracts", "tests", "security", "removed"]
        );
        let plan = plan(&settings).unwrap();
        assert_eq!(plan.at_once, 3);
        assert_eq!(plan.max_tool_calls, 30);
        assert_eq!(plan.timeout.as_secs(), 30 * 60);
    }

    #[test]
    fn one_of_yours_is_asked_beside_red_pens_and_one_can_be_turned_off() {
        let settings = Settings {
            specialists: Specialists {
                off: vec!["removed".into()],
                ..Specialists::default()
            },
            specialist: vec![OwnSpecialist {
                name: "migrations".into(),
                looks_for: Some("Database migrations.".into()),
                ..OwnSpecialist::default()
            }],
            ..Settings::default()
        };
        assert_eq!(
            names(&settings),
            [
                "concurrency",
                "contracts",
                "tests",
                "security",
                "migrations"
            ]
        );
        let plan = plan(&settings).unwrap();
        let migrations = plan.choose(Some(&["migrations".into()])).unwrap()[0];
        assert!(migrations.message().starts_with(
            "Review this pull request for one thing, your specialty. Database migrations."
        ));
        assert!(
            migrations.message().contains("report_finding"),
            "held to the same rules"
        );
        assert_eq!(
            plan.choose(Some(&["removed".into()])).unwrap()[0].name,
            "removed",
            "named, one turned off is still asked"
        );
    }

    #[test]
    fn a_specialist_can_have_its_own_agent_and_model_and_otherwise_has_the_one_chosen_in_settings()
    {
        let mut settings = Settings {
            agent: AgentKind::Claude,
            specialist: vec![
                OwnSpecialist {
                    name: "tests".into(),
                    model: Some("haiku".into()),
                    ..OwnSpecialist::default()
                },
                OwnSpecialist {
                    name: "security".into(),
                    agent: Some("Pi".into()),
                    ..OwnSpecialist::default()
                },
            ],
            ..Settings::default()
        };
        settings.set_chosen(
            AgentKind::Claude,
            Chosen::new(Some("opus".into()), Some("high".into())),
        );
        settings.set_chosen(AgentKind::Pi, Chosen::new(Some("gpt".into()), None));
        let plan = plan(&settings).unwrap();
        let one = |name: &str| {
            plan.specialists
                .iter()
                .find(|one| one.name == name)
                .unwrap()
        };
        assert_eq!(one("concurrency").agent, AgentKind::Claude);
        assert_eq!(one("concurrency").chosen.model.as_deref(), Some("opus"));
        assert_eq!(one("tests").chosen.model.as_deref(), Some("haiku"));
        assert_eq!(
            one("tests").chosen.effort.as_deref(),
            Some("high"),
            "kept where it isn't changed"
        );
        assert_eq!(one("security").agent, AgentKind::Pi);
        assert_eq!(
            one("security").chosen.model.as_deref(),
            Some("gpt"),
            "the model chosen for its own agent, not claude's"
        );
        assert!(one("tests").own && !one("concurrency").own);
    }

    #[test]
    fn a_name_that_isnt_a_specialist_is_refused_with_the_ones_there_are() {
        let plan = plan(&Settings::default()).unwrap();
        let said = plan.choose(Some(&["luck".into()])).unwrap_err();
        assert!(said.starts_with("There's no specialist called luck. There are: concurrency,"));
    }

    #[test]
    fn a_specialist_says_which_agent_and_model_ask_it() {
        let mut settings = Settings {
            agent: AgentKind::Pi,
            ..Settings::default()
        };
        assert_eq!(plan(&settings).unwrap().specialists[0].asked_by(), "pi");
        settings.set_chosen(AgentKind::Pi, Chosen::new(Some("gpt-5".into()), None));
        assert_eq!(
            plan(&settings).unwrap().specialists[0].asked_by(),
            "pi · gpt-5"
        );
    }

    #[test]
    fn listing_general_asks_it_too() {
        let settings = Settings {
            specialist: vec![OwnSpecialist {
                name: "general".into(),
                ..OwnSpecialist::default()
            }],
            ..Settings::default()
        };
        assert!(names(&settings).contains(&"general".to_string()));
    }

    #[test]
    fn whats_wrong_in_the_settings_file_is_said_in_sentences() {
        let settings = Settings {
            specialists: Specialists {
                at_once: 0,
                off: vec!["luck".into()],
                ..Specialists::default()
            },
            specialist: vec![
                OwnSpecialist {
                    name: "../up".into(),
                    looks_for: Some("x".into()),
                    ..OwnSpecialist::default()
                },
                OwnSpecialist {
                    name: "docs".into(),
                    ..OwnSpecialist::default()
                },
                OwnSpecialist {
                    name: "tests".into(),
                    agent: Some("claud".into()),
                    ..OwnSpecialist::default()
                },
                OwnSpecialist {
                    name: "gemini".into(),
                    looks_for: Some("x".into()),
                    agent: Some("acp".into()),
                    ..OwnSpecialist::default()
                },
            ],
            ..Settings::default()
        };
        let wrong = plan(&settings).unwrap_err();
        assert_eq!(wrong.len(), 6, "{wrong:#?}");
        assert!(wrong[0].contains("at_once is 0; it can be from 1 to 8"));
        assert!(
            wrong
                .iter()
                .any(|said| said.contains("\"../up\" needs a name"))
        );
        assert!(
            wrong
                .iter()
                .any(|said| said.contains("docs isn't one of Red Pen's"))
        );
        assert!(
            wrong
                .iter()
                .any(|said| said.contains("agent = \"claud\", which isn't one"))
        );
        assert!(
            wrong
                .iter()
                .any(|said| said.contains("none is chosen in Settings › Agent"))
        );
        assert!(wrong.iter().any(|said| said.contains("off names luck")));
    }

    #[test]
    fn a_mistyped_specialist_leaves_the_rest_of_the_settings_file_read() {
        let text = "refresh_minutes = 7\n[specialists]\nat_once = -2\n[[specialist]]\nname = \"x\"\nagent = \"nope\"\n";
        let settings: Settings = toml::from_str(text).unwrap();
        assert_eq!(settings.refresh_minutes, 7);
        assert!(plan(&settings).is_err());
    }
}
