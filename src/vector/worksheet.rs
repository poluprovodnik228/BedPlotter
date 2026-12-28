//! Fixed-cell glyph worksheets and scan importer for custom handwriting fonts.
//!
//! Each language sheet has 10 x 9 cells. Every cell contains one character
//! written between printed baseline/x-height guides. Four solid corner markers
//! align the scan, and dark pen ink is separated from the light-gray printed
//! grid, then thinned and traced into plotter polylines.

use super::handwriting::{self, Profile};
use image::GrayImage;
use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub const PAGE_W: f32 = 210.0;
pub const PAGE_H: f32 = 297.0;
pub const MARKER_CENTER: f32 = 11.0;
#[allow(dead_code)]
pub const MARKER_SIZE: f32 = 6.0;
pub const GRID_COLS: usize = 10;
pub const GRID_ROWS: usize = 9;
pub const CELL_W: f32 = 17.8;
pub const CELL_H: f32 = 22.0;
pub const GRID_LEFT: f32 = 16.0;
pub const GRID_TOP: f32 = 44.0;
pub const CELL_INSET: f32 = 1.3;
pub const BASELINE_FROM_TOP: f32 = 15.5;
pub const X_HEIGHT_MM: f32 = 8.0;
#[allow(dead_code)]
pub const CAP_HEIGHT_MM: f32 = 12.38;

const MARKER_SPAN_X: f32 = PAGE_W - 2.0 * MARKER_CENTER;
const MARKER_SPAN_Y: f32 = PAGE_H - 2.0 * MARKER_CENTER;
const SAMPLE_W: usize = 96;
const SAMPLE_H: usize = 128;
const MARKER_INK: u8 = 100;
const PEN_INK: u8 = 135;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorksheetLanguage {
    #[default]
    Russian,
    English,
    Polish,
}

impl WorksheetLanguage {
    pub const ALL: [Self; 3] = [Self::Russian, Self::English, Self::Polish];

    #[allow(dead_code)]
    pub fn code(self) -> &'static str {
        match self {
            Self::Russian => "russian",
            Self::English => "english",
            Self::Polish => "polish",
        }
    }

    #[allow(dead_code)]
    pub fn title(self) -> &'static str {
        match self {
            Self::Russian => "РУССКИЙ",
            Self::English => "ENGLISH",
            Self::Polish => "POLSKI",
        }
    }

    pub fn chars(self) -> Vec<char> {
        let groups: &[&str] = match self {
            Self::Russian => &[
                "АБВГДЕЁЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯ",
                "абвгдеёжзийклмнопрстуфхцчшщъыьэюя",
                "0123456789",
                ".,!?;:-",
            ],
            Self::English => &[
                "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
                "abcdefghijklmnopqrstuvwxyz",
                "0123456789",
                ".,!?;:-'\"",
            ],
            Self::Polish => &[
                "AĄBCĆDEĘFGHIJKLŁMNŃOÓPRSŚTUWYZŹŻ",
                "aąbcćdeęfghijklłmnńoóprsśtuwyzźż",
                "0123456789",
                ".,!?;:-",
            ],
        };
        let mut out = Vec::new();
        for ch in groups.iter().flat_map(|g| g.chars()) {
            if !out.contains(&ch) {
                out.push(ch);
            }
        }
        out
    }
}

const RUSSIAN_PDF: &[u8] = include_bytes!("../../assets/handwriting/glyph-russian-a4-v1.pdf");
const ENGLISH_PDF: &[u8] = include_bytes!("../../assets/handwriting/glyph-english-a4-v1.pdf");
const POLISH_PDF: &[u8] = include_bytes!("../../assets/handwriting/glyph-polish-a4-v1.pdf");

#[derive(Debug, Clone)]
pub enum PrintOutcome {
    Sent(PathBuf),
    Opened(PathBuf),
    Saved(PathBuf),
}

#[derive(Debug, Clone)]
pub struct ImportReport {
    #[allow(dead_code)]
    pub language: WorksheetLanguage,
    pub glyphs: usize,
    pub missing: Vec<char>,
}

fn cell_origin(index: usize) -> (f32, f32) {
    let col = index % GRID_COLS;
    let row = index / GRID_COLS;
    (
        GRID_LEFT + col as f32 * CELL_W,
        GRID_TOP + row as f32 * CELL_H,
    )
}

fn dark_mask(gray: &GrayImage, threshold: u8) -> Vec<bool> {
    gray.pixels().map(|p| p[0] < threshold).collect()
}

