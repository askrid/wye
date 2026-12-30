//! Checks on the built site: everything a page loads comes from the site
//! itself (no request to another origin, so nothing tracks a reader), its
//! scripts load nothing, every link and anchor resolves, those into the
//! repository too, and no directive is left unexpanded.
//!
//! And on the repository, for the way between the two: every link in one of
//! its documents resolves, and every address of the site that one of its
//! files gives, in a document or in what `wye` prints, is one of its pages.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::markdown;
use crate::sources::{Sources, git};

/// Files by their path, under `out/` or in the repository, with the HTML of
/// pages and documents, and the text of scripts.
type Files = BTreeMap<String, Option<String>>;

/// The repository the pages link into, and that links to them.
pub struct Repo {
    /// The site's own address.
    homepage: String,
    /// Where its files are on GitHub at the page's commit.
    files_url: String,
    /// The files Git tracks: a new one counts once it is added.
    files: Files,
    /// What follows the site's address wherever a file gives it, with the
    /// file's name before it.
    addresses: Vec<(String, String)>,
}

impl Repo {
    pub fn read(root: &Path, sources: &Sources) -> Result<Self, String> {
        let mut files = Files::new();
        for name in git(root, &["ls-files", "-z"])?.split_terminator('\0') {
            let path = root.join(name);
            let document = name.ends_with(".md").then(|| {
                let text = fs::read_to_string(&path).map_err(|e| crate::io_error(&path, e))?;
                Ok::<_, String>(markdown::to_html(&text, str::to_owned))
            });
            files.insert(name.to_owned(), document.transpose()?);
        }
        let address = format!("{}[a-z0-9/#_-]*", sources.homepage);
        let addresses = git(root, &["grep", "-zIoE", &address])?
            .lines()
            .filter_map(|line| line.split_once('\0'))
            .filter_map(|(file, address)| {
                let page = address.strip_prefix(&sources.homepage)?;
                Some((file.to_owned(), page.to_owned()))
            })
            .collect();
        Ok(Self {
            homepage: sources.homepage.clone(),
            files_url: sources.files_url(),
            files,
            addresses,
        })
    }
}

/// Every problem in the built site under `out` and on the way to it from the
/// repository, all reported at once.
pub fn check(out: &Path, repo: &Repo) -> Result<(), String> {
    let mut files = Files::new();
    collect(out, "", &mut files)?;
    let mut problems = problems(&files, repo);
    problems.extend(problems_in_repository(&files, repo));
    if problems.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} problem(s):\n  {}",
        problems.len(),
        problems.join("\n  ")
    ))
}

fn collect(dir: &Path, prefix: &str, files: &mut Files) -> Result<(), String> {
    for path in crate::sorted_entries(dir)? {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let relative = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if path.is_dir() {
            collect(&path, &relative, files)?;
        } else {
            let text = if relative.ends_with(".html") || relative.ends_with(".js") {
                Some(fs::read_to_string(&path).map_err(|e| crate::io_error(&path, e))?)
            } else {
                None
            };
            files.insert(relative, text);
        }
    }
    Ok(())
}

fn problems(files: &Files, repo: &Repo) -> Vec<String> {
    let mut found = Vec::new();
    let in_full = format!("=\"{}", repo.homepage);
    for (path, text) in files {
        if path.ends_with(".css") {
            found.push(format!("{path}: only what is inside a page is checked"));
        }
        let Some(text) = text else { continue };
        let mut openings = text.match_indices("{{");
        if openings.any(|(at, _)| !text[..at].ends_with('$')) {
            found.push(format!("{path}: an unexpanded directive"));
        }
        let script = path.ends_with(".js");
        let scripts = if script {
            vec![text.as_str()]
        } else {
            elements(text, "script")
        };
        for call in scripts.into_iter().flat_map(loads) {
            found.push(format!("{path}: a script loads something with {call}"));
        }
        if script {
            continue;
        }
        // Where a page gives the site's address in full, as in its canonical
        // link and its share card, one of the site's files comes after it.
        for rest in text.split(&in_full).skip(1) {
            let address = rest.split('"').next().unwrap_or_default();
            if let Some(fault) = fault(files, "index.html", address) {
                found.push(format!("{path}: the site's {address} {fault}"));
            }
        }
        for target in elements(text, "style").into_iter().flat_map(css_urls) {
            check_resource(files, path, target, &mut found);
        }
        for (reference, target) in references(text) {
            match reference {
                Reference::Link => check_link(files, repo, path, target, &mut found),
                Reference::Resource => check_resource(files, path, target, &mut found),
            }
        }
    }
    found
}

