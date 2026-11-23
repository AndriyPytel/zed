use std::collections::HashSet;

use anyhow::Result;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};

use super::{
    AccentStackEntry, NodeTracker, accent_class_name, add_class, add_to_event,
    is_foreign_object_fallback_group, parse_translate,
};

/// Ordinals (in document order) of node groups whose shapes carry an inline
/// `fill`/`stroke`, i.e. nodes the author styled with `classDef`/`style`/`:::`.
pub(super) fn user_styled_nodes(events: &[Event<'_>]) -> HashSet<usize> {
    let mut styled = HashSet::new();
    let mut ordinal = 0;
    let mut stack: Vec<Option<usize>> = Vec::new();
    for event in events {
        match event {
            Event::Start(e) if e.name().as_ref() == b"g" => {
                let node = is_node_group(e).then(|| {
                    ordinal += 1;
                    ordinal - 1
                });
                stack.push(node);
            }
            Event::End(e) if e.name().as_ref() == b"g" => {
                stack.pop();
            }
            Event::Start(e) | Event::Empty(e)
                if matches!(
                    e.name().as_ref(),
                    b"rect" | b"path" | b"circle" | b"polygon" | b"ellipse"
                ) && has_inline_paint(e) =>
            {
                if let Some(Some(node)) = stack.iter().rev().find(|node| node.is_some()) {
                    styled.insert(*node);
                }
            }
            _ => {}
        }
    }
    styled
}

fn is_node_group(e: &BytesStart<'_>) -> bool {
    if is_foreign_object_fallback_group(e).unwrap_or(false) {
        return false;
    }
    e.try_get_attribute("class")
        .ok()
        .flatten()
        .and_then(|class| class.normalized_value(XmlVersion::Implicit1_0).ok())
        .is_some_and(|class| {
            class
                .split_whitespace()
                .any(|token| token == "node" || token == "stateGroup")
        })
}

fn has_inline_paint(e: &BytesStart<'_>) -> bool {
    e.try_get_attribute("style")
        .ok()
        .flatten()
        .and_then(|style| style.normalized_value(XmlVersion::Implicit1_0).ok())
        .is_some_and(|style| style.contains("fill") || style.contains("stroke"))
}

pub(crate) struct ClassDiagramAccents {
    accent_count: usize,
    styled_nodes: HashSet<usize>,
    node_ordinal: usize,
    accent_g_stack: Vec<AccentStackEntry>,
    node_counter: usize,
    nodes: NodeTracker,
    current_text_accent: Option<usize>,
}

impl ClassDiagramAccents {
    pub(super) fn new(accent_count: usize, styled_nodes: HashSet<usize>) -> Self {
        Self {
            accent_count,
            styled_nodes,
            node_ordinal: 0,
            accent_g_stack: Vec::new(),
            node_counter: 0,
            nodes: NodeTracker::default(),
            current_text_accent: None,
        }
    }

    pub(super) fn process_event<'a>(&mut self, event: Event<'a>) -> Result<Event<'a>> {
        if self.accent_count == 0 {
            return Ok(event);
        }

        match &event {
            Event::Start(e) if e.name().as_ref() == b"g" => {
                if is_foreign_object_fallback_group(e)? {
                    self.accent_g_stack.push(AccentStackEntry::none());
                    return Ok(event);
                }

                let is_node = is_node_group(e);
                let is_user_styled = is_node && {
                    self.node_ordinal += 1;
                    self.styled_nodes.contains(&(self.node_ordinal - 1))
                };

                if is_node && !is_user_styled {
                    let accent_idx = self.node_counter % self.accent_count;
                    self.node_counter += 1;

                    let tracks_node = if let Some((cx, cy)) = parse_translate(e) {
                        self.nodes.start_node(cx, cy, 30.0, accent_idx);
                        true
                    } else {
                        false
                    };

                    self.accent_g_stack
                        .push(AccentStackEntry::accent(accent_idx, tracks_node));
                    let new_elem = add_class(e, &accent_class_name(accent_idx))?;
                    return Ok(Event::Start(new_elem));
                }

                self.accent_g_stack.push(AccentStackEntry::none());
                Ok(event)
            }

            Event::End(e) if e.name().as_ref() == b"g" => {
                if let Some(entry) = self.accent_g_stack.pop() {
                    if entry.tracks_node() {
                        self.nodes.maybe_finish_node();
                    }
                }
                Ok(event)
            }

            Event::Start(e) | Event::Empty(e)
                if matches!(
                    e.name().as_ref(),
                    b"rect" | b"path" | b"circle" | b"polygon" | b"ellipse"
                ) =>
            {
                if e.name().as_ref() == b"path" {
                    self.nodes.update_half_height(e);
                }

                Ok(event)
            }

            Event::Start(e) | Event::Empty(e)
                if e.name().as_ref() == b"text" || e.name().as_ref() == b"tspan" =>
            {
                let is_start = matches!(event, Event::Start(_));
                let is_text = e.name().as_ref() == b"text";

                let accent_idx = if is_text {
                    self.nodes
                        .lookup_accent(e)
                        .or_else(|| super::current_stack_accent(&self.accent_g_stack))
                } else {
                    self.current_text_accent
                };

                if let Some(idx) = accent_idx {
                    if is_text && is_start {
                        self.current_text_accent = Some(idx);
                    }
                    return add_to_event(&event, e, &accent_class_name(idx));
                }

                Ok(event)
            }

            Event::End(e) if e.name().as_ref() == b"text" => {
                self.current_text_accent = None;
                Ok(event)
            }

            _ => Ok(event),
        }
    }
}
