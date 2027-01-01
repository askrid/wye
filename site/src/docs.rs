//! The documentation. Each Markdown file in `docs/` becomes a page of
//! the site, framed by `site/pages/docs.html`, in the groups and the order
//! that `docs/README.md` lists them in. A file it does not list, or one
//! it lists that is missing, fails the build.

use crate::code;
use crate::markdown::{self, Link};
use crate::render::{Values, render};
use crate::search;
use crate::sources::Sources;

/// The most characters in a line of code: what the text column holds. A
/// longer one would be cut at the column's edge, unless it wraps.
const COLUMNS: usize = 79;

/// One page of the documentation.
#[derive(Debug, PartialEq)]
pub struct Doc {
    /// Its source, from the repository's root: `docs/teams.md`.
    pub file: String,
    /// Its address on the site: `docs/teams/`, or `docs/` for the first.
    pub address: String,
    /// Its name in the list of pages.
    label: String,
    /// The group it opens in that list.
    group: Option<String>,
}

/// The pages `list` names, in order: `- [Label](file.md)` is a page, and
/// `## Group` opens a group.
pub fn read_list(list: &str) -> Vec<Doc> {
    let mut docs: Vec<Doc> = Vec::new();
    let mut group = None;
    for line in list.lines() {
        if let Some(name) = line.strip_prefix("## ") {
            group = Some(name.to_owned());
        }
        let page = line
            .strip_prefix("- [")
            .and_then(|rest| rest.split_once("]("))
            .and_then(|(label, rest)| Some((label, rest.split_once(".md)")?.0)));
        if let Some((label, name)) = page {
            docs.push(Doc {
                file: format!("docs/{name}.md"),
                address: if docs.is_empty() {
                    "docs/".to_owned()
                } else {
                    format!("docs/{name}/")
                },
                label: label.to_owned(),
                group: group.take(),
            });
        }
    }
    docs
}

/// Every file of the documentation, by its address: the pages, `frame`
/// around each, and their Markdown, the search, and `llms.txt`, the list of
/// pages for a reader that is a program.
pub fn files(frame: &str, sources: &Sources) -> Result<Vec<(String, String)>, String> {
    let mut files = Vec::new();
    let mut index = String::new();
    let mut list = String::new();
    for (at, doc) in sources.docs.iter().enumerate() {
        let page = page(sources, at, doc).map_err(|e| format!("{}: {e}", doc.file))?;
        let html = render(frame, sources, &page.values)?;
        index.push_str(&search::lines(&doc.label, &doc.address, &page.article));
        if let Some(group) = &doc.group {
            list.push_str(&format!("\n## {group}\n\n"));
        }
        list.push_str(&format!(
            "- [{}]({}{}): {}\n",
            doc.label, sources.homepage, doc.file, page.description
        ));
        files.push((format!("{}index.html", doc.address), html));
        files.push((doc.file.clone(), page.markdown));
    }
    let (tagline, body) = markdown::opening(sources.document("README.md")?)
        .ok_or("README.md has no bold tagline with a paragraph after it")?;
    let description = markdown::description(body);
    let values = Values::from([("sections", search::literal(&index))]);
    files.push((
        "docs/search.js".to_owned(),
        render(sources.inline("search.js")?, sources, &values)?,
    ));
    files.push((
        "llms.txt".to_owned(),
        format!("# Wye\n\n> {tagline}\n\n{description}\n\n## Docs\n\n{list}"),
    ));
    Ok(files)
}

/// A page before its frame is around it.
struct Page {
    article: String,
    markdown: String,
    description: String,
    /// What fills the frame.
    values: Values,
}

fn page(sources: &Sources, at: usize, doc: &Doc) -> Result<Page, String> {
    let root = "../".repeat(doc.address.matches('/').count());
    let link = Link {
        sources,
        from: &doc.file,
        root: &root,
    };
    let here = Values::from([("root", root.clone())]);
    let source = sources.document(&doc.file)?;
    let text = render(source, sources, &here)?;
    let (title, body) = text
        .strip_prefix("# ")
        .and_then(|rest| rest.split_once('\n'))
        .ok_or("it does not begin with its title, `# Title`")?;
    let body = body.trim_start();
    if let Some(line) = cut(body) {
        return Err(format!(
            "over {COLUMNS} characters in a line of code: {line}"
        ));
    }
    let description = markdown::description(body);
    let article = markdown::to_html(body, |dest| link.url(dest));
    let next = sources.docs.get(at + 1).map_or_else(String::new, |next| {
        format!(
            "<p class=\"next\">Next: <a href=\"{root}{}\">{}</a></p>",
            next.address,
            markdown::escape(&next.label)
        )
    });
    let values = Values::from([
        ("title", markdown::escape(title)),
        ("description", markdown::escape(&description)),
        ("address", doc.address.clone()),
        ("source", doc.file.clone()),
        ("pages", list(sources, at, &root, &article)),
        ("version", version(&text, &sources.release)),
        ("next", next),
        ("article", article.clone()),
        ("root", root.clone()),
    ]);
    Ok(Page {
        markdown: on_its_own(source, &link)?,
        article,
        description,
        values,
    })
}

