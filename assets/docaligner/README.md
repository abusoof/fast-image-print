# DocAligner, corner detection model

`lcnet100_h_e_bifpn_256_fp32.onnx` finds the four corners of a sheet of paper in a photo.

- Made by DocsaidLab: https://github.com/DocsaidLab/DocAligner
- Licence: Apache License 2.0, see `licenses/docaligner/LICENSE`. The file is unmodified.
- SHA-256: `f4117b786e3a18470f3865c93f3c2bd69d9b998edd60f385574a5c665e79594e`

The program carries it inside its executable and runs it with
[rten](https://github.com/robertknight/rten) (MIT or Apache-2.0), an engine written in Rust.

Input `img`: 1 x 3 x 256 x 256, blue-green-red, 0 to 1. Output `heatmap`: 1 x 4 x 128 x 128, one
map per corner in the order top-left, top-right, bottom-right, bottom-left.
