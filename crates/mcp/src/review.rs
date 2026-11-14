//! `redpen review`: one of the prompts the Agent panel sends (`/review`, `/risks`, yours by name), answered about a
//! pull request by the agent chosen in Settings with no window open, so it can be run from a terminal, cron or
//! launchd. `redpen track` adds a pull request that asks nothing of you first. What the agent writes reaches the same places the panel's does: its notes on the diff, and its answer in
//! that pull request's conversation in the Agent panel, as well as on stdout. `--queue` asks about each pull request
//! in the Review Queue that hasn't been asked about at its head, so running it again only asks about what's new.

use std::fs::File;
use std::path::PathBuf;
use std::time::Duration;

use redpen_core::database::Database;
use redpen_core::headless::{self, Ask};
use redpen_core::prompts::{self, About, Prompt};
use redpen_core::{Item, Narrow, Section, Settings};
use typecase_agent::{Briefing, Server};

use crate::{On, lists, names, tree};

/// What reviewing needs from the app: its settings, its binary (which serves the MCP and runs as `redpen`), the folder
/// the Agent panel's agent works in, and where the panel keeps its conversations.
pub struct Reviewer {
    pub settings: Settings,
    pub binary: PathBuf,
    pub folder: PathBuf,
    pub conversations: Option<PathBuf>,
}

/// The most tool calls an agent makes about one pull request before it's told to answer with what it has, unless
/// `--max-tool-calls` says otherwise.
const MAX_TOOL_CALLS: usize = 30;

/// The longest an agent is given to answer about one pull request, unless `--timeout` says otherwise.
const TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// What `redpen review` was asked to do.
#[derive(Debug, PartialEq, Eq)]
struct Asked {
    which: Which,
    prompt: String,
    timeout: Duration,
    /// Asks again about pull requests already asked about at their head.
    again: bool,
    /// The most tool calls the agent makes before it's told to answer with what it has.
    max_tool_calls: usize,
}

#[derive(Debug, PartialEq, Eq)]
enum Which {
    Pull(String),
    /// The Review Queue, narrowed by a filter as `redpen queue` is.
    Queue(String),
}

fn parse(words: &[String]) -> Result<Asked, String> {
    let mut pull = None;
    let mut queue = false;
    let mut filter = vec![];
    let mut prompt = "review".to_string();
    let mut timeout = TIMEOUT;
    let mut again = false;
    let mut max_tool_calls = MAX_TOOL_CALLS;
    let mut rest = words.iter().skip(1);
    while let Some(word) = rest.next() {
        match word.as_str() {
            "--queue" => queue = true,
            "--again" => again = true,
            "--max-tool-calls" => {
                max_tool_calls = rest
                    .next()
                    .and_then(|calls| calls.parse().ok())
                    .filter(|calls| *calls > 0)
                    .ok_or("--max-tool-calls takes a number of tool calls.")?;
            }
            "--prompt" => {
                prompt = rest
                    .next()
                    .ok_or("--prompt takes a prompt's name, as the Agent panel's / menu gives it: review, risks…")?
                    .trim_start_matches('/')
                    .to_string();
            }
            "--timeout" => {
                let minutes: u64 = rest
                    .next()
                    .and_then(|minutes| minutes.parse().ok())
                    .filter(|minutes| *minutes > 0)
                    .ok_or("--timeout takes a number of minutes.")?;
                timeout = Duration::from_secs(minutes * 60);
            }
            _ if queue => filter.push(word.clone()),
            _ if pull.is_none() => pull = Some(word.clone()),
            _ => {
                return Err(format!(
                    "{USAGE}\n\nOne pull request at a time, or --queue."
                ));
            }
        }
    }
    let which = match (pull, queue) {
        (Some(pull), false) => Which::Pull(pull),
        (None, true) => Which::Queue(filter.join(" ")),
        _ => return Err(USAGE.to_string()),
    };
    Ok(Asked {
        which,
        prompt,
        timeout,
        again,
        max_tool_calls,
    })
}

