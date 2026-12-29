//! Reading the repository: everything a page may draw from, once per build.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;

/// The documents directives may read, relative to the repository root.
const DOCUMENTS: [&str; 3] = ["README.md", "docs/guide.md", "docs/operations.md"];

pub struct Sources {
    pub commit: String,
    pub repo_url: String,
    pub homepage: String,
    pub stylesheet: String,
    /// The pages' scripts, compacted, by their file names.
    pub scripts: HashMap<String, String>,
    pub documents: HashMap<&'static str, String>,
}

impl Sources {
    /// Reads every source a directive may use from the repository at `repo`.
    pub fn load(repo: &Path) -> Result<Self, String> {
        let read = |relative: &str| {
            let path = repo.join(relative);
            fs::read_to_string(&path).map_err(|e| crate::io_error(&path, e))
        };
        let mut documents = HashMap::new();
        for name in DOCUMENTS {
            // Windows line ends would hide paragraph and section breaks.
            documents.insert(name, read(name)?.replace("\r\n", "\n"));
        }
        let mut scripts = HashMap::new();
        for path in crate::sorted_entries(&repo.join("site/pages"))? {
            if path.extension().is_some_and(|ext| ext == "js") {
                let script = fs::read_to_string(&path).map_err(|e| crate::io_error(&path, e))?;
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                scripts.insert(name.into_owned(), compact_script(&script));
            }
        }
        Ok(Self {
            commit: commit(repo)?,
            repo_url: manifest_field(&read("Cargo.toml")?, "repository")
                .ok_or("Cargo.toml: no repository")?,
            // The site's own manifest, read when the generator is built.
            homepage: env!("CARGO_PKG_HOMEPAGE").to_owned(),
            stylesheet: minify_css(&read("site/pages/site.css")?),
            scripts,
            documents,
        })
    }

    /// Where the repository's files are at the page's commit.
    pub fn files_url(&self) -> String {
        format!("{}/blob/{}", self.repo_url, self.commit)
    }

    pub fn document(&self, file: &str) -> Result<&str, String> {
        self.documents.get(file).map(String::as_str).ok_or_else(|| {
            format!(
                "{file} is not a site source (one of {})",
                DOCUMENTS.join(", ")
            )
        })
    }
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
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        .map_err(|e| format!("git rev-parse: {e}"))?;
    let sha = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() || sha.is_empty() {
        return Err("no commit: not a Git checkout, and GITHUB_SHA is not set".into());
    }
    Ok(sha)
}

/// The value of the first `key = "value"` line in a Cargo manifest, a
/// comment after it allowed; a first `key` line in another form is `None`,
/// never a later line's value.
fn manifest_field(manifest: &str, key: &str) -> Option<String> {
    let rest = manifest.lines().find_map(|line| {
        let rest = line.trim_start().strip_prefix(key)?;
        rest.starts_with([' ', '=', '.']).then_some(rest)
    })?;
    let value = rest.trim_start().strip_prefix('=')?;
    let (value, _) = value.trim_start().strip_prefix('"')?.split_once('"')?;
    Some(value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for name in ["index.js", "pipes.js"] {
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

    #[test]
    fn reads_a_manifest_field() {
        let manifest =
            "[package]\nname = \"wye\"\nrust-version = \"1.98\"\nversion = \"0.1.0-rc.1\"\n";
        assert_eq!(
            manifest_field(manifest, "version").as_deref(),
            Some("0.1.0-rc.1")
        );
        // A comment after the value is allowed; a first line in another form
        // never falls through to a later table's value.
        let commented = "version = \"0.2.0\" # next\n[dependencies.x]\nversion = \"9\"\n";
        assert_eq!(
            manifest_field(commented, "version").as_deref(),
            Some("0.2.0")
        );
        let inline = "version.workspace = true\n[dependencies.x]\nversion = \"9\"\n";
        assert_eq!(manifest_field(inline, "version"), None);
    }
}
