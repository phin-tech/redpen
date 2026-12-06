//! Each check on a pull request's head commit, and the log of one, so an Agent can say why CI is failing. The
//! pull request's `Checks` is only their combined state; this asks the Forge for them one by one, now.
//!
//! GitHub has check runs (GitHub Actions' jobs and other apps') and the older commit statuses, which external CI posts.
//! An Actions job's log is a download; another app's check has only what it wrote. Forgejo and Gitea have commit
//! statuses, whose logs their API doesn't reach by a status, so there the check's address is given instead.

use anyhow::Context as _;
use redpen_core::{Account, Checks, Forge, Pull};
use serde::Deserialize;

use crate::{call, github, token};

/// One check on a commit, as its Forge reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    /// Failing, pending or passing; a check skipped or neutral counts as passing, as the Forge's own state does.
    pub state: Checks,
    /// What the Forge called it: `failure`, `timed_out`, `in_progress`, `success`…
    pub said: String,
    /// Where it can be seen on the Forge, or on the CI that ran it.
    pub url: Option<String>,
    /// What the check wrote of itself: a GitHub app's title, summary and text, or a status's description.
    pub output: String,
    /// The GitHub Actions job it is, whose log can be had; none for any other check.
    pub job: Option<u64>,
}

/// Every check on `pull`'s head commit, as Red Pen last saw it, failing ones first.
pub fn checks(account: &Account, pull: &Pull) -> anyhow::Result<Vec<Check>> {
    let token = token::get(account)?;
    let mut checks = match account.forge {
        Forge::GitHub => {
            let api = github::rest(&account.host);
            let auth = format!("bearer {token}");
            let runs = get(
                &format!(
                    "{api}/repos/{}/commits/{}/check-runs?per_page=100",
                    pull.repo, pull.head
                ),
                &auth,
                "check runs",
            )?;
            let statuses = get(
                &format!("{api}/repos/{}/commits/{}/status", pull.repo, pull.head),
                &auth,
                "commit statuses",
            )?;
            let mut checks = check_runs(&runs)?;
            checks.extend(statuses_of(&statuses)?);
            checks
        }
        Forge::Forgejo | Forge::Gitea => {
            let statuses = get(
                &format!(
                    "https://{}/api/v1/repos/{}/commits/{}/status",
                    account.host, pull.repo, pull.head
                ),
                &format!("token {token}"),
                "commit statuses",
            )?;
            statuses_of(&statuses)?
        }
    };
    checks.sort_by_key(|check| match check.state {
        Checks::Failing => 0,
        Checks::Pending => 1,
        Checks::Passing | Checks::None => 2,
    });
    Ok(checks)
}

/// The log of `check`, a GitHub Actions job: its errors and its end, which say why it failed. Any other check has
/// no log the Forge gives, which the error says.
pub fn log(account: &Account, pull: &Pull, check: &Check) -> anyhow::Result<String> {
    let Some(job) = check.job else {
        anyhow::bail!(match account.forge {
            Forge::GitHub => "only GitHub Actions' checks have a log on GitHub".to_string(),
            Forge::Forgejo | Forge::Gitea => format!(
                "{} doesn't give a check's log by its status; it's at the check's address",
                account.host
            ),
        });
    };
    let token = token::get(account)?;
    let url = format!(
        "{}/repos/{}/actions/jobs/{job}/logs",
        github::rest(&account.host),
        pull.repo
    );
    // GitHub answers with a redirect to the file, which is followed without the token, as the file's address carries
    // its own permission. The API refuses `text/plain` with a 415, though what it sends back is plain text.
    let (status, text) = call(
        "GET",
        &url,
        &format!("bearer {token}"),
        "application/vnd.github+json",
        None,
    )
    .with_context(|| format!("{} didn't send the log of {}", account.host, check.name))?;
    if !(200..300).contains(&status) {
        anyhow::bail!(refused(status, &text, "Actions"));
    }
    Ok(text)
}

/// Asks for JSON, saying plainly when the token isn't allowed to read `what`.
fn get(url: &str, auth: &str, what: &str) -> anyhow::Result<serde_json::Value> {
    let (status, text) = call("GET", url, auth, "application/json", None)?;
    if !(200..300).contains(&status) {
        anyhow::bail!(refused(status, &text, what));
    }
    serde_json::from_str(&text).with_context(|| format!("the {what} weren't JSON"))
}

