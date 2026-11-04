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
    };
    let lists = Lists::make(
        redpen_forges::fetch(&account)?,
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
    Ok(())
}
