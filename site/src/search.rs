//! What the search looks through (`pages/search.js`): one line for each
//! section of the documentation, and for each setting, with its address, its
//! page, its name and its text, a tab between them. Code in a name stands
//! between backticks.

/// The lines of one page, from the HTML of its article.
pub fn lines(page: &str, address: &str, article: &str) -> String {
    let mut sections: Vec<(String, String, String)> = Vec::new();
    // Only headings and settings have an id.
    for (at, part) in article.split(" id=\"").enumerate() {
        let (id, name, rest) = match part.split_once("\">") {
            Some((id, rest)) if at > 0 => {
                let end = ["</h", "</dt>"].iter().filter_map(|end| rest.find(end));
                let (name, rest) = rest.split_at(end.min().unwrap_or(0));
                (format!("#{id}"), text(name, "`"), rest)
            }
            _ => (String::new(), String::new(), part),
        };
        sections.push((id, name, text(rest, "")));
    }
    let mut out = String::new();
    let mut texts = sections.iter().map(|(_, _, text)| text.as_str());
    for (id, name, _) in &sections {
        // Several settings can share one explanation, after the last of them.
        let rest = texts.clone();
        let own = rest.take(4).find(|text| !text.is_empty()).unwrap_or("");
        texts.next();
        out.push_str(&format!("{address}{id}\t{page}\t{name}\t{own}\n"));
    }
    out
}

/// Lines as a string in a script.
pub fn literal(lines: &str) -> String {
    let text = lines
        .trim_end()
        .replace('\\', r"\\")
        .replace('"', r#"\""#)
        .replace('\n', r"\n")
        .replace('\t', r"\t");
    format!("\"{text}\"")
}

/// The words of a piece of HTML, which may break off within a tag, with
/// `quote` around code.
fn text(html: &str, quote: &str) -> String {
    let mut out = String::new();
    // Buttons are no part of the text.
    for (at, piece) in html.split("<button").enumerate() {
        let piece = match piece.split_once("</button>") {
            Some((_, after)) if at > 0 => after,
            _ => piece,
        };
        for (at, piece) in piece.split('<').enumerate() {
            let (tag, words) = match piece.split_once('>') {
                Some(parts) if at > 0 => parts,
                _ if at > 0 => (piece, ""),
                _ => ("", piece),
            };
            // Blocks stand apart, and what is marked within a line does not.
            let within = ["a", "b", "i", "em", "strong", "span", "var", "wbr"];
            let name = tag.trim_start_matches('/').split(' ').next();
            if name == Some("code") {
                out.push_str(quote);
            } else if !name.is_some_and(|name| within.contains(&name)) {
                out.push(' ');
            }
            out.push_str(words);
        }
    }
    let out = out
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_for_each_section_and_setting() {
        assert_eq!(
            lines(
                "Configuration",
                "docs/config/",
                "<p>One <a href=\"x\">TOML</a> file:</p><div class=\"code\">\
                 <button type=\"button\">Copy</button><pre>a = 1\n</pre></div>\n\
                 <h2 id=\"server\"><a href=\"#server\"><code>[server]</code></a></h2>\n<p>How.</p>\
                 <dl><dt id=\"server-a\"><code class=\"long\">a = &quot;1&quot;</code></dt>\
                 <dt id=\"server-b\"><code>b</code></dt><dd><p>Tom &amp; <b>Je</b>rry.</p></dd></dl>"
            ),
            "docs/config/\tConfiguration\t\tOne TOML file: a = 1\n\
             docs/config/#server\tConfiguration\t`[server]`\tHow.\n\
             docs/config/#server-a\tConfiguration\t`a = \"1\"`\tTom & Jerry.\n\
             docs/config/#server-b\tConfiguration\t`b`\tTom & Jerry.\n"
        );
    }

    #[test]
    fn a_script_reads_the_lines_back() {
        assert_eq!(literal("a\t\"b\"\nc\t\\n\n"), r#""a\t\"b\"\nc\t\\n""#);
    }
}
