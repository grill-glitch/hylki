//! HTML back to Markdown source.

use super::dom::{parse, Elem, Node};

/// HTML to Markdown source. Used when the composer switches format, and to
/// write the plain-text alternative of a message composed as HTML — Markdown
/// being, by design, the form of plain text that still reads as itself.
pub(crate) fn from_html(html: &str) -> String {
    let nodes = parse(html);
    let md = blocks(&nodes);
    md.trim_matches('\n').to_string()
}

/// The plain-text alternative for an HTML body.
pub(crate) fn html_to_text(html: &str) -> String {
    from_html(html)
}

/// Is this element a block, as far as the Markdown writer is concerned?
pub(super) fn is_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "li"
            | "blockquote"
            | "pre"
            | "hr"
            | "table"
            | "dl"
            | "dt"
            | "dd"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "main"
            | "aside"
            | "figure"
            | "figcaption"
            | "body"
            | "html"
            | "form"
            | "nav"
            | "tr"
            | "thead"
            | "tbody"
            | "tfoot"
    )
}

/// Render nodes in block context: each block on its own, paragraphs made out
/// of the inline runs between them.
fn blocks(nodes: &[Node]) -> String {
    let refs: Vec<&Node> = nodes.iter().collect();
    blocks_ref(&refs)
}

fn blocks_ref(nodes: &[&Node]) -> String {
    blocks_join(nodes, "\n\n")
}

/// Like [`blocks_ref`] for a tight list item: the inline run and the blocks
/// after it (a nested list, a quote) are separated by one newline rather than
/// a blank line, so the list reads back tight instead of loose.
fn tight_ref(nodes: &[&Node]) -> String {
    blocks_join(nodes, "\n")
}

fn blocks_join(nodes: &[&Node], sep: &str) -> String {
    let mut out = String::new();
    let mut pending: Vec<&Node> = Vec::new();

    fn flush(pending: &mut Vec<&Node>, out: &mut String, sep: &str) {
        if pending.is_empty() {
            return;
        }
        let text = inlines(pending.iter().copied());
        pending.clear();
        let text = text.trim_matches(|c: char| c == ' ' || c == '\n');
        if !text.is_empty() {
            push_block(out, text, sep);
        }
    }

    for node in nodes {
        match node {
            Node::Elem(e) if is_block(&e.name) || e.name == "table" => {
                flush(&mut pending, &mut out, sep);
                let rendered = block(e);
                if !rendered.trim().is_empty() {
                    push_block(&mut out, &rendered, sep);
                }
            }
            other => pending.push(other),
        }
    }
    flush(&mut pending, &mut out, sep);
    out
}

/// Append one block, separated from the last by `sep`.
fn push_block(out: &mut String, text: &str, sep: &str) {
    if !out.is_empty() {
        out.push_str(sep);
    }
    out.push_str(text.trim_end_matches('\n'));
}

/// Whether a blockquote is WebKit's Indent rather than a quote: it styles
/// its own as `margin: 0 0 0 40px; border: none; padding: 0px;`.
fn is_indent(e: &Elem) -> bool {
    e.attr("style").is_some_and(|s| {
        s.replace(' ', "")
            .to_ascii_lowercase()
            .contains("border:none")
    })
}

/// One block element as Markdown.
fn block(e: &Elem) -> String {
    match e.name.as_str() {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = e.name[1..].parse::<usize>().unwrap_or(1);
            let text = inlines(e.children.iter()).trim().to_string();
            let id = e
                .attr("id")
                .filter(|s| !s.is_empty())
                .map(|s| format!(" {{#{s}}}"))
                .unwrap_or_default();
            format!("{} {text}{id}", "#".repeat(level))
        }
        "hr" => "---".to_string(),
        "pre" => {
            // The fence keeps the code exactly; a `language-x` class on the
            // inner <code> is the info string it came from.
            let lang = find_code_language(&e.children).unwrap_or_default();
            let text = raw_text(&e.children);
            let text = text.trim_matches('\n');
            let fence = if text.contains("```") { "````" } else { "```" };
            format!("{fence}{lang}\n{text}\n{fence}")
        }
        // The composer's Indent is a blockquote too, with no border (#358):
        // an indent, which plain text and Markdown leave as the paragraphs.
        "blockquote" if is_indent(e) => blocks(&e.children),
        "blockquote" => alert_quote(e),
        "div" if class_has(e, "footnote-definition") => footnote_definition(e),
        "ul" | "ol" => list(e),
        "li" => blocks(&e.children),
        "dl" => definition_list(e),
        "dt" => inlines(e.children.iter()).trim().to_string(),
        "dd" => format!(": {}", inlines(e.children.iter()).trim()),
        "table" => table(e),
        _ => blocks(&e.children),
    }
}

