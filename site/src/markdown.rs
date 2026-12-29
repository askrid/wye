//! The Markdown the site reads from the repository: fenced blocks, sections,
//! and tables found by what they say, and text rendered with its links
//! pointed at GitHub.

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, html};

/// `text` safe in HTML text and in a double-quoted attribute.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// The code of the first fenced block whose first line starts with `start`.
pub fn fence(doc: &str, start: &str) -> Option<String> {
    let mut lines = doc.lines();
    while let Some(line) = lines.next() {
        if !line.starts_with("```") {
            continue;
        }
        let code: Vec<&str> = lines
            .by_ref()
            .take_while(|l| !l.starts_with("```"))
            .collect();
        if code.first().is_some_and(|first| first.starts_with(start)) {
            return Some(code.join("\n"));
        }
    }
    None
}

/// The text under `## heading`, up to the next heading of level one or two.
pub fn section<'a>(doc: &'a str, heading: &str) -> Option<&'a str> {
    let marker = format!("## {heading}");
    let (mut offset, mut start, mut in_fence) = (0, None, false);
    for line in doc.split_inclusive('\n') {
        let text = line.trim_end();
        if text.starts_with("```") {
            in_fence = !in_fence;
        } else if !in_fence {
            match start {
                Some(start) if text.starts_with("# ") || text.starts_with("## ") => {
                    return doc.get(start..offset);
                }
                None if text == marker => start = Some(offset + line.len()),
                _ => {}
            }
        }
        offset += line.len();
    }
    doc.get(start?..)
}

/// How a document opens, before its first section: its bold tagline
/// (`**LLM gateway without bloat.**`) and the paragraph after it.
pub fn opening(doc: &str) -> Option<(&str, &str)> {
    let head = doc.split("\n## ").next()?;
    let (_, rest) = head.split_once("\n\n**")?;
    let (tagline, rest) = rest.split_once("**\n\n")?;
    let lede = rest.split("\n\n").next()?.trim();
    (!lede.is_empty()).then_some((tagline, lede))
}

