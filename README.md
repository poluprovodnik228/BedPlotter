# 🖋️ BedPlotter — 3D Printer Pen Plotter Studio

<p align="center">
  <b>High-performance Rust desktop CAM software that transforms any FDM 3D printer into a precision pen plotter.</b><br>
  <i>Designed with OrcaSlicer / Bambu Studio dark industrial aesthetics and sub-millimeter precision.</i>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-2021_Edition-orange?logo=rust" alt="Rust">
  <img src="https://img.shields.io/badge/GUI-eframe%20%2F%20egui-blue" alt="GUI">
  <img src="https://img.shields.io/badge/Platform-macOS%20%7C%20Linux%20%7C%20Windows-brightgreen" alt="Platform">
  <img src="https://img.shields.io/badge/License-MIT-green" alt="License">
</p>

---

## ✨ Features

- 🖤 **OrcaSlicer / Bambu Studio Aesthetics:** Monolithic dark CAM layout (`#121214`), custom Inter typography, rigid 3-zone header, and streamlined toolbars.
- ✍️ **True Single-line Vector Fonts (WYSIWYG):**
  - **GOST 2.304** technical blueprint lettering.
  - **Handwritten Cursive** with natural continuous connecting strokes.
  - Live real-time typography editing directly on the bed canvas.
- 🎨 **Organic Hand-Drawn Humanizer:** Adds natural micro-jitter and imperfection to simulate genuine human handwriting with configurable jitter strength.
- 📐 **CAD Geometry & Hatch Infill:** 
  - Direct canvas click-to-place tools: Rectangles, Circles, Stars, and Bed Calibration Grids.
  - Interactive bounding box with drag-to-resize handles and aspect-ratio lock 🔗.
  - Linear hatch and cross-hatch shading with customizable density and angle.
- ⚡ **TSP Path Optimization:** Solves the Travelling Salesperson Problem (Nearest Neighbor) to minimize pen-up travel moves, reducing plotting time by up to 40%.
- ⏱️ **G-Code Simulation & Production ETA:**
  - Real-time travel/draw playback simulation with play/pause and progress scrubbing.
  - Accurate metrics: draw distance, travel distance, segment count, and exact time estimates.
- 📷 **Homography Bed Photo Calibration:** 3×3 projective homography transformation (`nalgebra`) with bilinear texture interpolation for 1:1 camera-to-bed alignment.
- 📄 **Sheet corners and notebook lines:** trace both the bed and a physical sheet in the calibration photo, pick A4/A5/Letter or a custom size, then align text automatically to virtual ruled lines on that sheet.
- 🖨️ **Pre-tuned Printer Profiles:**
  - **Anycubic Kobra 1** (222×222 mm, pre-configured Z-axis / Servo pen offsets).
  - Anycubic Kobra 2 / Neo / Go (220×220 mm).
  - Creality Ender 3 / V2 / S1 (220×220 mm) & CR-10 / Ender 3 Max (300×300 mm).
  - Bambu Lab X1 / P1P / P1S / A1 (256×256 mm).
  - Prusa i3 MK3S+ / MK4 (250×210 mm).
  - Voron 2.4 / Trident (300×300 & 350×350 mm).
- 🌐 **Full Dual-Language Support:** Instant 100% switching between English and Russian without restarts.

---

## 🚀 Quick Start

