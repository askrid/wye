//! The Markdown the site reads from the repository: fenced blocks, sections,
//! and tables found by what they say, and text rendered with its links
//! pointed at the site's own pages, or else at GitHub.

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, html};

use crate::code;
use crate::sources::Sources;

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

/// The code of the first fenced block whose first line starts with `start`,
/// as HTML. Its last line ends too, so that another block can follow.
pub fn fence(doc: &str, start: &str) -> Option<String> {
    let mut lines = doc.lines();
    while let Some(line) = lines.next() {
        let Some(language) = line.strip_prefix("```") else {
            continue;
        };
        let block: String = lines
            .by_ref()
            .take_while(|line| !line.starts_with("```"))
            .map(|line| format!("{line}\n"))
            .collect();
        if block.starts_with(start) {
            return Some(code::lines(language, &block));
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

/// A paragraph as one line of plain text, for a page description: the words
/// of links, code, and emphasis kept, and their markup dropped.
pub fn plain(markdown: &str) -> String {
    let text = words(Parser::new(markdown));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn words<'a>(events: impl Iterator<Item = Event<'a>>) -> String {
    let mut out = String::new();
    for event in events {
        match event {
            Event::Text(text) | Event::Code(text) => out.push_str(&text),
            Event::SoftBreak | Event::HardBreak => out.push(' '),
            _ => {}
        }
    }
    out
}

/// Where the links of a document lead from a page of the site.
pub struct Link<'a> {
    pub sources: &'a Sources,
    /// The document, from the repository's root.
    pub from: &'a str,
    /// The way from the page to the site's root: `../` for each folder down.
    pub root: &'a str,
}

impl Link<'_> {
    /// A documentation page and the site's own address stay on the site.
    /// Another file of the repository opens on GitHub at the page's commit,
    /// so it says what the page says.
    pub fn url(&self, dest: &str) -> String {
        if let Some(address) = dest.strip_prefix(&self.sources.homepage) {
            return format!("{}{address}", self.root);
        }
        if dest.contains("://") || dest.starts_with("mailto:") {
            return dest.to_owned();
        }
        let (file, anchor) = dest.split_at(dest.find('#').unwrap_or(dest.len()));
        let doc = |file: &str| self.sources.docs.iter().find(|doc| doc.file == file);
        if file.is_empty() && doc(self.from).is_some() {
            return anchor.to_owned();
        }
        let mut path: Vec<&str> = self.from.split('/').collect();
        if !file.is_empty() {
            path.pop();
        }
        for part in file.split('/') {
            match part {
                "" | "." => {}
                ".." => drop(path.pop()),
                part => path.push(part),
            }
        }
        let path = path.join("/");
        match doc(&path) {
            Some(doc) => format!("{}{}{anchor}", self.root, doc.address),
            None => format!("{}/{path}{anchor}", self.sources.files_url()),
        }
    }
}

/// Renders Markdown, each link leading where `url` says. Quotes and
/// apostrophes outside code become typographic ones, a table gets a box to
/// scroll in and its rows are named by their first cells, commands and long
/// names wrap, and a heading below the title is a link to itself, by the id
/// GitHub would give it.
pub fn to_html(markdown: &str, url: impl Fn(&str) -> String) -> String {
    let options = Options::ENABLE_SMART_PUNCTUATION
        | Options::ENABLE_TABLES
        | Options::ENABLE_DEFINITION_LIST;
    let markup = |html: String| Event::Html(CowStr::from(html));
    let in_a_sentence = |event| match event {
        Event::Code(code) => markup(code::inline(&code)),
        other => other,
    };
    let mut parser = Parser::new_ext(markdown, options).map(|event| match event {
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Link {
            link_type,
            dest_url: CowStr::from(url(&dest_url)),
            title,
            id,
        }),
        other => other,
    });
    let mut events = Vec::new();
    while let Some(event) = parser.next() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                let name: Vec<Event> = parser
                    .by_ref()
                    .take_while(|event| !matches!(event, Event::End(TagEnd::Heading(_))))
                    .collect();
                let id = heading_id(&words(name.iter().cloned()));
                events.push(markup(format!("<{level} id=\"{id}\"><a href=\"#{id}\">")));
                events.extend(name.into_iter().map(in_a_sentence));
                events.push(markup(format!("</a></{level}>\n")));
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let text = words(
                    parser
                        .by_ref()
                        .take_while(|event| !matches!(event, Event::End(TagEnd::CodeBlock))),
                );
                let info = match &kind {
                    CodeBlockKind::Fenced(info) => info,
                    CodeBlockKind::Indented => "",
                };
                events.push(markup(code::block(info, &text)));
            }
            Event::Start(Tag::Table(_)) => {
                events.extend([markup("<div class=\"table\">".to_owned()), event]);
            }
            Event::End(TagEnd::Table) => {
                events.extend([event, markup("</div>\n".to_owned())]);
            }
            other => events.push(in_a_sentence(other)),
        }
    }
    let mut out = String::with_capacity(markdown.len() * 2);
    html::push_html(&mut out, events.into_iter());
    let mut rows = out.split("<tr><td>");
    let before = rows.next().unwrap_or_default().to_owned();
    rows.fold(before, |out, row| {
        out + "<tr><th scope=\"row\">" + &row.replacen("</td>", "</th>", 1)
    })
}

