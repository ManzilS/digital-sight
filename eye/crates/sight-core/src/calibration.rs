use serde::{Deserialize, Serialize};

use crate::contracts::{BoundingBox, CalibratedTarget, CoordinateSpace, CoreError, SafePoint};
use crate::math::{fabs, sqrt};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Homography3x3 {
    matrix: [[f64; 3]; 3],
    inverse: [[f64; 3]; 3],
    space: CoordinateSpace,
    target_width: f32,
    target_height: f32,
    reprojection_error: f32,
    transform_version: u64,
}

impl Homography3x3 {
    /// Solves a 4-point Direct Linear Transform (DLT) mapping observed pixel quad corners
    /// `[top_left, top_right, bottom_right, bottom_left]` to `(0,0) -> (target_width, target_height)`.
    pub fn from_quad(
        src_corners: [(f32, f32); 4],
        target_width: f32,
        target_height: f32,
        space: CoordinateSpace,
        transform_version: u64,
    ) -> Result<Self, CoreError> {
        if !target_width.is_finite()
            || target_width <= 0.0
            || !target_height.is_finite()
            || target_height <= 0.0
        {
            return Err(CoreError::InvalidArgument(
                "target calibration dimensions must be finite and positive",
            ));
        }
        if transform_version == 0 {
            return Err(CoreError::InvalidArgument(
                "transform_version must be positive",
            ));
        }
        for (u, v) in src_corners {
            if !u.is_finite() || !v.is_finite() {
                return Err(CoreError::InvalidArgument(
                    "source quad corners must be finite",
                ));
            }
        }

        let src: [(f64, f64); 4] = [
            (src_corners[0].0 as f64, src_corners[0].1 as f64),
            (src_corners[1].0 as f64, src_corners[1].1 as f64),
            (src_corners[2].0 as f64, src_corners[2].1 as f64),
            (src_corners[3].0 as f64, src_corners[3].1 as f64),
        ];
        let dst: [(f64, f64); 4] = [
            (0.0, 0.0),
            (target_width as f64, 0.0),
            (target_width as f64, target_height as f64),
            (0.0, target_height as f64),
        ];

        // Hartley isotropic normalization improves numerical conditioning on large pixel coordinates.
        let (t_src, src_norm) = normalize_points(&src)?;
        let (t_dst, dst_norm) = normalize_points(&dst)?;
        let t_dst_inv = invert_3x3(&t_dst).ok_or(CoreError::SingularHomography)?;

        // Build 8x8 linear system A * h = b with h_22 = 1.
        let mut a = [[0.0_f64; 8]; 8];
        let mut b = [0.0_f64; 8];
        for i in 0..4 {
            let (u, v) = src_norm[i];
            let (x, y) = dst_norm[i];

            let r0 = i * 2;
            a[r0] = [u, v, 1.0, 0.0, 0.0, 0.0, -x * u, -x * v];
            b[r0] = x;

            let r1 = i * 2 + 1;
            a[r1] = [0.0, 0.0, 0.0, u, v, 1.0, -y * u, -y * v];
            b[r1] = y;
        }

        let h = solve_8x8(a, b).ok_or(CoreError::SingularHomography)?;
        let h_norm = [
            [h[0], h[1], h[2]],
            [h[3], h[4], h[5]],
            [h[6], h[7], 1.0],
        ];

        // Denormalize: H = T_dst^-1 * H_norm * T_src
        let mut matrix = matmul_3x3(&t_dst_inv, &matmul_3x3(&h_norm, &t_src));
        if fabs(matrix[2][2]) > 1e-12 {
            let scale = 1.0 / matrix[2][2];
            for row in &mut matrix {
                for cell in row.iter_mut() {
                    *cell *= scale;
                }
            }
        }

        let inverse = invert_3x3(&matrix).ok_or(CoreError::SingularHomography)?;

        // Verify reprojection RMSE across all 4 corners.
        let mut sq_err_sum = 0.0_f64;
        for (&(su, sv), &(dx_exp, dy_exp)) in src.iter().zip(dst.iter()) {
            let (px, py) = apply_3x3(&matrix, su, sv)?;
            let dx = px - dx_exp;
            let dy = py - dy_exp;
            sq_err_sum += dx * dx + dy * dy;
        }
        let rmse = sqrt(sq_err_sum / 4.0) as f32;
        if !rmse.is_finite() {
            return Err(CoreError::SingularHomography);
        }

        Ok(Self {
            matrix,
            inverse,
            space,
            target_width,
            target_height,
            reprojection_error: rmse,
            transform_version,
        })
    }

