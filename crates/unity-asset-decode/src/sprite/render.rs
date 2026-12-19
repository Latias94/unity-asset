use super::{Error, Mesh, Result, RgbaImage, Sprite, SpriteAtlasData};
type Point = [f32; 2];
fn edge(a: Point, b: Point, p: Point) -> f32 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}
impl Sprite {
    pub(super) fn render(
        &self,
        mesh: &Mesh,
        data: &SpriteAtlasData,
        texture: &RgbaImage,
        alpha: Option<&RgbaImage>,
        crop: &RgbaImage,
    ) -> Result<RgbaImage> {
        let (w, h) = crop.dimensions();
        let scale = self.pixels_to_units;
        if !scale.is_finite() || scale <= 0. {
            return Err(Error::invalid_data("invalid sprite scale"));
        }
        let origin = [
            self.pivot[0] * self.rect.width - data.texture_rect_offset[0],
            self.pivot[1] * self.rect.height - data.texture_rect_offset[1],
        ];
        let points: Vec<Point> = mesh
            .vertices
            .iter()
            .map(|&[x, y, _]| [x * scale + origin[0], y * scale + origin[1]])
            .collect();
        let uv = &mesh.uv[0];
        let sample = uv.iter().any(|p| p[0] != 0. || p[1] != 0.);
        if !points.iter().flatten().all(|x| x.is_finite())
            || !uv.iter().flatten().all(|x| x.is_finite())
        {
            return Err(Error::invalid_data("non-finite sprite vertex"));
        }
        let mut output = RgbaImage::new(w, h);
        for &tri in mesh.triangles() {
            let [a, b, c] = tri.map(|i| points[i as usize]);
            let area = edge(a, b, c);
            if area.abs() < f32::EPSILON {
                continue;
            }
            let bounds = |i: usize, limit: u32| {
                (a[i].min(b[i]).min(c[i]).floor() as u32)
                    ..(a[i].max(b[i]).max(c[i]).ceil() as u32).min(limit)
            };
            for y in bounds(1, h) {
                for x in bounds(0, w) {
                    let p = [x as f32 + 0.5, y as f32 + 0.5];
                    let weights = [
                        edge(b, c, p) / area,
                        edge(c, a, p) / area,
                        edge(a, b, p) / area,
                    ];
                    if weights.iter().any(|&a| a < -1e-6) {
                        continue;
                    }
                    let pixel = if sample {
                        // UVs already encode atlas rotation. Sample the original planes once.
                        let coord = |i: usize, size: u32| {
                            let value = tri
                                .iter()
                                .zip(weights)
                                .map(|(&idx, t)| uv[idx as usize][i] * t)
                                .sum::<f32>();
                            ((value * size as f32).floor() as u32).min(size - 1)
                        };
                        let sx = coord(0, texture.width());
                        let sy = texture.height() - 1 - coord(1, texture.height());
                        let mut px = *texture.get_pixel(sx, sy);
                        if let Some(a) = alpha {
                            px[3] = a.get_pixel(sx, sy)[0]
                        }
                        px
                    } else {
                        *crop.get_pixel(x, h - 1 - y)
                    };
                    output.put_pixel(x, h - 1 - y, pixel);
                }
            }
        }
        Ok(output)
    }
}
