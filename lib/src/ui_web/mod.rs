//! Accessible static DOM renderer for Fugue UI panels.
//!
//! The rendered document contains fixed markup and a small read-only client
//! stub; it never evaluates generated JavaScript or carries secret values.
//! The server bridge (10.3+) can attach command transport without changing
//! the descriptor model.

use crate::ui::{Column, Panel, Row, Widget};

fn escape(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#39;"),
            other => output.push(other),
        }
    }
    output
}

pub fn render_html(panel: &Panel) -> String {
    let mut html = String::new();
    html.push_str("<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\n");
    html.push_str("<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n");
    html.push_str("<title>Fugue UI: ");
    html.push_str(&escape(&panel.title));
    html.push_str("</title><style>");
    html.push_str(
        "body{font-family:system-ui,sans-serif;background:#111820;color:#e8eef5;margin:2rem}\
         .row{display:flex;gap:1.5rem;flex-wrap:wrap}.column{display:flex;flex-direction:column;gap:.75rem}\
         .widget{display:flex;flex-direction:column;gap:.25rem}button,input{font:inherit;padding:.35rem}\
         button{cursor:pointer;background:#52c7b8;color:#111820;border:0;border-radius:.25rem}\
         [role=status]{font-weight:600}",
    );
    html.push_str("</style></head><body data-fugue-panel=\"");
    html.push_str(&escape(&panel.id));
    html.push_str("\"><main><h1>");
    html.push_str(&escape(&panel.title));
    html.push_str("</h1>");
    for row in &panel.rows {
        render_row(&mut html, row);
    }
    html.push_str("</main></body></html>\n");
    html
}

pub fn render_live_html(panel: &Panel, token: &str) -> String {
    let static_html = render_html(panel).replacen(
        "</main>",
        "<p id=\"fugue-command-status\" role=\"status\" aria-live=\"polite\"></p></main>",
        1,
    );
    let token = serde_json::to_string(token).unwrap_or_else(|_| "\"\"".to_owned());
    let script = format!(
        r#"<script>
const token = {token};
async function refresh() {{
  const response = await fetch('/api/snapshot?token=' + encodeURIComponent(token));
  if (!response.ok) return;
  const snapshot = await response.json();
  for (const [binding, value] of Object.entries(snapshot.values || {{}})) {{
    for (const element of document.querySelectorAll('[data-fugue-binding="' + CSS.escape(binding) + '"]')) {{
      if ('value' in element) element.value = value;
      else element.textContent = String(value);
    }}
  }}
}}
function payloadFor(element) {{
  if (element.type === 'range') return Number(element.value);
  if (element.type === 'checkbox') return element.checked;
  if (element.tagName === 'INPUT' && element.type === 'text') return String(element.value);
  return null;
}}
async function sendCommand(element) {{
  const response = await fetch('/api/command?token=' + encodeURIComponent(token), {{
    method: 'POST', headers: {{'content-type':'application/json'}},
    body: JSON.stringify({{
      widget_id: element.closest('[data-fugue-widget]').dataset.fugueWidget,
      command_id: crypto.randomUUID(),
      capability: element.dataset.fugueCapability,
      payload: payloadFor(element)
    }})
  }});
  const result = await response.json().catch(() => ({{status: response.ok ? 'sent' : 'error', message: ''}}));
  const status = document.getElementById('fugue-command-status');
  if (status) {{
    status.textContent = result.status === 'accepted'
      ? 'command accepted'
      : 'command ' + result.status + ': ' + (result.message || '');
  }}
}}
document.addEventListener('input', async (event) => {{
  const element = event.target;
  if (!element.matches('[data-fugue-command]')) return;
  await sendCommand(element);
}});
document.addEventListener('click', async (event) => {{
  const element = event.target;
  if (!element.matches('[data-fugue-command]')) return;
  await sendCommand(element);
}});
setInterval(refresh, 250);
refresh();
</script>"#
    );
    static_html.replacen("</body>", &format!("{script}</body>"), 1)
}

fn render_row(html: &mut String, row: &Row) {
    html.push_str("<section class=\"row\" data-fugue-row=\"");
    html.push_str(&escape(&row.id));
    html.push_str("\">");
    for column in &row.columns {
        render_column(html, column);
    }
    html.push_str("</section>");
}

fn render_column(html: &mut String, column: &Column) {
    html.push_str("<section class=\"column\" data-fugue-column=\"");
    html.push_str(&escape(&column.id));
    html.push_str("\">");
    for widget in &column.widgets {
        render_widget(html, widget);
    }
    html.push_str("</section>");
}

