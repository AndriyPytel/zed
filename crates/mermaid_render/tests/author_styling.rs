use gpui::Hsla;
use mermaid_render::MermaidTheme;

fn rgb(r: u8, g: u8, b: u8) -> Hsla {
    gpui::Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: 1.0,
    }
    .into()
}

fn rgb_theme() -> MermaidTheme {
    MermaidTheme {
        dark_mode: true,
        font_family: "system-ui".to_string(),
        background: rgb(40, 44, 51),
        primary_color: rgb(47, 52, 62),
        primary_text_color: rgb(220, 224, 229),
        primary_border_color: rgb(70, 75, 87),
        secondary_color: rgb(46, 52, 62),
        tertiary_color: rgb(54, 60, 70),
        line_color: rgb(70, 75, 87),
        text_color: rgb(220, 224, 229),
        edge_label_background: rgb(40, 44, 51),
        cluster_background: rgb(47, 52, 62),
        cluster_border: rgb(54, 60, 70),
        note_background: rgb(47, 52, 62),
        note_border: rgb(54, 60, 70),
        actor_background: rgb(46, 52, 62),
        actor_border: rgb(70, 75, 87),
        activation_background: rgb(54, 60, 70),
        activation_border: rgb(70, 75, 87),
        git_branch_colors: [
            rgb(116, 173, 232),
            rgb(190, 80, 70),
            rgb(191, 149, 106),
            rgb(180, 119, 207),
            rgb(110, 180, 191),
            rgb(208, 114, 119),
            rgb(222, 193, 132),
            rgb(161, 193, 129),
        ],
        git_branch_label_colors: [
            rgb(116, 173, 232),
            rgb(190, 80, 70),
            rgb(191, 149, 106),
            rgb(180, 119, 207),
            rgb(110, 180, 191),
            rgb(208, 114, 119),
            rgb(222, 193, 132),
            rgb(161, 193, 129),
        ]
        .map(mermaid_render::text_color_for_background),
        er_attr_bg_odd: rgb(47, 52, 62),
        er_attr_bg_even: rgb(46, 52, 62),
        error_color: rgb(220, 38, 38),
        warning_color: rgb(217, 119, 6),
        accent_colors: vec![
            mermaid_render::AccentColor {
                foreground: rgb(116, 173, 232),
                background: rgb(116, 173, 232),
            },
            mermaid_render::AccentColor {
                foreground: rgb(190, 80, 70),
                background: rgb(190, 80, 70),
            },
            mermaid_render::AccentColor {
                foreground: rgb(191, 149, 106),
                background: rgb(191, 149, 106),
            },
            mermaid_render::AccentColor {
                foreground: rgb(180, 119, 207),
                background: rgb(180, 119, 207),
            },
            mermaid_render::AccentColor {
                foreground: rgb(110, 180, 191),
                background: rgb(110, 180, 191),
            },
            mermaid_render::AccentColor {
                foreground: rgb(208, 114, 119),
                background: rgb(208, 114, 119),
            },
            mermaid_render::AccentColor {
                foreground: rgb(222, 193, 132),
                background: rgb(222, 193, 132),
            },
            mermaid_render::AccentColor {
                foreground: rgb(161, 193, 129),
                background: rgb(161, 193, 129),
            },
        ],
    }
}

const STYLED: &str = "flowchart LR\n    A[Hot] --> B[Cool]\n    B --> C[Other]\n    classDef hot fill:#4a2a2d,stroke:#FA6675\n    class A hot\n    linkStyle 0 stroke:#F2C55C,stroke-width:3px";

fn node_group<'a>(svg: &'a str, id: &str) -> &'a str {
    let start = svg.find(&format!("flowchart-{id}-")).unwrap();
    let start = svg[..start].rfind("<g ").unwrap();
    &svg[start..start + svg[start..].find("</g>").unwrap()]
}

fn paths(svg: &str) -> Vec<(Option<usvg::Color>, Option<usvg::Color>, Option<f32>)> {
    fn color(paint: &usvg::Paint) -> Option<usvg::Color> {
        match paint {
            usvg::Paint::Color(c) => Some(*c),
            _ => None,
        }
    }
    fn walk(
        g: &usvg::Group,
        out: &mut Vec<(Option<usvg::Color>, Option<usvg::Color>, Option<f32>)>,
    ) {
        for node in g.children() {
            match node {
                usvg::Node::Group(g) => walk(g, out),
                usvg::Node::Path(p) => out.push((
                    p.fill().and_then(|f| color(f.paint())),
                    p.stroke().and_then(|s| color(s.paint())),
                    p.stroke().map(|s| s.width().get()),
                )),
                _ => {}
            }
        }
    }
    let tree = usvg::Tree::from_data(svg.as_bytes(), &usvg::Options::default()).unwrap();
    let mut out = Vec::new();
    walk(tree.root(), &mut out);
    out
}

#[test]
fn class_def_node_keeps_author_colors_and_others_keep_accents() {
    let svg = mermaid_render::render_to_svg(STYLED, &rgb_theme()).unwrap();
    assert!(!node_group(&svg, "A").contains("zed-accent"));
    assert!(node_group(&svg, "B").contains("zed-accent-0"));
    assert!(node_group(&svg, "C").contains("zed-accent-1"));
    let paths = paths(&svg);
    let hot = |p: &(Option<usvg::Color>, Option<usvg::Color>, Option<f32>)| {
        p.0 == Some(usvg::Color::new_rgb(0x4a, 0x2a, 0x2d))
            && p.1 == Some(usvg::Color::new_rgb(0xFA, 0x66, 0x75))
    };
    assert!(
        paths.iter().any(hot),
        "styled node fill/stroke must survive"
    );
}

#[test]
fn link_style_colours_line_and_arrowhead() {
    let svg = mermaid_render::render_to_svg(STYLED, &rgb_theme()).unwrap();
    let yellow = Some(usvg::Color::new_rgb(0xF2, 0xC5, 0x5C));
    let paths = paths(&svg);
    assert!(
        paths
            .iter()
            .any(|p| p.0.is_none() && p.1 == yellow && p.2 == Some(3.0))
    );
    assert!(
        paths
            .iter()
            .any(|p| p.0 == yellow && p.1 == yellow && p.2 == Some(1.0)),
        "arrowhead must be yellow"
    );
}

#[test]
fn unstyled_edges_are_one_and_a_half_px_in_line_color() {
    let svg = mermaid_render::render_to_svg("flowchart LR\n  A --> B", &rgb_theme()).unwrap();
    let line = Some(usvg::Color::new_rgb(70, 75, 87));
    assert!(
        paths(&svg)
            .iter()
            .any(|p| p.0.is_none() && p.1 == line && p.2 == Some(1.5)),
        "edge must be 1.5px in the theme line colour"
    );
    assert!(node_group(&svg, "A").contains("zed-accent-0"));
}

#[test]
fn frontmatter_and_init_directive_render() {
    for source in [
        "---\nconfig:\n  flowchart:\n    curve: linear\n---\nflowchart LR\n  A --> B",
        "%%{init: {\"flowchart\": {\"curve\": \"linear\"}}}%%\nflowchart LR\n  A --> B",
    ] {
        let svg = mermaid_render::render_to_svg(source, &rgb_theme()).unwrap();
        assert!(svg.contains("flowchart-A-"));
    }
}
