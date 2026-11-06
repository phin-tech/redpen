//! House notes as files in the repository, in `docs/house-notes/`: what the team knows about some code, versioned and
//! reviewed like it, and readable without Red Pen. Each is Markdown with a short header saying which file it's about
//! and the code it's on, which finds it wherever that code moves:
//!
//! ```text
//! ---
//! path: src/pool.rs
//! code: |
//!   let lease = queue.lease(Duration::from_secs(30)).await?;
//! by: Sam
//! ---
//! Every job takes a lease before it runs, so a crashed worker's jobs come back after 30 seconds.
//! ```
//!
//! `code` may be left out, for a note on the whole file. A House note written in Red Pen is a draft until it's
//! proposed, which opens a pull request adding its file, since review is what makes a note the team's.

/// Where House note files are kept in a repository.
pub const FOLDER: &str = "docs/house-notes";

/// A House note read from its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HouseNote {
    /// Its file, as `docs/house-notes/name.md`.
    pub file: String,
    /// The file in the repository it's about.
    pub path: String,
    /// The code it's on, a line each; empty for the whole file.
    pub code: String,
    pub by: String,
    pub body: String,
}

/// Reads `text`, the file at `file`; none if it doesn't start with a header naming the file it's about.
pub fn read(file: &str, text: &str) -> Option<HouseNote> {
    let text = text.replace("\r\n", "\n");
    let rest = text.strip_prefix("---\n")?;
    let (header, body) = rest.split_once("\n---")?;
    let body = body.strip_prefix('\n').unwrap_or(body);
    let (mut path, mut by, mut code) = (None, String::new(), vec![]);
    let mut in_code = false;
    for line in header.lines() {
        if in_code {
            if let Some(code_line) = line.strip_prefix("  ") {
                code.push(code_line.to_string());
                continue;
            }
            if line.trim().is_empty() {
                code.push(String::new());
                continue;
            }
            in_code = false;
        }
        match line.split_once(':') {
            Some(("path", value)) => path = Some(value.trim().to_string()),
            Some(("by", value)) => by = value.trim().to_string(),
            Some(("code", value)) if value.trim() == "|" => in_code = true,
            Some(("code", value)) => code.push(value.trim().to_string()),
            _ => {}
        }
    }
    while code.last().is_some_and(String::is_empty) {
        code.pop();
    }
    Some(HouseNote {
        file: file.to_string(),
        path: path.filter(|path| !path.is_empty())?,
        code: code.join("\n"),
        by,
        body: body.trim().to_string(),
    })
}

/// `note` as its file says it.
pub fn write(note: &HouseNote) -> String {
    let mut text = format!("---\npath: {}\n", note.path);
    if !note.code.trim().is_empty() {
        text.push_str("code: |\n");
        for line in note.code.lines() {
            text.push_str(&format!("  {line}\n"));
        }
    }
    if !note.by.is_empty() {
        text.push_str(&format!("by: {}\n", note.by));
    }
    text.push_str(&format!("---\n{}\n", note.body.trim()));
    text
}

/// A file name for a note saying `body`: its first words, lower case, joined with hyphens.
pub fn file_name(body: &str) -> String {
    let words: Vec<String> = body
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(6)
        .map(str::to_lowercase)
        .collect();
    let name = if words.is_empty() {
        "note".to_string()
    } else {
        words.join("-")
    };
    format!("{FOLDER}/{name}.md")
}

#[cfg(test)]
mod tests {
    use super::{HouseNote, file_name, read, write};

    fn note() -> HouseNote {
        HouseNote {
            file: "docs/house-notes/every-job-takes-a-lease.md".into(),
            path: "src/pool.rs".into(),
            code: "while let Some(job) = jobs.recv().await {\n    let lease = queue.lease(Duration::from_secs(30)).await?;"
                .into(),
            by: "Sam".into(),
            body: "Every job takes a lease before it runs.\n\nDon't run one without it.".into(),
        }
    }

    #[test]
    fn a_house_note_is_written_as_markdown_with_a_header_and_read_back_the_same() {
        let text = write(&note());
        insta::assert_snapshot!(text, @r"
        ---
        path: src/pool.rs
        code: |
          while let Some(job) = jobs.recv().await {
              let lease = queue.lease(Duration::from_secs(30)).await?;
        by: Sam
        ---
        Every job takes a lease before it runs.

        Don't run one without it.
        ");
        assert_eq!(read(&note().file, &text), Some(note()));
    }

    #[test]
    fn a_file_without_a_header_naming_its_file_is_not_a_house_note() {
        assert_eq!(read("docs/house-notes/README.md", "# House notes\n"), None);
        assert_eq!(read("x.md", "---\nby: Sam\n---\nNo path.\n"), None);
        let whole = read("x.md", "---\npath: Cargo.toml\n---\nPin tokio.\n").unwrap();
        assert_eq!(
            (whole.code.as_str(), whole.body.as_str()),
            ("", "Pin tokio.")
        );
    }

    #[test]
    fn a_note_is_named_for_its_first_words() {
        assert_eq!(
            file_name("Every job takes a lease, before it runs; always."),
            "docs/house-notes/every-job-takes-a-lease-before.md"
        );
        assert_eq!(file_name("!!"), "docs/house-notes/note.md");
    }
}