/// Finds a solid, roughly square dark corner marker inside a corner region.
fn find_marker(mask: &[bool], w: usize, h: usize, left: bool, top: bool) -> Result<(f32, f32), String> {
    let wx0 = if left { 0 } else { w * 87 / 100 };
    let wx1 = if left { w * 13 / 100 } else { w };
    let wy0 = if top { 0 } else { h * 88 / 100 };
    let wy1 = if top { h * 12 / 100 } else { h };
    let ww = wx1.saturating_sub(wx0);
    let wh = wy1.saturating_sub(wy0);
    let mut seen = vec![false; ww * wh];
    let mut best: Option<(usize, f32, f32)> = None;

    for sy in 0..wh {
        for sx in 0..ww {
            let start = sy * ww + sx;
            if seen[start] || !mask[(wy0 + sy) * w + wx0 + sx] {
                continue;
            }
            let mut queue = VecDeque::from([(sx, sy)]);
            seen[start] = true;
            let (mut min_x, mut max_x, mut min_y, mut max_y) = (sx, sx, sy, sy);
            let mut area = 0usize;
            while let Some((x, y)) = queue.pop_front() {
                area += 1;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                for (dx, dy) in [(-1i32, -1i32), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= ww as i32 || ny >= wh as i32 {
                        continue;
                    }
                    let (nx, ny) = (nx as usize, ny as usize);
                    let idx = ny * ww + nx;
                    if !seen[idx] && mask[(wy0 + ny) * w + wx0 + nx] {
                        seen[idx] = true;
                        queue.push_back((nx, ny));
                    }
                }
            }
            let bw = max_x - min_x + 1;
            let bh = max_y - min_y + 1;
            let aspect = bw as f32 / bh as f32;
            let fill = area as f32 / (bw * bh) as f32;
            if bw >= 4 && bh >= 4 && (0.62..=1.62).contains(&aspect) && fill >= 0.55 && area >= 16 {
                if best.is_none_or(|(best_area, _, _)| area > best_area) {
                    let cx = wx0 as f32 + (min_x + max_x) as f32 * 0.5;
                    let cy = wy0 as f32 + (min_y + max_y) as f32 * 0.5;
                    best = Some((area, cx, cy));
                }
            }
        }
    }
    best.map(|(_, x, y)| (x, y)).ok_or_else(|| {
        "Не найдены чёрные квадратные метки по углам бланка. Распечатайте бланк в масштабе 100% и снимите страницу целиком.".to_string()
    })
}

struct PageMapping {
    origin: [f32; 2],
    ax: [f32; 2],
    ay: [f32; 2],
}

impl PageMapping {
    fn new(markers: &[(f32, f32); 4]) -> Result<Self, String> {
        let [tl, tr, bl, _br] = *markers;
        let ax = [(tr.0 - tl.0) / MARKER_SPAN_X, (tr.1 - tl.1) / MARKER_SPAN_X];
        let ay = [(bl.0 - tl.0) / MARKER_SPAN_Y, (bl.1 - tl.1) / MARKER_SPAN_Y];
        let det = ax[0] * ay[1] - ax[1] * ay[0];
        if det.abs() < 1e-5 {
            return Err("Метки бланка вырождены или расположены не по углам".into());
        }
        Ok(Self {
            origin: [tl.0, tl.1],
            ax,
            ay,
        })
    }

    fn to_image(&self, x_mm: f32, y_mm: f32) -> (f32, f32) {
        let u = x_mm - MARKER_CENTER;
        let v = y_mm - MARKER_CENTER;
        (
            self.origin[0] + self.ax[0] * u + self.ay[0] * v,
            self.origin[1] + self.ax[1] * u + self.ay[1] * v,
        )
    }

    fn luminance(&self, gray: &GrayImage, x_mm: f32, y_mm: f32) -> u8 {
        let (px, py) = self.to_image(x_mm, y_mm);
        let (iw, ih) = (gray.width() as i32, gray.height() as i32);
        let x = (px.round() as i32).clamp(0, iw - 1) as u32;
        let y = (py.round() as i32).clamp(0, ih - 1) as u32;
        gray.get_pixel(x, y)[0]
    }
}