    pub fn project(&self, x: f32, y: f32) -> Result<(f32, f32), CoreError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(CoreError::InvalidArgument("input coordinates must be finite"));
        }
        let (tx, ty) = apply_3x3(&self.matrix, x as f64, y as f64)?;
        Ok((tx as f32, ty as f32))
    }

    pub fn inverse_project(&self, target_x: f32, target_y: f32) -> Result<(f32, f32), CoreError> {
        if !target_x.is_finite() || !target_y.is_finite() {
            return Err(CoreError::InvalidArgument("target coordinates must be finite"));
        }
        let (sx, sy) = apply_3x3(&self.inverse, target_x as f64, target_y as f64)?;
        Ok((sx as f32, sy as f32))
    }

    pub fn map_safe_point(&self, safe_point: &SafePoint) -> Result<CalibratedTarget, CoreError> {
        if !safe_point.is_valid() {
            return Err(CoreError::InvalidBounds("safe point is invalid"));
        }
        let (target_x, target_y) = self.project(safe_point.x, safe_point.y)?;
        Ok(CalibratedTarget {
            target_x,
            target_y,
            space: self.space,
            reprojection_error: self.reprojection_error,
            transform_version: self.transform_version,
            calibrated_bounds: None,
        })
    }

    /// Maps all 4 corners of `bounds` into calibrated target space and returns their axis-aligned bounding box.
    pub fn map_bounds(&self, bounds: &BoundingBox) -> Result<BoundingBox, CoreError> {
        if !bounds.is_valid() {
            return Err(CoreError::InvalidBounds("bounds are invalid"));
        }
        let corners = [
            (bounds.x, bounds.y),
            (bounds.right(), bounds.y),
            (bounds.right(), bounds.bottom()),
            (bounds.x, bounds.bottom()),
        ];
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for (cx, cy) in corners {
            let (tx, ty) = self.project(cx, cy)?;
            min_x = min_x.min(tx);
            max_x = max_x.max(tx);
            min_y = min_y.min(ty);
            max_y = max_y.max(ty);
        }
        BoundingBox::new(min_x, min_y, max_x - min_x, max_y - min_y)
    }

    /// Maps both `safe_point` and `bounds` into calibrated target space.
    pub fn map_element_target(
        &self,
        safe_point: &SafePoint,
        bounds: &BoundingBox,
    ) -> Result<CalibratedTarget, CoreError> {
        let mut target = self.map_safe_point(safe_point)?;
        target.calibrated_bounds = self.map_bounds(bounds).ok();
        Ok(target)
    }

    #[inline]
    pub fn matrix(&self) -> &[[f64; 3]; 3] {
        &self.matrix
    }

    #[inline]
    pub fn space(&self) -> CoordinateSpace {
        self.space
    }

    #[inline]
    pub fn target_width(&self) -> f32 {
        self.target_width
    }

    #[inline]
    pub fn target_height(&self) -> f32 {
        self.target_height
    }

    #[inline]
    pub fn reprojection_error(&self) -> f32 {
        self.reprojection_error
    }

    #[inline]
    pub fn transform_version(&self) -> u64 {
        self.transform_version
    }
}

type Matrix3x3 = [[f64; 3]; 3];
type NormalizedQuad = (Matrix3x3, [(f64, f64); 4]);

fn normalize_points(pts: &[(f64, f64); 4]) -> Result<NormalizedQuad, CoreError> {
    let mut cx = 0.0_f64;
    let mut cy = 0.0_f64;
    for &(x, y) in pts {
        cx += x;
        cy += y;
    }
    cx *= 0.25;
    cy *= 0.25;

    let mut mean_dist = 0.0_f64;
    for &(x, y) in pts {
        let dx = x - cx;
        let dy = y - cy;
        mean_dist += sqrt(dx * dx + dy * dy);
    }
    mean_dist *= 0.25;
    if mean_dist < 1e-9 || !mean_dist.is_finite() {
        return Err(CoreError::SingularHomography);
    }

    let scale = sqrt(2.0) / mean_dist;
    let t = [
        [scale, 0.0, -scale * cx],
        [0.0, scale, -scale * cy],
        [0.0, 0.0, 1.0],
    ];
    let mut out = [(0.0_f64, 0.0_f64); 4];
    for (slot, &(px, py)) in out.iter_mut().zip(pts.iter()) {
        *slot = ((px - cx) * scale, (py - cy) * scale);
    }
    Ok((t, out))
}

fn solve_8x8(mut a: [[f64; 8]; 8], mut b: [f64; 8]) -> Option<[f64; 8]> {
    for col in 0..8 {
        let mut pivot_row = col;
        let mut max_val = fabs(a[col][col]);
        for (row, row_vals) in a.iter().enumerate().skip(col + 1) {
            let v = fabs(row_vals[col]);
            if v > max_val {
                max_val = v;
                pivot_row = row;
            }
        }
        if max_val < 1e-12 || !max_val.is_finite() {
            return None;
        }
        if pivot_row != col {
            a.swap(col, pivot_row);
            b.swap(col, pivot_row);
        }

        let pivot = a[col][col];
        for cell in &mut a[col][col..8] {
            *cell /= pivot;
        }
        b[col] /= pivot;

        for row in 0..8 {
            if row == col {
                continue;
            }
            let factor = a[row][col];
            if fabs(factor) < 1e-15 {
                continue;
            }
            for c in col..8 {
                a[row][c] -= factor * a[col][c];
            }
            b[row] -= factor * b[col];
        }
    }

    if b.iter().all(|v| v.is_finite()) {
        Some(b)
    } else {
        None
    }
}

