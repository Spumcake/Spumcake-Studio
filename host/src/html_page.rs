//! An HTML page read as Markdown, so a Markdown block holding one, such as
//! a brief's page, shows readable: raw HTML is Markdown too, and its source
//! stays as written. Headings, paragraphs, lists, tables, code, emphasis,
//! and links are kept; the head, scripts, and images are not.

/// `text` as Markdown when it is a whole HTML page, or none.
pub(crate) fn as_markdown(text: &str) -> Option<String> {
    let start = text.trim_start().get(..14)?.to_ascii_lowercase();
    if !start.starts_with("<!doctype html") && !start.starts_with("<html") {
        return None;
    }
    let mut out = Page::default();
    let mut rest = text;
    while !rest.is_empty() {
        let Some(open) = rest.find('<') else {
            out.text(rest);
            break;
        };
        out.text(&rest[..open]);
        rest = &rest[open..];
        // A comment, or a tag to its close.
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        let Some(close) = rest.find('>') else { break };
        let tag = &rest[1..close];
        rest = &rest[close + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        // What is never shown is skipped whole: the head, with a page's
        // styles and title, and its scripts.
        if !closing && matches!(name.as_str(), "head" | "script" | "title") {
            let end = format!("</{name}");
            rest = find_ignoring_case(rest, &end).map_or("", |at| rest[at..].find('>').map_or("", |close| &rest[at + close + 1..]));
            continue;
        }
        out.tag(&name, closing, tag);
    }
    Some(out.finish())
}

fn find_ignoring_case(text: &str, needle: &str) -> Option<usize> {
    text.to_ascii_lowercase().find(needle)
}

#[derive(Default)]
struct Page {
    out: String,
    /// Each open list, ordered with its next number.
    lists: Vec<Option<u32>>,
    pre: bool,
    /// The table row being read, and whether its table has had a row.
    row: Option<Vec<String>>,
    rows: usize,
    /// Each open link's address.
    links: Vec<String>,
}

impl Page {
    fn text(&mut self, text: &str) {
        let text = entities(text);
        if self.pre {
            self.out.push_str(&text);
            return;
        }
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if words.is_empty() {
            if text.chars().any(char::is_whitespace) && !self.out.ends_with([' ', '\n']) {
                self.push(" ");
            }
            return;
        }
        let lead = text.starts_with(char::is_whitespace) && !self.out.ends_with([' ', '\n']);
        let trail = text.ends_with(char::is_whitespace);
        if lead {
            self.push(" ");
        }
        self.push(&words);
        if trail {
            self.push(" ");
        }
    }

    /// Text into the cell being read, or the page.
    fn push(&mut self, text: &str) {
        match self.row.as_mut().and_then(|row| row.last_mut()) {
            Some(cell) => cell.push_str(&text.replace('|', "/")),
            None => self.out.push_str(text),
        }
    }

    fn block(&mut self) {
        let trimmed = self.out.trim_end_matches(' ').len();
        self.out.truncate(trimmed);
        if !self.out.is_empty() && !self.out.ends_with("\n\n") {
            self.out.push_str(if self.out.ends_with('\n') { "\n" } else { "\n\n" });
        }
    }

    fn tag(&mut self, name: &str, closing: bool, whole: &str) {
        match (name, closing) {
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", false) => {
                self.block();
                let level = name[1..].parse::<usize>().unwrap_or(1);
                self.out.push_str(&"#".repeat(level));
                self.out.push(' ');
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "div" | "section" | "article" | "figure" | "figcaption" | "blockquote" | "header" | "footer" | "main", _) => self.block(),
            ("br", _) => self.block(),
            ("hr", _) => {
                self.block();
                self.out.push_str("---\n\n");
            }
            ("ul" | "ol", false) => {
                if self.lists.is_empty() {
                    self.block();
                }
                self.lists.push((name == "ol").then_some(1));
            }
            ("ul" | "ol", true) => {
                self.lists.pop();
                if self.lists.is_empty() {
                    self.block();
                }
            }
            ("li", false) => {
                let trimmed = self.out.trim_end_matches(' ').len();
                self.out.truncate(trimmed);
                if !self.out.is_empty() && !self.out.ends_with('\n') {
                    self.out.push('\n');
                }
                let depth = self.lists.len().saturating_sub(1);
                self.out.push_str(&"  ".repeat(depth));
                match self.lists.last_mut() {
                    Some(Some(number)) => {
                        self.out.push_str(&format!("{number}. "));
                        *number += 1;
                    }
                    _ => self.out.push_str("- "),
                }
            }
            ("b" | "strong", _) => self.push("**"),
            ("i" | "em", _) => self.push("*"),
            ("code", _) if !self.pre => self.push("`"),
            ("pre", false) => {
                self.block();
                self.out.push_str("```\n");
                self.pre = true;
            }
            ("pre", true) => {
                self.pre = false;
                if !self.out.ends_with('\n') {
                    self.out.push('\n');
                }
                self.out.push_str("```\n\n");
            }
            ("a", false) => {
                self.links.push(attribute(whole, "href").unwrap_or_default());
                self.push("[");
            }
            ("a", true) => {
                let href = self.links.pop().unwrap_or_default();
                self.push(&format!("]({href})"));
            }
            ("table", false) => {
                self.block();
                self.rows = 0;
            }
            ("table", true) => self.block(),
            ("tr", false) => self.row = Some(Vec::new()),
            ("tr", true) => {
                if let Some(row) = self.row.take() {
                    let cells: Vec<String> = row.iter().map(|cell| cell.trim().to_string()).collect();
                    self.out.push_str(&format!("| {} |\n", cells.join(" | ")));
                    if self.rows == 0 {
                        self.out.push_str(&format!("|{}\n", " --- |".repeat(cells.len().max(1))));
                    }
                    self.rows += 1;
                }
            }
            ("td" | "th", false) => {
                if let Some(row) = self.row.as_mut() {
                    row.push(String::new());
                }
            }
            _ => {}
        }
    }

    fn finish(self) -> String {
        self.out.trim().to_string()
    }
}