/// Whether an element carries `class` among its classes.
fn class_has(e: &Elem, class: &str) -> bool {
    e.attr("class")
        .is_some_and(|c| c.split_whitespace().any(|t| t == class))
}

/// A blockquote, with the marker line `[!NOTE]` back in front when
/// pulldown-cmark's GFM alerts gave it a `markdown-alert-*` class.
fn alert_quote(e: &Elem) -> String {
    let body = blocks(&e.children);
    let body = match alert_kind(e) {
        Some(kind) => format!("[!{kind}]\n{body}"),
        None => body,
    };
    prefix_lines(&body, "> ")
}

fn alert_kind(e: &Elem) -> Option<&'static str> {
    [
        ("note", "NOTE"),
        ("tip", "TIP"),
        ("important", "IMPORTANT"),
        ("warning", "WARNING"),
        ("caution", "CAUTION"),
    ]
    .into_iter()
    .find(|(name, _)| class_has(e, &format!("markdown-alert-{name}")))
    .map(|(_, kind)| kind)
}

/// A footnote definition goes back as `[^label]: text`, continuation lines
/// indented under the marker.
fn footnote_definition(e: &Elem) -> String {
    let label = e.attr("id").unwrap_or("1");
    let body_nodes: Vec<&Node> = e
        .children
        .iter()
        .filter(|n| !matches!(n, Node::Elem(x) if class_has(x, "footnote-definition-label")))
        .collect();
    let body = blocks_ref(&body_nodes);
    let mut lines = body.lines();
    let first = lines.next().unwrap_or("");
    let mut out = format!("[^{label}]: {first}");
    for line in lines {
        out.push('\n');
        if !line.is_empty() {
            out.push_str("    ");
        }
        out.push_str(line);
    }
    out
}

/// `-` or `1.` items, with continuation lines indented under their marker.
fn list(e: &Elem) -> String {
    let ordered = e.name == "ol";
    let mut n: usize = e.attr("start").and_then(|s| s.parse().ok()).unwrap_or(1);
    let mut out = String::new();
    for child in &e.children {
        let Node::Elem(li) = child else { continue };
        if li.name != "li" {
            continue;
        }
        let marker = if ordered {
            let m = format!("{n}. ");
            n += 1;
            m
        } else {
            "- ".to_string()
        };
        // A task list keeps its box: the checkbox is an <input> the writer
        // put there, and `- [x]` is how it goes back to Markdown.
        let (box_mark, body) = task_marker(li);
        let tight = !li
            .children
            .iter()
            .any(|n| matches!(n, Node::Elem(x) if x.name == "p"));
        let text = if tight {
            tight_ref(&body)
        } else {
            blocks_ref(&body)
        };
        let indent = " ".repeat(marker.chars().count());
        let mut lines = text.lines();
        let first = lines.next().unwrap_or("");
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("{marker}{box_mark}{first}"));
        for line in lines {
            out.push('\n');
            if line.is_empty() {
                continue;
            }
            out.push_str(&indent);
            out.push_str(line);
        }
    }
    out
}

/// `("[x] " | "[ ] " | "", the item's remaining children)`.
fn task_marker(li: &Elem) -> (String, Vec<&Node>) {
    let mut rest: Vec<&Node> = Vec::new();
    let mut mark = String::new();
    for child in &li.children {
        match child {
            Node::Elem(e) if e.name == "input" && e.attr("type") == Some("checkbox") => {
                mark = if e.attrs.iter().any(|(k, _)| k == "checked") {
                    "[x] ".into()
                } else {
                    "[ ] ".into()
                };
            }
            other => rest.push(other),
        }
    }
    (mark, rest)
}

fn definition_list(e: &Elem) -> String {
    let mut out = String::new();
    for child in &e.children {
        let Node::Elem(row) = child else { continue };
        match row.name.as_str() {
            "dt" => {
                if !out.is_empty() {
                    out.push_str("\n\n");
                }
                out.push_str(inlines(row.children.iter()).trim());
            }
            "dd" => {
                out.push_str("\n: ");
                out.push_str(inlines(row.children.iter()).trim());
            }
            _ => {}
        }
    }
    out
}