fn thin_zhang_suen(mask: &mut [bool], w: usize, h: usize) {
    const NB: [(i32, i32); 8] = [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)];
    loop {
        let mut changed = false;
        for phase in 0..2 {
            let mut remove = Vec::new();
            for y in 1..h.saturating_sub(1) {
                for x in 1..w.saturating_sub(1) {
                    if !mask[y * w + x] {
                        continue;
                    }
                    let mut p = [false; 8];
                    for (k, (dx, dy)) in NB.iter().enumerate() {
                        p[k] = mask[(y as i32 + dy) as usize * w + (x as i32 + dx) as usize];
                    }
                    let count = p.iter().filter(|&&v| v).count();
                    if !(2..=6).contains(&count) {
                        continue;
                    }
                    let mut transitions = 0;
                    for k in 0..8 {
                        if !p[k] && p[(k + 1) % 8] {
                            transitions += 1;
                        }
                    }
                    if transitions != 1 {
                        continue;
                    }
                    let (p2, p4, p6, p8) = (p[0], p[2], p[4], p[6]);
                    if phase == 0 && (p2 && p4 && p6 || p4 && p6 && p8) {
                        continue;
                    }
                    if phase == 1 && (p2 && p4 && p8 || p2 && p6 && p8) {
                        continue;
                    }
                    remove.push(y * w + x);
                }
            }
            if !remove.is_empty() {
                changed = true;
                for idx in remove {
                    mask[idx] = false;
                }
            }
        }
        if !changed {
            break;
        }
    }
}

fn simplify(points: &[[f32; 2]], tolerance: f32) -> Vec<[f32; 2]> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let (a, b) = (points[0], points[points.len() - 1]);
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len2 = dx * dx + dy * dy;
    let (mut best_idx, mut best_dist) = (0usize, -1.0f32);
    for (i, p) in points.iter().enumerate().take(points.len() - 1).skip(1) {
        let dist = if len2 < 1e-9 {
            (p[0] - a[0]).hypot(p[1] - a[1])
        } else {
            let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
            ((p[0] - a[0] - t * dx).powi(2) + (p[1] - a[1] - t * dy).powi(2)).sqrt()
        };
        if dist > best_dist {
            best_dist = dist;
            best_idx = i;
        }
    }
    if best_dist <= tolerance {
        return vec![a, b];
    }
    let mut left = simplify(&points[..=best_idx], tolerance);
    let right = simplify(&points[best_idx..], tolerance);
    left.pop();
    left.extend(right);
    left
}

/// Traces a thinned bitmap into polylines in grid-pixel coordinates.
fn trace_skeleton(mask: &[bool], w: usize, h: usize) -> Vec<Vec<[f32; 2]>> {
    let mut skeleton = mask.to_vec();
    thin_zhang_suen(&mut skeleton, w, h);
    let mut component_seen = vec![false; w * h];
    let mut out = Vec::new();
    const NB: [(i32, i32); 8] = [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)];

    for start in 0..w * h {
        if !skeleton[start] || component_seen[start] {
            continue;
        }
        let mut nodes = Vec::new();
        let mut queue = VecDeque::from([start]);
        component_seen[start] = true;
        while let Some(idx) = queue.pop_front() {
            nodes.push(idx);
            let (x, y) = ((idx % w) as i32, (idx / w) as i32);
            for (dx, dy) in NB {
                let (nx, ny) = (x + dx, y + dy);
                if nx >= 0 && ny >= 0 && nx < w as i32 && ny < h as i32 {
                    let ni = ny as usize * w + nx as usize;
                    if skeleton[ni] && !component_seen[ni] {
                        component_seen[ni] = true;
                        queue.push_back(ni);
                    }
                }
            }
        }
        if nodes.len() < 3 {
            continue;
        }
        let mut neighbors: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        let mut lookup = std::collections::HashMap::new();
        for (i, &idx) in nodes.iter().enumerate() {
            lookup.insert(idx, i);
        }
        for (i, &idx) in nodes.iter().enumerate() {
            let (x, y) = ((idx % w) as i32, (idx / w) as i32);
            for (dx, dy) in NB {
                let (nx, ny) = (x + dx, y + dy);
                if nx >= 0 && ny >= 0 && nx < w as i32 && ny < h as i32 {
                    let ni = ny as usize * w + nx as usize;
                    if let Some(&j) = lookup.get(&ni) {
                        if j > i {
                            neighbors[i].push(j);
                            neighbors[j].push(i);
                        }
                    }
                }
            }
        }
        let mut used: Vec<Vec<bool>> = neighbors.iter().map(|v| vec![false; v.len()]).collect();
        loop {
            let mut cur = None;
            for (i, list) in neighbors.iter().enumerate() {
                if list.iter().enumerate().any(|(k, _)| !used[i][k]) {
                    if cur.is_none() || list.len() != 2 {
                        cur = Some(i);
                        if list.len() != 2 {
                            break;
                        }
                    }
                }
            }
            let Some(mut c) = cur else { break };
            let start_c = c;
            let mut path_idx = vec![c];
            loop {
                let mut next = None;
                for (k, &n) in neighbors[c].iter().enumerate() {
                    if !used[c][k] {
                        used[c][k] = true;
                        if let Some(pos) = neighbors[n].iter().position(|&v| v == c) {
                            if !used[n][pos] {
                                used[n][pos] = true;
                                next = Some(n);
                                break;
                            }
                        }
                    }
                }
                if let Some(n) = next {
                    path_idx.push(n);
                    c = n;
                } else {
                    break;
                }
            }
            if path_idx.len() >= 2 {
                let mut pts: Vec<[f32; 2]> = path_idx
                    .iter()
                    .map(|&i| {
                        let idx = nodes[i];
                        [(idx % w) as f32, (idx / w) as f32]
                    })
                    .collect();
                let end_jump = pts[0] == pts[pts.len() - 1] && start_c == c;
                if end_jump {
                    pts.pop();
                }
                if pts.len() >= 2 {
                    let simplified = simplify(&pts, 0.55);
                    let len: f32 = simplified
                        .windows(2)
                        .map(|s| (s[1][0] - s[0][0]).hypot(s[1][1] - s[0][1]))
                        .sum();
                    if len >= 1.0 {
                        out.push(simplified);
                    }
                }
            }
        }
        // Tiny isolated specks left without edges.
        for &idx in &nodes {
            let i = lookup[&idx];
            if neighbors[i].is_empty() {
                // A real pen dot thins to one or two pixels; keep a minimal segment.
                let x = (idx % w) as f32;
                let y = (idx / w) as f32;
                out.push(vec![[x - 0.5, y], [x + 0.5, y]]);
            }
        }
    }
    out
}

