#!/usr/bin/env python3
"""Import public UI grounding datasets into AgentDigitalSight bench format.

Converts local JSON, JSONL, or Parquet exports from ScreenSpot, ScreenSpot-v2,
ScreenSpot-Pro, and WaveUI into ``eye/bench/labels_<name>.json`` with images
copied or linked into ``eye/test-set/<name>/`` so ``bench`` can score them:

    cargo run --release -p sight-server --bin bench -- \\
        --labels eye/bench/labels_<name>.json --images eye/test-set
"""

from __future__ import annotations

import argparse
import json
import os
import random
import shutil
import struct
import sys
from pathlib import Path
from typing import Any, Iterable

# ElementRole variants defined in eye/crates/sight-core/src/contracts.rs
ROLE_MAP: dict[str, str | None] = {
    "button": "Button",
    "btn": "Button",
    "pushbutton": "Button",
    "tab": "Button",
    "menuitem": "Button",
    "icon": "Icon",
    "image": "Icon",
    "img": "Icon",
    "glyph": "Icon",
    "svg": "Icon",
    "textbox": "TextBox",
    "text_box": "TextBox",
    "text_field": "TextBox",
    "textfield": "TextBox",
    "input": "TextBox",
    "edit": "TextBox",
    "textarea": "TextBox",
    "searchbox": "TextBox",
    "toggle": "Toggle",
    "switch": "Toggle",
    "checkbox": "Checkbox",
    "check_box": "Checkbox",
    "radio": "Radio",
    "radiobutton": "Radio",
    "radio_button": "Radio",
    "dropdown": "Dropdown",
    "select": "Dropdown",
    "combobox": "Dropdown",
    "combo_box": "Dropdown",
    "slider": "Slider",
    "range": "Slider",
    "text": "TextLabel",
    "label": "TextLabel",
    "textlabel": "TextLabel",
    "text_label": "TextLabel",
    "statictext": "TextLabel",
    "heading": "TextLabel",
    "link": "TextLabel",
    "a": "TextLabel",
    "container": "Container",
    "panel": "Container",
    "frame": "Container",
    "group": "Container",
    "widget": None,
    "unknown": None,
    "other": None,
}

_JPEG_SOF_MARKERS = frozenset({
    0xC0, 0xC1, 0xC2, 0xC3,
    0xC5, 0xC6, 0xC7,
    0xC9, 0xCA, 0xCB,
    0xCD, 0xCE, 0xCF,
})


def read_image_size(path: Path) -> tuple[int, int]:
    """Read (width, height) from PNG or JPEG headers using pure Python stdlib."""
    with path.open("rb") as f:
        header = f.read(24)
        if len(header) >= 24 and header[:8] == b"\x89PNG\r\n\x1a\n":
            width, height = struct.unpack(">II", header[16:24])
            if width <= 0 or height <= 0:
                raise ValueError(f"Invalid PNG dimensions in {path}: {width}x{height}")
            return int(width), int(height)

        if len(header) >= 2 and header[:2] == b"\xff\xd8":
            f.seek(2)
            while True:
                byte = f.read(1)
                if not byte:
                    break
                if byte != b"\xff":
                    continue
                marker_b = f.read(1)
                while marker_b == b"\xff":
                    marker_b = f.read(1)
                if not marker_b:
                    break
                marker = marker_b[0]

                # Standalone markers (SOI, EOI, RST0..RST7, TEM, stuffed 0x00)
                if marker in (0x00, 0x01, 0xD8, 0xD9) or (0xD0 <= marker <= 0xD7):
                    continue

                seg_len_bytes = f.read(2)
                if len(seg_len_bytes) < 2:
                    break
                seg_len = struct.unpack(">H", seg_len_bytes)[0]
                if seg_len < 2:
                    raise ValueError(f"Corrupt JPEG segment length in {path}: {seg_len}")

                if marker in _JPEG_SOF_MARKERS:
                    sof_data = f.read(5)
                    if len(sof_data) < 5:
                        raise ValueError(f"Truncated JPEG SOF header in {path}")
                    height, width = struct.unpack(">HH", sof_data[1:5])
                    if width <= 0 or height <= 0:
                        raise ValueError(f"Invalid JPEG dimensions in {path}: {width}x{height}")
                    return int(width), int(height)

                f.seek(seg_len - 2, os.SEEK_CUR)

            raise ValueError(f"No SOF frame marker found in JPEG: {path}")

    raise ValueError(f"Unsupported image format (expected PNG or JPEG): {path}")


