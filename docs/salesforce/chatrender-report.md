# Chat rendering report

Done:
- acp_thread: agent output markdown has parse_html + link_salesforce_ids
- markdown: color/background/font-weight in HTML blocks (p/div/span/h) and inline tags (span,div,b,i,u,del,mark...); script/style/iframe/button/object/embed/form/input tags stripped; parse_css_color (hex, rgb(a), basic names), unit tests
- https images: already handled by agent_ui resolve_agent_image for `![]()`; inline `<img>` now routed through the same resolver (width/height honoured, max_w_full); local/data unsupported by resolver
- Ids: record_id.rs in markdown (copy of salesforce_ui rules; markdown must not depend on salesforce_ui) -> `sfid:<id>` autolinks, not inside links/code. agent_ui/salesforce_record_link.rs + 4 lines in thread_view::open_link: `sf org open --target-org <.sf/config.json> --path /<id> --url-only --json` -> cx.open_url; only with sfdx-project.json; URL never shown/logged
- Tests: markdown (194 pass incl. new), no real sf call made
- cargo build -p zed passes

Assumptions: details/summary render as plain paragraphs (always expanded); `<br>` inside HTML blocks not handled (markdown-level br is). Ids in HTML blocks and user messages not linked.
