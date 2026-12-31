//! The Markdown the site reads from the repository, rendered with its links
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

/// README.md below its title and badges: its bold tagline
/// (`**LLM gateway without bloat.**`), and all that follows.
pub fn opening(doc: &str) -> Option<(&str, &str)> {
    let (_, rest) = doc.split_once("\n\n**")?;
    let (tagline, body) = rest.split_once("**\n\n")?;
    let a_line = !tagline.contains('\n') && !tagline.contains("**");
    (a_line && !body.starts_with('#')).then_some((tagline, body))
}

/// The first paragraph as one line of plain text, for a page's description:
/// the words of links, code, and emphasis kept, and their markup dropped.
pub fn description(markdown: &str) -> String {
    let paragraph = markdown.split("\n\n").next().unwrap_or_default();
    let text = words(Parser::new(paragraph));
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

    #[test]
    fn an_opening_needs_its_tagline_and_a_paragraph() {
        assert_eq!(
            opening("# T\n\n[badge](b)\n\n**Tag.**\n\nWhy.\n\n## Next\n"),
            Some(("Tag.", "Why.\n\n## Next\n"))
        );
        for doc in [
            "# T\n\n**Tag.**\n\n## Next\n\nNo.\n",
            "# T\n\nNo.\n",
            "# T\n\n**No:** one\n\ntwo **bold**\n\nNo.\n",
        ] {
            assert_eq!(opening(doc), None, "{doc}");
        }
    }

    #[test]
    fn a_description_is_the_first_paragraph_in_plain_words() {
        assert_eq!(
            description("Adds **under** a [millisecond](#p) per\n`request`.\n\nMore."),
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
        assert!(html("```toml\na = 'b'\n```\n", "README.md").contains(">a = 'b'\n</pre>"));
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