/// An attribute's value, quoted with ' or ".
fn attribute(tag: &str, name: &str) -> Option<String> {
    let at = find_ignoring_case(tag, &format!("{name}="))? + name.len() + 1;
    let rest = &tag[at..];
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let value = &rest[1..];
    Some(entities(&value[..value.find(quote)?]))
}

/// The entities a page's text uses, as their characters.
fn entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let found = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some(' '),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            "hellip" => Some('…'),
            "rsquo" => Some('’'),
            "lsquo" => Some('‘'),
            "rdquo" => Some('”'),
            "ldquo" => Some('“'),
            "times" => Some('×'),
            _ => name
                .strip_prefix("#x")
                .or_else(|| name.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|digits| digits.parse().ok()))
                .and_then(char::from_u32),
        };
        match found {
            Some(character) => {
                out.push(character);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Catches a brief's page shown as its tags: headings, paragraphs,
    /// lists, a table, emphasis, links, and entities read as Markdown, with
    /// its head and style left out; a text that is no page is not read.
    #[test]
    fn a_page_reads_as_markdown() {
        let page = "<!doctype html><html><head><title>Last order: brief 001</title><style>h1{font-size:22px}</style></head><body>\n\
                    <h1>Last order</h1><p class='meta'>The brief &mdash; see <a href='../canon'>canon</a>.</p>\n\
                    <h2>The brief</h2><ul><li><b>Otis</b>, the cook<ul><li>tired</li></ul></li><li>the diner</li></ul>\n\
                    <ol><li>one</li><li>two</li></ol>\n\
                    <table><tr><th>Cue</th><th>At</th></tr><tr><td>bell</td><td>0:00</td></tr></table>\n\
                    <pre>line one\nline two</pre></body></html>";
        let read = as_markdown(page).unwrap();
        assert_eq!(
            read,
            "# Last order\n\nThe brief — see [canon](../canon).\n\n## The brief\n\n- **Otis**, the cook\n  - tired\n- the diner\n\n1. one\n2. two\n\n| Cue | At |\n| --- | --- |\n| bell | 0:00 |\n\n```\nline one\nline two\n```"
        );
        assert!(as_markdown("# A beat sheet").is_none());
        assert!(as_markdown("<p>Only a fragment.</p>").is_none());
    }
}