const USAGE: &str =
    "Usage: redpen review owner/repo#123 [--prompt name] [--timeout minutes] [--max-tool-calls n]
       redpen review --queue [filter] [--prompt name] [--again] [--timeout minutes]";

/// Answers `redpen review …`: the agents' answers on stdout, and its status, 1 if any couldn't answer. `progress` is
/// told which pull request is being asked about as each starts, for stderr.
pub fn review_command(
    database: &Database,
    reviewer: &Reviewer,
    words: &[String],
    mut progress: impl FnMut(&str),
) -> Result<(String, i32), String> {
    // A Pi with only a shell may run Red Pen's command, and this would start another agent from inside it.
    if std::env::var_os("REDPEN_AGENT").is_some() {
        return Err("An agent can't start another with redpen review.".to_string());
    }
    let asked = parse(words)?;
    let prompt = prompts::by_slash(&asked.prompt, &reviewer.settings.prompts).ok_or_else(|| {
        format!(
            "There's no prompt called {}. {}",
            asked.prompt,
            known(reviewer)
        )
    })?;
    if prompt.about == About::Queue {
        return Err(format!(
            "{} is about the whole queue, not a pull request.",
            asked.prompt
        ));
    }
    let slash = prompts::slash(&prompt);
    let (items, _lock) = match &asked.which {
        Which::Pull(wanted) => {
            let item = find(database, wanted)?.ok_or_else(|| {
                format!("Red Pen isn't tracking {wanted}. Add it with: redpen track {wanted}")
            })?;
            (vec![item], None)
        }
        Which::Queue(filter) => {
            // A queue can take longer to review than cron waits between runs, so only one goes at a time.
            std::fs::create_dir_all(&reviewer.folder).map_err(|error| error.to_string())?;
            let lock = File::create(reviewer.folder.join("review.lock"))
                .map_err(|error| error.to_string())?;
            if lock.try_lock().is_err() {
                return Ok(("Another redpen review --queue is running.".to_string(), 0));
            }
            let items = waiting(database, filter, &slash, asked.again)?;
            (items, Some(lock))
        }
    };
    if items.is_empty() {
        return Ok((
            format!("Nothing in the Review Queue is new since {slash} was last asked."),
            0,
        ));
    }
    let mut said = vec![];
    let mut failed = false;
    for item in &items {
        let pull = &item.pull;
        let topic = format!("{}#{}", pull.repo, pull.number);
        progress(&format!("Asking about {topic}: {}", pull.title));
        let answer = ask(
            database,
            reviewer,
            item,
            &prompt,
            asked.timeout,
            asked.max_tool_calls,
        );
        match answer {
            Ok(answer) => {
                // Only an answer finished is kept, so a queue run again asks once more about what failed.
                database
                    .set_prompted(&pull.key(), &slash, &pull.head)
                    .map_err(|error| error.to_string())?;
                said.push(format!("## {topic}: {}\n\n{answer}", pull.title));
            }
            Err(why) => {
                failed = true;
                said.push(format!(
                    "## {topic}: {}\n\nIt couldn't be reviewed: {why}",
                    pull.title
                ));
            }
        }
    }
    Ok((said.join("\n\n"), i32::from(failed)))
}

/// Answers `redpen track owner/repo#12`: picks a pull request that asks nothing of you to review, as Review a Pull
/// Request… does, so it's listed under Picked and `redpen review` can be asked about it. An address works too. It
/// refuses to run under an agent, since it adds to what the person is shown.
pub fn track_command(database: &Database, words: &[String]) -> Result<(String, i32), String> {
    if std::env::var_os("REDPEN_AGENT").is_some() {
        return Err("An agent can't track a pull request for you.".to_string());
    }
    let [_, wanted] = words else {
        return Err(
            "Usage: redpen track owner/repo#123  (or the pull request's address)".to_string(),
        );
    };
    let key = pick(database, wanted)?;
    Ok((
        format!(
            "Tracking {key}. Merged or closed ones can be asked about too, though the app's refresh lets go of them."
        ),
        0,
    ))
}

