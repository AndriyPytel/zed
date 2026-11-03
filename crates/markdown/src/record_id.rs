use std::ops::Range;

use gpui::SharedString;
use pulldown_cmark::LinkType;

use crate::parser::{MarkdownEvent, MarkdownTag, MarkdownTagEnd};

pub const SALESFORCE_ID_SCHEME: &str = "sfid:";

const CHECKSUM_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ012345";

fn checksum_suffix(id15: &[u8]) -> [u8; 3] {
    let mut suffix = [0u8; 3];
    for (index, chunk) in id15.chunks(5).enumerate() {
        let bits = chunk
            .iter()
            .enumerate()
            .filter(|(_, byte)| byte.is_ascii_uppercase())
            .fold(0usize, |bits, (position, _)| bits | (1 << position));
        suffix[index] = CHECKSUM_ALPHABET[bits];
    }
    suffix
}

/// Same rules as `salesforce_ui::record_id`, copied because `markdown` must not depend on the
/// Salesforce UI crate: 15 or 18 characters, digits in positions 5..8, at least three digits, and
/// a valid case checksum on 18-character Ids.
fn is_record_id(token: &[u8]) -> bool {
    let well_formed = (token.len() == 15 || token.len() == 18)
        && token[5..8].iter().all(u8::is_ascii_digit)
        && token.iter().any(u8::is_ascii_alphabetic)
        && token.iter().filter(|byte| byte.is_ascii_digit()).count() >= 3;
    well_formed && (token.len() == 15 || checksum_suffix(&token[..15]) == token[15..])
}

pub(crate) fn find_ids(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut start = None;
    for index in 0..=bytes.len() {
        let alphanumeric = bytes.get(index).is_some_and(u8::is_ascii_alphanumeric);
        match (start, alphanumeric) {
            (None, true) => start = Some(index),
            (Some(from), false) => {
                start = None;
                let joined =
                    (from > 0 && bytes[from - 1] == b'_') || bytes.get(index) == Some(&b'_');
                if !joined && is_record_id(&bytes[from..index]) {
                    found.push(from..index);
                }
            }
            _ => {}
        }
    }
    found
}

/// Wraps Salesforce Ids found in plain text events into `sfid:<id>` links. Text inside links and
/// code blocks is left alone.
pub(crate) fn link_record_ids(
    source: &str,
    events: Vec<(Range<usize>, MarkdownEvent)>,
) -> Vec<(Range<usize>, MarkdownEvent)> {
    let mut linked = Vec::with_capacity(events.len());
    let mut link_depth = 0usize;
    let mut code_block_depth = 0usize;
    for (range, event) in events {
        match &event {
            MarkdownEvent::Start(MarkdownTag::Link { .. }) => link_depth += 1,
            MarkdownEvent::End(MarkdownTagEnd::Link) => link_depth = link_depth.saturating_sub(1),
            MarkdownEvent::Start(MarkdownTag::CodeBlock { .. }) => code_block_depth += 1,
            MarkdownEvent::End(MarkdownTagEnd::CodeBlock) => {
                code_block_depth = code_block_depth.saturating_sub(1)
            }
            MarkdownEvent::Text if link_depth == 0 && code_block_depth == 0 => {
                let ids = find_ids(&source[range.clone()]);
                if !ids.is_empty() {
                    let mut cursor = range.start;
                    for id in ids {
                        let id = range.start + id.start..range.start + id.end;
                        if id.start > cursor {
                            linked.push((cursor..id.start, MarkdownEvent::Text));
                        }
                        linked.push((
                            id.clone(),
                            MarkdownEvent::Start(MarkdownTag::Link {
                                link_type: LinkType::Autolink,
                                dest_url: SharedString::from(format!(
                                    "{SALESFORCE_ID_SCHEME}{}",
                                    &source[id.clone()]
                                )),
                                title: SharedString::default(),
                                id: SharedString::default(),
                            }),
                        ));
                        linked.push((id.clone(), MarkdownEvent::Text));
                        linked.push((id.clone(), MarkdownEvent::End(MarkdownTagEnd::Link)));
                        cursor = id.end;
                    }
                    if cursor < range.end {
                        linked.push((cursor..range.end, MarkdownEvent::Text));
                    }
                    continue;
                }
            }
            _ => {}
        }
        linked.push((range, event));
    }
    linked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_markdown_with_options;

    fn link_targets(markdown: &str) -> Vec<String> {
        let parsed = parse_markdown_with_options(markdown, false, false, false);
        link_record_ids(markdown, parsed.events)
            .into_iter()
            .filter_map(|(_, event)| match event {
                MarkdownEvent::Start(MarkdownTag::Link { dest_url, .. }) => {
                    Some(dest_url.to_string())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn plain_text_ids_become_links() {
        assert_eq!(
            link_targets("see 001WU00002IWSxzYAH and 005WU00001AoBLN now"),
            ["sfid:001WU00002IWSxzYAH", "sfid:005WU00001AoBLN"]
        );
    }

    #[test]
    fn bad_checksum_code_and_existing_links_are_untouched() {
        assert!(link_targets("001WU00002IWSxzYAX").is_empty());
        assert!(link_targets("`001WU00002IWSxzYAH`").is_empty());
        assert!(link_targets("```\n001WU00002IWSxzYAH\n```").is_empty());
        assert_eq!(
            link_targets("[x](https://a.b) 001WU00002IWSxzYAH"),
            ["https://a.b", "sfid:001WU00002IWSxzYAH"]
        );
    }
}