/// A GFM pipe table. Alignment comes from the cells' own `text-align`, which
/// is what [`to_html`] wrote there in the first place.
fn table(e: &Elem) -> String {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row_aligns: Vec<Vec<&'static str>> = Vec::new();
    let mut row_is_data: Vec<bool> = Vec::new();
    let mut header = 0usize;
    collect_rows(
        &e.children,
        &mut rows,
        &mut row_aligns,
        &mut row_is_data,
        &mut header,
    );
    if rows.is_empty() {
        return String::new();
    }
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    // The inline CSS gives every header cell `text-align: left`, so a left
    // alignment read off one says nothing about what the source asked for.
    // The body cells carry the alignment only when it was written out, so
    // they decide; the header is the fallback for a table with no body rows.
    let mut aligns: Vec<&'static str> = row_aligns
        .iter()
        .zip(&row_is_data)
        .find(|(_, is_data)| **is_data)
        .map(|(a, _)| a.clone())
        .or_else(|| row_aligns.first().cloned())
        .unwrap_or_default();
    aligns.resize(cols, "");
    let mut out = String::new();
    for (i, row) in rows.iter().enumerate() {
        let mut cells: Vec<String> = row.clone();
        cells.resize(cols, String::new());
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
        if i == 0 {
            let rule: Vec<String> = aligns
                .iter()
                .map(|a| match *a {
                    "center" => ":---:".to_string(),
                    "right" => "---:".to_string(),
                    "left" => ":---".to_string(),
                    _ => "---".to_string(),
                })
                .collect();
            out.push_str(&format!("| {} |\n", rule.join(" | ")));
        }
    }
    // A table with no header row still needs one: an empty first row keeps
    // it a table instead of collapsing into prose.
    if header == 0 {
        let empty: Vec<String> = (0..cols).map(|_| String::new()).collect();
        out = format!(
            "| {} |\n| {} |\n{}",
            empty.join(" | "),
            vec!["---"; cols].join(" | "),
            out
        );
    }
    out.trim_end().to_string()
}

fn collect_rows(
    nodes: &[Node],
    rows: &mut Vec<Vec<String>>,
    row_aligns: &mut Vec<Vec<&'static str>>,
    row_is_data: &mut Vec<bool>,
    header: &mut usize,
) {
    for node in nodes {
        let Node::Elem(e) = node else { continue };
        match e.name.as_str() {
            "thead" | "tbody" | "tfoot" => {
                if e.name == "thead" {
                    *header = 1;
                }
                collect_rows(&e.children, rows, row_aligns, row_is_data, header)
            }
            "tr" => {
                let mut row = Vec::new();
                let mut aligns = Vec::new();
                let mut is_data = false;
                for cell in &e.children {
                    let Node::Elem(c) = cell else { continue };
                    if c.name != "td" && c.name != "th" {
                        continue;
                    }
                    if c.name == "td" {
                        is_data = true;
                    }
                    aligns.push(alignment(c));
                    // A newline inside a cell would end the table row.
                    row.push(
                        inlines(c.children.iter())
                            .trim()
                            .replace('\n', " ")
                            .replace('|', "\\|"),
                    );
                }
                rows.push(row);
                row_aligns.push(aligns);
                row_is_data.push(is_data);
            }
            _ => collect_rows(&e.children, rows, row_aligns, row_is_data, header),
        }
    }
}

fn alignment(cell: &Elem) -> &'static str {
    let style = cell.attr("style").unwrap_or("").to_ascii_lowercase();
    let align = cell.attr("align").unwrap_or("").to_ascii_lowercase();
    for want in ["center", "right", "left"] {
        if style.contains(&format!("text-align: {want}"))
            || style.contains(&format!("text-align:{want}"))
            || align == want
        {
            return match want {
                "center" => "center",
                "right" => "right",
                _ => "left",
            };
        }
    }
    ""
}

/// The `language-x` class of a fenced block's inner `<code>`.
fn find_code_language(nodes: &[Node]) -> Option<String> {
    for node in nodes {
        if let Node::Elem(e) = node {
            if e.name == "code" {
                if let Some(class) = e.attr("class") {
                    if let Some(lang) = class
                        .split_whitespace()
                        .find_map(|c| c.strip_prefix("language-"))
                    {
                        return Some(lang.to_string());
                    }
                }
            }
            if let Some(found) = find_code_language(&e.children) {
                return Some(found);
            }
        }
    }
    None
}

/// The text of a subtree with nothing escaped and no whitespace collapsing —
/// what a `<pre>` holds.
fn raw_text(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Text(t) => out.push_str(t),
            Node::Elem(e) if e.name == "br" => out.push('\n'),
            Node::Elem(e) => out.push_str(&raw_text(&e.children)),
        }
    }
    out
}

/// The length of the longest run of backticks in `text`, the fence a code
/// span needs so none of its content closes it.
fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0usize;
    let mut run = 0usize;
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    longest
}

