# Names for icons

How `crates/sight-tier1/assets/icon_names.onnx` was made (experiment E122).

1. Unpack the npm packages of the icon sets into `sets/<name>/package`: bootstrap-icons, boxicons, feather-icons, @fortawesome/fontawesome-free, heroicons, ionicons, lucide-static, @material-symbols/svg-400, @mdi/svg, @phosphor-icons/core, @primer/octicons, @tabler/icons. All are free to use; none of their pictures are in this repository.
2. `python render.py` draws them (needs `resvg_py`, `numpy`, `pillow`; letters come from the fonts of Windows). `labels.py` says which file name gets which of our names.
3. `python train.py 24000` trains the network (needs `torch` and a graphics card; 12 minutes on an RTX 3060).
4. `python export.py icon_names.onnx` writes the model. The order of its names is repeated in `icon_names.rs`.