fn extract_cell(
    gray: &GrayImage,
    mapping: &PageMapping,
    cell_index: usize,
) -> Vec<Vec<[f32; 2]>> {
    let (cx, cy) = cell_origin(cell_index);
    let inner_x = cx + CELL_INSET;
    let inner_y = cy + CELL_INSET;
    let inner_w = CELL_W - 2.0 * CELL_INSET;
    let inner_h = CELL_H - 2.0 * CELL_INSET;
    let mut mask = vec![false; SAMPLE_W * SAMPLE_H];
    for j in 0..SAMPLE_H {
        for i in 0..SAMPLE_W {
            let x_mm = inner_x + (i as f32 + 0.5) / SAMPLE_W as f32 * inner_w;
            let y_mm = inner_y + (j as f32 + 0.5) / SAMPLE_H as f32 * inner_h;
            if mapping.luminance(gray, x_mm, y_mm) < PEN_INK {
                mask[j * SAMPLE_W + i] = true;
            }
        }
    }
    let traced = trace_skeleton(&mask, SAMPLE_W, SAMPLE_H);
    let baseline_mm = cy + BASELINE_FROM_TOP;
    let scale = 0.42 / X_HEIGHT_MM;
    traced
        .into_iter()
        .map(|stroke| {
            stroke
                .into_iter()
                .map(|[px, py]| {
                    let x_mm = inner_x + (px + 0.5) / SAMPLE_W as f32 * inner_w;
                    let y_mm = inner_y + (py + 0.5) / SAMPLE_H as f32 * inner_h;
                    [x_mm * scale, (baseline_mm - y_mm) * scale]
                })
                .collect()
        })
        .filter(|s: &Vec<[f32; 2]>| s.len() >= 2)
        .collect()
}

/// Imports a filled fixed-cell worksheet image and builds a runtime profile.
pub fn build_profile_from_image(
    path: &Path,
    language: WorksheetLanguage,
) -> Result<(Profile, ImportReport), String> {
    let gray = image::open(path)
        .map_err(|e| format!("Не удалось открыть изображение бланка: {e}"))?
        .to_luma8();
    let (w, h) = (gray.width() as usize, gray.height() as usize);
    if w < 400 || h < 400 {
        return Err("Слишком маленькое изображение бланка".into());
    }
    let mask = dark_mask(&gray, MARKER_INK);
    let markers = [
        find_marker(&mask, w, h, true, true)?,
        find_marker(&mask, w, h, false, true)?,
        find_marker(&mask, w, h, true, false)?,
        find_marker(&mask, w, h, false, false)?,
    ];
    let mapping = PageMapping::new(&markers)?;
    let chars = language.chars();
    if chars.len() > GRID_COLS * GRID_ROWS {
        return Err("Бланк не вмещает все символы языка".into());
    }
    let mut glyphs = Vec::new();
    let mut missing = Vec::new();
    for (index, ch) in chars.iter().enumerate() {
        let strokes = extract_cell(&gray, &mapping, index);
        if strokes.is_empty() {
            missing.push(*ch);
        } else {
            glyphs.push((*ch, strokes));
        }
    }
    let profile = Profile::from_glyphs(glyphs)?;
    let report = ImportReport {
        language,
        glyphs: profile.variant_count(),
        missing,
    };
    Ok((profile, report))
}