/// Why the Forge refused, in words an agent can pass on: a token without read access to `what` is the usual reason,
/// as a fine-grained token is given only what it was asked for, and GitHub says 404 rather than admit the thing is
/// there.
pub(crate) fn refused(status: u16, text: &str, what: &str) -> String {
    let said = serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|json| Some(json.get("message")?.as_str()?.to_string()))
        .unwrap_or_else(|| text.trim().chars().take(200).collect());
    // The file a log redirects to answers in XML of its own when it isn't there.
    if text.contains("BlobNotFound") {
        return "the log isn't there: the job may not have finished, or the forge no longer keeps it".to_string();
    }
    match status {
        401 => format!("the forge didn't accept the token ({status}: {said})"),
        403 | 404 => format!(
            "the forge refused ({status}: {said}). The Account's token may not be allowed to read {what}: a \
             fine-grained token needs read access to it, and a classic one the repo scope"
        ),
        410 => format!("the log is gone: the forge keeps logs for a while only ({status}: {said})"),
        _ => format!("the forge answered {status}: {said}"),
    }
}

#[derive(Deserialize)]
struct Runs {
    #[serde(default)]
    check_runs: Vec<Run>,
}

#[derive(Deserialize)]
struct Run {
    id: u64,
    name: String,
    status: String,
    conclusion: Option<String>,
    html_url: Option<String>,
    details_url: Option<String>,
    #[serde(default)]
    output: Output,
    app: Option<App>,
}

#[derive(Deserialize, Default)]
struct Output {
    title: Option<String>,
    summary: Option<String>,
    text: Option<String>,
}

#[derive(Deserialize)]
struct App {
    slug: String,
}

/// GitHub's check runs, from its answer.
pub(crate) fn check_runs(json: &serde_json::Value) -> anyhow::Result<Vec<Check>> {
    let runs = Runs::deserialize(json).context("check runs answered with something unexpected")?;
    Ok(runs
        .check_runs
        .into_iter()
        .map(|run| {
            let said = run.conclusion.clone().unwrap_or(run.status.clone());
            let state = match (run.status.as_str(), run.conclusion.as_deref()) {
                ("completed", Some("success" | "neutral" | "skipped")) => Checks::Passing,
                ("completed", _) => Checks::Failing,
                _ => Checks::Pending,
            };
            let actions = run
                .app
                .as_ref()
                .is_some_and(|app| app.slug == "github-actions");
            let output = [run.output.title, run.output.summary, run.output.text]
                .into_iter()
                .flatten()
                .map(|part| part.trim().to_string())
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
            Check {
                name: run.name,
                state,
                said,
                url: if actions {
                    run.html_url.or(run.details_url)
                } else {
                    run.details_url.or(run.html_url)
                },
                output,
                job: actions.then_some(run.id),
            }
        })
        .collect())
}

#[derive(Deserialize)]
struct Combined {
    #[serde(default)]
    statuses: Vec<Status>,
}

#[derive(Deserialize)]
struct Status {
    context: String,
    #[serde(alias = "status")]
    state: String,
    target_url: Option<String>,
    description: Option<String>,
}

/// Commit statuses from a combined status, GitHub's or Forgejo's and Gitea's, which share its shape, the latest of each
/// context only.
pub(crate) fn statuses_of(json: &serde_json::Value) -> anyhow::Result<Vec<Check>> {
    let combined = match json.get("statuses") {
        Some(_) => Combined::deserialize(json),
        None => Ok(Combined { statuses: vec![] }),
    }
    .context("commit statuses answered with something unexpected")?;
    let mut checks: Vec<Check> = vec![];
    for status in combined.statuses {
        if checks.iter().any(|check| check.name == status.context) {
            continue;
        }
        checks.push(Check {
            state: match status.state.as_str() {
                "success" => Checks::Passing,
                "failure" | "error" => Checks::Failing,
                _ => Checks::Pending,
            },
            name: status.context,
            said: status.state,
            url: status.target_url.filter(|url| !url.is_empty()),
            output: status.description.unwrap_or_default(),
            job: None,
        });
    }
    Ok(checks)
}

/// The most lines of a log given: the ones that look like errors, then the end, where a run says how it failed.
const ERROR_LINES: usize = 40;
const LAST_LINES: usize = 150;

/// What of `log` an agent needs to say why a run failed: the lines that look like errors, and its end, each line without
/// the time GitHub puts before it, and saying what was left out.
pub fn trimmed(log: &str) -> String {
    // GitHub's logs begin with a byte-order mark.
    let log = log.trim_start_matches('\u{feff}');
    let lines: Vec<&str> = log.lines().map(untimed).collect();
    let total = lines.len();
    if total <= ERROR_LINES + LAST_LINES {
        return lines.join("\n");
    }
    let end = total - LAST_LINES;
    let errors: Vec<String> = lines[..end]
        .iter()
        .enumerate()
        .filter(|(_, line)| looks_wrong(line))
        .map(|(at, line)| format!("{}: {line}", at + 1))
        .collect();
    let mut text = format!(
        "The log has {total} lines, trimmed to the ones before the end that look like errors and the last {LAST_LINES}.\n"
    );
    if !errors.is_empty() {
        text.push_str("\nLines that look like errors:\n");
        let skipped = errors.len().saturating_sub(ERROR_LINES);
        // The last of them, nearest the failure.
        for line in &errors[skipped..] {
            text.push_str(line);
            text.push('\n');
        }
        if skipped > 0 {
            text.push_str(&format!("(and {skipped} earlier ones)\n"));
        }
    }
    text.push_str(&format!("\nThe last {LAST_LINES} lines:\n"));
    text.push_str(&lines[end..].join("\n"));
    text
}