fn render_widget(html: &mut String, widget: &Widget) {
    html.push_str("<div class=\"widget\" data-fugue-widget=\"");
    html.push_str(&escape(&widget.id));
    html.push_str("\" data-fugue-kind=\"");
    html.push_str(&escape(&widget.kind));
    html.push_str("\">");
    match widget.kind.as_str() {
        "text" => {
            html.push_str("<p>");
            html.push_str(&escape(&widget.text));
            html.push_str("</p>");
        }
        "button" => {
            html.push_str("<button type=\"button\" data-fugue-command=\"");
            html.push_str(&escape(&widget.command));
            html.push_str("\" data-fugue-capability=\"");
            html.push_str(&escape(&widget.capability));
            html.push_str("\">");
            html.push_str(&escape(&widget.label));
            html.push_str("</button>");
        }
        "input" => {
            html.push_str("<label for=\"");
            html.push_str(&escape(&widget.id));
            html.push_str("\">");
            html.push_str(&escape(&widget.label));
            html.push_str("</label><input id=\"");
            html.push_str(&escape(&widget.id));
            html.push_str("\" type=\"text\" value=\"");
            html.push_str(&escape(&widget.text));
            html.push_str("\" data-fugue-binding=\"");
            html.push_str(&escape(&widget.value));
            html.push_str("\" data-fugue-command=\"");
            html.push_str(&escape(&widget.command));
            html.push_str("\" data-fugue-capability=\"");
            html.push_str(&escape(&widget.capability));
            html.push_str("\">");
        }
        "slider" => {
            html.push_str("<label for=\"");
            html.push_str(&escape(&widget.id));
            html.push_str("\">");
            html.push_str(&escape(&widget.label));
            html.push_str("</label><input id=\"");
            html.push_str(&escape(&widget.id));
            html.push_str("\" type=\"range\" min=\"");
            html.push_str(&widget.min.to_string());
            html.push_str("\" max=\"");
            html.push_str(&widget.max.to_string());
            html.push_str("\" step=\"0.01\" data-fugue-binding=\"");
            html.push_str(&escape(&widget.value));
            html.push_str("\" data-fugue-command=\"");
            html.push_str(&escape(&widget.command));
            html.push_str("\" data-fugue-capability=\"");
            html.push_str(&escape(&widget.capability));
            html.push_str("\">");
        }
        "toggle" => {
            html.push_str("<label><input type=\"checkbox\" data-fugue-binding=\"");
            html.push_str(&escape(&widget.value));
            html.push_str("\" data-fugue-command=\"");
            html.push_str(&escape(&widget.command));
            html.push_str("\" data-fugue-capability=\"");
            html.push_str(&escape(&widget.capability));
            html.push_str("\"> ");
            html.push_str(&escape(&widget.label));
            html.push_str("</label>");
        }
        "indicator" => {
            html.push_str("<span role=\"status\" data-fugue-binding=\"");
            html.push_str(&escape(&widget.value));
            html.push_str("\">");
            html.push_str(&escape(&widget.label));
            html.push_str("</span>");
        }
        other => {
            html.push_str("<span>Unsupported widget: ");
            html.push_str(&escape(other));
            html.push_str("</span>");
        }
    }
    html.push_str("</div>");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{Column, Panel, Row, Widget};

    #[test]
    fn renders_accessible_controls_and_command_metadata() {
        let panel = Panel {
            id: "foh".to_owned(),
            title: "FOH <Controls>".to_owned(),
            rows: vec![Row {
                id: "main".to_owned(),
                columns: vec![Column {
                    id: "col".to_owned(),
                    widgets: vec![
                        Widget {
                            id: "go".to_owned(),
                            kind: "button".to_owned(),
                            label: "GO".to_owned(),
                            text: String::new(),
                            min: 0.0,
                            max: 0.0,
                            value: String::new(),
                            command: "go".to_owned(),
                            capability: "cue.go".to_owned(),
                        },
                        Widget {
                            id: "level".to_owned(),
                            kind: "slider".to_owned(),
                            label: "Level".to_owned(),
                            text: String::new(),
                            min: 0.0,
                            max: 1.0,
                            value: "level.out".to_owned(),
                            command: "level".to_owned(),
                            capability: "lighting.control".to_owned(),
                        },
                    ],
                }],
            }],
        };
        let html = render_html(&panel);
        assert!(html.contains("data-fugue-panel=\"foh\""), "{html}");
        assert!(html.contains("data-fugue-widget=\"go\""), "{html}");
        assert!(html.contains("data-fugue-command=\"go\""), "{html}");
        assert!(html.contains("data-fugue-capability=\"cue.go\""), "{html}");
        assert!(html.contains("type=\"range\""), "{html}");
        assert!(html.contains("FOH &lt;Controls&gt;"), "{html}");
    }
}