/// Imports and installs the custom profile, also saving it to the config folder.
pub fn import_worksheet(path: &Path, language: WorksheetLanguage) -> Result<ImportReport, String> {
    let (profile, report) = build_profile_from_image(path, language)?;
    handwriting::install_custom_profile(profile);
    save_custom_to_default()?;
    Ok(report)
}

pub fn save_custom_to_default() -> Result<(), String> {
    handwriting::save_custom_profile_to_default().map(|_| ())
}

pub fn worksheet_pdf(language: WorksheetLanguage) -> &'static [u8] {
    match language {
        WorksheetLanguage::Russian => RUSSIAN_PDF,
        WorksheetLanguage::English => ENGLISH_PDF,
        WorksheetLanguage::Polish => POLISH_PDF,
    }
}

fn storage_dir(subdir: &str) -> PathBuf {
    let base = handwriting::custom_font_path()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join(subdir);
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Writes the embedded print-ready A4 PDF and opens it (or sends it to `lp`).
pub fn open_worksheet_for_print(language: WorksheetLanguage) -> Result<PrintOutcome, String> {
    let path = storage_dir("worksheets").join(format!("glyph-{}-a4-v1.pdf", language.code()));
    fs::write(&path, worksheet_pdf(language)).map_err(|e| format!("Не удалось сохранить бланк: {e}"))?;
    if let Ok(output) = Command::new("lp").arg(&path).output() {
        if output.status.success() {
            return Ok(PrintOutcome::Sent(path));
        }
    }
    match Command::new("xdg-open")
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => Ok(PrintOutcome::Opened(path)),
        Err(_) => Ok(PrintOutcome::Saved(path)),
    }
}

fn sane_config_dir() -> PathBuf {
    let dir = storage_dir("sane");
    let dll = dir.join("dll.conf");
    if !dll.exists() {
        let _ = fs::write(&dll, "airscan\n");
    }
    let conf = dir.join("airscan.conf");
    if !conf.exists() {
        let _ = fs::write(&conf, "[devices]\n");
    }
    dir
}

/// Locate the airscan backend installed in the user's Nix profile. The profile
/// `lib/sane` directory can be shadowed by the sane-backends output, so the
/// airscan library is loaded explicitly for scanner child processes.
fn airscan_lib_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let conf = PathBuf::from(home).join(".nix-profile/etc/sane.d/airscan.conf");
    let real = fs::canonicalize(conf).ok()?;
    let root = real.parent()?.parent()?.parent()?;
    let lib = root.join("lib/sane");
    (lib.join("libsane-airscan.so.1").exists() || lib.join("libsane-airscan.so").exists()).then_some(lib)
}

fn scanimage_command() -> Command {
    let mut command = Command::new("scanimage");
    command.env("SANE_CONFIG_DIR", sane_config_dir());
    if let Some(lib) = airscan_lib_dir() {
        let old = std::env::var("LD_LIBRARY_PATH").unwrap_or_default();
        let paths = if old.is_empty() {
            lib.display().to_string()
        } else {
            format!("{}:{old}", lib.display())
        };
        command.env("LD_LIBRARY_PATH", paths);
    }
    command
}

fn parse_sane_scanners(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let name = line.strip_prefix("device `")?.split('\'').next()?;
            (!name.starts_with("v4l:")).then(|| name.to_string())
        })
        .collect()
}

fn sane_scanners() -> Result<Vec<String>, String> {
    let output = scanimage_command()
        .arg("-L")
        .output()
        .map_err(|error| format!("SANE scanimage не запущен: {error}"))?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(parse_sane_scanners(&text))
}

fn tcp_open(ip: &str, port: u16) -> Option<TcpStream> {
    let addr: SocketAddr = format!("{ip}:{port}").parse().ok()?;
    TcpStream::connect_timeout(&addr, Duration::from_millis(220)).ok()
}

/// Checks whether an eSCL scanner capability endpoint responds on this port.
fn probe_escl_port(ip: &str, port: u16) -> Option<String> {
    let mut stream = tcp_open(ip, port)?;
    stream.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
    stream.set_write_timeout(Some(Duration::from_millis(300))).ok()?;
    let request = format!(
        "GET /eSCL/ScannerCapabilities HTTP/1.1\r\nHost: {ip}:{port}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).ok()?;
    let mut response = Vec::new();
    let mut buffer = [0u8; 1024];
    for _ in 0..3 {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => response.extend_from_slice(&buffer[..n]),
        }
        if response.len() >= 2048 {
            break;
        }
    }
    let text = String::from_utf8_lossy(&response);
    is_escl_response(&text).then(|| format!("http://{ip}:{port}/eSCL"))
}

