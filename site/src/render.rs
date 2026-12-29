//! Page rendering: each `{{name ARG|ARG}}` in a page becomes text drawn from
//! the repository (`sources.rs` reads it). One that cannot be filled fails
//! the build, and the error names the directive as written.
//!
//! - `{{repo}}`: the repository's address.
//! - `{{files}}`: where its files are on GitHub, at the page's commit.
//! - `{{homepage}}`: the site's own address, `homepage` in site/Cargo.toml, so
//!   a move changes one line.
//! - `{{stylesheet}}`: site/pages/site.css minified, for a `<style>` element,
//!   so the page draws without waiting for a second file.
//! - `{{script FILE}}`: site/pages/FILE without its comments, for a `<script>`
//!   element, for the same reason.
//! - `{{opening FILE|PART}}`: how FILE opens: its bold `tagline`, or the
//!   paragraph after it, rendered (`lede`) or as plain `text`.
//! - `{{fence FILE|START|END}}`: the code of the first fenced block whose
//!   first line starts with START, up to the first line that starts with END.
//! - `{{table FILE|HEADING|FIRST}}`: the table under `## HEADING` whose first
//!   column is headed FIRST.
//! - `{{check FILE|PHRASE}}`: nothing on the page, but the build fails unless
//!   FILE says PHRASE. The page's own sentences restate what the documents
//!   say; a check beside one has it read again when its source changes.

use crate::markdown;
use crate::sources::Sources;

impl Sources {
    fn expand(&self, directive: &str) -> Result<String, String> {
        let (name, args) = directive.split_once(' ').unwrap_or((directive, ""));
        let args: Vec<&str> = match args.trim() {
            "" => Vec::new(),
            args => args.split('|').map(str::trim).collect(),
        };
        match (name, args.as_slice()) {
            ("repo", []) => Ok(markdown::escape(&self.repo_url)),
            ("files", []) => Ok(markdown::escape(&self.files_url())),
            ("homepage", []) => Ok(markdown::escape(&self.homepage)),
            ("stylesheet", []) => Ok(self.stylesheet.clone()),
            ("script", [file]) => match self.scripts.get(*file) {
                // Either would end the script, or hide its end, in HTML.
                Some(script) if ["</script", "<!--"].iter().any(|end| script.contains(end)) => {
                    Err("the script holds </script or <!--".to_owned())
                }
                Some(script) => Ok(script.clone()),
                None => Err("site/pages has no such script".to_owned()),
            },
            ("opening", [file, part]) => {
                let (tagline, lede) = markdown::opening(self.document(file)?)
                    .ok_or_else(|| format!("{file}: no bold tagline with a paragraph after it"))?;
                match *part {
                    "tagline" => Ok(markdown::escape(tagline)),
                    "lede" => Ok(markdown::to_html(lede, &self.files_url(), file)),
                    "text" => Ok(markdown::escape(&markdown::plain(lede))),
                    _ => Err("the part is not tagline, lede, or text".to_owned()),
                }
            }
            ("fence", [file, start, end]) => {
                let code = markdown::fence(self.document(file)?, start)
                    .ok_or_else(|| format!("{file}: no fenced block starts with {start:?}"))?;
                let (kept, _) = code
                    .split_once(&format!("\n{end}"))
                    .ok_or_else(|| format!("{file}: no line of that block starts with {end:?}"))?;
                Ok(markdown::escape(kept.trim_end()))
            }
            ("table", [file, heading, first]) => {
                let section = markdown::section(self.document(file)?, heading)
                    .ok_or_else(|| format!("{file}: no section \"## {heading}\""))?;
                markdown::table(section, first, |name| {
                    markdown::to_html(name, &self.files_url(), file)
                })
                .ok_or_else(|| {
                    format!("{file}: no table under \"## {heading}\" has a first column {first:?}")
                })
            }
            ("check", [file, phrase]) => {
                if self.document(file)?.contains(phrase) {
                    return Ok(String::new());
                }
                Err(format!(
                    "{file} no longer says this: change the page to match it, then the check"
                ))
            }
            _ => Err("no such directive with these arguments".to_owned()),
        }
    }
}