/// The pull request `wanted` names (`owner/name#12`, or its address), if Red Pen tracks it.
fn find(database: &Database, wanted: &str) -> Result<Option<Item>, String> {
    let lists = lists(database, true)?;
    Ok(lists.rows().find(|item| names(item, wanted)).cloned())
}

/// Picks the pull request `wanted` names to review though it asks nothing of you, as Review a Pull Request… does:
/// through the Account on its host, fetched to see it's there and open, then kept.
fn pick(database: &Database, wanted: &str) -> Result<String, String> {
    let Some((host, repo, number)) = redpen_core::pull_to_pick(wanted) else {
        return Err(
            "That isn't a pull request. Write owner/name#12, or paste its address.".to_string(),
        );
    };
    let accounts = database.accounts().map_err(|error| error.to_string())?;
    // Without a host it's on GitHub, unless there's only one Account to look through.
    let account = match &host {
        Some(host) => accounts
            .iter()
            .find(|account| account.host.eq_ignore_ascii_case(host)),
        None if accounts.len() == 1 => accounts.first(),
        None => accounts.iter().find(|account| account.host == "github.com"),
    };
    let Some(account) = account else {
        let host = host.unwrap_or_else(|| "github.com".to_string());
        return Err(format!(
            "There's no Account on {host}. Add one in Settings › Accounts."
        ));
    };
    let pull = redpen_forges::fetch_pick_closed(account, &repo, number)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("{repo}#{number} isn't there."))?;
    database
        .pick(account.id, &pull.repo, pull.number)
        .map_err(|error| error.to_string())?;
    database
        .cache_pull(&pull)
        .map_err(|error| error.to_string())?;
    Ok(format!("{}#{}", pull.repo, pull.number))
}

/// The Review Queue, narrowed by `filter`, without those `prompt` was asked about at their head unless `again`.
fn waiting(
    database: &Database,
    filter: &str,
    prompt: &str,
    again: bool,
) -> Result<Vec<Item>, String> {
    let lists = lists(database, false)?.narrowed(&Narrow::parse(filter));
    let mut items: Vec<Item> = vec![];
    for section in [Section::Picked, Section::Review, Section::Team] {
        for item in lists.section(section) {
            let key = item.pull.key();
            if items.iter().any(|had| had.pull.key() == key) {
                continue;
            }
            let asked = database
                .prompted(&key, prompt)
                .map_err(|error| error.to_string())?;
            if again || asked.as_deref() != Some(item.pull.head.as_str()) {
                items.push(item.clone());
            }
        }
    }
    Ok(items)
}

/// Asks the agent `prompt` about `item`, as the Agent panel would, with the pull request's Repository Copy to read.
fn ask(
    database: &Database,
    reviewer: &Reviewer,
    item: &Item,
    prompt: &Prompt,
    timeout: Duration,
    max_tool_calls: usize,
) -> Result<String, String> {
    let pull = &item.pull;
    let topic = format!("{}#{}", pull.repo, pull.number);
    let copy = tree(database, &On::Pull(Box::new(item.clone())))?;
    let copy = std::fs::canonicalize(&copy).unwrap_or(copy);
    let settings = &reviewer.settings;
    let mut servers: Vec<Server> = settings
        .mcp
        .iter()
        .map(|server| server.to_server())
        .collect();
    // Your other apps you've allowed in Settings › Apps, as the panel gives them.
    servers.extend(
        settings
            .apps
            .servers(&typecase_agent::discovery::found("redpen")),
    );
    let briefing = Briefing::new(
        redpen_core::agent::prompt("redpen"),
        Server::new("redpen", reviewer.binary.to_string_lossy())
            .args(["mcp"])
            .agent_variable("REDPEN_AGENT"),
    )
    .with_servers(servers)
    .reads(copy);
    let ask = Ask {
        kind: settings.agent,
        acp: settings.acp.as_ref().map(|choice| choice.agent.clone()),
        briefing,
        chosen: settings.chosen(settings.agent),
        folder: reviewer.folder.clone(),
        command: ("redpen".to_string(), reviewer.binary.clone()),
        conversation: reviewer
            .conversations
            .as_ref()
            .map(|folder| typecase_agent::transcript::file(folder, Some(&topic))),
        topic,
        message: prompt.text.clone(),
        timeout,
        max_tool_calls: Some(max_tool_calls),
    };
    headless::ask(&ask).map_err(|error| error.to_string())
}

