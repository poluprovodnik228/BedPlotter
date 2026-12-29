//! Personal handwriting profile traced from the user's worksheet scans.
//!
//! The profile stores complete pen strokes and entry/exit connectors. Words are
//! assembled with dynamic programming so each letter form fits both neighbours.
//! Short joins use a cubic bridge; incompatible or long joins stay as pen lifts
//! and are reported to the UI instead of drawing an artificial connector.

use super::loader::Polyline;
use egui::{pos2, Pos2};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

const PROFILE_JSON: &str = include_str!("../../assets/handwriting/profile.json");
const TUCK_LOCAL: f32 = 0.24;
const EXTRA_LOCAL: f32 = 0.36;
const SHIFT_STEP: f32 = 0.02;
const MAX_LIFT_TUCK_XH: f32 = 0.42;
const CLEARANCE_XH: f32 = 0.12;
const MAX_BRIDGE_XH: f32 = 0.70;
const MIN_FORWARD: f32 = 0.20;
const DIRECT_JOIN_XH: f32 = 0.002;
const LIFT_COST: f32 = 3.4;
const VARIATION_TOLERANCE: f32 = 0.03;
const GEOMETRY_VARIATION: f32 = 0.02;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    cap_height: f32,
    x_height: f32,
    space_advance: f32,
    line_height: f32,
    variants: Vec<Variant>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    point: [f32; 2],
    inward: [f32; 2],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Exit {
    point: [f32; 2],
    outward: [f32; 2],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Variant {
    ch: String,
    position: String,
    #[allow(dead_code)]
    source: String,
    width: f32,
    strokes: Vec<Vec<[f32; 2]>>,
    entry: Option<Entry>,
    exit: Option<Exit>,
}

impl Variant {
    fn character(&self) -> Option<char> {
        let mut chars = self.ch.chars();
        let ch = chars.next()?;
        chars.next().is_none().then_some(ch)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinStatus {
    /// Connected continuously, either directly or with a short cubic bridge.
    Joined,
    /// Intentional separation, currently used for punctuation.
    Lift,
    /// No safe connection for this pair of letters.
    Unsupported,
}

#[derive(Debug, Clone)]
pub struct JoinInfo {
    pub from: char,
    pub to: char,
    pub status: JoinStatus,
    /// Polyline containing the merged join, when connected.
    pub stroke: Option<usize>,
    #[allow(dead_code)]
    pub gap_xh: f32,
    #[allow(dead_code)]
    pub alignment: f32,
}

#[derive(Debug, Clone, Default)]
pub struct LayoutReport {
    pub joins: Vec<JoinInfo>,
}

impl LayoutReport {
    pub fn unsupported_joins(&self) -> Vec<(char, char)> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for join in &self.joins {
            if join.status == JoinStatus::Unsupported && seen.insert((join.from, join.to)) {
                out.push((join.from, join.to));
            }
        }
        out
    }
}

struct LoadedProfile {
    profile: Profile,
    fits: Vec<OnceLock<PairFit>>,
    report_unsupported: bool,
}

impl LoadedProfile {
    fn new(profile: Profile) -> Arc<Self> {
        let n = profile.variants.len();
        let report_unsupported = profile
            .variants
            .iter()
            .any(|v| v.entry.is_some() || v.exit.is_some());
        Arc::new(Self {
            profile,
            fits: (0..n * n).map(|_| OnceLock::new()).collect(),
            report_unsupported,
        })
    }
}

fn validate_profile(profile: &Profile) -> Result<(), String> {
    if profile.cap_height <= 0.0 || profile.x_height <= 0.0 || profile.variants.is_empty() {
        return Err("Пустой или повреждённый профиль шрифта".into());
    }
    if profile.variants.iter().any(|v| v.strokes.iter().all(|s| s.len() < 2)) {
        return Err("В профиле есть буква без штрихов".into());
    }
    Ok(())
}

pub(crate) fn parse_profile(json: &str) -> Result<Profile, String> {
    let profile: Profile = serde_json::from_str(json).map_err(|e| format!("Ошибка чтения шрифта: {e}"))?;
    validate_profile(&profile)?;
    Ok(profile)
}

fn embedded_loaded() -> &'static Arc<LoadedProfile> {
    static PROFILE: OnceLock<Arc<LoadedProfile>> = OnceLock::new();
    PROFILE.get_or_init(|| {
        LoadedProfile::new(parse_profile(PROFILE_JSON).expect("embedded handwriting profile must be valid JSON"))
    })
}

fn profile() -> &'static Profile {
    &embedded_loaded().profile
}

static CUSTOM_PROFILE: RwLock<Option<Arc<LoadedProfile>>> = RwLock::new(None);

fn custom_loaded() -> Option<Arc<LoadedProfile>> {
    CUSTOM_PROFILE.read().ok().and_then(|guard| guard.clone())
}

pub fn has_custom_profile() -> bool {
    custom_loaded().is_some()
}

pub fn custom_profile_char_count() -> usize {
    custom_loaded().map_or(0, |loaded| {
        let chars: HashSet<char> = loaded.profile.variants.iter().filter_map(Variant::character).collect();
        chars.len()
    })
}

pub fn install_custom_profile(profile: Profile) {
    if validate_profile(&profile).is_ok() {
        if let Ok(mut guard) = CUSTOM_PROFILE.write() {
            *guard = Some(LoadedProfile::new(profile));
        }
    }
}

pub fn custom_profile_json() -> Option<String> {
    custom_loaded().and_then(|loaded| serde_json::to_string_pretty(&loaded.profile).ok())
}

pub fn custom_font_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("com", "bedplotter", "BedPlotter")
        .map(|dirs| dirs.config_dir().join("handwriting-custom.json"))
}

pub fn save_custom_profile_to(path: &Path) -> Result<(), String> {
    let json = custom_profile_json().ok_or_else(|| "Сначала создайте свой шрифт из бланка".to_string())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Не удалось создать папку: {e}"))?;
    }
    fs::write(path, json).map_err(|e| format!("Не удалось сохранить шрифт: {e}"))
}

pub fn save_custom_profile_to_default() -> Result<PathBuf, String> {
    let path = custom_font_path().ok_or_else(|| "Не найдена папка настроек".to_string())?;
    save_custom_profile_to(&path)?;
    Ok(path)
}

