//! Prints how incremental Tier 1 sees the change between consecutive images.
//!
//!     cargo run --release -p sight-server --example change_debug -- IMG_A IMG_B [IMG_C ...]

use sight_capture::decode_encoded_frame;

fn main() {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    let frames: Vec<_> = paths
        .iter()
        .map(|p| decode_encoded_frame(&std::fs::read(p).expect("read image"), 0).expect("decode"))
        .collect();
    for (i, pair) in frames.windows(2).enumerate() {
        println!(
            "{} -> {}: {}",
            paths[i],
            paths[i + 1],
            sight_tier1::explain_change(&pair[0], &pair[1])
        );
    }
}