def map_role_hint(raw_type: Any) -> str | None:
    """Map dataset element type strings (text/icon/widget/...) to ElementRole."""
    if raw_type is None:
        return None
    key = str(raw_type).strip().lower().replace("-", "_")
    if not key:
        return None
    return ROLE_MAP.get(key)


def _parse_bbox_values(raw_bbox: Any) -> list[float] | None:
    if raw_bbox is None:
        return None
    if isinstance(raw_bbox, str):
        raw_bbox = raw_bbox.strip()
        if not raw_bbox:
            return None
        try:
            raw_bbox = json.loads(raw_bbox)
        except json.JSONDecodeError:
            parts = [p.strip() for p in raw_bbox.strip("[]()").split(",") if p.strip()]
            if len(parts) != 4:
                return None
            return [float(p) for p in parts]
    if isinstance(raw_bbox, (list, tuple)) and len(raw_bbox) == 4:
        return [float(v) for v in raw_bbox]
    return None


def detect_coord_scale(coords: list[float], coord_scale: str) -> str:
    """Resolve coordinate scale: 'norm1', 'norm1000', or 'pixel'."""
    if coord_scale != "auto":
        return coord_scale
    if min(coords) >= -0.001 and max(coords) <= 1.0001:
        return "norm1"
    return "pixel"


def detect_bbox_format(
    coords: list[float],
    img_w: int,
    img_h: int,
    scale: str,
    bbox_format: str,
    dataset: str,
) -> str:
    """Resolve bounding box format: 'xywh' or 'xyxy'."""
    if bbox_format != "auto":
        return bbox_format

    c0, c1, c2, c3 = coords
    # Hard constraint 1: in xyxy, x2 > x1 and y2 > y1. If violated, must be xywh.
    if c2 <= c0 or c3 <= c1:
        return "xywh"

    # Hard constraint 2: if x + w > max_w or y + h > max_h, cannot be xywh.
    max_w = 1.01 if scale == "norm1" else (1001.0 if scale == "norm1000" else float(img_w) + 2.0)
    max_h = 1.01 if scale == "norm1" else (1001.0 if scale == "norm1000" else float(img_h) + 2.0)
    if (c0 + c2 > max_w) or (c1 + c3 > max_h):
        return "xyxy"

    # Dataset-specific defaults when geometrically ambiguous.
    if dataset in ("screenspot-pro", "waveui"):
        return "xyxy"
    return "xywh"


def convert_bbox_to_pixels(
    raw_bbox: Any,
    img_w: int,
    img_h: int,
    bbox_format: str = "auto",
    coord_scale: str = "auto",
    dataset: str = "auto",
) -> list[float] | None:
    """Convert [x1,y1,x2,y2] or [x,y,w,h] in norm1/norm1000/pixel to pixel [x,y,w,h]."""
    coords = _parse_bbox_values(raw_bbox)
    if coords is None:
        return None

    scale = detect_coord_scale(coords, coord_scale)
    fmt = detect_bbox_format(coords, img_w, img_h, scale, bbox_format, dataset)

    if scale == "norm1":
        sx, sy = float(img_w), float(img_h)
    elif scale == "norm1000":
        sx, sy = float(img_w) / 1000.0, float(img_h) / 1000.0
    else:
        sx, sy = 1.0, 1.0

    c0, c1, c2, c3 = coords[0] * sx, coords[1] * sy, coords[2] * sx, coords[3] * sy

    if fmt == "xyxy":
        x, y = c0, c1
        w, h = c2 - c0, c3 - c1
    else:
        x, y, w, h = c0, c1, c2, c3

    # Clamp to image bounds
    x1 = max(0.0, min(float(img_w), x))
    y1 = max(0.0, min(float(img_h), y))
    x2 = max(0.0, min(float(img_w), x + w))
    y2 = max(0.0, min(float(img_h), y + h))
    cw, ch = x2 - x1, y2 - y1
    if cw <= 0.0 or ch <= 0.0:
        return None

    return [round(x1, 2), round(y1, 2), round(cw, 2), round(ch, 2)]