/// Expands every `{{directive}}` in a page.
pub fn render(template: &str, sources: &Sources) -> Result<String, String> {
    let mut out = String::with_capacity(template.len() * 2);
    let mut rest = template;
    while let Some((before, open)) = rest.split_once("{{") {
        out.push_str(before);
        let (directive, after) = open.split_once("}}").ok_or("a {{ without its }}")?;
        let directive = directive.trim();
        let text = sources
            .expand(directive)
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

    fn sources() -> Sources {
        Sources {
            commit: "81e7951".into(),
            repo_url: "https://github.com/askrid/wye".into(),
            homepage: "https://askrid.github.io/wye/".into(),
            stylesheet: "nav > a { color: #ededed }".into(),
            scripts: [("a.js", "if (1 < 2) go();"), ("b.js", "say(`</script>`)")]
                .map(|(name, script)| (name.to_owned(), script.to_owned()))
                .into(),
            documents: [(
                "README.md",
                "# Wye\n\n**LLM gateway without bloat.**\n\n\
                 Small and [fast](#performance): one\n`binary`.\n\n\
                 ```toml\n[server]\nurl = \"a\"\n\n[pricing]\nx = 1\n```\n\n\
                 ## Performance\n\n\
                 | Gateway | Plain | TLS & h2 |\n|---|---|---|\n| [Other](docs/b.md) 1.7 | 2.8× | |\n"
                    .to_owned(),
            )]
            .into_iter()
            .collect(),
        }
    }

    fn page(template: &str) -> String {
        render(template, &sources()).unwrap()
    }

    fn error(template: &str) -> String {
        render(template, &sources()).unwrap_err()
    }

    #[test]
    fn expands_values() {
        assert_eq!(page("at {{ repo }}"), "at https://github.com/askrid/wye");
        // The stylesheet and scripts go in as written: escaping would break
        // `>` and `<`.
        assert_eq!(
            page("<style>{{stylesheet}}</style><script>{{script a.js}}</script>"),
            "<style>nav > a { color: #ededed }</style><script>if (1 < 2) go();</script>"
        );
        assert_eq!(
            page("{{files}}/a.md"),
            "https://github.com/askrid/wye/blob/81e7951/a.md"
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
    fn prints_a_block_of_code_up_to_a_line() {
        assert_eq!(
            page("{{fence README.md|[server]|[pricing]}}"),
            "[server]\nurl = &quot;a&quot;"
        );
    }

    #[test]
    fn prints_a_table() {
        assert_eq!(
            page("{{table README.md|Performance|Gateway}}"),
            "<table><thead><tr><th scope=\"col\">Gateway</th><th scope=\"col\">Plain</th>\
             <th scope=\"col\">TLS &amp; h2</th></tr></thead><tbody><tr><th scope=\"row\">\
             <a href=\"https://github.com/askrid/wye/blob/81e7951/docs/b.md\">Other</a> 1.7</th>\
             <td>2.8×</td><td></td></tr></tbody></table>"
        );
    }

    #[test]
    fn a_check_prints_nothing_and_fails_when_the_phrase_is_gone() {
        assert_eq!(page("a\n{{check README.md|Small and}}\nb"), "a\nb");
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
            ("{{fence README.md|no|[no]}}", "no fenced block starts with"),
            ("{{fence README.md|[server]|[no]}}", "no line of that block"),
            ("{{table README.md|No|Gateway}}", "no section \"## No\""),
            ("{{table README.md|Performance|No}}", "has a first column"),
            ("{{check docs/no.md|x}}", "not a site source"),
            ("{{table README.md|Performance}}", "no such directive"),
            ("{{script b.js}}", "holds </script or <!--"),
            ("{{script c.js}}", "no such script"),
            ("{{nonsense}}", "no such directive"),
            ("{{repo", "a {{ without its }}"),
        ] {
            let error = error(template);
            assert!(error.contains(reason), "{template}: {error}");
        }
    }
}