fn is_escl_response(text: &str) -> bool {
    let status_ok = text.lines().next().is_some_and(|line| line.contains(" 200 "));
    let is_escl = text.contains("ScannerCapabilities") || text.contains("eSCL") || text.contains("scan:");
    status_ok && is_escl
}

fn probe_escl_host(ip: &str) -> Option<String> {
    for port in [80u16, 8080u16] {
        if let Some(url) = probe_escl_port(ip, port) {
            return Some(url);
        }
    }
    // eSCL also often runs on HTTPS; use curl only when port 443 is open.
    if tcp_open(ip, 443).is_some() {
        let url = format!("https://{ip}/eSCL");
        let output = Command::new("curl")
            .args(["-k", "-sS", "--max-time", "2", &format!("{url}/ScannerCapabilities")])
            .output()
            .ok()?;
        if output.status.success()
            && (output.stdout.windows(20).any(|w| w == b"ScannerCapabilities")
                || output.stdout.windows(4).any(|w| w == b"eSCL")
                || output.stdout.windows(5).any(|w| w == b"scan:"))
        {
            return Some(url);
        }
    }
    None
}

fn local_ipv4_subnets() -> Vec<String> {
    let mut ips = Vec::new();
    if let Ok(output) = Command::new("ip").args(["-4", "-o", "addr", "show", "scope", "global"]).output() {
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let Some(pos) = line.split_whitespace().position(|token| token == "inet") else { continue };
            let Some(cidr) = line.split_whitespace().nth(pos + 1) else { continue };
            let Some(ip) = cidr.split('/').next() else { continue };
            ips.push(ip.to_string());
        }
    }
    if ips.is_empty() {
        if let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0") {
            if socket.connect("8.8.8.8:80").is_ok() {
                if let Ok(addr) = socket.local_addr() {
                    if let std::net::IpAddr::V4(ip) = addr.ip() {
                        ips.push(ip.to_string());
                    }
                }
            }
        }
    }
    ips
}

fn local_ipv4_targets() -> Vec<String> {
    let mut targets = Vec::new();
    for ip in local_ipv4_subnets() {
        let octets: Vec<u8> = ip.split('.').filter_map(|part| part.parse().ok()).collect();
        if octets.len() != 4 {
            continue;
        }
        for last in 1..=254u8 {
            if octets[3] == last {
                continue;
            }
            targets.push(format!("{}.{}.{}.{}", octets[0], octets[1], octets[2], last));
        }
    }
    targets.sort();
    targets.dedup();
    targets
}

fn discover_lan_escl() -> Option<(String, String)> {
    let targets = local_ipv4_targets();
    if targets.is_empty() {
        return None;
    }
    // Probe a /24 in parallel; this takes one TCP timeout even for an empty subnet.
    std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .into_iter()
            .map(|ip| scope.spawn(move || probe_escl_host(&ip).map(|url| (ip, url))))
            .collect();
        handles.into_iter().find_map(|handle| handle.join().ok().flatten())
    })
}

fn configure_airscan_device(url: &str) -> Result<(), String> {
    let dir = sane_config_dir();
    fs::write(dir.join("dll.conf"), "airscan\n").map_err(|e| format!("Не удалось записать dll.conf: {e}"))?;
    let conf = format!("[devices]\n\"BedPlotter LAN scanner\" = {url}\n");
    fs::write(dir.join("airscan.conf"), conf).map_err(|e| format!("Не удалось записать airscan.conf: {e}"))
}

fn resolve_scanner_device() -> Result<String, String> {
    if let Ok(devices) = sane_scanners() {
        if let Some(device) = devices.first() {
            return Ok(device.clone());
        }
    }
    let (ip, url) = discover_lan_escl().ok_or_else(|| {
        "Сканер не найден: проверьте, что HP включён и подключён к той же сети. Можно выбрать готовый скан вручную.".to_string()
    })?;
    configure_airscan_device(&url)?;
    let devices = sane_scanners()?;
    devices
        .first()
        .cloned()
        .ok_or_else(|| format!("Найден eSCL-принтер {ip}, но SANE не смог его подключить. Проверьте airscan.conf."))
}

/// Finds an available scanner (SANE or LAN eSCL), updates airscan config if needed.
pub fn discover_scanner() -> Result<String, String> {
    resolve_scanner_device()
}