/// A file the browser fetches on its own: it must be part of the site.
fn check_resource(files: &Files, from: &str, target: &str, found: &mut Vec<String>) {
    if target.contains("://") || target.starts_with("//") {
        found.push(format!("{from}: loads {target} from another origin"));
    } else if !resolve(from, target).is_some_and(|file| files.contains_key(&file)) {
        found.push(format!("{from}: {target} is not in the site"));
    }
}

/// A link the reader follows: other sites are fine, one into the
/// repository must name a file it has, and local ones must resolve.
fn check_link(files: &Files, repo: &Repo, from: &str, target: &str, found: &mut Vec<String>) {
    if let Some(file) = target
        .strip_prefix(&repo.files_url)
        .and_then(|rest| rest.strip_prefix('/'))
    {
        let file = file.split(['#', '?']).next().unwrap_or(file);
        if !repo.files.contains_key(file) {
            found.push(format!(
                "{from}: the link {target} names no file in the repository"
            ));
        }
        return;
    }
    if let Some(fault) = fault(files, from, target) {
        found.push(format!("{from}: the link {target} {fault}"));
    }
}

/// Every link in the repository's documents, and every address of the site
/// in its files, that does not resolve.
fn problems_in_repository(site: &Files, repo: &Repo) -> Vec<String> {
    let mut found = Vec::new();
    for (document, text) in &repo.files {
        for (_, target) in references(text.as_deref().unwrap_or_default()) {
            if let Some(fault) = fault(&repo.files, document, target) {
                found.push(format!("{document}: the link {target} {fault}"));
            }
        }
    }
    for (file, address) in &repo.addresses {
        if let Some(fault) = fault(site, "index.html", address) {
            found.push(format!("{file}: the site's {address} {fault}"));
        }
    }
    found
}

/// What is wrong with a link among `files`, in the one named `from`. A link
/// to another site is not checked.
fn fault(files: &Files, from: &str, target: &str) -> Option<&'static str> {
    if target.contains("://") || target.starts_with("mailto:") {
        return None;
    }
    let (path, anchor) = target.split_once('#').unwrap_or((target, ""));
    let page = if path.is_empty() {
        Some(from.to_owned())
    } else {
        resolve(from, path)
    };
    let Some(text) = page.and_then(|page| files.get(&page)) else {
        return Some("leads nowhere");
    };
    let text = text.as_deref().unwrap_or_default();
    let named = anchor.is_empty() || attribute_values(text, "id").contains(&anchor);
    (!named).then_some("names a missing anchor")
}

/// `target` relative to the page `from`, as a path under `out/`; a
/// directory means its `index.html`. None if it climbs out of the site.
fn resolve(from: &str, target: &str) -> Option<String> {
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    if target.is_empty() || target.ends_with('/') || target == "." {
        parts.push("index.html");
    }
    Some(parts.join("/"))
}

#[derive(Clone, Copy)]
enum Reference {
    /// Followed by the reader: `<a>`.
    Link,
    /// Fetched by the browser on its own: everything else.
    Resource,
}

/// Every `href`, `src` and `data-source` in the page, with what the browser
/// does with it. An attribute with other quotes or none, `srcset`, `ping`, a
/// `style` attribute, or `@import` with a string would pass unseen. The site
/// has none.
fn references(html: &str) -> Vec<(Reference, &str)> {
    let mut found = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        let (_, tag) = rest.split_at(start + 1);
        let (tag, after) = tag.split_at(tag.find('>').unwrap_or(tag.len()));
        rest = after;
        let name: String = tag
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        let name = name.to_ascii_lowercase();
        // A closing tag, a comment, or the doctype has no name here. A base
        // and a canonical link give an address, and nothing loads it.
        if name.is_empty() || name == "base" || tag.contains("rel=\"canonical\"") {
            continue;
        }
        let reference = if name == "a" {
            Reference::Link
        } else {
            Reference::Resource
        };
        for attribute in ["href", "src", "data-source"] {
            found.extend(
                attribute_values(tag, attribute)
                    .into_iter()
                    .map(|value| (reference, value)),
            );
        }
    }
    found
}

