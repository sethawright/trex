//! Linear: the issues a thread can start from.
//!
//! trex reads Linear with a personal API key. The key is never in the
//! config file: `LINEAR_API_KEY` holds it, or `[linear] key_command` names a
//! command that prints it, such as a password manager's.

use std::io::Write;
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const API: &str = "https://api.linear.app/graphql";

const FIELDS: &str = "identifier title url branchName description state { name type }";

/// An issue, as Linear returns it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    /// Such as `ENG-123`.
    pub identifier: String,
    pub title: String,
    pub url: String,
    /// The branch name Linear suggests for the issue.
    pub branch_name: String,
    pub description: Option<String>,
    state: StateName,
}

#[derive(Debug, Clone, Deserialize)]
struct StateName {
    name: String,
    /// Linear's own kind of the state, such as `started` or `completed`.
    /// Teams name their states; the kinds are the same for all.
    #[serde(default, rename = "type")]
    kind: String,
}

impl Issue {
    pub fn state(&self) -> &str {
        &self.state.name
    }

    /// Completed, canceled, or a duplicate: the work on the issue is over.
    pub fn is_done(&self) -> bool {
        matches!(self.state.kind.as_str(), "completed" | "canceled" | "duplicate")
    }

    /// What is kept on the thread.
    pub fn link(&self) -> IssueLink {
        IssueLink {
            id: self.identifier.clone(),
            title: self.title.clone(),
            url: self.url.clone(),
            done: self.is_done(),
        }
    }

    /// The agent's first message for a thread that starts from this issue.
    pub fn brief(&self) -> String {
        let mut brief = format!("Work on Linear issue {}: {}\n{}", self.identifier, self.title, self.url);
        if let Some(description) = self.description.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            brief.push_str("\n\nThe issue's description:\n\n");
            brief.push_str(description);
        }
        brief
    }
}

/// The issue a thread is linked to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IssueLink {
    pub id: String,
    pub title: String,
    pub url: String,
    /// The issue was done when it was last looked up.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
}

/// The API key: `LINEAR_API_KEY`, or what `key_command` prints.
pub fn key(key_command: &[String]) -> Result<String> {
    if let Ok(key) = std::env::var("LINEAR_API_KEY") {
        if !key.trim().is_empty() {
            return Ok(key.trim().to_string());
        }
    }
    let Some((program, args)) = key_command.split_first() else {
        bail!("no Linear API key: set key_command under [linear] in the config, or LINEAR_API_KEY");
    };
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("cannot run the Linear key command {program}"))?;
    let key = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || key.is_empty() {
        // What the command printed is not shown: it may hold part of a key.
        bail!("the Linear key command {program} gave no key");
    }
    Ok(key)
}