fn perform_scan(device: &str, scan_path: &Path) -> Result<(), String> {
    let _ = fs::remove_file(scan_path);
    let file = fs::File::create(scan_path).map_err(|e| format!("Не удалось создать файл скана: {e}"))?;
    let output = scanimage_command()
        .args(["-d", device, "--format=png", "--resolution=300"])
        .stdout(Stdio::from(file))
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Не удалось запустить сканер: {e}"))?
        .wait_with_output()
        .map_err(|e| format!("Ошибка сканирования: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Сканер не ответил: {}", stderr.trim()));
    }
    Ok(())
}

/// Scans one A4 page with SANE, imports the glyphs and removes the temporary scan.
pub fn scan_worksheet_from_scanner(language: WorksheetLanguage) -> Result<ImportReport, String> {
    let scan_path = storage_dir("scans").join(format!("worksheet-scan-{}.png", std::process::id()));
    let mut device = resolve_scanner_device()?;
    let mut scanned = perform_scan(&device, &scan_path);
    if scanned.is_err() {
        // The configured address may be stale after a DHCP change: rediscover and retry once.
        if let Some((_ip, url)) = discover_lan_escl() {
            if configure_airscan_device(&url).is_ok() {
                if let Ok(new_device) = resolve_scanner_device() {
                    if new_device != device {
                        device = new_device;
                        scanned = perform_scan(&device, &scan_path);
                    }
                }
            }
        }
    }
    if let Err(error) = scanned {
        let _ = fs::remove_file(&scan_path);
        return Err(error);
    }
    let result = import_worksheet(&scan_path, language);
    let _ = fs::remove_file(&scan_path);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn draw_disc(img: &mut RgbImage, cx: f32, cy: f32, radius: f32, color: Rgb<u8>) {
        let (w, h) = img.dimensions();
        let x0 = (cx - radius).floor().max(0.0) as u32;
        let x1 = (cx + radius).ceil().min(w as f32 - 1.0) as u32;
        let y0 = (cy - radius).floor().max(0.0) as u32;
        let y1 = (cy + radius).ceil().min(h as f32 - 1.0) as u32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                if dx * dx + dy * dy <= radius * radius {
                    img.put_pixel(x, y, color);
                }
            }
        }
    }

    fn draw_stroke(img: &mut RgbImage, sx: f32, sy: f32, points: &[(f32, f32)], color: Rgb<u8>) {
        for pair in points.windows(2) {
            let steps = ((pair[1].0 - pair[0].0).abs().max((pair[1].1 - pair[0].1).abs()) * 8.0)
                .ceil()
                .max(1.0) as usize;
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let x = pair[0].0 + (pair[1].0 - pair[0].0) * t;
                let y = pair[0].1 + (pair[1].1 - pair[0].1) * t;
                draw_disc(img, x * sx, y * sy, 1.0, color);
            }
        }
    }

    fn synthetic_worksheet(language: WorksheetLanguage, path: &Path) {
        let (w, h) = (1240u32, 1754u32);
        let (sx, sy) = (w as f32 / PAGE_W, h as f32 / PAGE_H);
        let mut img = RgbImage::from_pixel(w, h, Rgb([255, 255, 255]));
        for (mx, my) in [(11.0, 11.0), (199.0, 11.0), (11.0, 286.0), (199.0, 286.0)] {
            for y in ((my - 3.0) * sy).floor() as u32..=((my + 3.0) * sy).ceil() as u32 {
                for x in ((mx - 3.0) * sx).floor() as u32..=((mx + 3.0) * sx).ceil() as u32 {
                    if x < w && y < h {
                        img.put_pixel(x, y, Rgb([0, 0, 0]));
                    }
                }
            }
        }
        // Printed light-gray grid, guides and labels must not be picked up as pen ink.
        let gray = Rgb([205, 205, 205]);
        let light = Rgb([221, 221, 221]);
        for index in 0..GRID_COLS * GRID_ROWS {
            let (cx, cy) = cell_origin(index);
            let baseline = cy + BASELINE_FROM_TOP;
            draw_stroke(&mut img, sx, sy, &[(cx + CELL_INSET, cy + CELL_INSET), (cx + CELL_W - CELL_INSET, cy + CELL_INSET)], gray);
            draw_stroke(&mut img, sx, sy, &[(cx + CELL_INSET, baseline), (cx + CELL_W - CELL_INSET, baseline)], gray);
            draw_stroke(&mut img, sx, sy, &[(cx + CELL_INSET, baseline - X_HEIGHT_MM), (cx + CELL_W - CELL_INSET, baseline - X_HEIGHT_MM)], light);
            draw_stroke(&mut img, sx, sy, &[(cx + 1.5, cy + 3.0), (cx + 3.0, cy + 3.0)], gray);
        }
        for (index, _) in language.chars().iter().enumerate() {
            let (cx, cy) = cell_origin(index);
            let baseline = cy + BASELINE_FROM_TOP;
            // A simple arched pen stroke between the printed guides.
            draw_stroke(
                &mut img,
                sx,
                sy,
                &[
                    (cx + 4.2, baseline - 0.8),
                    (cx + 4.5, baseline - 7.5),
                    (cx + 7.5, baseline - 11.0),
                    (cx + 11.5, baseline - 7.5),
                    (cx + 13.2, baseline - 0.8),
                ],
                Rgb([25, 25, 25]),
            );
        }
        img.save(path).unwrap();
    }

    #[test]
    fn worksheet_layout_matches_printed_geometry() {
        assert_eq!(WorksheetLanguage::Russian.chars().len(), 83);
        assert_eq!(WorksheetLanguage::English.chars().len(), 71);
        assert_eq!(WorksheetLanguage::Polish.chars().len(), 81);
        assert!(GRID_COLS * GRID_ROWS >= 83);
        for language in WorksheetLanguage::ALL {
            let chars = language.chars();
            let mut unique = chars.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(chars.len(), unique.len(), "duplicate cells in {}", language.code());
            let svg = std::fs::read_to_string(format!(
                "assets/handwriting/glyph-{}-a4-v1.svg",
                language.code()
            ));
            if let Ok(svg) = svg {
                assert!(svg.contains("width=\"210mm\"") && svg.contains("height=\"297mm\""));
            }
            let pdf = worksheet_pdf(language);
            assert!(pdf.starts_with(b"%PDF-"), "embedded PDF for {}", language.code());
            assert!(pdf.len() > 1000);
        }
    }

    #[test]
    fn sane_device_list_skips_webcam() {
        let text = "device `v4l:/dev/video0' is a Noname camera\ndevice `airscan:e0:HP Smart Tank' is a eSCL HP Smart Tank ip=192.168.100.159\n";
        assert_eq!(parse_sane_scanners(text), vec!["airscan:e0:HP Smart Tank"]);
    }

    #[test]
    fn recognizes_escl_capabilities_response() {
        let ok = "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\n\r\n<scan:ScannerCapabilities></scan:ScannerCapabilities>";
        assert!(is_escl_response(ok));
        assert!(!is_escl_response("HTTP/1.1 404 Not Found\r\n\r\n<html>Not found</html>"));
        assert!(!is_escl_response("HTTP/1.1 200 OK\r\n\r\n<html>Router page</html>"));
    }

    #[test]
    #[ignore]
    fn discovers_real_network_scanner() {
        let found = discover_scanner().expect("scanner");
        eprintln!("found scanner: {found}");
    }

    #[test]
    fn synthetic_worksheets_import_into_three_fonts() {
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let phrases = [
            (WorksheetLanguage::Russian, "Привет, мир! 0123456789"),
            (WorksheetLanguage::English, "Hello, world! 0123456789"),
            (WorksheetLanguage::Polish, "Zażółć gęślą jaźń! 0123456789"),
        ];
        for (language, phrase) in phrases {
            let path = dir.join(format!("bedplotter-worksheet-{}-{pid}.png", language.code()));
            synthetic_worksheet(language, &path);
            let (profile, report) = build_profile_from_image(&path, language).unwrap();
            let _ = std::fs::remove_file(&path);
            assert_eq!(report.language, language);
            assert_eq!(report.glyphs, language.chars().len(), "glyphs for {}", language.code());
            assert!(report.missing.is_empty(), "missing for {}: {:?}", language.code(), report.missing);
            let json = serde_json::to_string(&profile).unwrap();
            let parsed = handwriting::parse_profile(&json).unwrap();
            assert_eq!(parsed.variant_count(), language.chars().len());
            handwriting::install_custom_profile(parsed);
            assert!(handwriting::missing_chars_custom(phrase).is_empty(), "phrase not covered: {phrase}");
            let polylines = handwriting::render_custom_text(phrase, 14.0);
            assert!(!polylines.is_empty(), "no rendered polylines for {phrase}");
            let saved_path = dir.join(format!("bedplotter-font-{}-{pid}.json", language.code()));
            handwriting::save_custom_profile_to(&saved_path).unwrap();
            let reloaded = handwriting::load_custom_profile_from(&saved_path).unwrap();
            assert_eq!(reloaded, language.chars().len());
            let _ = std::fs::remove_file(&saved_path);
        }
    }
}
