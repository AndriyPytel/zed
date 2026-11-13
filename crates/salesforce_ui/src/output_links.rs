use crate::transfer::OutputLink;
use editor::{Editor, EditorEvent, HighlightKey, SelectionEffects};
use gpui::{App, Entity, HighlightStyle, WeakEntity, Window, px};
use language::Point;
use multi_buffer::{MultiBufferOffset, ToPoint};
use std::rc::Rc;
use ui::prelude::*;
use util::ResultExt;
use workspace::{OpenOptions, Workspace};

fn link_for_line<'a>(links: &'a [OutputLink], line: &str) -> Option<&'a OutputLink> {
    links.iter().find(|link| link.line_text == line.trim_end())
}

fn link_line_ranges(text: &str, links: &[OutputLink]) -> Vec<std::ops::Range<usize>> {
    let mut start = 0;
    let mut ranges = Vec::new();
    for line in text.split('\n') {
        if link_for_line(links, line).is_some() {
            ranges.push(start..start + line.trim_end().len());
        }
        start += line.len() + 1;
    }
    ranges
}

pub fn install(
    editor: &Entity<Editor>,
    workspace: WeakEntity<Workspace>,
    links: Vec<OutputLink>,
    window: &mut Window,
    cx: &mut App,
) {
    if links.is_empty() {
        return;
    }
    editor.update(cx, |editor, cx| {
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        let ranges = link_line_ranges(&snapshot.text(), &links)
            .into_iter()
            .map(|range| {
                snapshot.anchor_after(MultiBufferOffset(range.start))
                    ..snapshot.anchor_before(MultiBufferOffset(range.end))
            })
            .collect::<Vec<_>>();
        editor.highlight_text(
            HighlightKey::ConsoleAnsiHighlight(0),
            ranges,
            HighlightStyle {
                color: Some(cx.theme().colors().text_accent),
                underline: Some(gpui::UnderlineStyle { thickness: px(1.), ..Default::default() }),
                ..Default::default()
            },
            cx,
        );
    });
    let links = Rc::new(links);
    window
        .subscribe(editor, cx, move |editor, event: &EditorEvent, window, cx| {
            if !matches!(event, EditorEvent::SelectionsChanged { local: true }) || !window.modifiers().secondary(cx) {
                return;
            }
            let line = editor.update(cx, |editor, cx| {
                let snapshot = editor.buffer().read(cx).snapshot(cx);
                let head: Point = editor.selections.newest_anchor().head().to_point(&snapshot);
                let start = Point::new(head.row, 0);
                let end = Point::new(head.row, snapshot.line_len(multi_buffer::MultiBufferRow(head.row)));
                snapshot.text_for_range(start..end).collect::<String>()
            });
            let Some(link) = link_for_line(&links, &line).cloned() else {
                return;
            };
            let workspace = workspace.clone();
            window.defer(cx, move |window, cx| {
                workspace
                    .update(cx, |workspace, cx| {
                        let task = workspace.open_abs_path(link.path.clone(), OpenOptions::default(), window, cx);
                        cx.spawn_in(window, async move |_, cx| {
                            let item = task.await?;
                            cx.update(|window, cx| {
                                if let Some(target) = item.downcast::<Editor>() {
                                    target.update(cx, |editor, cx| {
                                        let point = Point::new(link.row.saturating_sub(1), link.column.saturating_sub(1));
                                        editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                                            selections.select_ranges([point..point]);
                                        });
                                    });
                                }
                            })
                        })
                        .detach_and_log_err(cx);
                    })
                    .log_err();
            });
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn link(text: &str) -> OutputLink {
        OutputLink { line_text: text.to_string(), path: PathBuf::from("/p/A.cls"), row: 3, column: 9 }
    }

    #[test]
    fn only_failure_lines_are_links() {
        let links = [link("ApexClass A  3:9  bad")];
        assert!(link_for_line(&links, "ApexClass A  3:9  bad").is_some());
        assert!(link_for_line(&links, "Created   ApexClass A  x").is_none());
    }

    #[test]
    fn link_ranges_cover_the_whole_line() {
        let text = "Failures:\nApexClass A  3:9  bad\nnext";
        assert_eq!(link_line_ranges(text, &[link("ApexClass A  3:9  bad")]), vec![10..31]);
    }
}