def load_records(input_path: Path) -> list[dict[str, Any]]:
    """Load dataset records from JSON, JSONL, or Parquet."""
    suffix = input_path.suffix.lower()
    if suffix == ".json":
        with input_path.open("r", encoding="utf-8") as f:
            data = json.load(f)
        if isinstance(data, list):
            return [r for r in data if isinstance(r, dict)]
        if isinstance(data, dict):
            for key in ("cases", "data", "annotations", "rows", "samples"):
                if isinstance(data.get(key), list):
                    return [r for r in data[key] if isinstance(r, dict)]
        raise ValueError(f"Unsupported JSON structure in {input_path}")

    if suffix in (".jsonl", ".ndjson"):
        records: list[dict[str, Any]] = []
        with input_path.open("r", encoding="utf-8") as f:
            for line in f:
                line = line.strip()
                if line:
                    obj = json.loads(line)
                    if isinstance(obj, dict):
                        records.append(obj)
        return records

    if suffix == ".parquet":
        try:
            import pyarrow.parquet as pq  # type: ignore

            table = pq.read_table(input_path)
            return table.to_pylist()
        except ImportError:
            try:
                import pandas as pd  # type: ignore

                return pd.read_parquet(input_path).to_dict(orient="records")
            except ImportError as exc:
                raise RuntimeError(
                    "Reading .parquet requires 'pyarrow' or 'pandas'. "
                    "Install one (e.g. `pip install pyarrow`) or export to JSON/JSONL."
                ) from exc

    raise ValueError(f"Unsupported input file extension: {input_path.suffix}")


def _infer_dataset_kind(records: Iterable[dict[str, Any]], dataset: str) -> str:
    if dataset != "auto":
        return dataset
    for rec in records:
        if "action_detection" in rec or "application" in rec or "ui_id" in rec:
            return "screenspot-pro"
        if "data_source" in rec and "img_filename" in rec:
            return "screenspot"
        if "source" in rec and ("caption" in rec or "text" in rec):
            return "waveui"
    return "screenspot"


def _extract_fields(rec: dict[str, Any]) -> tuple[Any, str | None, Any, Any, list[str]]:
    """Extract (image_ref, target, raw_bbox, raw_type, tags) from a raw record."""
    image_ref = (
        rec.get("img_filename")
        or rec.get("image_path")
        or rec.get("file_name")
        or rec.get("screenshot")
        or rec.get("image")
        or rec.get("img")
    )

    target = (
        rec.get("instruction")
        or rec.get("target")
        or rec.get("text")
        or rec.get("query")
        or rec.get("caption")
        or rec.get("prompt")
    )
    if target is not None:
        target = str(target).strip()

    raw_bbox = rec.get("bbox") or rec.get("box") or rec.get("bounding_box") or rec.get("BBox")
    raw_type = (
        rec.get("data_type")
        or rec.get("ui_type")
        or rec.get("element_type")
        or rec.get("type")
        or rec.get("role")
    )

    action_det = rec.get("action_detection")
    if isinstance(action_det, dict):
        if raw_bbox is None:
            raw_bbox = action_det.get("bounding_box") or action_det.get("bbox")
        if raw_type is None:
            raw_type = action_det.get("label")

    tags: list[str] = []
    for key in ("data_source", "platform", "group", "application", "source"):
        val = rec.get(key)
        if val:
            tags.append(str(val).strip().lower().replace(" ", "-"))
    if raw_type:
        tags.append(str(raw_type).strip().lower().replace(" ", "-"))

    return image_ref, target, raw_bbox, raw_type, tags