pub fn load_custom_profile_from(path: &Path) -> Result<usize, String> {
    let json = fs::read_to_string(path).map_err(|e| format!("Не удалось открыть шрифт: {e}"))?;
    let profile = parse_profile(&json)?;
    let chars: HashSet<char> = profile.variants.iter().filter_map(Variant::character).collect();
    install_custom_profile(profile);
    Ok(chars.len())
}

pub fn load_saved_custom_profile() -> Result<usize, String> {
    let path = custom_font_path().ok_or_else(|| "Не найдена папка настроек".to_string())?;
    if !path.exists() {
        return Err("Сохранённый шрифт ещё не создан".into());
    }
    load_custom_profile_from(&path)
}

impl Profile {
    pub fn variant_count(&self) -> usize {
        self.variants.len()
    }

    /// Builds an isolated-glyph profile from normalized strokes relative to baseline/x-height.
    pub fn from_glyphs(glyphs: Vec<(char, Vec<Vec<[f32; 2]>>)>) -> Result<Self, String> {
        let mut variants = Vec::new();
        for (ch, mut strokes) in glyphs {
            strokes.retain(|s| s.len() >= 2);
            if strokes.is_empty() {
                continue;
            }
            let max_x = strokes.iter().flatten().map(|p| p[0]).fold(f32::MIN, f32::max);
            let min_x = strokes.iter().flatten().map(|p| p[0]).fold(f32::MAX, f32::min);
            let width = (max_x - min_x).max(0.05) + 0.08;
            for stroke in &mut strokes {
                for p in stroke {
                    p[0] -= min_x;
                }
            }
            variants.push(Variant {
                ch: ch.to_string(),
                position: "isolated".into(),
                source: "worksheet".into(),
                width,
                strokes,
                entry: None,
                exit: None,
            });
        }
        let profile = Self {
            cap_height: 0.65,
            x_height: 0.42,
            space_advance: 0.55,
            line_height: 1.65,
            variants,
        };
        validate_profile(&profile)?;
        Ok(profile)
    }
}

fn profile_has_char(p: &Profile, ch: char) -> bool {
    p.variants.iter().any(|variant| variant.character() == Some(ch))
}

/// Characters from `text` that have no traced glyph in the personal profile.
pub fn missing_chars(text: &str) -> Vec<char> {
    missing_chars_in(profile(), text)
}

fn missing_chars_in(p: &Profile, text: &str) -> Vec<char> {
    let mut seen = HashSet::new();
    let mut missing = Vec::new();
    for ch in text.chars() {
        if ch.is_whitespace() || seen.contains(&ch) || profile_has_char(p, ch) {
            continue;
        }
        seen.insert(ch);
        missing.push(ch);
    }
    missing
}

pub fn missing_chars_custom(text: &str) -> Vec<char> {
    match custom_loaded() {
        Some(loaded) => missing_chars_in(&loaded.profile, text),
        None => text.chars().filter(|c| !c.is_whitespace()).collect(),
    }
}

/// Renders with the profile and returns join diagnostics from the same pass.
/// Characters absent from the profile are skipped.
pub fn layout_report(text: &str, font_size_mm: f32) -> LayoutReport {
    render_layout(text, font_size_mm).1
}

/// Renders `text` with the profile. Characters absent from the profile are skipped;
/// use [`missing_chars`] to show a diagnostic in the UI.
pub fn render_text(text: &str, font_size_mm: f32) -> Vec<Polyline> {
    render_layout(text, font_size_mm).0
}

pub fn render_custom_text(text: &str, font_size_mm: f32) -> Vec<Polyline> {
    custom_loaded()
        .map(|loaded| render_layout_loaded(&loaded, text, font_size_mm).0)
        .unwrap_or_default()
}

fn render_layout(text: &str, font_size_mm: f32) -> (Vec<Polyline>, LayoutReport) {
    render_layout_loaded(embedded_loaded(), text, font_size_mm)
}

fn render_layout_loaded(loaded: &LoadedProfile, text: &str, font_size_mm: f32) -> (Vec<Polyline>, LayoutReport) {
    let p = loaded;
    let font_size = font_size_mm.max(0.5);
    let scale = font_size / p.profile.cap_height;
    let line_height = p.profile.line_height * font_size;
    let space_advance = p.profile.space_advance * scale;
    let mut strokes: Vec<Vec<Pos2>> = Vec::new();
    let mut joins: Vec<JoinInfo> = Vec::new();
    let mut baseline_y = 0.0_f32;
    let mut word_index = 0usize;

    for (line_index, line) in text.split('\n').enumerate() {
        if line_index > 0 {
            baseline_y -= line_height;
        }
        let mut cur_x = 0.0_f32;
        let mut run: Vec<char> = Vec::new();

        for ch in line.chars() {
            if ch.is_whitespace() {
                if !run.is_empty() {
                    cur_x += place_word(&run, cur_x, baseline_y, p, scale, &mut strokes, &mut joins, word_index);
                    word_index += 1;
                    run.clear();
                }
                cur_x += space_advance;
            } else if profile_has_char(&p.profile, ch) {
                run.push(ch);
            } else {
                if !run.is_empty() {
                    cur_x += place_word(&run, cur_x, baseline_y, p, scale, &mut strokes, &mut joins, word_index);
                    word_index += 1;
                    run.clear();
                }
                cur_x += 0.3 * scale;
            }
        }
        if !run.is_empty() {
            place_word(&run, cur_x, baseline_y, p, scale, &mut strokes, &mut joins, word_index);
        }
    }

    let mut id_map = vec![usize::MAX; strokes.len()];
    let mut compacted = Vec::new();
    for (old_id, points) in strokes.into_iter().enumerate() {
        if points.len() >= 2 {
            id_map[old_id] = compacted.len();
            compacted.push(Polyline { points });
        }
    }
    for join in &mut joins {
        if let Some(old_id) = join.stroke {
            let new_id = id_map.get(old_id).copied().unwrap_or(usize::MAX);
            join.stroke = (new_id != usize::MAX).then_some(new_id);
        }
    }
    (compacted, LayoutReport { joins })
}

#[derive(Debug, Clone, Copy)]
struct PairFit {
    bridge: Option<[[f32; 2]; 10]>,
    delta: f32,
    gap_xh: f32,
    alignment: f32,
    cost: f32,
}

