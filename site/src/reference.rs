//! The configuration page, made from `examples/wye.toml`, which is the
//! reference for every setting. In that file `# words` is a comment and
//! `#key = value`, without the space, a setting that is off.
//!
//! A comment above a table introduces it, and one above settings explains
//! them. On the page a setting comes first and what it does after it. A
//! comment with an empty line after it, as at the top of the file, is about
//! the file and stays there.

use crate::code;
use crate::markdown::{self, Link};

/// The reference as Markdown: a heading for each table, and its settings
/// with their explanations as definition lists.
pub fn to_markdown(toml: &str, link: &Link) -> String {
    let mut out = String::new();
    let mut words: Vec<&str> = Vec::new();
    let mut settings: Vec<&str> = Vec::new();
    let mut table = String::new();
    for line in toml.lines().chain([""]) {
        let comment = match line {
            "#" => Some(""),
            line => line.strip_prefix("# "),
        };
        let setting = line.strip_prefix('#').unwrap_or(line);
        // Words after a setting, a table, or an empty line are about the
        // next one.
        if !settings.is_empty()
            && (comment.is_some() || line.is_empty() || setting.starts_with('['))
        {
            out.push_str(&entry(&table, &settings, &words, link));
            settings.clear();
            words.clear();
        }
        if let Some(comment) = comment {
            words.push(comment);
        } else if let Some(name) = setting.strip_prefix('[') {
            table = markdown::heading_id(setting);
            let level = if name.contains('.') { "###" } else { "##" };
            let words = explain(&std::mem::take(&mut words), link);
            out.push_str(&format!("{level} `{setting}`\n\n{words}\n\n"));
        } else if line.is_empty() {
            words.clear();
        } else {
            settings.push(setting);
        }
    }
    out
}

/// A comment as HTML, whose links lead on from the config file.
fn explain(words: &[&str], link: &Link) -> String {
    let words = markdown::to_html(&words.join("\n"), |dest| link.url(dest));
    words.trim_end().to_owned()
}

/// Settings of a table and what they do, each with an address of its own.
/// HTML, since Markdown has no such list, and without an empty line, which
/// would end it.
fn entry(table: &str, settings: &[&str], words: &[&str], link: &Link) -> String {
    let term = |setting: &&str| {
        let name = setting.split(" = ").next().unwrap_or_default();
        let id = format!("{table}-{name}");
        let code = code::inline(setting);
        format!("<dt id=\"{id}\"><a href=\"#{id}\">{code}</a></dt>")
    };
    let terms: String = settings.iter().map(term).collect();
    format!("<dl>{terms}<dd>{}</dd></dl>\n\n", explain(words, link))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::tests::sources;

    #[test]
    fn explains_each_setting_after_it() {
        let sources = sources();
        let link = Link {
            sources: &sources,
            from: "docs/start.md",
            root: "../",
        };
        assert_eq!(
            to_markdown(
                "# About the file.\n\n\
                 # How it is served.\n[server]\n# Where it listens,\n# with `[auth]` anywhere.\n\
                 #\n# A port too.\nlisten = \"a\"\n# Off.\n#drain = \"0s\"\n#grace = \"<1s\"\n\n\
                 # Tokens.\n#[auth]\n#[[auth.identity_providers]]\n",
                &link
            ),
            "## `[server]`\n\n<p>How it is served.</p>\n\n\
             <dl><dt id=\"server-listen\"><a href=\"#server-listen\">\
             <code>listen = &quot;a&quot;</code></a></dt><dd><p>Where it listens,\n\
             with <code>[auth]</code> anywhere.</p>\n<p>A port too.</p></dd></dl>\n\n\
             <dl><dt id=\"server-drain\"><a href=\"#server-drain\">\
             <code>drain = &quot;0s&quot;</code></a></dt>\
             <dt id=\"server-grace\"><a href=\"#server-grace\">\
             <code>grace = &quot;&lt;1s&quot;</code></a></dt><dd><p>Off.</p></dd></dl>\n\n\
             ## `[auth]`\n\n<p>Tokens.</p>\n\n### `[[auth.identity_providers]]`\n\n\n\n"
        );
    }
}
