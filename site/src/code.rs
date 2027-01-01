//! Code, as the site shows it. A block stands in a panel, under the name of
//! the file it goes into and with a button that copies it. Marked is only
//! what a reader wants to tell apart at a glance: comments (`c`), text in
//! quotes (`s`), the names of tables (`<b>`), what to fill in (`<var>`), and
//! in a terminal the prompt (`p`) and what a command printed (`o`).

use crate::markdown::escape;

/// A block of code. After its language, `info` can name the file it goes
/// into: `toml ~/.wye/wye.toml`.
pub fn block(info: &str, text: &str) -> String {
    let (language, file) = info.split_once(' ').unwrap_or((info, ""));
    let mut head = String::new();
    if !file.is_empty() {
        head = format!("<p>{}</p>", escape(file));
    }
    // Nobody pastes what a command printed.
    if !language.is_empty() || text.lines().any(|line| line.starts_with(PROMPT)) {
        head.push_str("<button type=\"button\" class=\"copy\">Copy</button>");
    }
    // One that scrolls has to be reached by the keyboard too.
    let kind = if wraps(language) {
        "class=\"run\""
    } else {
        "tabindex=\"0\""
    };
    let code = lines(language, text);
    format!("<div class=\"code\">{head}<pre {kind}>{code}</pre></div>\n")
}

const PROMPT: &str = "$ ";

/// Whether lines of code in the language `info` begins with wrap: commands,
/// queries, and what a terminal shows. A file is laid out by its author and
/// scrolls, also when it is a script (`sh`).
pub fn wraps(info: &str) -> bool {
    matches!(info.split(' ').next(), Some("bash" | "console" | "promql"))
}

/// The text of a block of code, as HTML.
pub fn lines(info: &str, text: &str) -> String {
    let language = info.split(' ').next().unwrap_or_default();
    let line = |line: &str| match language {
        "bash" => command(line),
        "" | "console" => match line.strip_prefix(PROMPT) {
            Some(rest) => format!("<span class=\"p\">{PROMPT}</span>{}", command(rest)),
            None => format!("<span class=\"o\">{}</span>", escape(line)),
        },
        _ => setting(line),
    };
    let lines = text.split_inclusive('\n').map(|text| {
        let (text, end) = text.strip_suffix('\n').map_or((text, ""), |t| (t, "\n"));
        let code = line(text);
        if wraps(language) {
            // An element of its own, so that one that wraps can hang under
            // itself.
            format!("<span>{code}{end}</span>")
        } else {
            code + end
        }
    });
    lines.collect()
}

/// A command. An address may break after a slash, and its last part stays
/// whole.
fn command(line: &str) -> String {
    let (line, comment) = split_comment(line);
    let words: Vec<String> = line
        .split(' ')
        .map(|word| match word.rsplit_once('/') {
            Some((folder, file)) if word.contains("://") => {
                let folder = escape(folder).replace('/', "/<wbr>");
                let folder = folder.replacen("/<wbr>/<wbr>", "//", 1);
                format!("{folder}/<wbr><i>{}</i>", escape(file))
            }
            _ => whole(word),
        })
        .collect();
    to_fill_in(&words.join(" ")) + &marked("c", comment)
}

/// A line of a config file.
fn setting(line: &str) -> String {
    let (line, comment) = split_comment(line);
    if line.starts_with('[') {
        return format!("<b>{}</b>{}", escape(line), marked("c", comment));
    }
    let mut out = String::new();
    let mut rest = line;
    while let Some((before, after)) = rest.split_once('"') {
        let Some((text, after)) = after.split_once('"') else {
            break;
        };
        out.push_str(&escape(before));
        let text = format!("\"{text}\"");
        // In JSON, a name is in quotes too.
        if after.starts_with(':') {
            out.push_str(&escape(&text));
        } else {
            out.push_str(&marked("s", &text));
        }
        rest = after;
    }
    out + &escape(rest) + &marked("c", comment)
}

/// A line and the comment at its end, with the spaces before it. A `#` within
/// quotes begins none.
fn split_comment(line: &str) -> (&str, &str) {
    let mut quoted = false;
    let start = line.char_indices().find(|&(at, c)| {
        quoted ^= c == '"';
        let before = line.get(..at).unwrap_or_default();
        c == '#' && !quoted && (before.trim().is_empty() || before.ends_with(' '))
    });
    let Some((at, _)) = start else {
        return (line, "");
    };
    line.split_at(line.get(..at).unwrap_or_default().trim_end().len())
}

fn marked(class: &str, text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let text = to_fill_in(&escape(text));
    format!("<span class=\"{class}\">{text}</span>")
}

/// Marks what the reader has to put in, such as `<key>`, in escaped code.
fn to_fill_in(code: &str) -> String {
    let mut out = String::new();
    let mut rest = code;
    while let Some((before, after)) = rest.split_once("&lt;") {
        out.push_str(before);
        match after.split_once("&gt;") {
            Some((name, after)) if is_a_name(name) => {
                out.push_str(&format!("<var>&lt;{name}&gt;</var>"));
                rest = after;
            }
            _ => {
                out.push_str("&lt;");
                rest = after;
            }
        }
    }
    out + rest
}

fn is_a_name(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text
            .chars()
            .all(|c| c.is_ascii_alphabetic() || " -".contains(c))
}

