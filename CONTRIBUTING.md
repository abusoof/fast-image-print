# Contributing

Ideas and bug reports are as welcome as code. Write them in English or Arabic
under [Issues](../../issues).

## Set up

1. Install [Rust](https://rustup.rs) and the *Desktop development with C++* tools of
   Visual Studio Build Tools.
2. `cargo run --release` builds and opens the program.

## Where things are

| Place | Contents |
| --- | --- |
| `src/detect`, `src/geometry.rs`, `src/warp.rs` | Finds the sheet in a photo and straightens it |
| `src/enhance` | Removes shadows and applies the chosen look |
| `src/print` | Printer options, print jobs, saving as PDF and as pictures |
| `src/batch.rs`, `src/workers.rs` | The list of photos and the work on it in the background |
| `src/app`, `ui` | The window, drawn with [Slint](https://slint.dev) |
| `ui/strings.slint`, `src/i18n.rs` | Every text, in Arabic and in English |

## Tools

| Command | What it does |
| --- | --- |
| `cargo run --release --example scenes -- <folder> <how many>` | Makes test photos of paper, so nobody has to share real documents |
| `cargo run --release --no-default-features --example bench -- <folder>` | Measures how long somebody waits |
| `cargo run --features drive --example drive` | Operates the window without a person or a screen |

## Before a pull request

```
cargo fmt --all
cargo clippy --all-targets --features drive -- -D warnings
cargo test --features drive
```

- The tests never use a real printer. They print on *Microsoft Print to PDF* and skip
  that part where it is not installed.
- A photo that may be cropped wrongly must stay whole and be marked *Check it*. Cutting
  off part of a document without a word is the worst thing this program could do.
- Every new text needs both languages.
