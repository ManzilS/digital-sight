//! Prints the common-icon classifier's scores for labeled icon targets.
//!
//!     cargo run --release -p sight-server --example icon_debug -- bench/labels_edge.json [tag ...]
//!
//! For each case whose tags include one of the given tags (default: icon-only), the label box
//! padded by 4 px (about what the detector draws) is classified, and the top three scores are
//! printed next to the decision `classify_icon_crop` makes.

use sight_capture::decode_encoded_frame;
use sight_core::{classify_icon_crop, icons::icon_scores, BoundingBox};

fn main() {
    let mut args = std::env::args().skip(1);
    let labels = args
        .next()
        .unwrap_or_else(|| "bench/labels_edge.json".to_string());
    // `--box IMAGE X Y W H [X Y W H ...]`: score exact boxes, e.g. the detector's.
    if labels == "--box" {
        let image = args.next().expect("image");
        let nums: Vec<f32> = args.map(|v| v.parse().expect("number")).collect();
        let bytes = std::fs::read(format!("test-set/{image}")).expect("read image");
        let frame = decode_encoded_frame(&bytes, 0).expect("decode");
        for b in nums.chunks(4) {
            let bounds = BoundingBox::new(b[0], b[1], b[2], b[3]).unwrap();
            let decision = classify_icon_crop(frame.as_view(), bounds)
                .map(|m| format!("{} {:.2}", m.label, m.confidence));
            let top: Vec<String> = icon_scores(frame.as_view(), bounds)
                .map(|s| {
                    s.into_iter()
                        .take(4)
                        .map(|(l, v)| format!("{l} {v:.2}"))
                        .collect()
                })
                .unwrap_or_else(|| vec!["no glyph".to_string()]);
            println!(
                "{b:?} -> {} [{}]",
                decision.unwrap_or_else(|| "-".into()),
                top.join(", ")
            );
        }
        return;
    }
    let mut tags: Vec<String> = args.collect();
    if tags.is_empty() {
        tags.push("icon-only".to_string());
    }
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&labels).expect("read labels"))
            .expect("labels json");
    let mut frames = std::collections::HashMap::new();
    for c in doc["cases"].as_array().expect("cases") {
        let ctags: Vec<&str> = c["tags"]
            .as_array()
            .map(|t| t.iter().filter_map(|x| x.as_str()).collect())
            .unwrap_or_default();
        if !tags.iter().any(|t| ctags.contains(&t.as_str())) {
            continue;
        }
        let image = c["image"].as_str().unwrap();
        let frame = frames.entry(image.to_string()).or_insert_with(|| {
            let bytes = std::fs::read(format!("test-set/{image}")).expect("read image");
            decode_encoded_frame(&bytes, 0).expect("decode")
        });
        let b: Vec<f32> = c["box"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap() as f32)
            .collect();
        let bounds = BoundingBox::new(b[0] - 4.0, b[1] - 4.0, b[2] + 8.0, b[3] + 8.0).unwrap();
        let view = frame.as_view();
        let decision =
            classify_icon_crop(view, bounds).map(|m| format!("{} {:.2}", m.label, m.confidence));
        let top: Vec<String> = icon_scores(view, bounds)
            .map(|s| {
                s.into_iter()
                    .take(3)
                    .map(|(l, v)| format!("{l} {v:.2}"))
                    .collect()
            })
            .unwrap_or_else(|| vec!["no glyph".to_string()]);
        println!(
            "{:<34} {:<18} -> {:<18} [{}]",
            c["id"].as_str().unwrap(),
            c["target"].as_str().unwrap(),
            decision.unwrap_or_else(|| "-".to_string()),
            top.join(", ")
        );
    }
}