### Prerequisites
Make sure you have [Rust and Cargo](https://rustup.rs/) installed:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

### Build & Run

```bash
# Clone the repository
git clone https://github.com/<your-username>/bedplotter.git
cd bedplotter

# Run in release mode
cargo run --release
```

### Running Tests

```bash
cargo test
```

---

## ⌨️ Keyboard Shortcuts

| Shortcut | Action |
|---|---|
| `Cmd + O` / `Ctrl + O` | Import SVG vector file |
| `Cmd + S` / `Ctrl + S` | Export `.gcode` file |
| `V` | Select & Transform tool |
| `T` | Single-line Vector Text tool |
| `R` | Rectangle tool |
| `C` | Circle tool |
| `S` | Star tool |
| `G` | Calibration Grid tool |
| `Delete` / `Backspace` | Delete selected shape (when not typing text) |
| `Esc` | Cancel current tool / Return to Select |

---

## Sheet on the bed and virtual notebook lines

Calibration is a two-step flow in the **Calibrate** tab:

1. Load a photo of the bed and drag the blue (bed) corner handles, then press **1. Rectify and crop bed**. The photo is unwrapped and cropped to the bed.
2. On the cropped bed drag the green sheet corner handles. Choose the sheet size with the **A4 / A5 / Letter / Custom** buttons (or type width × height and use `⇄` to rotate), then press **2. Go to the bed**. **Edit bed corners** returns to step 1 without losing the sheet.

In the bed view BedPlotter draws the sheet outline (green) and virtual notebook lines (blue). Configure them in the Calibrate card:

- show/hide notebook lines;
- line spacing (default 10 mm);
- left, right, top and bottom margins.

When notebook lines are visible and the photo is rectified, adding text in the **Text** tool places it on the next free ruled line inside the sheet, follows the sheet rotation, and automatically picks a text height whose line step equals the line spacing. Multi-line text stays aligned to the rules, and editing the text preserves its left-baseline anchor. Turn notebook lines off to return to free placement in the bed center.

The **Distribute all text across lines** button in the Text tool collects every text block in the document, wraps the combined text to the sheet width (preserving paragraph breaks), replaces the old text blocks with one block and lays it from the first ruled line down, aligned to the sheet. If the wrapped text needs more lines than the sheet has, BedPlotter still lays it out and reports the overflow so you can reduce the text or line spacing.

## Handwriting samples and custom fonts

### Import your own font from a worksheet

Print one of the fixed-cell A4 worksheets at **100% scale**:

- [Russian](assets/handwriting/glyph-russian-a4-v1.pdf)
- [English](assets/handwriting/glyph-english-a4-v1.pdf)
- [Polish](assets/handwriting/glyph-polish-a4-v1.pdf)
- [Remaining characters sheet](assets/handwriting/glyph-remaining-pl-a4-v1.pdf) — used offline to trace the last capitals and punctuation for the embedded test profile

Each page has one character per cell, light-gray guides and four solid black corner markers. Write **one character in each cell**, without joining neighbouring cells: lowercase letters between the x-height line and the lower baseline, capitals and tall letters up to the upper guide, descenders below the baseline. Use a dark pen. Scan the whole page without cropping the four corner markers.

In the Text tool choose the worksheet language. The built-in PDFs are embedded in the app:

1. Click **1. Print worksheet** — BedPlotter saves the PDF, sends it to the default printer with `lp` if available, or opens it in the system PDF viewer. Print on A4 at 100% scale.
2. Fill the cells with dark pen ink and put the page on the scanner.
3. Click **2. Scan and create font** — BedPlotter runs SANE `scanimage` at 300 dpi and builds the font from the scan. If no scanner is configured, click **Choose scanned image…** and pick a scanned PNG/JPEG file instead.

BedPlotter finds the four black corner markers, separates dark pen ink from the light printed grid, thins the strokes and creates a standalone font for the selected language. Empty/unrecognised cells are listed in the status bar. The new font is saved automatically to the BedPlotter config folder (`handwriting-custom.json`) and is available as **Custom font** after restart. Direct scanning requires SANE (`scanimage`) and a configured scanner; direct printing requires a configured CUPS printer (otherwise the PDF is opened for manual printing). BedPlotter discovers network eSCL/AirScan scanners automatically on the local subnet (the button **Find scanner** shows the found device), writes the result to its SANE config (`sane/airscan.conf` in the app config folder) and retries a stale address after a scan failure. For multi-subnet or non-eSCL scanners, add the scanner URL to that file manually, for example `"HP Smart Tank" = http://192.168.100.159/eSCL`.

Use **Save font…** to export the created font as a JSON file and **Load font…** to import it later. The embedded **My handwriting (Polish, test)** style remains as a test profile and is not affected by custom fonts. The other sentence worksheets ([Polish](assets/handwriting/polish-a4-v1.pdf) · [Russian](assets/handwriting/russian-a4-v1.pdf)) are still sample-collection sheets for the traced test profile.

### My handwriting mode (test profile)

The Text tool has a **My handwriting (Polish, test)** style. It builds words from pen strokes traced from the scanned Polish sheet. It checks distances between neighbouring stroke segments and only adds short bridges that clear the nearby strokes. Bounding boxes may overlap without the letters touching. Some letters have several scanned variants; close matches can alternate deterministically. Local width and spacing, and each word's height, also vary by up to 2% without changing the word's overall width or breaking its strokes. The profile is stored in [profile.json](assets/handwriting/profile.json).

Current coverage: the complete Polish uppercase and lowercase alphabet, digits `0–9`, punctuation `. , ! ? : ; -`, and spaces. The remaining capitals and punctuation were written on a second fixed-cell sheet and traced offline into the embedded profile. Some accents use a separate stroke taken from another letter on the same scan. Missing characters are skipped and listed below the font selector. If two letters cannot be connected without distorting their shapes, they stay separate and the pair is listed as unsupported. Separate letters can sit closer if there's enough clearance between their strokes; word spaces are unchanged. Handwriting polylines keep their stroke order and direction in preview and G-code; ordinary shapes can still be optimized. Every stroke uses one plotter line width.

---
## 📜 License

This project is licensed under the [MIT License](LICENSE).