fn looks_wrong(line: &str) -> bool {
    let lower = line.to_lowercase();
    ["error", "fail", "panic", "exception", "fatal"]
        .iter()
        .any(|word| lower.contains(word))
}

/// A line of an Actions log without the time it begins with: `2026-11-12T09:00:00.1234567Z `.
fn untimed(line: &str) -> &str {
    match line.split_once(' ') {
        Some((time, rest))
            if time.len() >= 20
                && time.ends_with('Z')
                && time.as_bytes()[4] == b'-'
                && time.as_bytes()[10] == b'T' =>
        {
            rest
        }
        _ => line,
    }
}

#[cfg(test)]
mod tests {
    use redpen_core::Checks;
    use serde_json::json;

    use super::{check_runs, refused, statuses_of, trimmed};

    #[test]
    fn check_runs_say_which_are_actions_jobs_and_what_other_apps_wrote() {
        let answer = json!({ "total_count": 3, "check_runs": [
            { "id": 11, "name": "test", "status": "completed", "conclusion": "failure",
              "html_url": "https://github.com/acme/api/actions/runs/1/job/11", "details_url": "https://github.com/x",
              "output": { "title": null, "summary": null, "text": null }, "app": { "slug": "github-actions" } },
            { "id": 12, "name": "lint", "status": "in_progress", "conclusion": null,
              "app": { "slug": "github-actions" } },
            { "id": 13, "name": "coverage", "status": "completed", "conclusion": "neutral",
              "details_url": "https://codecov.io/1",
              "output": { "title": "Coverage fell", "summary": "71% (-2%)", "text": "" },
              "app": { "slug": "codecov" } },
        ]});
        let checks = check_runs(&answer).unwrap();
        assert_eq!(checks[0].state, Checks::Failing);
        assert_eq!(checks[0].job, Some(11));
        assert_eq!(
            checks[0].url.as_deref(),
            Some("https://github.com/acme/api/actions/runs/1/job/11")
        );
        assert_eq!(
            (checks[1].state, checks[1].said.as_str()),
            (Checks::Pending, "in_progress")
        );
        assert_eq!(checks[2].state, Checks::Passing);
        assert_eq!(checks[2].job, None);
        assert_eq!(checks[2].output, "Coverage fell\n\n71% (-2%)");
        assert_eq!(checks[2].url.as_deref(), Some("https://codecov.io/1"));
    }

    #[test]
    fn commit_statuses_keep_the_latest_of_each_context() {
        let answer = json!({ "state": "failure", "total_count": 2, "statuses": [
            { "context": "ci/build", "status": "failure", "target_url": "https://ci/2", "description": "Tests failed" },
            { "context": "ci/build", "status": "pending", "target_url": "https://ci/1", "description": "Running" },
            { "context": "ci/docs", "state": "success", "target_url": "", "description": null },
        ]});
        let checks = statuses_of(&answer).unwrap();
        assert_eq!(checks.len(), 2);
        assert_eq!(checks[0].state, Checks::Failing);
        assert_eq!(checks[0].output, "Tests failed");
        assert_eq!(checks[1].url, None);
        assert!(statuses_of(&json!({})).unwrap().is_empty());
    }

    #[test]
    fn a_long_log_is_trimmed_to_its_errors_and_its_end_and_says_so() {
        let mut log = String::new();
        for line in 1..=400 {
            let said = if line == 100 {
                "error[E0425]: cannot find value `lease`".to_string()
            } else {
                format!("step {line}")
            };
            log.push_str(&format!("2026-11-12T09:00:00.1234567Z {said}\n"));
        }
        let text = trimmed(&log);
        assert!(text.starts_with("The log has 400 lines, trimmed"), "{text}");
        assert!(text.contains("\n100: error[E0425]: cannot find value `lease`\n"));
        assert!(!text.contains("step 250\n"));
        assert!(text.ends_with("step 399\nstep 400"));
        assert_eq!(trimmed("2026-11-12T09:00:00.1Z ok\nplain"), "ok\nplain");
    }

    #[test]
    fn a_refusal_says_the_token_may_not_be_allowed_to_read_it() {
        let said = refused(
            403,
            r#"{"message": "Resource not accessible by personal access token"}"#,
            "Actions",
        );
        assert!(
            said.contains("may not be allowed to read Actions"),
            "{said}"
        );
        assert!(said.contains("Resource not accessible"), "{said}");
        assert!(refused(410, "", "Actions").contains("gone"));
    }
}
