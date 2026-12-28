# Work of others in Fast Image Print

| Part | What it does here | Licence | Source |
|---|---|---|---|
| DocAligner (DocsaidLab), model `lcnet100_h_e_bifpn_256_fp32` | Finds the sheet of paper in a photo | Apache-2.0, text in `licenses/docaligner/` | https://github.com/DocsaidLab/DocAligner |
| rten (Robert Knight) | Runs that model | MIT OR Apache-2.0 | https://github.com/robertknight/rten |
| ScanCraft, "Even Light" (Copyright 2026 ArtCraft Team and the ScanCraft contributors) | The method behind the shadow removal in `src/enhance/light.rs`, written anew for small 8-bit copies, whole regions of paper and identity cards | MIT OR Apache-2.0, texts in `licenses/scancraft/` | https://github.com/kgantchev/scancraft |
| Slint | The window | Slint Royalty-free Desktop, Mobile, and Web Applications License 2.0, shown in the About box | https://slint.dev |

All other libraries come from crates.io and are listed with their versions in `Cargo.lock`.
