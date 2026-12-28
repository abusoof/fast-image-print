<p align="center"><img src="assets/icon/app.svg" width="104" alt=""></p>

<h1 align="center">Fast Image Print</h1>

<p align="center"><b>Open-source, high-performance Windows app built in Rust: crop your photos, clean them up and print them in the shortest time, or save them as pictures or PDF.</b></p>

<p align="center" dir="rtl">برنامج مفتوح المصدر مبني بلغة Rust فائقة الأداء، يمكنك من خلاله قص الصور وفلترتها وطباعتها بأسرع وقت، أو حفظها كصور أو PDF.</p>

<p align="center">
  <a href="../../releases/latest/download/FastImagePrint.exe"><b>Download for Windows</b></a> ·
  <a href="README.ar.md">العربية</a> ·
  <a href="../../issues/new/choose">Suggest an idea</a>
</p>

<p align="center"><img src="docs/editor-en.png" width="860" alt="A tilted, shaded phone photo of a page on the left, and the straight, clean page that gets printed on the right"></p>

Printing a photo of a page should not take a browser, an online converter and a heavy
editor. Drop your photos into one window and press **Print**.

## Three steps

1. **Drop** photos or a whole folder into the window, or paste with `Ctrl+V`.
2. **Look** them over. Every sheet is already cropped, straightened and free of shadows.
3. **Print**, or save one PDF or separate pictures.

<p align="center"><img src="docs/gallery-en.png" width="860" alt="Six photos, all cropped and ready, next to the print options"></p>

## What it does

- **Finds the sheet by itself**, also when the photo was taken from the side or the paper is
  bent.
- **Prints at once.** Each page goes to the printer as soon as it is ready, so the first one
  does not wait for the rest.
- **Keeps stamps and pens in colour** while the paper turns white. Grey, black and white, or
  the original colours are one click away.
- **Asks when it is not sure.** Such a photo stays whole and is marked *Check it*, so no part
  of a document is lost without a word.
- **Lets you take over.** Drag the corners, bend an edge, rotate, change the order, and set
  shadow removal, brightness and contrast.
- **Has the print options you need:** copies, range, paper size, both sides, several photos
  on a sheet, margins, actual size, and the settings of your printer itself.
- **Speaks Arabic and English**, and switches at once.

## Your photos stay with you

The program has no code that connects to the internet. There are no uploads, no account, no
ads and no statistics, and your original photos are never changed. More in
[SECURITY.md](SECURITY.md).

## Download

**[FastImagePrint.exe](../../releases/latest/download/FastImagePrint.exe)** is one file for
64-bit Windows 10 and 11. Nothing to install: open it and start.

Windows may say that the publisher is unknown, because the file is not signed yet. Choose
*More info*, then *Run anyway*. You can compare your download with `SHA256SUMS.txt` in the
[release](../../releases/latest).

It opens JPEG, PNG, WebP, GIF, BMP, TIFF, HEIC, AVIF and JPEG XR. HEIC photos of an iPhone need
Microsoft's *HEIF Image Extensions* from the Microsoft Store.

## Good to know

- A finger at the edge of the sheet stays in the picture.
- Crumpled receipts often need a look and a hand on the corners.
- Of a TIFF file with several pages, only the first is opened.
- The automatic tests print on *Microsoft Print to PDF*. How does it do on your printer?
  [Tell us](../../issues/new/choose).

## Missing something?

[Suggest an idea or report a problem](../../issues/new/choose), in English or Arabic. Code is
welcome too: [CONTRIBUTING.md](CONTRIBUTING.md) shows where things are.

## Build it yourself

```
cargo build --release
```

You need [Rust](https://rustup.rs) with the MSVC toolchain. The program is
`target/release/fast-image-print.exe`.

## License

[MIT](LICENSE). Fast Image Print stands on the work of others: DocAligner finds the sheet,
rten runs that model, Slint draws the window, and the shadow removal follows ScanCraft. Their
licences are in [licenses](licenses/README.md).
