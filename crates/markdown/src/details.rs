//! Recognises the HTML blocks that make up a `<details>` element.
//!
//! pulldown-cmark ends an HTML block at a blank line, so agent output like
//! `<details><summary>Logs</summary>`, a blank line, markdown and `</details>` arrives as two
//! HTML blocks with real markdown between them. The parser turns the pair into a
//! `MarkdownTag::Details` event pair instead of letting the HTML tree drop the tags.

#[derive(Debug, PartialEq)]
pub(crate) enum DetailsBlock {
    Open { open: bool, summary: String },
    Summary(String),
    Close,
}

/// `is_last_block` is true when the block runs to the end of the source, which means a reply
/// that is still streaming may have cut the `<summary>` short.
pub(crate) fn classify(block: &str, is_last_block: bool) -> Option<DetailsBlock> {
    let block = block.trim();
    if let Some(rest) = strip_tag_name(block, "</details") {
        return (rest.trim() == ">").then_some(DetailsBlock::Close);
    }
    if let Some(rest) = strip_tag_name(block, "<details") {
        let (attributes, rest) = split_tag(rest)?;
        let open = has_boolean_attribute(attributes, "open");
        let summary = if rest.trim().is_empty() {
            String::new()
        } else {
            parse_summary(rest, is_last_block)?
        };
        return Some(DetailsBlock::Open { open, summary });
    }
    if block
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("<summary"))
    {
        return parse_summary(block, is_last_block).map(DetailsBlock::Summary);
    }
    None
}

fn strip_tag_name<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let prefix = text.get(..tag.len())?;
    if !prefix.eq_ignore_ascii_case(tag) {
        return None;
    }
    let rest = &text[tag.len()..];
    rest.starts_with(|character: char| character.is_whitespace() || character == '>')
        .then_some(rest)
}

/// Splits `rest` of an opening tag, past the tag name, into its attributes and what follows
/// the closing `>`.
fn split_tag(rest: &str) -> Option<(&str, &str)> {
    let mut quote = None;
    for (ix, character) in rest.char_indices() {
        match (quote, character) {
            (None, '>') => return Some((&rest[..ix], &rest[ix + 1..])),
            (None, '"' | '\'') => quote = Some(character),
            (Some(open_quote), _) if character == open_quote => quote = None,
            _ => {}
        }
    }
    None
}

fn has_boolean_attribute(attributes: &str, name: &str) -> bool {
    attributes.split_whitespace().any(|attribute| {
        attribute
            .split('=')
            .next()
            .is_some_and(|key| key.eq_ignore_ascii_case(name))
    })
}

fn parse_summary(text: &str, is_last_block: bool) -> Option<String> {
    let rest = strip_tag_name(text.trim_start(), "<summary")?;
    let (_, rest) = split_tag(rest)?;
    let Some(close_ix) = find_ignore_ascii_case(rest, "</summary>") else {
        return is_last_block.then(|| plain_text(rest));
    };
    let after = &rest[close_ix + "</summary>".len()..];
    after
        .trim()
        .is_empty()
        .then(|| plain_text(&rest[..close_ix]))
}

fn find_ignore_ascii_case(haystack: &str, needle: &str) -> Option<usize> {
    haystack.char_indices().map(|(ix, _)| ix).find(|&ix| {
        haystack
            .get(ix..ix + needle.len())
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(needle))
    })
}

/// Drops inline tags and collapses whitespace, because the summary is shown as one plain line.
fn plain_text(html: &str) -> String {
    let mut text = String::new();
    let mut inside_tag = false;
    for character in html.chars() {
        match character {
            '<' => inside_tag = true,
            '>' if inside_tag => inside_tag = false,
            _ if !inside_tag => text.push(character),
            _ => {}
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