/// A string inside double quotes in a curl config file.
fn curl_quote(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for c in text.chars() {
        match c {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// Sends one GraphQL query and returns its `data`. curl reads the key from
/// its standard input, so the key is in no argument list.
fn query(key: &str, query: &str, variables: Value) -> Result<Value> {
    let body = json!({ "query": query, "variables": variables }).to_string();
    let config = format!(
        "url = {}\nheader = {}\nheader = \"Content-Type: application/json\"\ndata = {}\n",
        // TREX_LINEAR_URL: another server, for tests.
        curl_quote(&std::env::var("TREX_LINEAR_URL").unwrap_or_else(|_| API.to_string())),
        curl_quote(&format!("Authorization: {key}")),
        curl_quote(&body),
    );
    let mut child = Command::new("curl")
        .args(["--silent", "--show-error", "--max-time", "15", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("cannot run curl")?;
    child.stdin.take().context("curl has no input")?.write_all(config.as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("Linear: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let reply: Value = serde_json::from_slice(&out.stdout).context("Linear did not answer with JSON")?;
    if let Some(message) = reply.pointer("/errors/0/message").and_then(Value::as_str) {
        bail!("Linear: {message}");
    }
    reply.get("data").cloned().context("Linear's answer has no data")
}

/// The open issues assigned to the key's owner, the newest change first.
pub fn assigned(key: &str) -> Result<Vec<Issue>> {
    let data = query(
        key,
        &format!(
            "query {{ viewer {{ assignedIssues(first: 100, orderBy: updatedAt, \
             filter: {{ state: {{ type: {{ nin: [\"completed\", \"canceled\", \"duplicate\"] }} }} }}) \
             {{ nodes {{ {FIELDS} }} }} }} }}"
        ),
        json!({}),
    )?;
    let nodes = data.pointer("/viewer/assignedIssues/nodes").cloned().context("Linear listed no issues")?;
    serde_json::from_value(nodes).context("cannot read Linear's issues")
}

/// One issue by its identifier, such as `ENG-123`.
pub fn issue(key: &str, id: &str) -> Result<Issue> {
    let data = query(key, &format!("query($id: String!) {{ issue(id: $id) {{ {FIELDS} }} }}"), json!({ "id": id }))?;
    let issue = data.get("issue").cloned().filter(|i| !i.is_null());
    serde_json::from_value(issue.with_context(|| format!("Linear has no issue {id}"))?)
        .context("cannot read Linear's issue")
}

/// The first issue identifier in `text`, in capitals: `fix hal-12 now` gives
/// `HAL-12`. A team key is 2 to 10 letters or digits and starts with a
/// letter.
pub fn find_id(text: &str) -> Option<String> {
    let words = text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-');
    for word in words {
        let parts: Vec<&str> = word.split('-').collect();
        for pair in parts.windows(2) {
            let (team, number) = (pair[0], pair[1]);
            let team_ok = (2..=10).contains(&team.len())
                && team.starts_with(|c: char| c.is_ascii_alphabetic())
                && team.chars().all(|c| c.is_ascii_alphanumeric());
            let number_ok = !number.is_empty() && number.len() <= 7 && number.chars().all(|c| c.is_ascii_digit());
            if team_ok && number_ok {
                return Some(format!("{}-{number}", team.to_ascii_uppercase()));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_an_issue_id() {
        assert_eq!(find_id("fix hal-12 now"), Some("HAL-12".to_string()));
        assert_eq!(find_id("seth/ENG-123-tidy-the-thing"), Some("ENG-123".to_string()));
        assert_eq!(find_id("eng-123"), Some("ENG-123".to_string()));
        assert_eq!(find_id("tidy the readme"), None);
        assert_eq!(find_id("add utf-8 support"), Some("UTF-8".to_string()));
        assert_eq!(find_id("a-1 and 12-34"), None);
    }

    #[test]
    fn quotes_for_curl() {
        assert_eq!(curl_quote("a \"b\" \\ c\nd"), "\"a \\\"b\\\" \\\\ c\\nd\"");
    }

    #[test]
    fn briefs_the_agent() {
        let issue: Issue = serde_json::from_value(json!({
            "identifier": "ENG-1", "title": "Tidy", "url": "https://linear.app/x/issue/ENG-1",
            "branchName": "me/eng-1-tidy", "description": " Do it. ", "state": { "name": "Todo" }
        }))
        .unwrap();
        assert_eq!(
            issue.brief(),
            "Work on Linear issue ENG-1: Tidy\nhttps://linear.app/x/issue/ENG-1\n\nThe issue's description:\n\nDo it."
        );
        assert_eq!(issue.state(), "Todo");
        assert!(!issue.is_done());
    }

    #[test]
    fn knows_a_done_issue_by_the_kind_of_its_state() {
        let issue = |kind: &str| -> Issue {
            serde_json::from_value(json!({
                "identifier": "ENG-1", "title": "Tidy", "url": "u", "branchName": "b",
                "description": null, "state": { "name": "Shipped", "type": kind }
            }))
            .unwrap()
        };
        assert!(issue("completed").is_done());
        assert!(issue("canceled").is_done());
        assert!(!issue("started").is_done());
        assert!(issue("completed").link().done);
        // A record from before `done` was kept reads as not done.
        let link: IssueLink = serde_json::from_value(json!({ "id": "ENG-1", "title": "Tidy", "url": "u" })).unwrap();
        assert!(!link.done);
    }
}
