//! Reading the repository: everything a page may draw from, once per build.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use crate::docs::{self, Doc};

/// The files a page may draw from besides the documentation.
const DOCUMENTS: [&str; 2] = ["README.md", "examples/wye.toml"];

pub struct Sources {
    pub commit: String,
    pub repo_url: String,
    pub homepage: String,
    /// The latest release, the newest in CHANGELOG.md: `0.2`.
    pub release: String,
    /// The pages' stylesheets, minified, and scripts, compacted, by their
    /// file names.
    pub inline: HashMap<String, String>,
    /// The documentation's pages, in order.
    pub docs: Vec<Doc>,
    /// The text of each document, the documentation's included, by its path
    /// from the repository's root.
    pub documents: HashMap<String, String>,
}

impl Sources {
    /// Reads every source a directive may use from the repository at `repo`.
    pub fn load(repo: &Path) -> Result<Self, String> {
        let read = |relative: &str| {
            let path = repo.join(relative);
            fs::read_to_string(&path).map_err(|e| crate::io_error(&path, e))
        };
        let docs = docs::read_list(&read("docs/README.md")?);
        let release = latest(&read("CHANGELOG.md")?).ok_or("CHANGELOG.md names no release")?;
        let mut documents = HashMap::new();
        let listed = docs.iter().map(|doc| doc.file.as_str());
        for name in DOCUMENTS.into_iter().chain(listed) {
            // Windows line ends would hide paragraph and section breaks.
            documents.insert(name.to_owned(), read(name)?.replace("\r\n", "\n"));
        }
        for path in crate::sorted_entries(&repo.join("docs"))? {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name != "README.md" && !documents.contains_key(&format!("docs/{name}")) {
                return Err(format!("docs/README.md does not list {name}"));
            }
        }
        let mut inline = HashMap::new();
        for path in crate::sorted_entries(&repo.join("site/pages"))? {
            let compact = match path.extension().and_then(|ext| ext.to_str()) {
                Some("css") => minify_css,
                Some("js") => compact_script,
                _ => continue,
            };
            let text = fs::read_to_string(&path).map_err(|e| crate::io_error(&path, e))?;
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            inline.insert(name.into_owned(), compact(&text));
        }
        Ok(Self {
            commit: commit(repo)?,
            // From site/Cargo.toml, read when the generator is built.
            repo_url: env!("CARGO_PKG_REPOSITORY").to_owned(),
            homepage: env!("CARGO_PKG_HOMEPAGE").to_owned(),
            release,
            inline,
            docs,
            documents,
        })
    }

    /// Where the repository's files are at the page's commit.
    pub fn files_url(&self) -> String {
        format!("{}/blob/{}", self.repo_url, self.commit)
    }

    pub fn document(&self, file: &str) -> Result<&str, String> {
        self.documents
            .get(file)
            .map(String::as_str)
            .ok_or_else(|| format!("the site does not read {file}"))
    }
}

/// The newest release that a changelog has a heading for, without its last
/// number: `0.2` for `## 0.2.0`.
fn latest(changelog: &str) -> Option<String> {
    let mut names = changelog
        .lines()
        .filter_map(|line| line.strip_prefix("## "));
    let name = names.find(|name| name.starts_with(|c: char| c.is_ascii_digit()))?;
    Some(name.rsplit_once('.')?.0.to_owned())
}

/// The stylesheet as a browser needs it: no comments, and no whitespace
/// beyond one space where CSS needs one. Its strings hold none of the
/// punctuation trimmed here.
fn minify_css(css: &str) -> String {
    let mut text = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        text.push_str(&rest[..start]);
        rest = rest[start..]
            .find("*/")
            .map_or("", |end| &rest[start + end + 2..]);
    }
    text.push_str(rest);
    let mut out = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for mark in ["{", "}", ";", ",", ">"] {
        out = out
            .replace(&format!(" {mark}"), mark)
            .replace(&format!("{mark} "), mark);
    }
    out.replace(": ", ":").replace(";}", "}")
}

