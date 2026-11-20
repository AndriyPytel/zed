use std::collections::HashMap;

use gpui::TextStyleRefinement;

use crate::html::html_parser::{html_style_from_html_styles, parse_style_declarations};

pub(crate) struct InlineTag {
    pub name: String,
    pub closing: bool,
    pub attrs: HashMap<String, String>,
}

const STYLING_TAGS: [&str; 12] = [
    "span", "div", "b", "strong", "i", "em", "u", "ins", "del", "s", "small", "mark",
];
const STRIPPED_TAGS: [&str; 8] = [
    "script", "style", "iframe", "button", "object", "embed", "form", "input",
];

impl InlineTag {
    pub fn is_styling(&self) -> bool {
        STYLING_TAGS.contains(&self.name.as_str())
    }

    pub fn is_web_view(&self) -> bool {
        matches!(self.name.as_str(), "iframe" | "video")
    }

    pub fn is_stripped(&self) -> bool {
        STRIPPED_TAGS.contains(&self.name.as_str())
    }

    pub fn text_style(&self) -> TextStyleRefinement {
        let mut style = self
            .attrs
            .get("style")
            .and_then(|style| html_style_from_html_styles(parse_style_declarations(style)))
            .unwrap_or_default();
        match self.name.as_str() {
            "b" | "strong" => style.weight = gpui::FontWeight::BOLD,
            "i" => style.italic = true,
            "em" => style.oblique = true,
            "u" | "ins" => style.underline = true,
            "del" | "s" => style.strikethrough = true,
            "mark" if style.background.is_none() => style.background = Some(0xFFEB3B80),
            _ => {}
        }
        let mut refinement = TextStyleRefinement::default();
        crate::html::html_rendering::apply_html_highlight_style(&mut refinement, &style);
        refinement
    }
}

pub(crate) fn parse_inline_tag(html: &str) -> Option<InlineTag> {
    let inner = html.trim().strip_prefix('<')?.strip_suffix('>')?;
    let inner = inner.strip_suffix('/').unwrap_or(inner);
    let (closing, inner) = match inner.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, inner),
    };
    let name_end = inner
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(inner.len());
    let name = inner[..name_end].to_ascii_lowercase();
    if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    Some(InlineTag {
        name,
        closing,
        attrs: parse_attributes(&inner[name_end..]),
    })
}

fn parse_attributes(mut rest: &str) -> HashMap<String, String> {
    let mut attrs = HashMap::new();
    loop {
        rest = rest.trim_start();
        let Some(equals) = rest.find('=') else {
            break;
        };
        let key = rest[..equals].trim().to_ascii_lowercase();
        rest = rest[equals + 1..].trim_start();
        let value = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let body = &rest[1..];
                let end = body.find(quote).unwrap_or(body.len());
                rest = body.get(end + 1..).unwrap_or("");
                &body[..end]
            }
            _ => {
                let end = rest
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(rest.len());
                let value = &rest[..end];
                rest = &rest[end..];
                value
            }
        };
        attrs.insert(key, value.to_string());
    }
    attrs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn span_style_becomes_text_style() {
        let tag = parse_inline_tag(
            "<span style=\"color: #ff0000; background-color: yellow; font-weight: bold\">",
        )
        .unwrap();
        assert!(tag.is_styling() && !tag.closing);
        let style = tag.text_style();
        assert_eq!(style.color, Some(gpui::rgba(0xFF0000FF).into()));
        assert_eq!(style.background_color, Some(gpui::rgba(0xFFFF00FF).into()));
        assert_eq!(style.font_weight, Some(gpui::FontWeight::BOLD));
    }

    #[test]
    fn closing_stripped_and_unknown_tags() {
        assert!(parse_inline_tag("</span>").unwrap().closing);
        assert!(parse_inline_tag("<script src='x'>").unwrap().is_stripped());
        assert!(
            parse_inline_tag("<String>").is_some_and(|tag| !tag.is_styling() && !tag.is_stripped())
        );
        assert!(parse_inline_tag("<!-- x -->").is_none());
    }

    #[test]
    fn img_attributes_are_read() {
        let tag = parse_inline_tag("<img src=\"https://a/b.png\" alt='pic' width=40 />").unwrap();
        assert_eq!(tag.attrs["src"], "https://a/b.png");
        assert_eq!(tag.attrs["alt"], "pic");
        assert_eq!(tag.attrs["width"], "40");
    }
}