/// A heading's id, as GitHub makes it: in lower case, spaces as hyphens, and
/// no other punctuation than hyphens and underscores.
pub fn heading_id(name: &str) -> String {
    name.chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c => c.is_alphanumeric().then(|| c.to_ascii_lowercase()),
        })
        .collect()
}

/// The id and the name of each `<h2>` that `to_html` made.
pub fn sections(html: &str) -> impl Iterator<Item = (&str, &str)> {
    html.split("<h2 id=\"").skip(1).filter_map(|rest| {
        let (id, rest) = rest.split_once('"')?;
        let (_, rest) = rest.split_once("<a href=\"#")?.1.split_once("\">")?;
        Some((id, rest.split_once("</a></h2>")?.0))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::tests::sources;

    const DOC: &str = "# T\n\n```bash\nls\n```\n\n```\n$ wye report\n<ok>\n```\n\n## Status\n\nOne.\n\n```md\n## not a heading\n```\n\nTwo.\n\n## Next\n\nThree.\n";

    #[test]
    fn finds_a_fence_by_its_first_line() {
        assert_eq!(
            fence(DOC, "$ wye").as_deref(),
            Some("<span class=\"p\">$ </span>wye report\n<span class=\"o\">&lt;ok&gt;</span>\n")
        );
        assert_eq!(fence(DOC, "ls").as_deref(), Some("<span>ls\n</span>"));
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
    fn plain_text_keeps_the_words_of_links_and_code() {
        assert_eq!(
            plain("Adds **under** a [millisecond](#p) per\n`request`."),
            "Adds under a millisecond per request."
        );
    }

    /// `markdown` as a page two folders down shows it.
    fn html(markdown: &str, from: &str) -> String {
        let sources = sources();
        let link = Link {
            sources: &sources,
            from,
            root: "../../",
        };
        to_html(markdown, |dest| link.url(dest))
    }

    #[test]
    fn sets_quotes_in_prose_and_leaves_code_alone() {
        assert_eq!(
            html("The keys' limits, Claude Code's `'a' --b`.", "README.md"),
            "<p>The keys’ limits, Claude Code’s <code>'a' --b</code>.</p>\n"
        );
        assert!(html("```toml\na = 'b'\n```\n", "README.md").contains("<pre>a = 'b'\n</pre>"));
    }

    #[test]
    fn only_long_code_can_break_and_never_in_an_option() {
        assert_eq!(
            html("`cache_read` and `<a>`", "README.md"),
            "<p><code>cache_read</code> and <code>&lt;a&gt;</code></p>\n"
        );
        assert_eq!(
            html("`wye serve --usage-log <a_file> …`", "README.md"),
            "<p><code class=\"long\">wye serve <i>--usage-log</i> \
             &lt;a_<wbr>file&gt;\u{a0}…</code></p>\n"
        );
    }

    #[test]
    fn a_heading_links_to_itself() {
        let page = html(
            "## What `wye report` can't say\n\nx\n\n### Of_a-kind\n",
            "README.md",
        );
        assert_eq!(
            page,
            "<h2 id=\"what-wye-report-cant-say\"><a href=\"#what-wye-report-cant-say\">\
             What <code>wye report</code> can’t say</a></h2>\n<p>x</p>\n\
             <h3 id=\"of_a-kind\"><a href=\"#of_a-kind\">Of_a-kind</a></h3>\n"
        );
        assert_eq!(
            sections(&page).collect::<Vec<_>>(),
            [(
                "what-wye-report-cant-say",
                "What <code>wye report</code> can’t say"
            )]
        );
    }

    #[test]
    fn a_table_can_scroll_and_a_list_can_define() {
        assert_eq!(
            html("| a | b |\n|---|--:|\n| `<td>` | 2 |\n", "README.md"),
            "<div class=\"table\"><table><thead><tr><th>a</th>\
             <th style=\"text-align: right\">b</th></tr></thead><tbody>\n\
             <tr><th scope=\"row\"><code>&lt;td&gt;</code></th>\
             <td style=\"text-align: right\">2</td></tr>\n</tbody></table>\n</div>\n"
        );
        assert_eq!(
            html("`a`\n: One.\n", "README.md"),
            "<dl>\n<dt><code>a</code></dt>\n<dd>One.</dd>\n</dl>\n"
        );
    }

    #[test]
    fn links_stay_on_the_site_where_it_has_the_page() {
        let sources = sources();
        let url = |dest: &str, from: &str| {
            let link = Link {
                sources: &sources,
                from,
                root: "../",
            };
            link.url(dest)
        };
        for (dest, from, to) in [
            ("teams.md", "docs/start.md", "../docs/teams/"),
            ("start.md#install", "docs/teams.md", "../docs/#install"),
            ("docs/teams.md#a", "README.md", "../docs/teams/#a"),
            ("#install", "docs/start.md", "#install"),
            (
                "https://askrid.github.io/wye/docs/",
                "README.md",
                "../docs/",
            ),
            ("https://x.dev/", "README.md", "https://x.dev/"),
        ] {
            assert_eq!(url(dest, from), to);
        }
        for (dest, from, to) in [
            ("docs/a.md", "README.md", "docs/a.md"),
            ("#performance", "README.md", "README.md#performance"),
            ("../../LICENSE", "docs/start.md", "LICENSE"),
        ] {
            assert_eq!(
                url(dest, from),
                format!("https://github.com/askrid/wye/blob/81e7951/{to}")
            );
        }
    }
}