/// A script as the browser needs it: no comment lines, indentation, or
/// blank lines. The source keeps its comments on lines of their own, and
/// its only template literals over several lines are shaders, which need
/// none of these either, so lines are safe to cut this way.
fn compact_script(script: &str) -> String {
    script
        .lines()
        .map(str::trim_start)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The commit a page is built from, abbreviated: `GITHUB_SHA` in a GitHub
/// workflow, else the checkout's `HEAD`.
fn commit(repo: &Path) -> Result<String, String> {
    if let Some(sha) = std::env::var("GITHUB_SHA")
        .ok()
        .and_then(|sha| sha.get(..7).map(str::to_owned))
    {
        return Ok(sha);
    }
    git(repo, &["rev-parse", "--short=7", "HEAD"]).map(|sha| sha.trim().to_owned())
}

/// What Git prints in the repository at `repo`.
pub fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git {}: {}", args.join(" "), error.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A small repository, for the tests of what is made from one.
    pub fn sources() -> Sources {
        let owned = |(name, text): (&str, &str)| (name.to_owned(), text.to_owned());
        Sources {
            commit: "81e7951".into(),
            repo_url: "https://github.com/askrid/wye".into(),
            homepage: "https://askrid.github.io/wye/".into(),
            release: "0.2".into(),
            inline: [
                ("a.css", "nav > a { src: url(\"assets/a.woff2\") }"),
                ("a.js", "if (1 < 2) go();"),
                ("b.js", "say(`</script>`)"),
                ("search.js", "const sections = {{sections}};"),
            ]
            .map(owned)
            .into(),
            docs: docs::read_list(
                "- [Start](start.md)\n\n## Guides\n\n- [Teams & tokens](teams.md)\n",
            ),
            documents: [
                (
                    "README.md",
                    "# Wye\n\n**LLM gateway without bloat.**\n\n\
                     Small and [fast](#performance): one\n`binary`.\n\n\
                     ```toml\n[server]\nurl = \"a\"\n```\n\n\
                     ## Performance\n\n\
                     | Gateway | Plain | TLS & h2 |\n|---|---|---|\n\
                     | [Other](docs/b.md) 1.7 | 2.8× | |\n\n## Empty\n",
                ),
                (
                    "docs/start.md",
                    "# Get started\n\nFour commands.\n\n## Install\n\n\
                     See [tokens](teams.md#a-token).\n",
                ),
                (
                    "docs/teams.md",
                    "# Teams\n\nOne gateway. [How](../LICENSE), [start](start.md#install).\n\n\
                     {{reference a.toml}}\n",
                ),
                ("a.toml", "# See [start](docs/start.md).\n[auth]\n"),
            ]
            .map(owned)
            .into(),
        }
    }

    #[test]
    fn finds_the_latest_release() {
        let log = "# Changelog\n\n## Unreleased\n\n- New.\n\n## 0.2.0\n\n## 0.1.0\n";
        assert_eq!(latest(log).unwrap(), "0.2");
        assert_eq!(latest("# Changelog\n\n## Unreleased\n"), None);
    }

    #[test]
    fn minifies_the_stylesheet() {
        let css = "/* a */\n.a > b, .c {\n  color: #fff; /* b */\n  font: 1em \"Wye Mono\";\n}\n@media (max-width: 40rem) { .a { margin: 0 auto; } }\n";
        assert_eq!(
            minify_css(css),
            ".a>b,.c{color:#fff;font:1em \"Wye Mono\"}@media (max-width:40rem){.a{margin:0 auto}}"
        );
        // A space before a pseudo-class is a descendant combinator: kept.
        assert_eq!(
            minify_css(".period :is(svg, canvas) { x: 1 }\n.part > :is(a, b) {}"),
            ".period :is(svg,canvas){x:1}.part>:is(a,b){}"
        );
    }

    #[test]
    fn compacts_a_script() {
        assert_eq!(
            compact_script(
                "// what\nconst a = 1;\n\n  if (a) {\n    // why\n    go(\"//x\");\n  }\n"
            ),
            "const a = 1;\nif (a) {\ngo(\"//x\");\n}"
        );
    }

    #[test]
    fn keeps_a_shader_and_a_trailing_comment() {
        assert_eq!(
            compact_script(
                "const s = `\n    void main() {\n      // glsl\n      x = 1; // keep\n    }`;\n"
            ),
            "const s = `\nvoid main() {\nx = 1; // keep\n}`;"
        );
    }

    /// The site's own scripts keep every template literal whole: as many
    /// backticks and `${` after compaction as before.
    #[test]
    fn compacts_the_sites_scripts_without_breaking_literals() {
        let pages = Path::new(env!("CARGO_MANIFEST_DIR")).join("pages");
        for name in ["docs.js", "index.js"] {
            let script = fs::read_to_string(pages.join(name)).unwrap();
            let compact = compact_script(&script);
            for mark in ["`", "${"] {
                assert_eq!(
                    script.matches(mark).count(),
                    compact.matches(mark).count(),
                    "{name}: {mark}"
                );
            }
        }
    }
}
