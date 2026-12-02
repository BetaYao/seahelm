//! `seahelm canvas text`: an `.excalidraw` file as a short outline an agent
//! can read — its shapes with the words in them, what each arrow joins, the
//! free text, in reading order — instead of the file's JSON, which spends
//! most of its bytes on seeds, versions and styling. Read here, from the file;
//! nothing is asked of the app.
//!
//! People draw loosely: a word typed over a box without binding it, an
//! arrow dropped near a box rather than on it. So a free text whose middle is
//! inside a shape counts as that shape's words, and a loose arrow end on or
//! within [`NEAR`] of a shape counts as joining it.

use std::collections::HashMap;

use serde_json::Value;

/// How close a loose arrow end has to be to a shape to count as joining it.
const NEAR: f64 = 16.0;

const SHAPES: [&str; 5] = ["rectangle", "ellipse", "diamond", "embeddable", "iframe"];

/// The outline of the scene `json` (a whole `.excalidraw` file), headed by
/// `name`.
pub fn outline(name: &str, json: &str) -> Result<String, String> {
    let file: Value = serde_json::from_str(json).map_err(|e| format!("not JSON: {e}"))?;
    if let Some(kind) = file["type"].as_str() {
        if kind != "excalidraw" {
            return Err(format!("not an Excalidraw file (type \"{kind}\")"));
        }
    }
    let elements: Vec<&Value> = file["elements"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|e| e["isDeleted"].as_bool() != Some(true))
                .collect()
        })
        .unwrap_or_default();

    let by_id: HashMap<&str, &Value> = elements
        .iter()
        .filter_map(|e| Some((e["id"].as_str()?, *e)))
        .collect();
    // A container's words are the text elements bound to it.
    let mut labels: HashMap<&str, String> = HashMap::new();
    for e in &elements {
        if e["type"] == "text" {
            if let Some(container) = e["containerId"].as_str() {
                labels.insert(container, words(e));
            }
        }
    }
    // Free text over a shape: the smallest shape its middle sits in.
    let shapes_only: Vec<&Value> = elements
        .iter()
        .copied()
        .filter(|e| SHAPES.contains(&kind(e)))
        .collect();
    let mut absorbed: Vec<&str> = Vec::new();
    for t in &elements {
        if t["type"] != "text" || t["containerId"].as_str().is_some() {
            continue;
        }
        let (cx, cy) = (
            num(t, "x") + num(t, "width") / 2.0,
            num(t, "y") + num(t, "height") / 2.0,
        );
        let holder = shapes_only
            .iter()
            .filter(|s| {
                !labels.contains_key(s["id"].as_str().unwrap_or("")) && contains(s, cx, cy, 0.0)
            })
            .min_by(|a, b| area(a).total_cmp(&area(b)));
        if let (Some(holder), Some(id)) = (holder, t["id"].as_str()) {
            labels.insert(holder["id"].as_str().unwrap_or(""), words(t));
            absorbed.push(id);
        }
    }
    let name_of = |id: &str| -> String {
        match (labels.get(id), by_id.get(id)) {
            (Some(label), _) => format!("\"{label}\""),
            (None, Some(e)) => format!("{} at {}", kind(e), at(e)),
            (None, None) => "?".into(),
        }
    };

    let mut ordered = elements.clone();
    ordered.sort_by(|a, b| {
        let key = |e: &Value| (num(e, "y").round() as i64, num(e, "x").round() as i64);
        key(a).cmp(&key(b))
    });

    let mut shapes = Vec::new();
    let mut arrows = Vec::new();
    let mut texts = Vec::new();
    let mut frames = Vec::new();
    let (mut strokes, mut images) = (0, 0);
    for e in &ordered {
        let id = e["id"].as_str().unwrap_or("");
        match e["type"].as_str().unwrap_or("") {
            "rectangle" | "ellipse" | "diamond" | "embeddable" | "iframe" => {
                let label = labels
                    .get(id)
                    .map(|l| format!(" \"{l}\""))
                    .unwrap_or_default();
                shapes.push(format!("  {}{label} at {}, {}", kind(e), at(e), size(e)));
            }
            "arrow" | "line" => {
                let end = |which: &str, point: usize| -> String {
                    match e[which]["elementId"].as_str() {
                        Some(target) => name_of(target),
                        None => {
                            let p = &e["points"][point];
                            let (x, y) = (
                                num(e, "x") + p[0].as_f64().unwrap_or(0.0),
                                num(e, "y") + p[1].as_f64().unwrap_or(0.0),
                            );
                            let near = shapes_only
                                .iter()
                                .filter(|s| contains(s, x, y, NEAR))
                                .min_by(|a, b| area(a).total_cmp(&area(b)));
                            match near.and_then(|s| s["id"].as_str()) {
                                Some(target) => name_of(target),
                                None => format!("({}, {})", x.round(), y.round()),
                            }
                        }
                    }
                };
                let last = e["points"]
                    .as_array()
                    .map_or(1, |p| p.len().saturating_sub(1));
                let joint = if e["type"] == "arrow" { "→" } else { "—" };
                let label = labels
                    .get(id)
                    .map(|l| format!("  \"{l}\""))
                    .unwrap_or_default();
                arrows.push(format!(
                    "  {} {joint} {}{label}",
                    end("startBinding", 0),
                    end("endBinding", last)
                ));
            }
            "text" if e["containerId"].as_str().is_none() && !absorbed.contains(&id) => {
                texts.push(format!("  \"{}\" at {}", words(e), at(e)));
            }
            "frame" | "magicframe" => {
                let inside = elements
                    .iter()
                    .filter(|c| c["frameId"].as_str() == Some(id))
                    .count();
                let title = e["name"]
                    .as_str()
                    .map(|n| format!(" \"{n}\""))
                    .unwrap_or_default();
                frames.push(format!(
                    "  frame{title} at {}, {}, {inside} elements",
                    at(e),
                    size(e)
                ));
            }
            "freedraw" => strokes += 1,
            "image" => images += 1,
            _ => {}
        }
    }

    let mut out = format!(
        "{name}: {} shapes, {} connectors, {} text{}\n",
        shapes.len(),
        arrows.len(),
        texts.len(),
        if texts.len() == 1 { "" } else { "s" }
    );
    for (heading, lines) in [
        ("Frames", &frames),
        ("Shapes", &shapes),
        ("Connectors", &arrows),
        ("Text", &texts),
    ] {
        if !lines.is_empty() {
            out += &format!("{heading}:\n{}\n", lines.join("\n"));
        }
    }
    if strokes > 0 || images > 0 {
        out += &format!(
            "Also: {strokes} freehand stroke(s), {images} image(s) — see `seahelm canvas png`\n"
        );
    }
    if elements.is_empty() {
        out += "(empty)\n";
    }
    Ok(out)
}