def _resolve_and_place_image(
    image_ref: Any,
    idx: int,
    images_dir: Path | None,
    input_dir: Path,
    dest_dir: Path,
    use_link: bool,
) -> tuple[str, Path]:
    """Copy, link, or materialize an image into dest_dir and return (filename, dest_path)."""
    dest_dir.mkdir(parents=True, exist_ok=True)

    # Embedded bytes (e.g., HuggingFace Parquet image column)
    if isinstance(image_ref, dict):
        img_bytes = image_ref.get("bytes")
        rel_name = Path(str(image_ref.get("path") or f"img_{idx:06d}.png")).name
        if img_bytes is not None:
            dest_path = dest_dir / rel_name
            if not dest_path.exists():
                dest_path.write_bytes(bytes(img_bytes))
            return rel_name, dest_path
        image_ref = image_ref.get("path")

    if not image_ref:
        raise ValueError(f"Record {idx} is missing an image path or bytes")

    ref_path = Path(str(image_ref))
    candidates: list[Path] = []
    if ref_path.is_absolute():
        candidates.append(ref_path)
    else:
        if images_dir is not None:
            candidates.append(images_dir / ref_path)
            candidates.append(images_dir / ref_path.name)
        candidates.append(input_dir / ref_path)

    src_path = next((p for p in candidates if p.is_file()), None)
    if src_path is None:
        raise FileNotFoundError(
            f"Image '{image_ref}' not found in {[str(c) for c in candidates]}"
        )

    dest_name = ref_path.name
    dest_path = dest_dir / dest_name
    if not dest_path.exists():
        if use_link:
            try:
                os.link(src_path, dest_path)
            except OSError:
                shutil.copy2(src_path, dest_path)
        else:
            shutil.copy2(src_path, dest_path)

    return dest_name, dest_path


def _assign_difficulty(box: list[float], img_w: int, img_h: int, mode: str) -> str:
    if mode != "auto":
        return mode
    area_ratio = (box[2] * box[3]) / float(img_w * img_h)
    if area_ratio < 0.0015:
        return "hard"
    if area_ratio < 0.01:
        return "medium"
    return "easy"


