//! Page rendering: each `{{name ARG|ARG}}` in a page becomes text drawn from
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
//! - `{{opening FILE|PART}}`: how FILE opens: its bold `tagline`, or the
//!   paragraph after it, rendered (`lede`) or as plain `text`.
//! - `{{code FILE|START}}`: the first fenced block whose first line starts
//!   with START, as the documentation shows it, with its button.
//! - `{{fence FILE|START}}`: only the code of that block, for a `<pre>`, with
//!   the class `run` if the block is `bash` or `console`.
//! - `{{table FILE|HEADING}}`: the table under `## HEADING`.
//! - `{{check FILE|PHRASE}}`: nothing on the page, but the build fails unless
//!   FILE says PHRASE. The page's own sentences restate what the documents
//!   say; a check beside one has it read again when its source changes.
//! - `{{reference FILE}}`: a config file with a comment for every setting, as
//!   Markdown (`reference.rs`).
//!
//! The frame of a documentation page has values of its own (`docs.rs`).

use std::collections::HashMap;

use crate::code;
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
        let (name, args) = directive.split_once(' ').unwrap_or((directive, ""));
        let args: Vec<&str> = match (name, args.trim()) {
            (_, "") => Vec::new(),
            // A phrase can hold a `|`, as a row of a table does.
            ("check", args) => args.splitn(2, '|').map(str::trim).collect(),
            (_, args) => args.split('|').map(str::trim).collect(),
        };
        match (name, args.as_slice()) {
            ("repo", []) => Ok(markdown::escape(&self.repo_url)),
            ("files", []) => Ok(markdown::escape(&self.files_url())),
            ("homepage", []) => Ok(markdown::escape(&self.homepage)),
            // Its files are named from the site's root.
            ("style", [file]) => Ok(self
                .inline(file)?
                .replace("url(\"", &format!("url(\"{root}"))),
            ("script", [file]) => {
                let script = self.inline(file)?;
                // Either would end the script, or hide its end, in HTML.
                if ["</script", "<!--"].iter().any(|end| script.contains(end)) {
                    return Err("the script holds </script or <!--".to_owned());
                }
                Ok(script.to_owned())
            }
            ("opening", [file, part]) => {
                let (tagline, lede) = markdown::opening(self.document(file)?)
                    .ok_or_else(|| format!("{file}: no bold tagline with a paragraph after it"))?;
                match *part {
                    "tagline" => Ok(markdown::escape(tagline)),
                    "lede" => Ok(markdown::to_html(lede, |dest| link(file).url(dest))),
                    "text" => Ok(markdown::escape(&markdown::plain(lede))),
                    _ => Err("the part is not tagline, lede, or text".to_owned()),
                }
            }
            ("code" | "fence", [file, start]) => {
                let (info, text) = markdown::fence(self.document(file)?, start)
                    .ok_or_else(|| format!("{file}: no fenced block starts with {start:?}"))?;
                Ok(match name {
                    "code" => code::block(info, &text),
                    _ => code::lines(info, &text),
                })
            }
            ("table", [file, heading]) => {
                let section = markdown::section(self.document(file)?, heading)
                    .ok_or_else(|| format!("{file}: no section \"## {heading}\""))?;
                let in_table = |line: &&str| line.starts_with('|');
                let lines = section.lines().skip_while(|line| !in_table(line));
                let table: Vec<&str> = lines.take_while(in_table).collect();
                if table.is_empty() {
                    return Err(format!("{file}: no table under \"## {heading}\""));
                }
                Ok(markdown::to_html(&table.join("\n"), |dest| {
                    link(file).url(dest)
                }))
            }
            ("check", [file, phrase]) => {
                if self.document(file)?.contains(phrase) {
                    return Ok(String::new());
                }
                Err(format!(
                    "{file} no longer says this: change the page to match it, then the check"
                ))
            }
            ("reference", [file]) => Ok(reference::to_markdown(self.document(file)?, &link(file))),
            _ => Err("no such directive with these arguments".to_owned()),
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
        // A line that only checks leaves none behind.
        rest = match after.strip_prefix('\n') {
            Some(next) if text.is_empty() => next,
            _ => after,
        };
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
    fn splits_the_opening_at_its_tagline() {
        assert_eq!(
            page("{{opening README.md|tagline}}|{{opening README.md|text}}"),
            "LLM gateway without bloat.|Small and fast: one binary."
        );
        assert_eq!(
            page("{{opening README.md|lede}}"),
            "<p>Small and \
             <a href=\"https://github.com/askrid/wye/blob/81e7951/README.md#performance\">fast</a>: one\n\
             <code>binary</code>.</p>\n"
        );
    }

    #[test]
    fn prints_a_block_of_code() {
        assert_eq!(
            page("{{fence README.md|[server]}}"),
            "<b>[server]</b>\nurl = <span class=\"s\">&quot;a&quot;</span>\n"
        );
        assert_eq!(
            page("{{code README.md|[server]}}"),
            code::block("toml", "[server]\nurl = \"a\"\n")
        );
    }

    #[test]
    fn prints_a_table() {
        assert_eq!(
            page("{{table README.md|Performance}}"),
            "<div class=\"table\"><table><thead><tr><th>Gateway</th><th>Plain</th>\
             <th>TLS &amp; h2</th></tr></thead><tbody>\n<tr><th scope=\"row\">\
             <a href=\"https://github.com/askrid/wye/blob/81e7951/docs/b.md\">Other</a> 1.7</th>\
             <td>2.8×</td><td></td></tr>\n</tbody></table>\n</div>\n"
        );
    }

    #[test]
    fn a_check_prints_nothing_and_fails_when_the_phrase_is_gone() {
        assert_eq!(page("a\n{{check README.md|Small and}}\nb"), "a\nb");
        assert_eq!(page("{{check README.md|1.7 | 2.8×}}"), "");
        assert_eq!(
            error("{{ check README.md|Large and }}"),
            "{{check README.md|Large and}}: README.md no longer says this: \
             change the page to match it, then the check"
        );
    }

    #[test]
    fn refuses_what_it_cannot_fill() {
        for (template, reason) in [
            ("{{opening README.md|title}}", "not tagline, lede, or text"),
            ("{{fence README.md|no}}", "no fenced block starts with"),
            ("{{table README.md|No}}", "no section \"## No\""),
            ("{{table README.md|Empty}}", "no table under \"## Empty\""),
            ("{{check docs/no.md|x}}", "does not read docs/no.md"),
            ("{{table README.md}}", "no such directive"),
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
