#!/usr/bin/env python3
"""Unit tests for eye/tools/import_dataset.py."""

from __future__ import annotations

import json
import struct
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import import_dataset  # noqa: E402


def _make_minimal_png(width: int, height: int) -> bytes:
    """Construct a minimal valid PNG header + IHDR chunk."""
    sig = b"\x89PNG\r\n\x1a\n"
    ihdr_data = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    ihdr_len = struct.pack(">I", len(ihdr_data))
    ihdr_crc = b"\x00\x00\x00\x00"
    return sig + ihdr_len + b"IHDR" + ihdr_data + ihdr_crc


def _make_minimal_jpeg(width: int, height: int, sof_marker: int = 0xC0) -> bytes:
    """Construct a minimal JPEG byte stream with APP0 and SOF0/SOF2."""
    soi = b"\xff\xd8"
    # APP0 segment: length 16 (2 bytes length + 14 bytes payload)
    app0 = b"\xff\xe0" + struct.pack(">H", 16) + (b"\x00" * 14)
    # SOF segment: length 11 (2 + 1 precision + 2 height + 2 width + 4 trailing)
    sof = (
        bytes([0xFF, sof_marker])
        + struct.pack(">HBHH", 11, 8, height, width)
        + b"\x03\x01\x11\x00"
    )
    eoi = b"\xff\xd9"
    return soi + app0 + sof + eoi