/// The values of `name="…"` where the name starts an attribute.
fn attribute_values<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
    let pattern = format!("{name}=\"");
    text.match_indices(pattern.as_str())
        .filter(|(at, _)| {
            text.get(..*at)
                .and_then(|before| before.chars().last())
                .is_some_and(char::is_whitespace)
        })
        .filter_map(|(at, _)| {
            text.get(at + pattern.len()..)?
                .split_once('"')
                .map(|(value, _)| value)
        })
        .collect()
}

/// The text of each element `name` in a page, a `<style>` or a `<script>`.
fn elements<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    let close = format!("</{name}>");
    html.split(&format!("<{name}"))
        .skip(1)
        .filter_map(|rest| Some(rest.split_once('>')?.1.split_once(&close)?.0))
        .collect()
}

/// The calls with which `script` loads something, but for two: a worker that
/// starts from text in the page, and what an element of the page names in its
/// `data-source`, which is checked like every other file the page loads.
fn loads(script: &str) -> Vec<&'static str> {
    const LOADS: [&str; 9] = [
        "Worker(",
        "importScripts(",
        "import(",
        "fetch(",
        "XMLHttpRequest(",
        "EventSource(",
        "WebSocket(",
        "sendBeacon(",
        ".src",
    ];
    let script = script
        .replace("Worker(URL.createObjectURL(", "")
        .replace("fetch(element.dataset.source)", "")
        .replace("import(dialog.dataset.source)", "");
    LOADS
        .into_iter()
        .filter(|call| script.contains(call))
        .collect()
}