fn stroke_bbox(stroke: &[[f32; 2]]) -> (f32, f32, f32, f32) {
    let mut x0 = f32::MAX;
    let mut x1 = f32::MIN;
    let mut y0 = f32::MAX;
    let mut y1 = f32::MIN;
    for p in stroke {
        x0 = x0.min(p[0]);
        x1 = x1.max(p[0]);
        y0 = y0.min(p[1]);
        y1 = y1.max(p[1]);
    }
    (x0, x1, y0, y1)
}

fn strokes_clear(
    a: &[Vec<[f32; 2]>],
    b: &[Vec<[f32; 2]>],
    shift: f32,
    clearance: f32,
    seam: Option<(usize, usize, [f32; 2])>,
) -> bool {
    for (ia, sa) in a.iter().enumerate() {
        for (ib, sb) in b.iter().enumerate() {
            let contact = seam.filter(|&(i, j, _)| (ia, ib) == (i, j)).map(|(_, _, p)| p);
            if !paths_clear(sa, sb, shift, clearance, contact) {
                return false;
            }
        }
    }
    true
}

fn paths_clear(
    a: &[[f32; 2]], b: &[[f32; 2]], shift: f32, clearance: f32, seam: Option<[f32; 2]>,
) -> bool {
    let separated = |(ax0, ax1, ay0, ay1), (bx0, bx1, by0, by1)| {
        ax0 > bx1 + shift + clearance || bx0 + shift > ax1 + clearance
            || ay0 > by1 + clearance || by0 > ay1 + clearance
    };
    if separated(stroke_bbox(a), stroke_bbox(b)) {
        return true;
    }
    let clearance2 = clearance * clearance;
    let in_seam = |p, center| { let d = sub2(p, center); dot2(d, d) <= 4.0 * clearance2 };
    for aw in a.windows(2) {
        let ab = stroke_bbox(aw);
        for bw in b.windows(2) {
            if separated(ab, stroke_bbox(bw)) {
                continue;
            }
            let [p, q] = [aw[0], aw[1]];
            let [r, s] = [[bw[0][0] + shift, bw[0][1]], [bw[1][0] + shift, bw[1][1]]];
            let cross = |a: [f32; 2], b: [f32; 2]| a[0] * b[1] - a[1] * b[0];
            let opposite = |a, b| (a < 0.0 && b > 0.0) || (a > 0.0 && b < 0.0);
            let pq = sub2(q, p);
            let rs = sub2(s, r);
            if (opposite(cross(pq, sub2(r, p)), cross(pq, sub2(s, p)))
                && opposite(cross(rs, sub2(p, r)), cross(rs, sub2(q, r))))
                || [(p, r, s), (q, r, s), (r, p, q), (s, p, q)]
                    .into_iter().any(|(x, u, v)| {
                        let d = sub2(v, u);
                        let w = sub2(x, u);
                        let t = (dot2(w, d) / dot2(d, d).max(1e-12)).clamp(0.0, 1.0);
                        let gap = [w[0] - t * d[0], w[1] - t * d[1]];
                        // Only the contact points near the cut are exempt, never a crossing.
                        dot2(gap, gap) < clearance2 && !seam.is_some_and(|c| {
                            in_seam(x, c) && in_seam(sub2(x, gap), c)
                        })
                    })
            {
                return false;
            }
        }
    }
    true
}

/// Deterministic pair geometry used by both dynamic programming and drawing.
fn fit_pair(a: &Variant, b: &Variant, x_height: f32) -> PairFit {
    let clearance = CLEARANCE_XH * x_height;
    let exit_stroke = a
        .exit
        .as_ref()
        .and_then(|exit| endpoint_info(&a.strokes, exit.point));
    let entry_stroke = b
        .entry
        .as_ref()
        .and_then(|entry| endpoint_info(&b.strokes, entry.point));
    let steps = ((TUCK_LOCAL + EXTRA_LOCAL) / SHIFT_STEP).round() as i32;
    let mut best_join: Option<PairFit> = None;
    let mut best_lift: Option<f32> = None;

    for k in 0..=steps {
        let delta = -TUCK_LOCAL + k as f32 * SHIFT_STEP;
        let shift = a.width + delta;
        if shift < clearance {
            continue;
        }
        if let (Some(exit), Some(entry), Some((ai, a_start)), Some((bi, b_start))) =
            (&a.exit, &b.entry, exit_stroke, entry_stroke)
        {
            let at = &a.strokes[ai];
            let bt = &b.strokes[bi];
            let e = if a_start { at[0] } else { at[at.len() - 1] };
            let [bx, by] = if b_start { bt[0] } else { bt[bt.len() - 1] };
            let i = [shift + bx, by];
            let (ok, gap_xh, alignment) = join_metrics(
                e[0], e[1], exit.outward, i[0], i[1], entry.inward, x_height,
            );
            let mid = [(e[0] + i[0]) * 0.5, (e[1] + i[1]) * 0.5];
            let seam = (gap_xh <= CLEARANCE_XH).then_some((ai, bi, mid));
            if ok && strokes_clear(&a.strokes, &b.strokes, shift, clearance, seam) {
                let cost = 0.45 * gap_xh
                    + 0.35 * (1.0 - alignment.clamp(-1.0, 1.0))
                    + 0.70 * delta.abs() / x_height
                    + 0.03;
                if best_join.as_ref().is_none_or(|best| cost < best.cost - 1e-6) {
                    let bridge = bridge_points(e, exit.outward, i, entry.inward);
                    if a.strokes.iter().enumerate().all(|(j, s)| {
                        paths_clear(&bridge, s, 0.0, clearance, (j == ai).then_some(e))
                    }) && b.strokes.iter().enumerate().all(|(j, s)| {
                        paths_clear(&bridge, s, shift, clearance, (j == bi).then_some(i))
                    }) {
                        best_join = Some(PairFit {
                            bridge: Some(bridge), delta, gap_xh, alignment, cost,
                        });
                    }
                }
            }
        }
        if delta >= -1e-6 && best_lift.is_none()
            && strokes_clear(&a.strokes, &b.strokes, shift, clearance, None)
        {
            best_lift = Some(delta);
        }
    }

    if let Some(fit) = best_join {
        fit
    } else {
        let mut delta = best_lift.unwrap_or_else(|| {
            let right = a.strokes.iter().map(|s| stroke_bbox(s).1).fold(f32::MIN, f32::max);
            let left = b.strokes.iter().map(|s| stroke_bbox(s).0).fold(f32::MAX, f32::min);
            (right - left + clearance - a.width).max(0.0)
        });
        if delta.abs() < 1e-6
            && a.character().is_some_and(char::is_alphabetic)
            && b.character().is_some_and(char::is_alphabetic)
        {
            // Stop at the first obstruction rather than moving one letter through another.
            let max_tuck = (MAX_LIFT_TUCK_XH * x_height).min(a.width * 0.40);
            for step in 1..=(max_tuck / SHIFT_STEP) as u32 {
                let tuck = step as f32 * SHIFT_STEP;
                if !strokes_clear(&a.strokes, &b.strokes, a.width - tuck, clearance, None) {
                    break;
                }
                delta = -tuck;
            }
        }
        PairFit {
            bridge: None,
            delta,
            gap_xh: 0.0,
            alignment: 0.0,
            cost: LIFT_COST + 0.10 * delta.max(0.0),
        }
    }
}

