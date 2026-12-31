//! Page rendering: each `{{name ARG}}` in a page becomes text drawn from
//! the repository (`sources.rs` reads it). One that cannot be filled fails
//! the build, and the error names the directive as written.
//!
//! - `{{repo}}`: the repository's address.
//! - `{{files}}`: where its files are on GitHub, at the page's commit.
//! - `{{homepage}}`: the site's own address, `homepage` in site/Cargo.toml, so
//!   a move changes one line.
//! - `{{style FILE}}`: the stylesheet site/pages/FILE minified, for a `<style>`
//!   element, so the page draws without waiting for a second file.
//! - `{{script FILE}}`: the script site/pages/FILE without its comments, for a
//!   `<script>` element, for the same reason.
//! - `{{readme PART}}`: README.md below its title, which is the text of the
//!   front page: its bold `tagline`, the paragraph after it as plain words
//!   (`description`), or all that follows the tagline, rendered (`body`).
//! - `{{reference FILE}}`: a config file with a comment for every setting, as
//!   Markdown (`reference.rs`).
//!
//! The frame of a documentation page has values of its own (`docs.rs`).

use std::collections::HashMap;

use crate::markdown::{self, Link};
use crate::reference;
use crate::sources::Sources;

/// What a page's own directives become, by their names. `root` is the way
/// from the page to the site's root, nothing where it is not given.
pub type Values = HashMap<&'static str, String>;

impl Sources {
    fn expand(&self, directive: &str, values: &Values) -> Result<String, String> {
        if let Some(value) = values.get(directive) {
            return Ok(value.clone());
        }
        let root = values.get("root").map_or("", String::as_str);
        let link = |from| Link {
            sources: self,
            from,
            root,
        };
        let (name, arg) = directive.split_once(' ').unwrap_or((directive, ""));
        match (name, arg.trim()) {
            ("repo", "") => Ok(markdown::escape(&self.repo_url)),
            ("files", "") => Ok(markdown::escape(&self.files_url())),
            ("homepage", "") => Ok(markdown::escape(&self.homepage)),
            // Its files are named from the site's root.
            ("style", file) => Ok(self
                .inline(file)?
                .replace("url(\"", &format!("url(\"{root}"))),
            ("script", file) => {
                let script = self.inline(file)?;
                // Either would end the script, or hide its end, in HTML.
                if ["</script", "<!--"].iter().any(|end| script.contains(end)) {
                    return Err("the script holds </script or <!--".to_owned());
                }
                Ok(script.to_owned())
            }
            ("readme", part) => {
                const FILE: &str = "README.md";
                let (tagline, body) = markdown::opening(self.document(FILE)?)
                    .ok_or("README.md has no bold tagline with a paragraph after it")?;
                match part {
                    "tagline" => Ok(markdown::escape(tagline)),
                    "description" => Ok(markdown::escape(&markdown::description(body))),
                    "body" => Ok(markdown::to_html(body, |dest| link(FILE).url(dest))),
                    _ => Err("the part is not tagline, description, or body".to_owned()),
                }
            }
            ("reference", file) => Ok(reference::to_markdown(self.document(file)?, &link(file))),
            _ => Err("no such directive".to_owned()),
        }
    }

    /// The stylesheet or script site/pages/FILE, as a page gets it.
    pub fn inline(&self, file: &str) -> Result<&str, String> {
        self.inline
            .get(file)
            .map(String::as_str)
            .ok_or_else(|| "site/pages has no such file".to_owned())
    }
}

/// A page as written, without its comments. They are for whoever changes it.
pub fn without_comments(page: &str) -> String {
    let mut parts = page.split("<!--");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let rest = part.split_once("-->").map_or("", |(_, rest)| rest);
        out.push_str(rest.strip_prefix('\n').unwrap_or(rest));
    }
    out
}

/// Expands every `{{directive}}` in a page, `values` first. `${{ … }}` stays:
/// it belongs to a file that the page shows, such as a workflow.
pub fn render(template: &str, sources: &Sources, values: &Values) -> Result<String, String> {
    let mut out = String::with_capacity(template.len() * 2);
    let mut rest = template;
    while let Some((before, open)) = rest.split_once("{{") {
        out.push_str(before);
        if before.ends_with('$') {
            out.push_str("{{");
            rest = open;
            continue;
        }
        let (directive, after) = open.split_once("}}").ok_or("a {{ without its }}")?;
        let directive = directive.trim();
        let text = sources
            .expand(directive, values)
            .map_err(|e| format!("{{{{{directive}}}}}: {e}"))?;
        out.push_str(&text);
        rest = after;
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::tests::sources;

    fn page(template: &str) -> String {
        render(template, &sources(), &Values::default()).unwrap()
    }

    fn error(template: &str) -> String {
        render(template, &sources(), &Values::default()).unwrap_err()
    }

    #[test]
    fn expands_values() {
        assert_eq!(page("at {{ repo }}"), "at https://github.com/askrid/wye");
        assert_eq!(
            page("key: ${{ secrets.KEY }}, {{repo}}"),
            "key: ${{ secrets.KEY }}, https://github.com/askrid/wye"
        );
        // Stylesheets and scripts go in as written: escaping would break `>`
        // and `<`.
        assert_eq!(
            page("<style>{{style a.css}}</style><script>{{script a.js}}</script>"),
            "<style>nav > a { src: url(\"assets/a.woff2\") }</style>\
             <script>if (1 < 2) go();</script>"
        );
        // A page's own values come first, and a stylesheet's files are found
        // from any folder.
        let values = Values::from([("root", "../../".to_owned()), ("title", "T".to_owned())]);
        assert_eq!(
            render("{{title}} {{style a.css}}", &sources(), &values).unwrap(),
            "T nav > a { src: url(\"../../assets/a.woff2\") }"
        );
        assert_eq!(
            page("{{files}}/a.md"),
            "https://github.com/askrid/wye/blob/81e7951/a.md"
        );
    }

    #[test]
    fn comments_stay_in_the_source() {
        assert_eq!(
            without_comments("<p>a</p>\n<!-- why\nso -->\n<p>b<!-- c --> d</p>\n"),
            "<p>a</p>\n<p>b d</p>\n"
        );
    }

    #[test]
    fn prints_the_readme_from_its_tagline_on() {
        assert_eq!(
            page("{{readme tagline}}|{{readme description}}"),
            "LLM gateway without bloat.|Small and fast: one binary."
        );
        let body = page("{{readme body}}");
        assert!(
            body.starts_with(
                "<p>Small and \
                 <a href=\"https://github.com/askrid/wye/blob/81e7951/README.md#performance\">fast</a>: one\n\
                 <code>binary</code>.</p>\n<div class=\"code\">"
            ),
            "{body}"
        );
        assert!(!body.contains("without bloat"), "{body}");
    }

    #[test]
    fn refuses_what_it_cannot_fill() {
        for (template, reason) in [
            ("{{readme title}}", "not tagline, description, or body"),
            ("{{reference docs/no.md}}", "does not read docs/no.md"),
            ("{{script b.js}}", "holds </script or <!--"),
            ("{{script c.js}}", "no such file"),
            ("{{title}}", "no such directive"),
            ("{{nonsense}}", "no such directive"),
            ("{{repo", "a {{ without its }}"),
        ] {
            let error = error(template);
            assert!(error.contains(reason), "{template}: {error}");
        }
    }
}
