use egui::{Color32, ColorImage, Context, Pos2, Rect, Stroke, TextureHandle, Vec2};
use image::{GenericImageView, ImageReader, Rgba, RgbaImage};
use nalgebra::{Matrix3, Vector3};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetPreset {
    A4,
    A5,
    Letter,
    Custom,
}

impl SheetPreset {
    pub const ALL: [Self; 4] = [Self::A4, Self::A5, Self::Letter, Self::Custom];

    pub fn name(self) -> &'static str {
        match self {
            Self::A4 => "A4",
            Self::A5 => "A5",
            Self::Letter => "Letter",
            Self::Custom => "Custom",
        }
    }

    pub fn dimensions_mm(self) -> Option<(f32, f32)> {
        match self {
            Self::A4 => Some((210.0, 297.0)),
            Self::A5 => Some((148.0, 210.0)),
            Self::Letter => Some((215.9, 279.4)),
            Self::Custom => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppMode {
    Calibration, // 4-point perspective setup
    BedView,     // Working bed view with rectified photo & grid
}

pub struct PerspectiveCalibration {
    /// Bed corners in normalized image coordinates [0.0 .. 1.0]:
    /// 0: Bottom-Left, 1: Bottom-Right, 2: Top-Right, 3: Top-Left
    pub points_norm: [Pos2; 4],
    /// Physical sheet corners in the same normalized image coordinates.
    pub sheet_points_norm: [Pos2; 4],
    pub active_point_idx: Option<usize>,
    pub active_sheet_point_idx: Option<usize>,
    pub sheet_preset: SheetPreset,
    pub sheet_width_mm: f32,
    pub sheet_height_mm: f32,

    // Loaded raw image
    pub raw_image: Option<RgbaImage>,
    pub image_width: u32,
    pub image_height: u32,

    // Textures for egui
    pub original_texture: Option<TextureHandle>,
    pub rectified_texture: Option<TextureHandle>,

    // Calibration state
    pub homography_matrix: Option<Matrix3<f64>>,
    pub is_rectified: bool,
    pub photo_opacity: f32, // 0.0 to 1.0
}

impl Default for PerspectiveCalibration {
    fn default() -> Self {
        Self {
            points_norm: [
                Pos2::new(0.1, 0.9), // BL
                Pos2::new(0.9, 0.9), // BR
                Pos2::new(0.9, 0.1), // TR
                Pos2::new(0.1, 0.1), // TL
            ],
            sheet_points_norm: [
                Pos2::new(0.23, 0.82), // BL
                Pos2::new(0.77, 0.82), // BR
                Pos2::new(0.77, 0.18), // TR
                Pos2::new(0.23, 0.18), // TL
            ],
            active_point_idx: None,
            active_sheet_point_idx: None,
            sheet_preset: SheetPreset::A4,
            sheet_width_mm: 210.0,
            sheet_height_mm: 297.0,
            raw_image: None,
            image_width: 0,
            image_height: 0,
            original_texture: None,
            rectified_texture: None,
            homography_matrix: None,
            is_rectified: false,
            photo_opacity: 0.85,
        }
    }
}

impl PerspectiveCalibration {
    pub fn load_image_from_path(&mut self, path: &Path, ctx: &Context) -> Result<(), Box<dyn std::error::Error>> {
        let reader = ImageReader::open(path)?.with_guessed_format()?;
        let dyn_img = reader.decode()?;
        
        // Resize down if photo is gigantic (> 2400px on long edge) for UI smoothness
        let (w, h) = dyn_img.dimensions();
        let max_dim = 2400;
        let dyn_img = if w > max_dim || h > max_dim {
            dyn_img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
        } else {
            dyn_img
        };

        let rgba = dyn_img.to_rgba8();
        let (width, height) = rgba.dimensions();

        // Build egui ColorImage
        let pixels = rgba.as_raw();
        let color_image = ColorImage::from_rgba_unmultiplied(
            [width as usize, height as usize],
            pixels,
        );

        let texture = ctx.load_texture("bed_photo_original", color_image, egui::TextureOptions::LINEAR);

        self.raw_image = Some(rgba);
        self.image_width = width;
        self.image_height = height;
        self.original_texture = Some(texture);
        self.rectified_texture = None;
        self.is_rectified = false;

        // Reset default corners near edges
        self.points_norm = [
            Pos2::new(0.15, 0.85), // BL
            Pos2::new(0.85, 0.85), // BR
            Pos2::new(0.85, 0.15), // TR
            Pos2::new(0.15, 0.15), // TL
        ];
        self.reset_sheet_corners();

        Ok(())
    }

    /// Reset bed control points near the image corners.
    pub fn reset_corners(&mut self) {
        self.points_norm = [
            Pos2::new(0.05, 0.95), // BL
            Pos2::new(0.95, 0.95), // BR
            Pos2::new(0.95, 0.05), // TR
            Pos2::new(0.05, 0.05), // TL
        ];
    }

    /// Reset sheet control points to a centered physical sheet inside the bed.
    pub fn reset_sheet_corners(&mut self) {
        let (x0, x1, y0, y1) = (0.23, 0.77, 0.82, 0.18);
        self.sheet_points_norm = [
            Pos2::new(x0, y0),
            Pos2::new(x1, y0),
            Pos2::new(x1, y1),
            Pos2::new(x0, y1),
        ];
    }

    pub fn apply_sheet_preset(&mut self, preset: SheetPreset) {
        self.sheet_preset = preset;
        if let Some((w, h)) = preset.dimensions_mm() {
            self.sheet_width_mm = w;
            self.sheet_height_mm = h;
        }
    }

    pub fn swap_sheet_orientation(&mut self) {
        std::mem::swap(&mut self.sheet_width_mm, &mut self.sheet_height_mm);
        self.sheet_preset = SheetPreset::Custom;
    }

    /// Compute 3x3 homography matrix mapping normalized image coords to bed mm coords
    pub fn compute_homography(&mut self, bed_width: f64, bed_height: f64) -> Option<Matrix3<f64>> {
        let (dst_w, dst_h) = (bed_width, bed_height);

        let dst = [
            (0.0, 0.0),       // BL
            (dst_w, 0.0),     // BR
            (dst_w, dst_h),   // TR
            (0.0, dst_h),     // TL
        ];

        let src = [
            (self.points_norm[0].x as f64, self.points_norm[0].y as f64),
            (self.points_norm[1].x as f64, self.points_norm[1].y as f64),
            (self.points_norm[2].x as f64, self.points_norm[2].y as f64),
            (self.points_norm[3].x as f64, self.points_norm[3].y as f64),
        ];

        let mut a = nalgebra::DMatrix::<f64>::zeros(8, 8);
        let mut b = nalgebra::DVector::<f64>::zeros(8);

        for i in 0..4 {
            let (sx, sy) = src[i];
            let (dx, dy) = dst[i];

            a[(2 * i, 0)] = sx;
            a[(2 * i, 1)] = sy;
            a[(2 * i, 2)] = 1.0;
            a[(2 * i, 6)] = -dx * sx;
            a[(2 * i, 7)] = -dx * sy;
            b[2 * i] = dx;

            a[(2 * i + 1, 3)] = sx;
            a[(2 * i + 1, 4)] = sy;
            a[(2 * i + 1, 5)] = 1.0;
            a[(2 * i + 1, 6)] = -dy * sx;
            a[(2 * i + 1, 7)] = -dy * sy;
            b[2 * i + 1] = dy;
        }

        let decomp = a.lu();
        if let Some(h_vec) = decomp.solve(&b) {
            let h = Matrix3::new(
                h_vec[0], h_vec[1], h_vec[2],
                h_vec[3], h_vec[4], h_vec[5],
                h_vec[6], h_vec[7], 1.0,
            );
            self.homography_matrix = Some(h);
            Some(h)
        } else {
            None
        }
    }

    /// Perform rectification (unwarping) using inverse homography and bilinear interpolation
    pub fn rectify(&mut self, ctx: &Context, bed_width: f64, bed_height: f64) -> Result<(), String> {
        if self.raw_image.is_none() {
            return Err("No photo loaded to calibrate".to_string());
        }

        let h_matrix = match self.compute_homography(bed_width, bed_height) {
            Some(h) => h,
            None => return Err("Failed to solve homography matrix (singular points)".to_string()),
        };

        // Inverse homography maps (dst_x_mm, dst_y_mm) -> (norm_src_x, norm_src_y)
        let h_inv = match h_matrix.try_inverse() {
            Some(inv) => inv,
            None => return Err("Homography matrix is not invertible".to_string()),
        };

        let raw = self.raw_image.as_ref().unwrap();

        let (target_w, target_h) = (bed_width.max(10.0), bed_height.max(10.0));

        // Resolution for rectified bed texture (e.g. ~4-5 pixels per mm)
        let out_w = 1200u32;
        let out_h = ((1200.0 * (target_h / target_w)).round() as u32).clamp(400, 2400);

        let mut out_img = RgbaImage::new(out_w, out_h);
        let src_w = self.image_width as f64;
        let src_h = self.image_height as f64;

        for out_y in 0..out_h {
            // Note: in bed coordinates, Y=0 is bottom, but in image texture Y=0 is top.
            // So dst_y_mm goes from 0 at bottom to target_h at top:
            let dst_y_mm = ((out_h - 1 - out_y) as f64 / (out_h - 1) as f64) * target_h;

            for out_x in 0..out_w {
                let dst_x_mm = (out_x as f64 / (out_w - 1) as f64) * target_w;

                let pt = Vector3::new(dst_x_mm, dst_y_mm, 1.0);
                let src_proj = h_inv * pt;
                if src_proj.z.abs() < 1e-9 {
                    continue;
                }

                let norm_u = src_proj.x / src_proj.z;
                let norm_v = src_proj.y / src_proj.z;

                if norm_u >= 0.0 && norm_u <= 1.0 && norm_v >= 0.0 && norm_v <= 1.0 {
                    // Bilinear interpolation
                    let px = norm_u * (src_w - 1.0);
                    let py = norm_v * (src_h - 1.0);

                    let x0 = px.floor() as u32;
                    let x1 = (x0 + 1).min(self.image_width - 1);
                    let y0 = py.floor() as u32;
                    let y1 = (y0 + 1).min(self.image_height - 1);

                    let fx = (px - x0 as f64) as f32;
                    let fy = (py - y0 as f64) as f32;

                    let c00 = raw.get_pixel(x0, y0);
                    let c10 = raw.get_pixel(x1, y0);
                    let c01 = raw.get_pixel(x0, y1);
                    let c11 = raw.get_pixel(x1, y1);

                    let mut sampled = [0u8; 4];
                    for c in 0..4 {
                        let top = (c00[c] as f32) * (1.0 - fx) + (c10[c] as f32) * fx;
                        let bot = (c01[c] as f32) * (1.0 - fx) + (c11[c] as f32) * fx;
                        sampled[c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
                    }

                    out_img.put_pixel(out_x, out_y, Rgba(sampled));
                } else {
                    out_img.put_pixel(out_x, out_y, Rgba([20, 24, 30, 255]));
                }
            }
        }

        // Upload to egui GPU texture
        let color_img = ColorImage::from_rgba_unmultiplied(
            [out_w as usize, out_h as usize],
            out_img.as_raw(),
        );

        let tex = ctx.load_texture("bed_photo_rectified", color_img, egui::TextureOptions::LINEAR);
        self.rectified_texture = Some(tex);
        self.is_rectified = true;

        Ok(())
    }

    /// Projects the four sheet corners from the photo into bed millimeters.
    pub fn sheet_corners_bed(&self) -> Option<[Pos2; 4]> {
        let h = self.homography_matrix.as_ref()?;
        let mut out = [Pos2::ZERO; 4];
        for (i, p) in self.sheet_points_norm.iter().enumerate() {
            let v = h * Vector3::new(p.x as f64, p.y as f64, 1.0);
            if v.z.abs() < 1e-9 {
                return None;
            }
            out[i] = Pos2::new((v.x / v.z) as f32, (v.y / v.z) as f32);
        }
        Some(out)
    }

    /// Maps physical sheet millimeters to bed millimeters using the sheet quad.
    pub fn sheet_to_bed(&self, x_mm: f32, y_mm: f32) -> Option<Pos2> {
        let c = self.sheet_corners_bed()?;
        let w = self.sheet_width_mm.max(1.0);
        let h = self.sheet_height_mm.max(1.0);
        let u = x_mm / w;
        let v = y_mm / h;
        let lerp = |a: Pos2, b: Pos2, t: f32| Pos2::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
        let bottom = lerp(c[0], c[1], u);
        let top = lerp(c[3], c[2], u);
        Some(lerp(bottom, top, v))
    }

    /// Rotation of the sheet's left-to-right axis in bed degrees.
    pub fn sheet_rotation_deg(&self) -> f32 {
        let Some(c) = self.sheet_corners_bed() else { return 0.0 };
        let dx = c[1].x - c[0].x;
        let dy = c[1].y - c[0].y;
        if dx.abs() + dy.abs() < 1e-6 { 0.0 } else { dy.atan2(dx).to_degrees() }
    }

    /// Sheet-local notebook rules (horizontal baselines + left margin rule) in bed mm.
    pub fn notebook_lines_bed(
        &self,
        line_spacing_mm: f32,
        margin_left_mm: f32,
        margin_right_mm: f32,
        margin_top_mm: f32,
        margin_bottom_mm: f32,
    ) -> Vec<[Pos2; 2]> {
        let w = self.sheet_width_mm.max(1.0);
        let h = self.sheet_height_mm.max(1.0);
        let spacing = line_spacing_mm.max(2.0);
        let left = margin_left_mm.clamp(0.0, (w - 5.0).max(0.0));
        let right = (w - margin_right_mm).max(left + 5.0).min(w);
        let top = (h - margin_top_mm).max(0.0);
        let bottom = margin_bottom_mm.clamp(0.0, (h - 5.0).max(0.0));
        let mut lines = Vec::new();
        let mut y = top - spacing;
        while y >= bottom - 0.01 {
            if let (Some(a), Some(b)) = (self.sheet_to_bed(left, y), self.sheet_to_bed(right, y)) {
                lines.push([a, b]);
            }
            y -= spacing;
        }
        if let (Some(a), Some(b)) = (self.sheet_to_bed(left, bottom), self.sheet_to_bed(left, top)) {
            lines.push([a, b]);
        }
        lines
    }

    /// Render calibration view (image with draggable handles)
    pub fn render_calibration_editor(
        &mut self,
        ui: &mut egui::Ui,
        canvas_rect: Rect,
    ) {
        let painter = ui.painter_at(canvas_rect);

        // Fill background: #121214
        painter.rect_filled(canvas_rect, 0.0, Color32::from_rgb(18, 18, 20));

        let tex = match &self.original_texture {
            Some(t) => t,
            None => {
                painter.text(
                    canvas_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Фотография стола не загружена.\nНажмите 'Загрузить фото' на панели справа.",
                    egui::FontId::proportional(15.0),
                    Color32::from_rgb(161, 161, 170),
                );
                return;
            }
        };

        // Compute aspect-fit rect for the photo inside canvas
        let img_w = self.image_width as f32;
        let img_h = self.image_height as f32;
        let scale = ((canvas_rect.width() - 40.0) / img_w)
            .min((canvas_rect.height() - 40.0) / img_h)
            .max(0.01);

        let draw_size = Vec2::new(img_w * scale, img_h * scale);
        let img_rect = Rect::from_center_size(canvas_rect.center(), draw_size);

        // Draw photo
        painter.image(
            tex.id(),
            img_rect,
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );

        // Map normalized points to screen
        let to_screen = |norm: Pos2| -> Pos2 {
            Pos2::new(
                img_rect.min.x + norm.x * img_rect.width(),
                img_rect.min.y + norm.y * img_rect.height(),
            )
        };

        let bed_pts: [Pos2; 4] = [
            to_screen(self.points_norm[0]),
            to_screen(self.points_norm[1]),
            to_screen(self.points_norm[2]),
            to_screen(self.points_norm[3]),
        ];
        let sheet_pts: [Pos2; 4] = [
            to_screen(self.sheet_points_norm[0]),
            to_screen(self.sheet_points_norm[1]),
            to_screen(self.sheet_points_norm[2]),
            to_screen(self.sheet_points_norm[3]),
        ];

        let bed_stroke = egui::Stroke::new(1.5_f32, Color32::from_rgb(59, 130, 246));
        let sheet_stroke = egui::Stroke::new(2.0_f32, Color32::from_rgb(16, 185, 129));
        for i in 0..4 {
            let next = (i + 1) % 4;
            painter.line_segment([bed_pts[i], bed_pts[next]], bed_stroke);
            painter.line_segment([sheet_pts[i], sheet_pts[next]], sheet_stroke);
        }

        let handle_radius = 12.0;
        let sheet_radius = 9.0;
        let bed_labels = [
            ("1: BL", Color32::from_rgb(239, 68, 68)),
            ("2: BR", Color32::from_rgb(245, 158, 11)),
            ("3: TR", Color32::from_rgb(16, 185, 129)),
            ("4: TL", Color32::from_rgb(59, 130, 246)),
        ];
        let sheet_labels = [
            ("Sheet BL", Color32::from_rgb(20, 184, 166)),
            ("Sheet BR", Color32::from_rgb(20, 184, 166)),
            ("Sheet TR", Color32::from_rgb(20, 184, 166)),
            ("Sheet TL", Color32::from_rgb(20, 184, 166)),
        ];

        let mouse_pos = ui.input(|i| i.pointer.interact_pos());
        let pointer_down = ui.input(|i| i.pointer.primary_down());

        if pointer_down {
            if let Some(active) = self.active_sheet_point_idx {
                if let Some(m_pos) = mouse_pos {
                    let norm_x = ((m_pos.x - img_rect.min.x) / img_rect.width()).clamp(0.0, 1.0);
                    let norm_y = ((m_pos.y - img_rect.min.y) / img_rect.height()).clamp(0.0, 1.0);
                    self.sheet_points_norm[active] = Pos2::new(norm_x, norm_y);
                }
            } else if let Some(active) = self.active_point_idx {
                if let Some(m_pos) = mouse_pos {
                    let norm_x = ((m_pos.x - img_rect.min.x) / img_rect.width()).clamp(0.0, 1.0);
                    let norm_y = ((m_pos.y - img_rect.min.y) / img_rect.height()).clamp(0.0, 1.0);
                    self.points_norm[active] = Pos2::new(norm_x, norm_y);
                }
            } else if let Some(m_pos) = mouse_pos {
                let mut nearest: Option<(f32, bool, usize)> = None;
                for (idx, &pt) in bed_pts.iter().enumerate() {
                    let d = pt.distance(m_pos);
                    if d <= handle_radius * 1.5 && nearest.is_none_or(|(best, _, _)| d < best) {
                        nearest = Some((d, false, idx));
                    }
                }
                for (idx, &pt) in sheet_pts.iter().enumerate() {
                    let d = pt.distance(m_pos);
                    if d <= sheet_radius * 1.6 && nearest.is_none_or(|(best, _, _)| d < best) {
                        nearest = Some((d, true, idx));
                    }
                }
                if let Some((_, is_sheet, idx)) = nearest {
                    if is_sheet {
                        self.active_sheet_point_idx = Some(idx);
                    } else {
                        self.active_point_idx = Some(idx);
                    }
                }
            }
        } else {
            self.active_point_idx = None;
            self.active_sheet_point_idx = None;
        }

        let draw_handle = |pt: Pos2, radius: f32, col: Color32, label: &str, active: bool, label_dy: f32| {
            let is_hovered = mouse_pos.is_some_and(|m| m.distance(pt) <= radius * 1.5);
            let r = if active || is_hovered { radius + 3.0 } else { radius };
            let border = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 200);
            let dot = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 180);
            painter.circle_stroke(pt, r, egui::Stroke::new(1.5_f32, border));
            painter.circle_filled(pt, (r - 2.0).max(1.0), Color32::from_rgba_unmultiplied(24, 24, 27, 80));
            painter.circle_filled(pt, 3.0, dot);
            let label_pos = pt + Vec2::new(16.0, label_dy);
            let label_rect = Rect::from_min_size(label_pos + Vec2::new(-4.0, -2.0), Vec2::new(72.0, 18.0));
            painter.rect_filled(label_rect, 4.0, Color32::from_rgba_unmultiplied(39, 39, 42, 140));
            painter.rect_stroke(label_rect, 4.0, Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(63, 63, 70, 160)));
            painter.text(
                label_pos,
                egui::Align2::LEFT_TOP,
                label,
                egui::FontId::monospace(10.0),
                Color32::from_rgba_unmultiplied(244, 244, 245, 220),
            );
        };

        for i in 0..4 {
            draw_handle(
                bed_pts[i],
                handle_radius,
                bed_labels[i].1,
                bed_labels[i].0,
                self.active_point_idx == Some(i),
                -10.0,
            );
        }
        for i in 0..4 {
            draw_handle(
                sheet_pts[i],
                sheet_radius,
                sheet_labels[i].1,
                sheet_labels[i].0,
                self.active_sheet_point_idx == Some(i),
                12.0,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_presets_and_projection_follow_bed_homography() {
        let mut cal = PerspectiveCalibration::default();
        cal.apply_sheet_preset(SheetPreset::A5);
        assert_eq!((cal.sheet_width_mm, cal.sheet_height_mm), (148.0, 210.0));
        cal.swap_sheet_orientation();
        assert_eq!((cal.sheet_width_mm, cal.sheet_height_mm), (210.0, 148.0));
        assert_eq!(cal.sheet_preset, SheetPreset::Custom);

        // Identity-like image->bed mapping: image bottom row is bed Y=0.
        cal.points_norm = [
            Pos2::new(0.0, 1.0),
            Pos2::new(1.0, 1.0),
            Pos2::new(1.0, 0.0),
            Pos2::new(0.0, 0.0),
        ];
        cal.sheet_points_norm = [
            Pos2::new(0.25, 0.75),
            Pos2::new(0.75, 0.75),
            Pos2::new(0.75, 0.25),
            Pos2::new(0.25, 0.25),
        ];
        assert!(cal.compute_homography(200.0, 200.0).is_some());
        let corners = cal.sheet_corners_bed().expect("sheet corners");
        assert!((corners[0].x - 50.0).abs() < 1e-3 && (corners[0].y - 50.0).abs() < 1e-3);
        assert!((corners[2].x - 150.0).abs() < 1e-3 && (corners[2].y - 150.0).abs() < 1e-3);
    }

    #[test]
    fn notebook_lines_follow_sheet_size_and_rotation() {
        let mut cal = PerspectiveCalibration::default();
        cal.points_norm = [
            Pos2::new(0.0, 1.0),
            Pos2::new(1.0, 1.0),
            Pos2::new(1.0, 0.0),
            Pos2::new(0.0, 0.0),
        ];
        cal.sheet_points_norm = [
            Pos2::new(0.25, 0.75),
            Pos2::new(0.75, 0.75),
            Pos2::new(0.75, 0.25),
            Pos2::new(0.25, 0.25),
        ];
        cal.sheet_width_mm = 100.0;
        cal.sheet_height_mm = 100.0;
        cal.compute_homography(200.0, 200.0).unwrap();
        assert!(cal.sheet_rotation_deg().abs() < 1e-3);
        let lines = cal.notebook_lines_bed(10.0, 10.0, 10.0, 10.0, 10.0);
        let first = lines[0];
        assert!((first[0].x - 60.0).abs() < 1e-3 && (first[0].y - 130.0).abs() < 1e-3);
        assert!((first[1].x - 140.0).abs() < 1e-3 && (first[1].y - 130.0).abs() < 1e-3);
        let vertical = lines.last().unwrap();
        assert!((vertical[0].x - 60.0).abs() < 1e-3 && (vertical[1].x - 60.0).abs() < 1e-3);
    }
}