fn profile_pair(loaded: &LoadedProfile, a: usize, b: usize) -> PairFit {
    let p = &loaded.profile;
    let n = p.variants.len();
    *loaded.fits[a * n + b].get_or_init(|| fit_pair(&p.variants[a], &p.variants[b], p.x_height))
}

fn variation_tie(word_index: usize, char_index: usize, variant: usize) -> u64 {
    let mut x = (word_index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (char_index as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ (variant as u64).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    x & 0xFFFF_FFFF
}

fn vary_word(strokes: &mut [Vec<Pos2>], mut cuts: Vec<f32>, baseline_y: f32, word_index: usize) {
    let sample = |i, channel| 2.0 * (variation_tie(word_index, i, channel) as f32 / u32::MAX as f32) - 1.0;
    let height = 1.0 + GEOMETRY_VARIATION * sample(0, 1);
    let (left, right) = strokes.iter().flatten().fold((f32::INFINITY, f32::NEG_INFINITY), |(l, r), p| {
        (l.min(p.x), r.max(p.x))
    });
    cuts.retain(|&x| x > left && x < right);
    cuts.dedup();
    let mut knots = vec![(left, 0.0)];
    if left < right {
        for (i, x) in cuts.into_iter().chain([right]).enumerate() {
            let (last_x, offset) = *knots.last().unwrap();
            knots.push((x, offset + (x - last_x) * (0.5 * GEOMETRY_VARIATION * sample(i, 2))));
        }
        // Removing the mean strain pins both ink edges without exceeding the variation limit.
        let drift = knots.last().unwrap().1 / (right - left);
        for (x, offset) in &mut knots {
            *offset -= (*x - left) * drift;
        }
        knots.last_mut().unwrap().1 = 0.0;
    }

    for path in strokes.iter_mut().filter(|s| !s.is_empty()) {
        let original = std::mem::take(path);
        path.reserve(original.len());
        let map = |p: Pos2| {
            let i = knots.partition_point(|&(x, _)| x < p.x);
            let offset = if i == 0 { 0.0 } else {
                let (l, a) = knots[i - 1];
                let (r, b) = knots[i];
                a + (b - a) * ((p.x - l) / (r - l))
            };
            pos2(p.x + offset, baseline_y + (p.y - baseline_y) * height)
        };
        path.push(map(original[0]));
        for pair in original.windows(2) {
            let [a, b] = [pair[0], pair[1]];
            let lo = knots.partition_point(|&(x, _)| x <= a.x.min(b.x));
            let hi = knots.partition_point(|&(x, _)| x < a.x.max(b.x));
            // Split at each bend so the same continuous map applies to strokes and bridges.
            for j in lo..hi {
                let (x, offset) = knots[if a.x < b.x { j } else { hi - 1 - (j - lo) }];
                let y = a.y + (b.y - a.y) * ((x - a.x) / (b.x - a.x));
                path.push(pos2(x + offset, baseline_y + (y - baseline_y) * height));
            }
            path.push(map(b));
        }
    }
}

fn choose_variants(chars: &[char], word_index: usize, loaded: &LoadedProfile) -> Option<Vec<usize>> {
    let p = &loaded.profile;
    let candidates: Vec<Vec<usize>> = chars
        .iter()
        .map(|&ch| {
            p.variants
                .iter()
                .enumerate()
                .filter_map(|(i, v)| (v.character() == Some(ch)).then_some(i))
                .collect()
        })
        .collect();
    if candidates.iter().any(Vec::is_empty) {
        return None;
    }
    let n = chars.len();
    let mut dp: Vec<Vec<f32>> = candidates.iter().map(|c| vec![f32::INFINITY; c.len()]).collect();
    let mut tie: Vec<Vec<u64>> = candidates.iter().map(|c| vec![u64::MAX; c.len()]).collect();
    let mut parent: Vec<Vec<usize>> = candidates.iter().map(|c| vec![usize::MAX; c.len()]).collect();

    for (j, &vi) in candidates[0].iter().enumerate() {
        dp[0][j] = boundary_cost(&p.variants[vi], true)
            + position_cost(&p.variants[vi], 0, n);
        tie[0][j] = variation_tie(word_index, 0, vi);
    }
    for i in 1..n {
        for (j, &vi) in candidates[i].iter().enumerate() {
            let cur = &p.variants[vi];
            for (k, &prev_vi) in candidates[i - 1].iter().enumerate() {
                let fit = profile_pair(loaded, prev_vi, vi);
                let total = dp[i - 1][k] + fit.cost + position_cost(cur, i, n);
                let cand_tie = tie[i - 1][k].wrapping_add(variation_tie(word_index, i, vi));
                let close = (total - dp[i][j]).abs() <= VARIATION_TOLERANCE;
                let better = !dp[i][j].is_finite()
                    || total < dp[i][j] - VARIATION_TOLERANCE
                    || (close && cand_tie < tie[i][j]);
                if better {
                    dp[i][j] = total;
                    tie[i][j] = cand_tie;
                    parent[i][j] = k;
                }
            }
        }
    }

    let mut best_j = 0usize;
    let mut best_cost = f32::INFINITY;
    let mut best_tie = u64::MAX;
    for (j, &vi) in candidates[n - 1].iter().enumerate() {
        let total = dp[n - 1][j] + boundary_cost(&p.variants[vi], false);
        let close = (total - best_cost).abs() <= VARIATION_TOLERANCE;
        let better = !best_cost.is_finite()
            || total < best_cost - VARIATION_TOLERANCE
            || (close && tie[n - 1][j] < best_tie);
        if better {
            best_cost = total;
            best_tie = tie[n - 1][j];
            best_j = j;
        }
    }

    let mut chosen = vec![0usize; n];
    chosen[n - 1] = candidates[n - 1][best_j];
    for i in (1..n).rev() {
        best_j = parent[i][best_j];
        chosen[i - 1] = candidates[i - 1][best_j];
    }
    Some(chosen)
}

#[allow(clippy::too_many_arguments)]
fn place_word(
    chars: &[char],
    start_x: f32,
    baseline_y: f32,
    loaded: &LoadedProfile,
    scale: f32,
    strokes: &mut Vec<Vec<Pos2>>,
    joins: &mut Vec<JoinInfo>,
    word_index: usize,
) -> f32 {
    if chars.is_empty() {
        return 0.0;
    }
    let p = &loaded.profile;
    let Some(chosen) = choose_variants(chars, word_index, loaded) else {
        return 0.0;
    };

    let first_word_stroke = strokes.len();
    let mut variation_cuts = Vec::new();
    let mut cursor_x = start_x;
    let mut prev_variant: Option<usize> = None;
    let mut previous_exit: Option<ExitEndpoint> = None;
    let mut previous_char: Option<char> = None;

    for (char_index, &vi) in chosen.iter().enumerate() {
        let ch = chars[char_index];
        let variant = &p.variants[vi];
        let previous_x = cursor_x;
        let mut pair_fit = None;
        if let Some(prev_vi) = prev_variant {
            let prev = &p.variants[prev_vi];
            let fit = profile_pair(loaded, prev_vi, vi);
            cursor_x += (prev.width + fit.delta) * scale;
            pair_fit = Some(fit);
            if previous_char.is_some_and(char::is_alphabetic) && ch.is_alphabetic() {
                variation_cuts.push(cursor_x);
            }
        }

        let first_stroke = strokes.len();
        for stroke in &variant.strokes {
            strokes.push(
                stroke
                    .iter()
                    .map(|[x, y]| pos2(cursor_x + x * scale, baseline_y + y * scale))
                    .collect(),
            );
        }
        let entry_endpoint = variant.entry.as_ref().and_then(|entry| {
            endpoint_info(&variant.strokes, entry.point).map(|(i, at_start)| (i, at_start, entry))
        });
        let exit_endpoint = variant.exit.as_ref().and_then(|exit| {
            endpoint_info(&variant.strokes, exit.point).map(|(i, at_start)| (i, at_start, exit))
        });

        let mut current_exit = None;
        let mut joined = false;
        if let (Some(fit), Some(prev_ch)) = (pair_fit, previous_char) {
            if let (Some(prev), Some((entry_idx, entry_at_start, _)), Some(bridge)) =
                (previous_exit.as_ref(), entry_endpoint.as_ref(), fit.bridge)
            {
                let prev_id = prev.stroke_id;
                let entry_id = first_stroke + *entry_idx;
                if prev.at_start {
                    strokes[prev_id].reverse();
                }
                if !*entry_at_start {
                    strokes[entry_id].reverse();
                }
                let mut merged = std::mem::take(&mut strokes[prev_id]);
                merged.extend(bridge[1..9].iter().map(|[x, y]| {
                    pos2(previous_x + x * scale, baseline_y + y * scale)
                }));
                merged.append(&mut strokes[entry_id]);
                strokes[prev_id] = merged;
                joins.push(JoinInfo {
                    from: prev_ch,
                    to: ch,
                    status: JoinStatus::Joined,
                    stroke: Some(prev_id),
                    gap_xh: fit.gap_xh,
                    alignment: fit.alignment,
                });
                joined = true;
                if let Some((exit_idx, _, _)) = exit_endpoint.as_ref() {
                    if exit_idx == entry_idx {
                        current_exit = Some(ExitEndpoint { stroke_id: prev_id, at_start: false });
                    }
                }
            }
            if !joined {
                let is_letter_pair = prev_ch.is_alphabetic() && ch.is_alphabetic();
                joins.push(JoinInfo {
                    from: prev_ch,
                    to: ch,
                    status: if is_letter_pair && loaded.report_unsupported { JoinStatus::Unsupported } else { JoinStatus::Lift },
                    stroke: None,
                    gap_xh: fit.gap_xh,
                    alignment: fit.alignment,
                });
            }
        }

        if current_exit.is_none() {
            if let Some((exit_idx, exit_at_start, _)) = exit_endpoint.as_ref() {
                current_exit = Some(ExitEndpoint {
                    stroke_id: first_stroke + *exit_idx,
                    at_start: *exit_at_start,
                });
            }
        }
        previous_exit = current_exit;
        previous_char = Some(ch);
        prev_variant = Some(vi);
    }

    if chars.iter().any(|ch| ch.is_alphabetic()) {
        vary_word(&mut strokes[first_word_stroke..], variation_cuts, baseline_y, word_index);
    }
    let last_width = chosen.last().map(|&vi| p.variants[vi].width).unwrap_or(0.0);
    cursor_x - start_x + last_width * scale
}

struct ExitEndpoint {
    stroke_id: usize,
    at_start: bool,
}

fn endpoint_info(strokes: &[Vec<[f32; 2]>], point: [f32; 2]) -> Option<(usize, bool)> {
    let mut best: Option<(f32, usize, bool)> = None;
    for (i, stroke) in strokes.iter().enumerate() {
        if stroke.len() < 2 {
            continue;
        }
        for (at_start, p) in [(true, stroke[0]), (false, *stroke.last().unwrap())] {
            let dist = ((p[0] - point[0]).powi(2) + (p[1] - point[1]).powi(2)).sqrt();
            if dist <= 0.01 && best.map_or(true, |(d, _, _)| dist < d) {
                best = Some((dist, i, at_start));
            }
        }
    }
    best.map(|(_, i, at_start)| (i, at_start))
}

fn boundary_cost(variant: &Variant, start: bool) -> f32 {
    if start {
        if variant.entry.is_some() { 0.55 } else { 0.0 }
    } else if variant.exit.is_some() {
        0.9
    } else {
        0.0
    }
}

fn position_cost(variant: &Variant, index: usize, len: usize) -> f32 {
    let pos = variant.position.as_str();
    if len == 1 {
        return match pos {
            "isolated" => 0.0,
            "initial" | "final" => 0.08,
            _ => 0.2,
        };
    }
    if index == 0 {
        match pos {
            "initial" => 0.0,
            "isolated" => 0.08,
            "medial" => 0.2,
            _ => 0.5,
        }
    } else if index + 1 == len {
        match pos {
            "final" => 0.0,
            "isolated" => 0.08,
            "medial" => 0.25,
            _ => 0.6,
        }
    } else {
        match pos {
            "medial" => 0.0,
            "initial" | "final" => 0.25,
            _ => 0.6,
        }
    }
}

/// Checks whether two connectors may be merged. Near-coincident cut points form
/// a direct join; longer bridges need both tangents to point along the chord.
/// Returns `(compatible, gap_in_x_heights, alignment)`.
fn join_metrics(
    ex: f32,
    ey: f32,
    outward: [f32; 2],
    ix: f32,
    iy: f32,
    inward: [f32; 2],
    x_height: f32,
) -> (bool, f32, f32) {
    let dx = ix - ex;
    let dy = iy - ey;
    let gap = (dx * dx + dy * dy).sqrt();
    let gap_xh = gap / x_height.max(1e-6);
    let out = unit2(outward);
    let into = unit2(inward);
    let tangent_align = dot2(out, into);
    if gap_xh <= DIRECT_JOIN_XH && tangent_align >= MIN_FORWARD {
        return (true, gap_xh, tangent_align);
    }
    let chord = unit2([dx, dy]);
    let out_align = dot2(out, chord);
    let in_align = dot2(into, chord);
    let alignment = out_align.min(in_align);
    let ok = gap_xh <= MAX_BRIDGE_XH && out_align >= MIN_FORWARD && in_align >= MIN_FORWARD;
    (ok, gap_xh, alignment)
}

fn unit2(v: [f32; 2]) -> [f32; 2] {
    let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if len > 1e-6 { [v[0] / len, v[1] / len] } else { [0.0, 0.0] }
}

fn dot2(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn sub2(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn bridge_points(e: [f32; 2], out_dir: [f32; 2], i: [f32; 2], in_dir: [f32; 2]) -> [[f32; 2]; 10] {
    let d = sub2(i, e);
    let handle = dot2(d, d).sqrt() * 0.38;
    let out = unit2(out_dir);
    let into = unit2(in_dir);
    std::array::from_fn(|step| {
        let t = step as f32 / 9.0;
        let u = 1.0 - t;
        std::array::from_fn(|axis| {
            let c1 = e[axis] + out[axis] * handle;
            let c2 = i[axis] - into[axis] * handle;
            u * u * u * e[axis] + 3.0 * u * u * t * c1 + 3.0 * u * t * t * c2 + t * t * t * i[axis]
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_contains_both_demo_phrases() {
        assert!(missing_chars("Witaj, świecie!").is_empty());
        assert!(missing_chars("poczekaj.").is_empty());
        assert!(missing_chars("Witaj Q").contains(&'Q'));
    }

    #[test]
    fn unknown_characters_are_reported_once_in_order() {
        assert_eq!(missing_chars("Witaj qq"), vec!['q']);
    }

    #[test]
    fn renders_finite_strokes_for_target_words() {
        for text in ["Witaj, świecie!", "poczekaj.", "Samochód czeka."] {
            let lines = render_text(text, 14.0);
            assert!(!lines.is_empty(), "expected strokes for {text}");
            assert!(lines.iter().all(|layer| layer.points.len() >= 2));
            assert!(lines.iter().flat_map(|layer| &layer.points).all(|p| p.x.is_finite() && p.y.is_finite()));
        }
    }

    #[test]
    fn unsupported_glyph_is_not_silently_substituted() {
        let with_missing = render_text("Witaj q", 14.0);
        let without_missing = render_text("Witaj ", 14.0);
        let length = |layers: &[Polyline]| layers.iter().map(Polyline::length).sum::<f32>();
        assert!((length(&with_missing) - length(&without_missing)).abs() < 1e-3);
    }

    #[test]
    fn join_compatibility_rejects_long_and_reverse_bridges() {
        // Straight continuation with no gap is always allowed.
        assert!(join_metrics(0.0, 0.0, [1.0, 0.0], 0.0, 0.0, [1.0, 0.0], 0.42).0);
        // A long straight bridge is rejected.
        let (ok, gap_xh, align) = join_metrics(0.0, 0.0, [1.0, 0.0], 0.8, 0.0, [1.0, 0.0], 0.42);
        assert!(!ok && gap_xh > MAX_BRIDGE_XH && align > 0.9);
        // A short bridge pointing backwards is rejected despite fitting the length limit.
        let (ok, gap_xh, align) = join_metrics(0.0, 0.0, [1.0, 0.0], 0.2, 0.0, [-1.0, 0.0], 0.42);
        assert!(!ok && gap_xh <= MAX_BRIDGE_XH && align < 0.0);
        // A moderate gap is allowed only when both connector directions agree.
        assert!(join_metrics(0.0, 0.0, [1.0, 0.0], 0.2, 0.0, [1.0, 0.0], 0.42).0);
        // Even a very short bridge must not double back.
        let (ok, gap_xh, _) = join_metrics(0.0, 0.0, [1.0, 0.0], 0.01, 0.0, [-1.0, 0.0], 0.42);
        assert!(!ok && gap_xh < CLEARANCE_XH);
    }

    #[test]
    fn target_phrases_keep_safe_joins_and_report_unsupported_pairs() {
        let (strokes, report) = render_layout("poczekaj.", 14.0);
        assert!(report.unsupported_joins().contains(&('o', 'c')));
        for pair in [('c', 'z'), ('z', 'e'), ('e', 'k'), ('k', 'a'), ('a', 'j')] {
            let join = report
                .joins
                .iter()
                .find(|j| (j.from, j.to) == pair)
                .unwrap_or_else(|| panic!("missing join {pair:?}"));
            assert_eq!(join.status, JoinStatus::Joined, "pair {pair:?} should be joined");
            let sid = join.stroke.expect("joined pair must point at one merged polyline");
            assert!(strokes[sid].points.len() >= 4, "merged stroke {sid} for {pair:?} must contain both glyphs");
        }

        let (_, report) = render_layout("Witaj, świecie!", 14.0);
        assert!(report.unsupported_joins().contains(&('W', 'i')));
        assert_eq!(report.joins.iter().filter(|j| (j.from, j.to) == ('i', 'e') && j.status == JoinStatus::Joined).count(), 2);
        // Punctuation is separate even without a space.
        let last = report.joins.last().unwrap();
        assert_eq!((last.from, last.to), ('e', '!'));
        assert_eq!(last.status, JoinStatus::Lift);
    }

    #[test]
    fn incompatible_pair_is_reported_and_not_merged() {
        let (strokes, report) = render_layout("Wo", 14.0);
        let join = report.joins.iter().find(|j| (j.from, j.to) == ('W', 'o')).unwrap();
        assert_eq!(join.status, JoinStatus::Unsupported);
        assert!(join.stroke.is_none());
        assert_eq!(report.unsupported_joins(), vec![('W', 'o')]);
        assert_eq!(strokes.len(), render_text("W o", 14.0).len());
    }

    #[test]
    fn profile_has_real_alternative_forms_from_scan() {
        for (ch, position, source) in [
            ('w', "initial", "wody"),
            ('j', "initial", "jesienią"),
            ('j', "medial", "przyjaciółka"),
            ('i', "medial", "kupiliśmy"),
        ] {
            let found = profile().variants.iter().any(|v| {
                v.character() == Some(ch) && v.position == position && v.source.contains(source)
            });
            assert!(found, "missing real variant {ch} {position} from {source}");
        }
    }

    fn variant_index(ch: char, position: &str, source: &str) -> usize {
        profile()
            .variants
            .iter()
            .position(|v| v.character() == Some(ch) && v.position == position && v.source.contains(source))
            .unwrap_or_else(|| panic!("missing variant {ch} {position} {source}"))
    }

    #[test]
    fn compact_fit_allows_overhang_but_blocks_collisions() {
        let p = profile();
        let clearance = CLEARANCE_XH * p.x_height;
        let down = [[0.0, 0.0], [1.0, 1.0]];
        let crossing = [[0.0, 1.0], [1.0, 0.0]];
        assert!(!paths_clear(&down, &crossing, 0.0, clearance, Some([0.0, 0.0])));
        assert!(paths_clear(&down, &down, 0.25, clearance, None));
        let o = &p.variants[variant_index('o', "isolated", "Jutro")];
        let c = &p.variants[variant_index('c', "initial", "czeka")];
        let blocked = fit_pair(o, c, p.x_height);
        assert!(blocked.bridge.is_none());
        assert!(strokes_clear(&o.strokes, &c.strokes, o.width + blocked.delta, clearance, None));
    }

    #[test]
    fn tucks_separate_letters_without_touching_or_tucking_punctuation() {
        let p = profile();
        let o = &p.variants[variant_index('o', "isolated", "Jutro")];
        let s = &p.variants[variant_index('s', "initial", "się")];
        let fit = fit_pair(o, s, p.x_height);
        let clearance = CLEARANCE_XH * p.x_height;
        assert!(fit.bridge.is_none() && fit.delta < 0.0);
        assert!(strokes_clear(&o.strokes, &s.strokes, o.width + fit.delta, clearance, None));
        let period = &p.variants[variant_index('.', "isolated", ".")];
        assert!(fit_pair(o, period, p.x_height).delta >= -1e-6);
    }

    #[test]
    fn bridge_cannot_cross_another_stroke() {
        let a = Variant {
            ch: "a".into(), position: "medial".into(), source: "test".into(), width: 0.6,
            strokes: vec![vec![[-0.4, 0.0], [0.0, 0.0]], vec![[0.18, -0.5], [0.18, 0.5]]],
            entry: None,
            exit: Some(Exit { point: [0.0, 0.0], outward: [1.0, 0.0] }),
        };
        let b = Variant {
            ch: "b".into(), position: "medial".into(), source: "test".into(), width: 0.4,
            strokes: vec![vec![[0.0, 0.0], [0.4, 0.0]]],
            entry: Some(Entry { point: [0.0, 0.0], inward: [1.0, 0.0] }),
            exit: None,
        };
        assert!(strokes_clear(&a.strokes, &b.strokes, a.width, 0.12, None));
        assert!(fit_pair(&a, &b, 1.0).bridge.is_none());
        let mut a = a;
        a.strokes.pop();
        assert!(fit_pair(&a, &b, 1.0).bridge.is_some());
    }

    #[test]
    fn scanned_i_leaves_room_for_e_and_keeps_its_dot() {
        let p = profile();
        let i = variant_index('i', "medial", "kupiliśmy");
        let e = variant_index('e', "medial", "czeka");
        let fit = profile_pair(embedded_loaded(), i, e);
        assert!(fit.bridge.is_some());
        let i = &p.variants[i];
        let e = &p.variants[e];
        let step = i.width + fit.delta;
        assert!(step >= 0.6 * p.x_height, "the i stem must not collapse into the loop of e");
        let clearance = CLEARANCE_XH * p.x_height;
        assert!(paths_clear(&i.strokes[0], &e.strokes[0], step, clearance, None));
        assert!(paths_clear(&i.strokes[1], &e.strokes[0], step, clearance, None));
        let (strokes, report) = render_layout("ie", 14.0);
        assert_eq!(report.joins[0].status, JoinStatus::Joined);
        assert_eq!(strokes.len(), 2, "the i dot stays off the joined polyline");
    }

    #[test]
    fn word_variation_is_bounded_and_keeps_paths_continuous() {
        let original = vec![vec![pos2(0.0, 0.0), pos2(10.0, 5.0), pos2(0.0, 10.0)], vec![]];
        let mut varied = original.clone();
        vary_word(&mut varied, vec![3.0, 7.0], 0.0, 1);
        assert!(varied[1].is_empty());
        let xs: Vec<_> = varied[0].iter().map(|p| p.x).collect();
        assert_eq!((xs[0], xs[3], xs[6]), (0.0, 10.0, 0.0));
        assert_eq!(&xs[1..3], &[xs[5], xs[4]]);
        assert_ne!(&xs[1..3], &[3.0, 7.0]);
        for (warped, original) in xs[..4].windows(2).zip([3.0, 4.0, 3.0]) {
            assert!(((warped[1] - warped[0]) / original - 1.0).abs() <= GEOMETRY_VARIATION + 1e-6);
        }
        assert!((varied[0][6].y / 10.0 - 1.0).abs() <= GEOMETRY_VARIATION + 1e-6);
    }

    #[test]
    fn scanned_variants_are_reproducible() {
        let text = "i Wiesz, świecie!\ni Wiesz, świecie!";
        let a = render_text(text, 14.0);
        let b = render_text(text, 14.0);
        let points = |lines: &[Polyline]| lines.iter().map(|l| l.points.clone()).collect::<Vec<_>>();
        assert_eq!(points(&a), points(&b));
    }

    #[test]
    fn gcode_has_one_pen_lift_per_joined_polyline() {
        use crate::config::PrinterProfile;
        use crate::gcode::generator::GcodeGenerator;

        let profile = PrinterProfile::anycubic_kobra_1();
        let polylines = render_text("poczekaj.", 14.0);
        let gcode = GcodeGenerator::generate_with_multipass(&polylines, &profile, 1);
        assert_eq!(gcode.matches("; pen down").count(), polylines.len());
        assert_eq!(gcode.matches("; pen up").count(), polylines.len());
        // Every polyline, including unsupported letter pairs, gets one pen down/up pair.
    }

    #[test]
    fn scanned_a_is_one_stroke() {
        let variants: Vec<_> = profile().variants.iter().filter(|v| v.character() == Some('a')).collect();
        assert!(variants.iter().any(|v| v.position == "isolated"));
        assert!(variants.iter().any(|v| v.position == "medial" && v.entry.is_some() && v.exit.is_some()));
        assert!(variants.iter().all(|v| v.strokes.len() == 1));
        assert_eq!(render_text("a", 14.0).len(), 1);
    }

    #[test]
    fn profile_capitals_match_w_cap_height() {
        let p = profile();
        let target = p.cap_height;
        for v in &p.variants {
            let Some(ch) = v.character() else { continue };
            if !ch.is_uppercase() {
                continue;
            }
            let ys = v.strokes.iter().flatten().map(|pt| pt[1]);
            let min_y = ys.clone().fold(f32::INFINITY, f32::min);
            let max_y = ys.fold(f32::NEG_INFINITY, f32::max);
            assert!((max_y - min_y - target).abs() < 0.005, "{ch}: height {}", max_y - min_y);
            assert!(min_y.abs() < 0.005, "{ch}: baseline {}", min_y);
        }
    }

    #[test]
    fn profile_covers_the_complete_polish_worksheet_alphabet() {
        let all = "AĄBCĆDEĘFGHIJKLŁMNŃOÓPRSŚTUWYZŹŻaąbcćdeęfghijklłmnńoóprsśtuwyzźż0123456789.,!?;:-";
        assert!(missing_chars(all).is_empty(), "missing: {:?}", missing_chars(all));
        assert_eq!(missing_chars("Q"), vec!['Q']);
    }

    #[test]
    fn renders_all_native_polish_lowercase_letters() {
        let alphabet = "aąbcćdeęfghijklłmnńoóprsśtuwyzźż";
        assert!(missing_chars(alphabet).is_empty());
        for ch in alphabet.chars().chain("CDGJPSW".chars()) {
            let strokes = render_text(&ch.to_string(), 14.0);
            assert!(!strokes.is_empty(), "missing strokes for {ch}");
            assert!(strokes.iter().all(|s| s.length() > 0.0), "empty stroke in {ch}");
        }
    }

    #[test]
    fn export_readability_review() {
        use std::{fmt::Write, path::Path};

        let Ok(dir) = std::env::var("HANDWRITING_REVIEW_DIR") else { return };
        let sentences = "Wiesz, co jesz i co pijesz!\nWiesz, co czujesz i co powiesz!\nWiesz, kto to kupi i kto to zje!\nWiesz, jak to jest i co czujesz!\nWiesz, co tu jest i kto tu czeka!";
        for (name, text) in [
            ("witaj_swiecie", "Witaj, świecie!"), ("poczekaj", "poczekaj."),
            ("sentences", sentences),
            ("readability", "świecie\nWiesz,\npoczekaj."),
            ("alphabet", "a ą b c ć d e ę f g h i j\nk l ł m n ń o ó p r s ś\nt u w y z ź ż C D G J P S W"),
            ("coverage", "Samochód czeka.\nCzesia czeka na przystanku.\nJutro będzie padać.\nPóźną jesienią Grześ czyta.\nWsiadam do pociągu, a Dżem z wiśni pachnie."),
            ("remaining", "Tak, Krysia ma 8:30? 24679.\nNa Żółtym: 015? 24679."),
            ("full_alphabet", "AĄBCĆDEĘFGHIJKLŁMNŃOÓPRSŚTUWYZŹŻ\n0123456789 .,!?;:-"),
            ("a", "a"),
            ("czeka", "czeka"), ("posluchaj", "posłuchaj"), ("schowal", "schował"),
        ] {
            let (strokes, report) = render_layout(text, 20.0);
            let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
            for p in strokes.iter().flat_map(|s| &s.points) {
                (x0, x1, y0, y1) = (x0.min(p.x), x1.max(p.x), y0.min(p.y), y1.max(p.y));
            }
            let (w, h) = (x1 - x0 + 6.0, y1 - y0 + 6.0);
            let mut svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.3}mm\" height=\"{h:.3}mm\" viewBox=\"0 0 {w:.3} {h:.3}\"><rect width=\"100%\" height=\"100%\" fill=\"white\"/><g fill=\"none\" stroke=\"#111\" stroke-width=\"0.4\" stroke-linecap=\"round\" stroke-linejoin=\"round\">\n");
            for stroke in &strokes {
                svg.push_str("<polyline points=\"");
                for p in &stroke.points {
                    write!(svg, "{:.3},{:.3} ", p.x - x0 + 3.0, y1 - p.y + 3.0).unwrap();
                }
                svg.push_str("\"/>\n");
            }
            svg.push_str("</g></svg>");
            std::fs::write(Path::new(&dir).join(format!("{name}.svg")), svg).unwrap();
            eprintln!("{name}: {} paths, {:?}", strokes.len(), report.unsupported_joins());
        }
    }
}
