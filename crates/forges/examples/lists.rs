//! Prints your lists from GitHub, through `gh`'s account: `cargo run -p redpen-forges --example lists [host]`.

use std::collections::HashMap;

use redpen_core::{Account, Forge, Lists, Section, TokenSource};

fn main() -> anyhow::Result<()> {
    let host = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "github.com".to_string());
    let token = redpen_forges::token::gh(&host)?;
    let login = redpen_forges::github_viewer(&host, &token)?;
    let account = Account {
        id: 1,
        forge: Forge::GitHub,
        host,
        login,
        token: TokenSource::Gh,
        follows: std::env::var("REDPEN_FOLLOW")
            .map(|repo| vec![repo])
            .unwrap_or_default(),
        // `REDPEN_ORGS="acme acme-labs"` brings only theirs.
        orgs: redpen_core::orgs_from(&std::env::var("REDPEN_ORGS").unwrap_or_default()),
        picks: vec![],
    };
    let lists = Lists::make(
        redpen_forges::fetch(&account, &[], &|step| eprintln!("{step:?}"))?,
        &HashMap::new(),
        jiff::Timestamp::now(),
    );
    for section in Section::ALL {
        println!("{} ({})", section.title(), lists.section(section).len());
        for item in lists.section(section) {
            println!(
                "  {}#{} {} — {}",
                item.pull.repo,
                item.pull.number,
                item.pull.title,
                item.status()
            );
        }
    }
    // And what's been said on the first one, to try the conversation.
    let wanted = std::env::var("REDPEN_PR").unwrap_or_default();
    if let Some(item) = lists
        .rows()
        .find(|item| wanted.is_empty() || item.pull.key().ends_with(&wanted))
    {
        println!("\nConversation on {}#{}:", item.pull.repo, item.pull.number);
        for comment in redpen_forges::conversation(&account, &item.pull)? {
            let first = comment.body.lines().next().unwrap_or("");
            println!(
                "  {} {:?} {}: {first}",
                comment.at, comment.kind, comment.author
            );
        }
    }
    Ok(())
}
