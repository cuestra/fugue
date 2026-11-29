//! Read-only scene visualization.
//!
//! The first viewport is deliberately renderer-free: it emits deterministic
//! SVG/HTML from a scene snapshot. A GPU/glTF backend can replace the drawing
//! layer without giving the viewer any write path into the executor.

use std::fmt::Write;

use fugue_scene::SceneSnapshot;

const WIDTH: f64 = 720.0;
const HEIGHT: f64 = 480.0;
const MARGIN: f64 = 48.0;

pub fn render_svg(snapshot: &SceneSnapshot) -> String {
    let bounds = Bounds::from(snapshot);
    let mut svg = String::new();
    let _ = writeln!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}" role="img" aria-label="Fugue scene {}">"##,
        escape(&snapshot.scene_id)
    );
    let _ = writeln!(
        svg,
        r##"<rect width="{WIDTH}" height="{HEIGHT}" fill="#111820"/>"##
    );
    let _ = writeln!(
        svg,
        r##"<text x="{MARGIN}" y="28" fill="#e8eef5" font-family="sans-serif" font-size="16">scene: {}</text>"##,
        escape(&snapshot.scene_id)
    );
    for object in &snapshot.objects {
        if object.parent.is_empty() {
            continue;
        }
        if let Some(parent) = snapshot
            .objects
            .iter()
            .find(|candidate| candidate.id == object.parent)
        {
            let (x1, y1) = bounds.map(parent.position.0, parent.position.1);
            let (x2, y2) = bounds.map(object.position.0, object.position.1);
            let _ = writeln!(
                svg,
                r##"<line x1="{x1:.2}" y1="{y1:.2}" x2="{x2:.2}" y2="{y2:.2}" stroke="#3b4a5a" stroke-width="1"/>"##
            );
        }
    }
    for object in &snapshot.objects {
        let (x, y) = bounds.map(object.position.0, object.position.1);
        let _ = writeln!(
            svg,
            r##"<circle cx="{x:.2}" cy="{y:.2}" r="7" fill="#52c7b8" stroke="#e8eef5" stroke-width="2"/>"##
        );
        let _ = writeln!(
            svg,
            r##"<text x="{:.2}" y="{:.2}" fill="#e8eef5" font-family="sans-serif" font-size="12">{} <tspan fill="#91a4b7">{}</tspan></text>"##,
            x + 12.0,
            y - 10.0,
            escape(&object.id),
            escape(&object.schema)
        );
        let _ = writeln!(
            svg,
            r##"<text x="{:.2}" y="{:.2}" fill="#91a4b7" font-family="sans-serif" font-size="10">({:.2}, {:.2}, {:.2})</text>"##,
            x + 12.0,
            y + 5.0,
            object.position.0,
            object.position.1,
            object.position.2
        );
    }
    let _ = writeln!(svg, "</svg>");
    svg
}

pub fn render_html(snapshot: &SceneSnapshot) -> String {
    format!(
        "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>Fugue scene {}</title></head><body style=\"margin:0;background:#111820\">{}</body></html>\n",
        escape(&snapshot.scene_id),
        render_svg(snapshot)
    )
}

struct Bounds {
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
}

impl Bounds {
    fn from(snapshot: &SceneSnapshot) -> Self {
        let mut bounds = Self {
            min_x: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            min_y: f64::INFINITY,
            max_y: f64::NEG_INFINITY,
        };
        for object in &snapshot.objects {
            bounds.min_x = bounds.min_x.min(object.position.0);
            bounds.max_x = bounds.max_x.max(object.position.0);
            bounds.min_y = bounds.min_y.min(object.position.1);
            bounds.max_y = bounds.max_y.max(object.position.1);
        }
        if !bounds.min_x.is_finite() {
            bounds = Self {
                min_x: -1.0,
                max_x: 1.0,
                min_y: -1.0,
                max_y: 1.0,
            };
        }
        bounds
    }

    fn map(&self, x: f64, y: f64) -> (f64, f64) {
        let width = (self.max_x - self.min_x).max(1.0);
        let height = (self.max_y - self.min_y).max(1.0);
        let inner_width = WIDTH - 2.0 * MARGIN;
        let inner_height = HEIGHT - 2.0 * MARGIN;
        (
            MARGIN + (x - self.min_x) / width * inner_width,
            HEIGHT - MARGIN - (y - self.min_y) / height * inner_height,
        )
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use fugue_scene::SceneObjectSnapshot;

    #[test]
    fn svg_contains_objects_and_labels() {
        let snapshot = SceneSnapshot {
            scene_id: "stage".to_owned(),
            objects: vec![SceneObjectSnapshot {
                id: "spot".to_owned(),
                schema: "lighting.moving_head@1".to_owned(),
                parent: String::new(),
                position: (1.0, 2.0, 3.0),
                properties: Vec::new(),
            }],
        };
        let svg = render_svg(&snapshot);
        assert!(svg.contains("<svg"));
        assert!(svg.contains("spot"));
        assert!(svg.contains("lighting.moving_head@1"));
    }
}