fn apply_3x3(m: &[[f64; 3]; 3], x: f64, y: f64) -> Result<(f64, f64), CoreError> {
    let w = m[2][0] * x + m[2][1] * y + m[2][2];
    if fabs(w) < 1e-9 || !w.is_finite() {
        return Err(CoreError::ProjectionOutOfDomain);
    }
    let rx = (m[0][0] * x + m[0][1] * y + m[0][2]) / w;
    let ry = (m[1][0] * x + m[1][1] * y + m[1][2]) / w;
    if !rx.is_finite() || !ry.is_finite() {
        return Err(CoreError::ProjectionOutOfDomain);
    }
    Ok((rx, ry))
}

fn matmul_3x3(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0_f64; 3]; 3];
    for (out_row, a_row) in out.iter_mut().zip(a.iter()) {
        for (j, cell) in out_row.iter_mut().enumerate() {
            *cell = a_row[0] * b[0][j] + a_row[1] * b[1][j] + a_row[2] * b[2][j];
        }
    }
    out
}

fn invert_3x3(m: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let c00 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
    let c01 = -(m[1][0] * m[2][2] - m[1][2] * m[2][0]);
    let c02 = m[1][0] * m[2][1] - m[1][1] * m[2][0];

    let det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
    if fabs(det) < 1e-12 || !det.is_finite() {
        return None;
    }

    let c10 = -(m[0][1] * m[2][2] - m[0][2] * m[2][1]);
    let c11 = m[0][0] * m[2][2] - m[0][2] * m[2][0];
    let c12 = -(m[0][0] * m[2][1] - m[0][1] * m[2][0]);

    let c20 = m[0][1] * m[1][2] - m[0][2] * m[1][1];
    let c21 = -(m[0][0] * m[1][2] - m[0][2] * m[1][0]);
    let c22 = m[0][0] * m[1][1] - m[0][1] * m[1][0];

    let inv_det = 1.0 / det;
    Some([
        [c00 * inv_det, c10 * inv_det, c20 * inv_det],
        [c01 * inv_det, c11 * inv_det, c21 * inv_det],
        [c02 * inv_det, c12 * inv_det, c22 * inv_det],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perspective_skewed_quad_projects_accurately_and_inverts() {
        // Simulated tilted camera viewing a 300mm x 200mm physical control panel.
        let quad = [
            (180.0_f32, 110.0_f32),  // TL
            (1080.0_f32, 140.0_f32), // TR
            (1160.0_f32, 720.0_f32), // BR
            (120.0_f32, 680.0_f32),  // BL
        ];
        let h = Homography3x3::from_quad(
            quad,
            300.0,
            200.0,
            CoordinateSpace::CalibratedPlaneMm,
            1,
        )
        .unwrap();

        assert!(
            h.reprojection_error() < 0.01,
            "expected < 0.01 mm RMSE, got {}",
            h.reprojection_error()
        );

        let expected = [(0.0, 0.0), (300.0, 0.0), (300.0, 200.0), (0.0, 200.0)];
        for (i, &(u, v)) in quad.iter().enumerate() {
            let (tx, ty) = h.project(u, v).unwrap();
            assert!((tx - expected[i].0).abs() < 0.05);
            assert!((ty - expected[i].1).abs() < 0.05);
        }

        // Round-trip interior center point: target (150mm, 100mm) -> camera px -> target mm.
        let (cam_u, cam_v) = h.inverse_project(150.0, 100.0).unwrap();
        let sp = SafePoint::new(cam_u, cam_v, 10.0).unwrap();
        let calibrated = h.map_safe_point(&sp).unwrap();
        assert_eq!(calibrated.space, CoordinateSpace::CalibratedPlaneMm);
        assert!((calibrated.target_x - 150.0).abs() < 0.1);
        assert!((calibrated.target_y - 100.0).abs() < 0.1);
        assert_eq!(calibrated.transform_version, 1);
    }

    #[test]
    fn rejects_collinear_or_degenerate_quad() {
        let collinear = [
            (0.0_f32, 0.0_f32),
            (10.0_f32, 10.0_f32),
            (20.0_f32, 20.0_f32),
            (30.0_f32, 30.0_f32),
        ];
        let err = Homography3x3::from_quad(
            collinear,
            100.0,
            100.0,
            CoordinateSpace::CalibratedTargetPixels,
            1,
        )
        .unwrap_err();
        assert_eq!(err, CoreError::SingularHomography);
    }
}