def import_dataset(
    input_path: Path,
    name: str,
    images_dir: Path | None = None,
    out_labels: Path | None = None,
    out_images_dir: Path | None = None,
    dataset: str = "auto",
    bbox_format: str = "auto",
    coord_scale: str = "auto",
    limit: int | None = None,
    seed: int = 42,
    difficulty: str = "unrated",
    use_link: bool = False,
) -> dict[str, Any]:
    """Convert a dataset export to bench LabelFile format and place images."""
    eye_root = Path(__file__).resolve().parent.parent
    labels_path = out_labels or (eye_root / "bench" / f"labels_{name}.json")
    test_set_root = out_images_dir or (eye_root / "test-set" / name)

    records = load_records(input_path)
    detected_dataset = _infer_dataset_kind(records, dataset)

    if limit is not None and limit < len(records):
        rng = random.Random(seed)
        indices = list(range(len(records)))
        rng.shuffle(indices)
        records = [records[i] for i in indices[:limit]]

    images_meta: dict[str, list[int]] = {}
    cases: list[dict[str, Any]] = []
    skipped = 0

    for idx, rec in enumerate(records):
        image_ref, target, raw_bbox, raw_type, tags = _extract_fields(rec)
        if not target or raw_bbox is None:
            skipped += 1
            continue

        dest_name, dest_path = _resolve_and_place_image(
            image_ref=image_ref,
            idx=idx,
            images_dir=images_dir,
            input_dir=input_path.parent,
            dest_dir=test_set_root,
            use_link=use_link,
        )

        # Path relative to eye/test-set/ when using default layout, else name
        rel_image = f"{name}/{dest_name}" if out_images_dir is None else dest_name

        if rel_image not in images_meta:
            w, h = read_image_size(dest_path)
            images_meta[rel_image] = [w, h]
        else:
            w, h = images_meta[rel_image][0], images_meta[rel_image][1]

        box = convert_bbox_to_pixels(
            raw_bbox=raw_bbox,
            img_w=w,
            img_h=h,
            bbox_format=bbox_format,
            coord_scale=coord_scale,
            dataset=detected_dataset,
        )
        if box is None:
            skipped += 1
            continue

        case_id = str(rec.get("id") or rec.get("ui_id") or f"{name}-{idx:05d}")
        diff = _assign_difficulty(box, w, h, difficulty)

        cases.append({
            "id": case_id,
            "image": rel_image,
            "target": target,
            "role_hint": map_role_hint(raw_type),
            "box": box,
            "difficulty": diff,
            "tags": sorted(set([detected_dataset, *tags])),
        })

    label_file = {
        "version": 1,
        "notes": (
            f"Imported from {input_path.name} ({detected_dataset}, {len(cases)} cases, "
            f"{skipped} skipped). Boxes are [x, y, width, height] in display pixels."
        ),
        "images": images_meta,
        "cases": cases,
    }

    labels_path.parent.mkdir(parents=True, exist_ok=True)
    with labels_path.open("w", encoding="utf-8") as f:
        json.dump(label_file, f, indent=2)

    return label_file


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Convert ScreenSpot / ScreenSpot-v2 / ScreenSpot-Pro / WaveUI exports to bench labels."
    )
    parser.add_argument("--input", required=True, type=Path, help="Path to JSON, JSONL, or Parquet export.")
    parser.add_argument("--name", required=True, help="Output slice name (writes labels_<name>.json).")
    parser.add_argument("--images-dir", type=Path, default=None, help="Directory containing source screenshots.")
    parser.add_argument("--out-labels", type=Path, default=None, help="Optional explicit output JSON path.")
    parser.add_argument("--out-images-dir", type=Path, default=None, help="Optional explicit output image dir.")
    parser.add_argument(
        "--dataset",
        choices=("auto", "screenspot", "screenspot-v2", "screenspot-pro", "waveui"),
        default="auto",
        help="Dataset family hint for bbox disambiguation.",
    )
    parser.add_argument(
        "--bbox-format",
        choices=("auto", "xywh", "xyxy"),
        default="auto",
        help="Input bounding box format.",
    )
    parser.add_argument(
        "--coord-scale",
        choices=("auto", "norm1", "norm1000", "pixel"),
        default="auto",
        help="Input coordinate scale.",
    )
    parser.add_argument("--limit", type=int, default=None, help="Maximum number of records to sample.")
    parser.add_argument("--seed", type=int, default=42, help="Random seed for --limit sampling.")
    parser.add_argument(
        "--difficulty",
        choices=("unrated", "easy", "medium", "hard", "auto"),
        default="unrated",
        help="Difficulty label for imported cases ('auto' infers from target box area).",
    )
    parser.add_argument("--link", action="store_true", help="Hardlink images instead of copying when possible.")

    args = parser.parse_args(argv)
    result = import_dataset(
        input_path=args.input,
        name=args.name,
        images_dir=args.images_dir,
        out_labels=args.out_labels,
        out_images_dir=args.out_images_dir,
        dataset=args.dataset,
        bbox_format=args.bbox_format,
        coord_scale=args.coord_scale,
        limit=args.limit,
        seed=args.seed,
        difficulty=args.difficulty,
        use_link=args.link,
    )
    print(f"Wrote {len(result['cases'])} cases across {len(result['images'])} images.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