/// The table in `text` whose first column is headed `first`. A row is named
/// by its first cell, which is Markdown `html` renders; the other cells are
/// plain text.
pub fn table(text: &str, first: &str, html: impl Fn(&str) -> String) -> Option<String> {
    let cells = |line: &str| -> Option<Vec<String>> {
        let inner = line.trim().strip_prefix('|')?;
        let inner = inner.strip_suffix('|').unwrap_or(inner);
        Some(
            inner
                .split('|')
                .map(|cell| cell.trim().to_owned())
                .collect(),
        )
    };
    let mut lines = text.lines();
    let header = lines
        .by_ref()
        .filter_map(cells)
        .find(|row| row.first().is_some_and(|cell| cell == first))?;
    let mut out = String::from("<table><thead><tr>");
    for cell in header {
        out.push_str(&format!("<th scope=\"col\">{}</th>", escape(&cell)));
    }
    out.push_str("</tr></thead><tbody>");
    // The line under the header is the separator.
    for row in lines.skip(1).map_while(cells) {
        let (name, values) = row.split_first()?;
        let name = html(name);
        let name = name
            .trim()
            .trim_start_matches("<p>")
            .trim_end_matches("</p>");
        out.push_str(&format!("<tr><th scope=\"row\">{name}</th>"));
        for value in values {
            out.push_str(&format!("<td>{}</td>", escape(value)));
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table>");
    Some(out)
}

/// A paragraph as one line of plain text, for a page description: the words
/// of links, code, and emphasis kept, and their markup dropped.
pub fn plain(markdown: &str) -> String {
    let text: String = Parser::new(markdown)
        .filter_map(|event| match event {
            Event::Text(text) | Event::Code(text) => Some(text.into_string()),
            Event::SoftBreak | Event::HardBreak => Some(" ".to_owned()),
            _ => None,
        })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Renders Markdown from `source` (a path relative to the repository root);
/// `files_url` is where the repository's files are, at one commit. Quotes and
/// apostrophes outside code become typographic ones, like the page's own.
pub fn to_html(markdown: &str, files_url: &str, source: &str) -> String {
    let options = Options::ENABLE_SMART_PUNCTUATION;
    let events = Parser::new_ext(markdown, options).map(|event| match event {
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Link {
            link_type,
            dest_url: CowStr::from(link_url(&dest_url, files_url, source)),
            title,
            id,
        }),
        other => other,
    });
    let mut out = String::with_capacity(markdown.len() * 2);
    html::push_html(&mut out, events);
    out
}

/// Where a link in a repository document points once its text is on the
/// site: other files and headings open on GitHub at the page's commit, so
/// they say what the page says.
fn link_url(dest: &str, files_url: &str, source: &str) -> String {
    if dest.contains("://") || dest.starts_with("mailto:") {
        return dest.to_owned();
    }
    if dest.starts_with('#') {
        return format!("{files_url}/{source}{dest}");
    }
    match source.rsplit_once('/') {
        Some((dir, _)) => format!("{files_url}/{dir}/{dest}"),
        None => format!("{files_url}/{dest}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "# T\n\n```bash\nls\n```\n\n```console\n$ wye report\nok\n```\n\n## Status\n\nOne.\n\n```md\n## not a heading\n```\n\nTwo.\n\n## Next\n\nThree.\n";

    #[test]
    fn finds_a_fence_by_its_first_line() {
        assert_eq!(fence(DOC, "$ wye").as_deref(), Some("$ wye report\nok"));
        assert_eq!(fence(DOC, "ls").as_deref(), Some("ls"));
        assert_eq!(fence(DOC, "nothing"), None);
    }

    #[test]
    fn a_section_ends_at_the_next_heading_outside_a_fence() {
        let status = section(DOC, "Status").unwrap();
        assert!(
            status.contains("One.")
                && status.contains("## not a heading")
                && status.contains("Two.")
        );
        assert!(!status.contains("Three."));
        assert_eq!(section(DOC, "Next"), Some("\nThree.\n"));
        assert_eq!(section(DOC, "Missing"), None);
    }

    #[test]
    fn an_opening_needs_its_tagline_and_a_paragraph() {
        assert_eq!(
            opening("# T\n\n**Tag.**\n\nWhy\nso.\n\nMore.\n\n## Next\n"),
            Some(("Tag.", "Why\nso."))
        );
        assert_eq!(opening("# T\n\n**Tag.**\n\n## Next\n\nNo.\n"), None);
        assert_eq!(opening(DOC), None);
    }

    #[test]
    fn a_table_ends_with_its_rows() {
        let text = "| Other | A |\n|---|---|\n| x | 1 |\n\n\
                    | What | A & B |\n|---|---|\n| x | 2 |\n| y | 3 |\n\n| z | 4 |\n";
        assert_eq!(
            table(text, "What", str::to_owned).unwrap(),
            "<table><thead><tr><th scope=\"col\">What</th><th scope=\"col\">A &amp; B</th></tr></thead>\
             <tbody><tr><th scope=\"row\">x</th><td>2</td></tr><tr><th scope=\"row\">y</th><td>3</td></tr></tbody></table>"
        );
        assert_eq!(table(text, "Missing", str::to_owned), None);
    }

    #[test]
    fn plain_text_keeps_the_words_of_links_and_code() {
        assert_eq!(
            plain("Adds **under** a [millisecond](#p) per\n`request`."),
            "Adds under a millisecond per request."
        );
    }

    #[test]
    fn sets_quotes_in_prose_and_leaves_code_alone() {
        assert_eq!(
            to_html("The keys' limits, Claude Code's `'a' --b`.", "", ""),
            "<p>The keys’ limits, Claude Code’s <code>'a' --b</code>.</p>\n"
        );
    }

    #[test]
    fn links_open_on_github() {
        let files = "https://github.com/askrid/wye/blob/81e7951";
        for (dest, source, url) in [
            ("docs/a.md", "README.md", "/docs/a.md"),
            ("#features", "README.md", "/README.md#features"),
            ("#a", "docs/guide.md", "/docs/guide.md#a"),
            ("product.md", "docs/guide.md", "/docs/product.md"),
        ] {
            assert_eq!(link_url(dest, files, source), format!("{files}{url}"));
        }
        assert_eq!(
            link_url("https://x.dev/", files, "README.md"),
            "https://x.dev/"
        );
    }
}