/// What stands under the title of a page that names a version of Wye. Pages
/// describe what `main` has, and name the latest release where that one is
/// different (CONTRIBUTING.md, "Documentation"). These notes go with the next
/// release, and so does this line.
fn version(text: &str, release: &str) -> String {
    let mut names = text.split("Wye ").skip(1);
    if !names.any(|rest| rest.starts_with(|c: char| c.is_ascii_digit())) {
        return String::new();
    }
    format!(
        "<p class=\"version\">This page describes the next version, and says where {release}, \
         the latest release, is different.</p>"
    )
}

/// A page's Markdown for someone who has only that: links into the repository
/// lead to GitHub, and a config the page is made from stands in it.
fn on_its_own(source: &str, link: &Link) -> Result<String, String> {
    let mut parts = source.split("](");
    let mut text = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (dest, rest) = part.split_at(part.find(')').unwrap_or(0));
        let url = link.url(dest);
        let elsewhere = url.starts_with(&link.sources.files_url());
        text.push_str("](");
        text.push_str(if elsewhere { &url } else { dest });
        text.push_str(rest);
    }
    let mut parts = text.split("{{reference ");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (file, rest) = part.split_once("}}").ok_or("a {{ without its }}")?;
        let config = link.sources.document(file)?;
        out.push_str(&format!("```toml\n{config}```{rest}"));
    }
    Ok(out)
}

/// The first line of code in `markdown` that the text column would cut.
fn cut(markdown: &str) -> Option<&str> {
    let mut fence = None;
    markdown.lines().find(|line| {
        if let Some(info) = line.trim_start().strip_prefix("```") {
            fence = fence.is_none().then_some(info);
            return false;
        }
        fence.is_some_and(|info| !code::wraps(info)) && line.chars().count() > COLUMNS
    })
}