/// Code within a sentence. A long one may break, also after an underscore or
/// between the names of an address, but not in the numbers of one or before an
/// ellipsis. A short one never does.
pub fn inline(code: &str) -> String {
    const LONG: usize = 18;
    if code.chars().count() <= LONG {
        return format!("<code>{}</code>", escape(code));
    }
    let words = code.split(' ').map(|word| {
        let word = whole(word);
        if !word.contains("://") {
            return word;
        }
        let mut address = String::new();
        for name in word.split_inclusive('.') {
            if address.ends_with('.') && !name.starts_with(|c: char| c.is_ascii_digit()) {
                address.push_str("<wbr>");
            }
            address.push_str(name);
        }
        address
    });
    let words: Vec<String> = words.collect();
    let words = words
        .join(" ")
        .replace('_', "_<wbr>")
        .replace(" …", "\u{a0}…");
    format!("<code class=\"long\">{words}</code>")
}

/// A word of code. An option such as `--usage-log` and a name such as
/// `claude-sonnet-5-5` stay whole, where a line would break after a hyphen,
/// and a list of names breaks after a comma. A longer word breaks where it can.
fn whole(word: &str) -> String {
    const LONG: usize = 24;
    let names = word.split_inclusive(',').map(|name| {
        let short = name.contains('-') && name.chars().count() <= LONG;
        if short || name.starts_with('-') {
            format!("<i>{}</i>", escape(name))
        } else {
            escape(name)
        }
    });
    names.collect::<Vec<_>>().join("<wbr>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_names_its_file_and_can_be_copied() {
        assert_eq!(
            block("toml wye.toml", "a = 1\n"),
            "<div class=\"code\"><p>wye.toml</p><button type=\"button\" class=\"copy\">Copy</button>\
             <pre tabindex=\"0\">a = 1\n</pre></div>\n"
        );
        assert_eq!(
            block("bash", "ls\n"),
            "<div class=\"code\"><button type=\"button\" class=\"copy\">Copy</button>\
             <pre class=\"run\"><span>ls\n</span></pre></div>\n"
        );
        // Output has nothing to copy, unless the command stands above it.
        assert!(!block("", "3 requests\n").contains("<button"));
        assert!(block("", "$ wye report\n3 requests\n").contains("<button"));
    }

    #[test]
    fn a_terminal_shows_what_was_typed() {
        assert_eq!(
            lines("console", "$ wye explain -c a.toml\nconfig: <a>"),
            "<span><span class=\"p\">$ </span>wye explain <i>-c</i> a.toml\n</span>\
             <span><span class=\"o\">config: &lt;a&gt;</span></span>"
        );
        assert_eq!(
            lines("", "$ wye report\n3 requests\n"),
            "<span class=\"p\">$ </span>wye report\n<span class=\"o\">3 requests</span>\n"
        );
    }

    #[test]
    fn a_command_marks_its_comment_and_what_to_fill_in() {
        for (command, html) in [
            (
                "ulimit -n 8192  # macOS allows 256",
                "ulimit <i>-n</i> 8192<span class=\"c\">  # macOS allows 256</span>",
            ),
            ("# first", "<span class=\"c\"># first</span>"),
            ("jq \"a # b\" c#d", "jq &quot;a # b&quot; c#d"),
            (
                "export WYE_TOKEN=<their token>",
                "export WYE_TOKEN=<var>&lt;their token&gt;</var>",
            ),
            ("sort < a > b 2>&1", "sort &lt; a &gt; b 2&gt;&amp;1"),
            (
                "--models 'claude-sonnet-*,claude-haiku-*' a,b",
                "<i>--models</i> <i>'claude-sonnet-*,</i><wbr><i>claude-haiku-*'</i> a,<wbr>b",
            ),
            (
                "curl https://github.com/a/b.sh | sh",
                "curl https://github.com/<wbr>a/<wbr><i>b.sh</i> | sh",
            ),
        ] {
            assert_eq!(lines("bash", command), format!("<span>{html}</span>"));
        }
    }

    #[test]
    fn an_address_breaks_between_its_names_and_not_in_a_number() {
        for (address, html) in [
            (
                "https://wye.example.com/v1",
                "https://wye.<wbr>example.<wbr>com/v1",
            ),
            ("http://127.0.0.1:8080/v1", "http://127.0.0.1:8080/v1"),
        ] {
            assert_eq!(
                inline(address),
                format!("<code class=\"long\">{html}</code>")
            );
        }
    }

    #[test]
    fn a_config_marks_its_tables_values_and_comments() {
        for (language, line, html) in [
            ("toml", "[[upstreams]]", "<b>[[upstreams]]</b>"),
            (
                "toml",
                "id = \"a#b\"  # why",
                "id = <span class=\"s\">&quot;a#b&quot;</span><span class=\"c\">  # why</span>",
            ),
            ("toml", "standby = true", "standby = true"),
            ("yaml", "- run: \"one", "- run: &quot;one"),
            (
                "json",
                "  \"TOKEN\": \"<their token>\",",
                "  &quot;TOKEN&quot;: <span class=\"s\">&quot;<var>&lt;their token&gt;</var>\
                 &quot;</span>,",
            ),
            (
                "yaml",
                "  - run: a  # b",
                "  - run: a<span class=\"c\">  # b</span>",
            ),
            ("sh", "# asks", "<span class=\"c\"># asks</span>"),
        ] {
            assert_eq!(lines(language, line), html, "{line}");
        }
    }
}