fn prefix_lines(text: &str, prefix: &str) -> String {
    text.lines()
        .map(|l| {
            if l.is_empty() {
                prefix.trim_end().to_string()
            } else {
                format!("{prefix}{l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Render an inline run. Whitespace is collapsed across the run, not per text
/// node: a node that starts after an inline element keeps the single space
/// that separates them, and a node that ends before one keeps its trailing
/// space for [`wrap`] to put outside the marker.
fn inlines<'a>(nodes: impl Iterator<Item = &'a Node>) -> String {
    let mut out = String::new();
    let mut space = false;
    for node in nodes {
        match node {
            Node::Text(t) => {
                for c in t.chars() {
                    if c.is_whitespace() && c != '\u{a0}' {
                        space = true;
                        continue;
                    }
                    push_space(&mut out, &mut space);
                    push_escaped(&mut out, c);
                }
            }
            Node::Elem(e) => {
                push_space(&mut out, &mut space);
                out.push_str(&inline(e));
            }
        }
    }
    push_space(&mut out, &mut space);
    out
}

/// Write the one space pending whitespace stands for, if anything precedes it.
fn push_space(out: &mut String, space: &mut bool) {
    if *space && !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
    *space = false;
}

/// Backslash the character if it would otherwise be read as markup. `_` is
/// left alone deliberately: it is far more often part of a name than an
/// emphasis mark, and CommonMark ignores it inside a word anyway.
fn push_escaped(out: &mut String, c: char) {
    if matches!(c, '\\' | '*' | '`' | '[' | ']' | '<') {
        out.push('\\');
    }
    out.push(c);
}

fn inline(e: &Elem) -> String {
    let inner = || inlines(e.children.iter());
    match e.name.as_str() {
        "br" => "  \n".to_string(),
        "strong" | "b" => wrap(&inner(), "**"),
        "em" | "i" => wrap(&inner(), "*"),
        "del" | "s" | "strike" => wrap(&inner(), "~~"),
        "mark" => wrap(&inner(), "=="),
        "sup" if class_has(e, "footnote-reference") => {
            let label = raw_text(&e.children).trim().to_string();
            let label = if label.is_empty() {
                e.children
                    .iter()
                    .find_map(|n| match n {
                        Node::Elem(a) if a.name == "a" => a
                            .attr("href")
                            .map(|h| h.trim_start_matches('#').to_string()),
                        _ => None,
                    })
                    .unwrap_or_default()
            } else {
                label
            };
            format!("[^{label}]")
        }
        "sup" => wrap(&inner(), "^"),
        "sub" => wrap(&inner(), "~"),
        "code" => {
            let text = raw_text(&e.children).replace(['\r', '\n'], " ");
            let fence = "`".repeat(longest_backtick_run(&text) + 1);
            // One space inside the fence on both sides keeps a backtick or a
            // space at either end of the content from being read as part of
            // the fence or stripped as padding.
            let pad = if text.starts_with('`')
                || text.ends_with('`')
                || (text.starts_with(' ') && text.ends_with(' ') && !text.chars().all(|c| c == ' '))
            {
                " "
            } else {
                ""
            };
            format!("{fence}{pad}{text}{pad}{fence}")
        }
        "kbd" => format!("<kbd>{}</kbd>", raw_text(&e.children)),
        "img" => {
            let alt = e.attr("alt").unwrap_or("");
            let src = e.attr("src").unwrap_or("");
            format!("![{alt}]({src})")
        }
        "a" => {
            let href = e.attr("href").unwrap_or("").to_string();
            let text = inner();
            let bare = text.trim();
            // A link with nothing to click (an empty anchor, or the outer
            // half of the <a><a> Outlook writes) is not worth writing.
            if href.is_empty() || bare.is_empty() {
                text
            } else if bare == href
                || href == format!("mailto:{bare}")
                || crate::mail::at_link::whole_link(bare).is_some_and(|h| h == href)
            {
                // An autolink reads better as itself than as a link whose
                // text and target are the same string twice.
                bare.replace('\\', "")
            } else {
                format!("[{}]({})", text.trim(), href)
            }
        }
        // Structure with no Markdown of its own: keep the text.
        _ => inner(),
    }
}

/// Wrap `text` in a marker, keeping the spaces it starts or ends with
/// outside — `** bold **` is not emphasis at all.
fn wrap(text: &str, marker: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return text.to_string();
    }
    let lead = if text.starts_with(' ') { " " } else { "" };
    let trail = if text.ends_with(' ') { " " } else { "" };
    format!("{lead}{marker}{trimmed}{marker}{trail}")
}