/// The prompts there are, by name, for saying when one isn't found.
fn known(reviewer: &Reviewer) -> String {
    let names: Vec<String> = prompts::all(&reviewer.settings.prompts)
        .iter()
        .filter(|prompt| prompt.about == About::Pull)
        .map(prompts::slash)
        .collect();
    format!("There are: {}.", names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::{Asked, MAX_TOOL_CALLS, TIMEOUT, Which, parse};
    use std::time::Duration;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_pull_request_is_reviewed_with_the_review_prompt_unless_another_is_named() {
        assert_eq!(
            parse(&words("review acme/api#1")),
            Ok(Asked {
                which: Which::Pull("acme/api#1".into()),
                prompt: "review".into(),
                timeout: TIMEOUT,
                again: false,
                max_tool_calls: MAX_TOOL_CALLS,
            })
        );
        assert_eq!(
            parse(&words("review acme/api#1 --prompt /risks --timeout 5"))
                .map(|asked| (asked.prompt, asked.timeout)),
            Ok(("risks".into(), Duration::from_secs(300)))
        );
    }

    #[test]
    fn the_tool_calls_an_agent_may_make_can_be_set_and_must_be_a_number() {
        assert_eq!(
            parse(&words("review acme/api#1 --max-tool-calls 12"))
                .map(|asked| asked.max_tool_calls),
            Ok(12)
        );
        assert!(parse(&words("review acme/api#1 --max-tool-calls many")).is_err());
        assert!(parse(&words("review acme/api#1 --max-tool-calls 0")).is_err());
    }

    #[test]
    fn the_queue_takes_the_words_after_it_as_its_filter() {
        assert_eq!(
            parse(&words("review --queue repo:acme/api is:direct --again"))
                .map(|asked| (asked.which, asked.again)),
            Ok((Which::Queue("repo:acme/api is:direct".into()), true))
        );
    }

    #[test]
    fn something_that_is_not_a_pull_request_is_not_picked() {
        let database = redpen_core::database::Database::in_memory().unwrap();
        assert!(
            super::pick(&database, "acme/api")
                .unwrap_err()
                .contains("isn't a pull request")
        );
    }

    #[test]
    fn a_pull_request_on_a_host_with_no_account_is_not_picked() {
        let database = redpen_core::database::Database::in_memory().unwrap();
        let why = super::pick(&database, "https://git.example.com/acme/api/pulls/3").unwrap_err();
        assert!(why.contains("no Account on git.example.com"), "{why}");
    }

    #[test]
    fn tracking_takes_one_pull_request() {
        let database = redpen_core::database::Database::in_memory().unwrap();
        assert!(
            super::track_command(&database, &words("track"))
                .unwrap_err()
                .contains("Usage")
        );
        assert!(
            super::track_command(&database, &words("track acme/api#1 acme/api#2"))
                .unwrap_err()
                .contains("Usage")
        );
    }

    #[test]
    fn reviewing_needs_one_pull_request_or_the_queue() {
        assert!(parse(&words("review")).is_err());
        assert!(parse(&words("review acme/api#1 acme/api#2")).is_err());
        assert!(parse(&words("review --timeout soon acme/api#1")).is_err());
    }
}