class TestImageHeaderParsing(unittest.TestCase):
    def test_png_dimensions(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "sample.png"
            p.write_bytes(_make_minimal_png(2560, 1440))
            self.assertEqual(import_dataset.read_image_size(p), (2560, 1440))

    def test_jpeg_sof0_and_sof2_dimensions(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            p0 = Path(tmp) / "baseline.jpg"
            p0.write_bytes(_make_minimal_jpeg(1920, 1080, sof_marker=0xC0))
            self.assertEqual(import_dataset.read_image_size(p0), (1920, 1080))

            p2 = Path(tmp) / "progressive.jpg"
            p2.write_bytes(_make_minimal_jpeg(3840, 2160, sof_marker=0xC2))
            self.assertEqual(import_dataset.read_image_size(p2), (3840, 2160))

    def test_invalid_image_raises(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "bad.bin"
            p.write_bytes(b"not an image")
            with self.assertRaises(ValueError):
                import_dataset.read_image_size(p)


class TestCoordinateConversion(unittest.TestCase):
    def test_norm1_xywh(self) -> None:
        box = import_dataset.convert_bbox_to_pixels(
            [0.25, 0.5, 0.1, 0.2], 1000, 500, bbox_format="xywh", coord_scale="auto"
        )
        self.assertEqual(box, [250.0, 250.0, 100.0, 100.0])

    def test_norm1_xyxy(self) -> None:
        box = import_dataset.convert_bbox_to_pixels(
            [0.2, 0.1, 0.5, 0.4], 1000, 1000, bbox_format="xyxy", coord_scale="auto"
        )
        self.assertEqual(box, [200.0, 100.0, 300.0, 300.0])

    def test_norm1000_xyxy(self) -> None:
        box = import_dataset.convert_bbox_to_pixels(
            [100, 200, 600, 500], 1920, 1080, bbox_format="xyxy", coord_scale="norm1000"
        )
        self.assertEqual(box, [192.0, 216.0, 960.0, 324.0])

    def test_pixel_xyxy_and_clamping(self) -> None:
        box = import_dataset.convert_bbox_to_pixels(
            [-10, 50, 2000, 200], 1920, 1080, bbox_format="xyxy", coord_scale="pixel"
        )
        self.assertEqual(box, [0.0, 50.0, 1920.0, 150.0])

    def test_auto_detect_xywh_vs_xyxy(self) -> None:
        # c2 <= c0 forces xywh
        box_wh = import_dataset.convert_bbox_to_pixels(
            [0.8, 0.5, 0.1, 0.1], 1000, 1000, bbox_format="auto", coord_scale="auto"
        )
        self.assertEqual(box_wh, [800.0, 500.0, 100.0, 100.0])

        # c0 + c2 > 1.0 forces xyxy
        box_xy = import_dataset.convert_bbox_to_pixels(
            [0.6, 0.6, 0.9, 0.8], 1000, 1000, bbox_format="auto", coord_scale="auto"
        )
        self.assertEqual(box_xy, [600.0, 600.0, 300.0, 200.0])

    def test_string_bbox_and_degenerate_box(self) -> None:
        box = import_dataset.convert_bbox_to_pixels(
            "[0.1, 0.2, 0.3, 0.4]", 1000, 1000, bbox_format="xywh", coord_scale="auto"
        )
        self.assertEqual(box, [100.0, 200.0, 300.0, 400.0])

        bad = import_dataset.convert_bbox_to_pixels(
            [500, 500, 400, 400], 1000, 1000, bbox_format="xyxy", coord_scale="pixel"
        )
        self.assertIsNone(bad)


class TestRoleMapping(unittest.TestCase):
    def test_role_hints(self) -> None:
        self.assertEqual(import_dataset.map_role_hint("text"), "TextLabel")
        self.assertEqual(import_dataset.map_role_hint("ICON"), "Icon")
        self.assertEqual(import_dataset.map_role_hint("button"), "Button")
        self.assertEqual(import_dataset.map_role_hint("text_field"), "TextBox")
        self.assertEqual(import_dataset.map_role_hint("checkbox"), "Checkbox")
        self.assertIsNone(import_dataset.map_role_hint("widget"))
        self.assertIsNone(import_dataset.map_role_hint(None))


class TestEndToEndImport(unittest.TestCase):
    def test_import_screenspot_and_pro_jsonl(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            src_imgs = root / "src_imgs"
            src_imgs.mkdir()
            (src_imgs / "a.png").write_bytes(_make_minimal_png(1000, 1000))
            (src_imgs / "b.jpg").write_bytes(_make_minimal_jpeg(2000, 1000))

            records = [
                {
                    "img_filename": "a.png",
                    "instruction": "Close",
                    "bbox": [0.9, 0.05, 0.05, 0.05],
                    "data_type": "icon",
                    "data_source": "desktop",
                },
                {
                    "ui_id": "pro-1",
                    "image": "b.jpg",
                    "instruction": "Export Layer",
                    "application": "photoshop",
                    "action_detection": {
                        "label": "text",
                        "bounding_box": [0.1, 0.2, 0.15, 0.05],
                    },
                },
                {
                    "img_filename": "a.png",
                    "instruction": "Submit",
                    "bbox": [0.4, 0.8, 0.2, 0.1],
                    "data_type": "button",
                },
            ]
            jsonl_path = root / "export.jsonl"
            jsonl_path.write_text(
                "\n".join(json.dumps(r) for r in records) + "\n", encoding="utf-8"
            )

            out_labels = root / "labels_test.json"
            out_imgs = root / "out_imgs"
            result = import_dataset.import_dataset(
                input_path=jsonl_path,
                name="testslice",
                images_dir=src_imgs,
                out_labels=out_labels,
                out_images_dir=out_imgs,
                bbox_format="xywh",
                limit=2,
                seed=7,
                difficulty="auto",
            )

            self.assertTrue(out_labels.is_file())
            self.assertEqual(result["version"], 1)
            self.assertEqual(len(result["cases"]), 2)
            for case in result["cases"]:
                self.assertIn(case["image"], result["images"])
                self.assertTrue((out_imgs / case["image"]).is_file())
                self.assertEqual(len(case["box"]), 4)
                self.assertIn(case["difficulty"], ("easy", "medium", "hard"))
                self.assertIn(case["role_hint"], ("Icon", "TextLabel", "Button"))


if __name__ == "__main__":
    unittest.main()