/// The list of pages, as it stands beside page `here`, whose own sections
/// are listed under its name.
fn list(sources: &Sources, here: usize, root: &str, article: &str) -> String {
    let mut out = String::from("<ul>");
    for (at, doc) in sources.docs.iter().enumerate() {
        if let Some(group) = &doc.group {
            out.push_str(&format!(
                "</ul>\n<h2>{}</h2>\n<ul>",
                markdown::escape(group)
            ));
        }
        let (address, label) = (&doc.address, markdown::escape(&doc.label));
        if at != here {
            out.push_str(&format!("\n<li><a href=\"{root}{address}\">{label}</a>"));
            continue;
        }
        out.push_str(&format!(
            "\n<li><a href=\"{root}{address}\" aria-current=\"page\">{label}</a>"
        ));
        let sections: String = markdown::sections(article)
            .map(|(id, name)| format!("\n<li><a href=\"#{id}\">{name}</a>"))
            .collect();
        if !sections.is_empty() {
            out.push_str(&format!(
                "<div><p>On this page</p><ul>{sections}</ul></div>"
            ));
        }
    }
    out.push_str("</ul>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::tests::sources;

    const FRAME: &str = "{{title}}|{{description}}|{{address}}|{{root}}\n{{pages}}\n\
                         {{article}}{{next}}";

    #[test]
    fn reads_the_list_of_pages() {
        let doc = |name: &str, address: &str, label: &str, group: Option<&str>| Doc {
            file: format!("docs/{name}.md"),
            address: address.to_owned(),
            label: label.to_owned(),
            group: group.map(str::to_owned),
        };
        assert_eq!(
            read_list(
                "# Docs\n\nRead [them](https://x.dev/).\n\n- [Start](start.md)\n\n\
                 ## Guides\n\n- [Teams](teams.md)\n- [Apps](apps.md)\n"
            ),
            [
                doc("start", "docs/", "Start", None),
                doc("teams", "docs/teams/", "Teams", Some("Guides")),
                doc("apps", "docs/apps/", "Apps", None),
            ]
        );
    }

    fn file(address: &str) -> String {
        let files = files(FRAME, &sources()).unwrap();
        let (_, text) = files.into_iter().find(|(at, _)| at == address).unwrap();
        text
    }

    #[test]
    fn frames_each_page_with_the_list_and_the_next_one() {
        assert_eq!(
            file("docs/index.html"),
            "Get started|Four commands.|docs/|../\n\
             <ul>\n<li><a href=\"../docs/\" aria-current=\"page\">Start</a>\
             <div><p>On this page</p><ul>\n<li><a href=\"#install\">Install</a></ul></div></ul>\n\
             <h2>Guides</h2>\n<ul>\n<li><a href=\"../docs/teams/\">Teams &amp; tokens</a></ul>\n\
             <p>Four commands.</p>\n\
             <h2 id=\"install\"><a href=\"#install\">Install</a></h2>\n\
             <p>See <a href=\"../docs/teams/#a-token\">tokens</a>.</p>\n\
             <p class=\"next\">Next: <a href=\"../docs/teams/\">Teams &amp; tokens</a></p>"
        );
        let last = file("docs/teams/index.html");
        assert!(last.starts_with("Teams|One gateway. How, start.|docs/teams/|../../\n"));
        // What a directive in the page makes knows where the page is, too.
        assert!(last.contains("See <a href=\"../../docs/\">start</a>."));
        assert!(!last.contains("Next:"));
    }

    #[test]
    fn a_program_gets_the_pages_as_text() {
        let docs = sources().homepage + "docs";
        assert_eq!(
            file("llms.txt"),
            format!(
                "# Wye\n\n> A small gateway.\n\nSmall and fast: one binary.\n\n\
                 ## Docs\n\n- [Start]({docs}/start.md): Four commands.\n\n\
                 ## Guides\n\n- [Teams & tokens]({docs}/teams.md): One gateway. How, start.\n"
            )
        );
        // Its own links stay, and one into the repository says where that is.
        assert_eq!(
            file("docs/teams.md"),
            "# Teams\n\nOne gateway. [How](https://github.com/askrid/wye/blob/81e7951/LICENSE), \
             [start](start.md#install).\n\n\
             ```toml\n# See [start](docs/start.md).\n[auth]\n```\n"
        );
    }

    #[test]
    fn the_search_has_every_page() {
        assert_eq!(
            file("docs/search.js"),
            "const sections = \"docs/\\tStart\\t\\tFour commands.\\n\
             docs/#install\\tStart\\tInstall\\tSee tokens.\\n\
             docs/teams/\\tTeams & tokens\\t\\tOne gateway. How, start.\\n\
             docs/teams/#auth\\tTeams & tokens\\t`[auth]`\\tSee start.\";"
        );
    }

    #[test]
    fn a_page_that_names_a_version_says_which_one_it_describes() {
        for (text, line) in [
            ("Wye 0.2 has no such setting.", true),
            ("From Wye 0.3 on, there is one.", true),
            ("Wye has had one since 2026.", false),
        ] {
            assert_eq!(version(text, "0.2").contains("where 0.2,"), line, "{text}");
        }
    }

    #[test]
    fn a_page_begins_with_its_title() {
        let mut sources = sources();
        sources
            .documents
            .insert("docs/start.md".into(), "Four commands.".into());
        assert_eq!(
            files(FRAME, &sources).unwrap_err(),
            "docs/start.md: it does not begin with its title, `# Title`"
        );
    }

    #[test]
    fn a_line_of_code_fits_the_column_unless_it_wraps() {
        let line = "x".repeat(COLUMNS + 1);
        for (page, found) in [
            (format!("Text.\n\n```toml\na = 1\n{line}\n```\n"), true),
            (format!("```\n{line}\n```\n"), true),
            (format!("```bash\n{line}\n```\n\n{line}\n"), false),
            (format!("```console\n{line}\n```\n"), false),
            (format!("```promql\n{line}\n```\n"), false),
            (format!("1. One:\n\n   ```toml\n{line}\n   ```\n"), true),
            (format!("```toml\n{}\n```\n{line}", &line[1..]), false),
        ] {
            assert_eq!(cut(&page).is_some(), found, "{page}");
        }
    }
}