fn css_urls(css: &str) -> Vec<&str> {
    css.split("url(")
        .skip(1)
        .filter_map(|rest| {
            rest.split_once(')')
                .map(|(url, _)| url.trim().trim_matches(['"', '\'']))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOMEPAGE: &str = "https://askrid.github.io/wye/";
    const FILES_URL: &str = "https://github.com/askrid/wye/blob/abc";

    fn repo(documents: &[(&str, &str)], addresses: &[(&str, &str)]) -> Repo {
        let owned = |(a, b): &(&str, &str)| ((*a).to_owned(), (*b).to_owned());
        Repo {
            homepage: HOMEPAGE.to_owned(),
            files_url: FILES_URL.to_owned(),
            files: site(documents, &["LICENSE"]),
            addresses: addresses.iter().map(owned).collect(),
        }
    }

    fn problems(files: &Files) -> Vec<String> {
        super::problems(files, &repo(&[("docs/how.md", "")], &[]))
    }

    fn site(pages: &[(&str, &str)], others: &[&str]) -> Files {
        let mut files: Files = pages
            .iter()
            .map(|(p, t)| ((*p).to_owned(), Some((*t).to_owned())))
            .collect();
        files.extend(others.iter().map(|p| ((*p).to_owned(), None)));
        files
    }

    #[test]
    fn a_self_contained_site_passes() {
        let files = site(
            &[(
                "index.html",
                "<link rel=\"canonical\" href=\"https://askrid.github.io/wye/\">\n<link rel=\"icon\" href=\"assets/icon.svg\">\n<h2 id=\"costs\">Costs</h2>\n<a href=\"#costs\">x</a> <a href=\"./\">home</a> <a href=\"https://github.com/askrid/wye\">GitHub</a> ${{ secrets.KEY }}",
            )],
            &["assets/icon.svg"],
        );
        assert_eq!(problems(&files), Vec::<String>::new());
    }

    #[test]
    fn outside_resources_broken_links_and_leftovers_fail() {
        let files = site(
            &[(
                "index.html",
                "<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com/css2\">\n<img src=\"a.png\">\n<a href=\"#nowhere\">x</a> <a href=\"guide.html\">g</a> {{version}}",
            )],
            &[],
        );
        assert_eq!(
            problems(&files),
            [
                "index.html: an unexpanded directive",
                "index.html: loads https://fonts.googleapis.com/css2 from another origin",
                "index.html: a.png is not in the site",
                "index.html: the link #nowhere names a missing anchor",
                "index.html: the link guide.html leads nowhere",
            ]
        );
    }

    #[test]
    fn a_pages_own_styles_load_from_the_site_too() {
        let page = "<style>@font-face { src: url(\"assets/fonts/o.woff2\") }\
                    body { background: url(//cdn.example/x.png) }</style>";
        assert_eq!(
            problems(&site(&[("index.html", page)], &["assets/fonts/o.woff2"])),
            ["index.html: loads //cdn.example/x.png from another origin"]
        );
    }

    #[test]
    fn scripts_load_nothing() {
        let page = "<script type=\"text/plain\" id=\"w\">importScripts(\"a.js\")</script>\
                    <script>new Worker(URL.createObjectURL(new Blob([w])));\
                    fetch(url); new Worker(\"b.js\")</script>";
        let file = "import(dialog.dataset.source); import(\"b.js\")";
        assert_eq!(
            problems(&site(&[("index.html", page), ("a.js", file)], &["b.css"])),
            [
                "a.js: a script loads something with import(",
                "b.css: only what is inside a page is checked",
                "index.html: a script loads something with importScripts(",
                "index.html: a script loads something with Worker(",
                "index.html: a script loads something with fetch(",
            ]
        );
    }

    #[test]
    fn the_sites_address_leads_to_its_files() {
        let page = |canonical: &str, image: &str| {
            format!(
                "<base href=\"{HOMEPAGE}\"><link rel=\"canonical\" href=\"{HOMEPAGE}{canonical}\">\
                 <meta property=\"og:image\" content=\"{HOMEPAGE}{image}\">"
            )
        };
        let (front, docs) = (page("docs/", "s.jpg"), page("docs/gone/", "t.jpg"));
        let files = site(
            &[("index.html", &front), ("docs/index.html", &docs)],
            &["s.jpg"],
        );
        assert_eq!(
            problems(&files),
            [
                "docs/index.html: the site's docs/gone/ leads nowhere",
                "docs/index.html: the site's t.jpg leads nowhere",
            ]
        );
    }

    #[test]
    fn links_into_the_repository_name_its_files() {
        let page = format!(
            "<a href=\"{FILES_URL}/docs/how.md#aliases\">g</a> <a href=\"{FILES_URL}/docs/gone.md\">x</a>"
        );
        assert_eq!(
            problems(&site(&[("index.html", &page)], &[])),
            [format!(
                "index.html: the link {FILES_URL}/docs/gone.md names no file in the repository"
            )]
        );
    }

    #[test]
    fn the_repository_leads_to_its_files_and_the_sites_pages() {
        let documents = [
            (
                "README.md",
                "<a href=\"docs/a.md#b\">b</a> <a href=\"docs/a.md#c\">c</a> \
                 <a href=\"docs\">d</a> <a href=\"https://x.example/\">x</a>",
            ),
            (
                "docs/a.md",
                "<h2 id=\"b\">b</h2><a href=\"#b\">b</a> <a href=\"../LICENSE\">l</a> \
                 <img src=\"../gone.png\">",
            ),
        ];
        let addresses = [
            ("src/init.rs", ""),
            ("src/init.rs", "docs/server/#https"),
            ("src/init.rs", "docs/server/#http"),
            ("wye.toml", "docs/gone/"),
        ];
        let site = site(
            &[
                ("index.html", ""),
                ("docs/server/index.html", "<h2 id=\"https\">HTTPS</h2>"),
            ],
            &[],
        );
        assert_eq!(
            problems_in_repository(&site, &repo(&documents, &addresses)),
            [
                "README.md: the link docs/a.md#c names a missing anchor",
                "README.md: the link docs leads nowhere",
                "docs/a.md: the link ../gone.png leads nowhere",
                "src/init.rs: the site's docs/server/#http names a missing anchor",
                "wye.toml: the site's docs/gone/ leads nowhere",
            ]
        );
    }

    #[test]
    fn attributes_match_only_whole_names() {
        assert_eq!(
            attribute_values("<a data-href=\"x\" href=\"y\">", "href"),
            ["y"]
        );
    }

    #[test]
    fn paths_resolve_inside_the_site_only() {
        assert_eq!(resolve("index.html", "../x.css"), None);
        assert_eq!(
            resolve("docs/guide.html", "../assets/s.css").as_deref(),
            Some("assets/s.css")
        );
    }
}