/// Whether (x, y) is inside `e`'s box grown by `margin` on every side.
fn contains(e: &Value, x: f64, y: f64, margin: f64) -> bool {
    let (left, top) = (num(e, "x") - margin, num(e, "y") - margin);
    let (right, bottom) = (
        num(e, "x") + num(e, "width") + margin,
        num(e, "y") + num(e, "height") + margin,
    );
    x >= left && x <= right && y >= top && y <= bottom
}

fn area(e: &Value) -> f64 {
    num(e, "width") * num(e, "height")
}

fn kind(e: &Value) -> &str {
    e["type"].as_str().unwrap_or("element")
}

fn num(e: &Value, key: &str) -> f64 {
    e[key].as_f64().unwrap_or(0.0)
}

fn at(e: &Value) -> String {
    format!("({}, {})", num(e, "x").round(), num(e, "y").round())
}

fn size(e: &Value) -> String {
    format!("{}×{}", num(e, "width").round(), num(e, "height").round())
}

/// A text element's words on one line.
fn words(e: &Value) -> String {
    let raw = e["originalText"]
        .as_str()
        .or_else(|| e["text"].as_str())
        .unwrap_or("");
    raw.split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" / ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = r#"{"type":"excalidraw","elements":[
      {"id":"a","type":"rectangle","x":0,"y":0,"width":100,"height":40,"boundElements":[{"id":"ta","type":"text"}]},
      {"id":"ta","type":"text","x":10,"y":10,"text":"Client","containerId":"a"},
      {"id":"b","type":"ellipse","x":300,"y":0,"width":80,"height":80},
      {"id":"ar","type":"arrow","x":100,"y":20,"points":[[0,0],[200,20]],
       "startBinding":{"elementId":"a"},"endBinding":{"elementId":"b"}},
      {"id":"tar","type":"text","x":150,"y":0,"text":"calls","containerId":"ar"},
      {"id":"loose","type":"arrow","x":0,"y":200,"points":[[0,0],[50,0]]},
      {"id":"n","type":"text","x":0,"y":300,"text":"two\nlines"},
      {"id":"gone","type":"rectangle","x":0,"y":0,"width":1,"height":1,"isDeleted":true},
      {"id":"s","type":"freedraw","x":5,"y":5}
    ],"appState":{},"files":{}}"#;

    #[test]
    fn names_shapes_by_their_words_and_arrows_by_what_they_join() {
        let text = outline("board.excalidraw", SCENE).unwrap();
        assert!(
            text.starts_with("board.excalidraw: 2 shapes, 2 connectors, 1 text\n"),
            "{text}"
        );
        assert!(
            text.contains("  rectangle \"Client\" at (0, 0), 100×40"),
            "{text}"
        );
        assert!(
            text.contains("  \"Client\" → ellipse at (300, 0)  \"calls\""),
            "{text}"
        );
        assert!(text.contains("  (0, 200) → (50, 200)"), "{text}");
        assert!(text.contains("  \"two / lines\" at (0, 300)"), "{text}");
        assert!(text.contains("1 freehand stroke(s)"), "{text}");
        assert!(!text.contains("gone"));
    }

    #[test]
    fn loose_words_and_arrows_count_for_the_shape_they_sit_on() {
        let scene = r#"{"type":"excalidraw","elements":[
          {"id":"a","type":"rectangle","x":0,"y":0,"width":200,"height":80},
          {"id":"ta","type":"text","x":20,"y":30,"width":60,"height":20,"text":"Web"},
          {"id":"b","type":"rectangle","x":400,"y":0,"width":200,"height":80},
          {"id":"tb","type":"text","x":420,"y":30,"width":60,"height":20,"text":"DB"},
          {"id":"ar","type":"arrow","x":205,"y":40,"points":[[0,0],[190,0]]},
          {"id":"far","type":"text","x":0,"y":400,"width":60,"height":20,"text":"note"}
        ]}"#;
        let text = outline("b", scene).unwrap();
        assert!(text.contains("  rectangle \"Web\" at (0, 0)"), "{text}");
        assert!(text.contains("  \"Web\" → \"DB\""), "{text}");
        assert!(text.contains("  \"note\" at (0, 400)"), "{text}");
        assert!(
            !text.contains("\"Web\" at (20"),
            "absorbed text is not listed again: {text}"
        );
    }

    #[test]
    fn an_empty_canvas_says_so_and_other_files_are_refused() {
        let empty = outline("e", r#"{"type":"excalidraw","elements":[]}"#).unwrap();
        assert!(empty.ends_with("(empty)\n"));
        assert!(outline("x", r#"{"type":"tldraw"}"#).is_err());
        assert!(outline("x", "not json").is_err());
    }
}
