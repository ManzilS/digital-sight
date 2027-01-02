# Third-party notices

This project's own code is under the MIT license ([`LICENSE`](LICENSE)). These parts were made with the work of others:

## `icon_names.onnx` (in this repository)

A small network of our own that names icons. It was trained on pictures drawn from these icon sets; none of the pictures
are in this repository. How it was made: [`eye/tools/icon_names/README.md`](eye/tools/icon_names/README.md).

| Icon set | License |
|---|---|
| [Font Awesome Free](https://fontawesome.com), by Fonticons, Inc. | icons [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), fonts OFL-1.1, code MIT |
| [Boxicons](https://boxicons.com) | icons [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) (also OFL-1.1, MIT) |
| [Bootstrap Icons](https://icons.getbootstrap.com), [Feather](https://feathericons.com), [Heroicons](https://heroicons.com), [Ionicons](https://ionic.io/ionicons), [Phosphor](https://phosphoricons.com), [Octicons](https://primer.style/octicons), [Tabler Icons](https://tabler.io/icons) | MIT |
| [Lucide](https://lucide.dev) | ISC |
| [Material Symbols](https://fonts.google.com/icons), [Material Design Icons](https://pictogrammers.com/library/mdi/) | Apache-2.0 |

The icons were drawn in many sizes, colours and with noise, and turned into the weights of a network.

## The ready-to-run folder for Windows (a download, not in this repository)

Its programs contain [ONNX Runtime](https://github.com/microsoft/onnxruntime) (MIT) and about 200 Rust and web packages, and
Microsoft's `DirectML.dll` lies beside them (its own license, for use on Windows). The license texts are in its `licenses`
folder, made by [`eye/tools/collect_licenses.py`](eye/tools/collect_licenses.py). This software is based in part on the work of
the Independent JPEG Group.

## Model files that `setup-models.ps1` downloads (not in this repository)

| File | From | License |
|---|---|---|
| `ppocr_det.onnx`, `ppocr_rec.onnx` | PP-OCRv4 of [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR), converted to ONNX by others ([RapidOCR](https://huggingface.co/SWHL/RapidOCR), [cycloneboy](https://huggingface.co/cycloneboy/en_PP-OCRv4_rec_infer)) | Apache-2.0 |
| our own detector, `ui_typed_rtdetrv2_r18_e39.onnx` | [RT-DETRv2-S](https://github.com/lyuwenyu/RT-DETR) with its COCO weights, trained further by us | Apache-2.0 (base); our changes: the output layer has 8 kinds of controls, and it was trained on our own pictures of web pages |
| OmniParser `icon_detect`, only if you choose it | [microsoft/OmniParser-v2.0](https://huggingface.co/microsoft/OmniParser-v2.0) | **AGPL-3.0** |
