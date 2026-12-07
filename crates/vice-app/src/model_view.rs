//! Software-rendered WDR model preview. The camera orbit and flat-shaded
//! triangle raster follow the interaction ideas of Blender's viewport, but the
//! implementation is VICE's own and has no Blender dependency.

use crate::{
    texture::{self, DecodedTexture},
    wdr::WdrMesh,
};
use gpui_kit::{FocusHandle, Pixels, Point, RenderImage};
use std::sync::Arc;

/// The rendered viewport is fixed so orbiting does not depend on a layout pass.
pub const VIEW_WIDTH: u32 = 720;
pub const VIEW_HEIGHT: u32 = 540;
/// The image is rendered at twice this size and box-filtered down for cleaner
/// silhouettes. Map drawables are small enough for this to stay interactive.
const SUPERSAMPLE: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrbitCamera {
    /// Rotation around the model's +Z axis, in radians.
    pub yaw: f32,
    /// Elevation above the model's XY plane, in radians.
    pub pitch: f32,
    pub zoom: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            yaw: 0.7,
            pitch: 0.35,
            zoom: 1.0,
        }
    }
}

impl OrbitCamera {
    const MIN_ZOOM: f32 = 0.15;
    const MAX_ZOOM: f32 = 12.0;

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        self.yaw = (self.yaw + dx * 0.012).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + dy * 0.012).clamp(-1.45, 1.45);
    }

    pub fn zoom_by(&mut self, steps: f32) {
        if !steps.is_finite() {
            return;
        }
        self.zoom = (self.zoom * 1.12f32.powf(steps)).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The open model preview. `image` and `error` are empty while decoding.
pub struct ModelPreview {
    pub id: u64,
    /// The project-relative path, or `archive / entry` for an archive member.
    pub source: String,
    pub mesh: Option<Arc<WdrMesh>>,
    pub image: Option<Arc<RenderImage>>,
    pub error: Option<String>,
    pub focus: FocusHandle,
    pub camera: OrbitCamera,
    pub last_pointer: Option<Point<Pixels>>,
    pub dragging: bool,
}

impl ModelPreview {
    pub fn new(id: u64, source: String, focus: FocusHandle) -> Self {
        Self {
            id,
            source,
            mesh: None,
            image: None,
            error: None,
            focus,
            camera: OrbitCamera::default(),
            last_pointer: None,
            dragging: false,
        }
    }

    /// Installs a decoded mesh and renders the first frame. Returns false for
    /// a drawable without triangles.
    pub fn install(&mut self, mesh: WdrMesh) -> bool {
        if mesh.is_empty() {
            return false;
        }
        self.mesh = Some(Arc::new(mesh));
        self.error = None;
        self.refresh()
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) -> bool {
        if dx == 0.0 && dy == 0.0 {
            return false;
        }
        self.camera.orbit(dx, dy);
        self.refresh()
    }

    pub fn zoom_by(&mut self, steps: f32) -> bool {
        self.camera.zoom_by(steps);
        self.refresh()
    }

    pub fn reset_view(&mut self) -> bool {
        self.camera.reset();
        self.refresh()
    }

    fn refresh(&mut self) -> bool {
        let Some(mesh) = &self.mesh else {
            return false;
        };
        let rendered = render(mesh, &self.camera);
        match texture::render_image(rendered) {
            Some(image) => {
                self.image = Some(image);
                self.error = None;
                true
            }
            None => {
                self.error = Some("the model image could not be created".into());
                false
            }
        }
    }
}

/// Renders the mesh into a fixed-size BGRA image for GPUI.
pub fn render(mesh: &WdrMesh, camera: &OrbitCamera) -> DecodedTexture {
    render_at(mesh, camera, VIEW_WIDTH, VIEW_HEIGHT)
}

fn render_at(mesh: &WdrMesh, camera: &OrbitCamera, width: u32, height: u32) -> DecodedTexture {
    let width = width.max(1);
    let height = height.max(1);
    let render_width = width.saturating_mul(SUPERSAMPLE);
    let render_height = height.saturating_mul(SUPERSAMPLE);
    let pixels = (render_width as usize)
        .saturating_mul(render_height as usize)
        .saturating_mul(4);
    let mut color = vec![0u8; pixels];
    fill_background(&mut color, render_width, render_height);
    let mut depth = vec![f32::NEG_INFINITY; render_width as usize * render_height as usize];

    let center = [
        (mesh.bounds_min[0] + mesh.bounds_max[0]) * 0.5,
        (mesh.bounds_min[1] + mesh.bounds_max[1]) * 0.5,
        (mesh.bounds_min[2] + mesh.bounds_max[2]) * 0.5,
    ];
    let size = [
        mesh.bounds_max[0] - mesh.bounds_min[0],
        mesh.bounds_max[1] - mesh.bounds_min[1],
        mesh.bounds_max[2] - mesh.bounds_min[2],
    ];
    let mut radius = 0.5 * (size[0] * size[0] + size[1] * size[1] + size[2] * size[2]).sqrt();
    if !radius.is_finite() || radius < 1e-5 {
        radius = 1.0;
    }

    let (sin_yaw, cos_yaw) = camera.yaw.sin_cos();
    let (sin_pitch, cos_pitch) = camera.pitch.sin_cos();
    let projection = Projection {
        center,
        right: [-sin_yaw, cos_yaw, 0.0],
        up: [-sin_pitch * cos_yaw, -sin_pitch * sin_yaw, cos_pitch],
        toward_viewer: [cos_pitch * cos_yaw, cos_pitch * sin_yaw, sin_pitch],
        scale: render_width.min(render_height) as f32 * 0.43 * camera.zoom / radius,
        half_width: render_width as f32 * 0.5,
        half_height: render_height as f32 * 0.5,
    };
    let half_width = projection.half_width;
    let half_height = projection.half_height;

    let view: Vec<[f32; 3]> = mesh
        .positions
        .iter()
        .map(|position| projection.view(*position))
        .collect();

    let light = normalize([-0.35, 0.55, 0.76]);
    for triangle in &mesh.triangles {
        let [a, b, c] = triangle.map(|index| view[index as usize]);
        if triangle
            .iter()
            .any(|index| !view[*index as usize].iter().all(|value| value.is_finite()))
        {
            continue;
        }
        let normal = cross(sub(b, a), sub(c, a));
        let length = dot(normal, normal).sqrt();
        if !length.is_finite() || length < 1e-8 {
            continue;
        }
        let mut normal = [normal[0] / length, normal[1] / length, normal[2] / length];
        let back_face = normal[2] < 0.0;
        if back_face {
            normal = [-normal[0], -normal[1], -normal[2]];
        }
        let diffuse = dot(normal, light).max(0.0);
        let rim = (1.0 - normal[2].abs()).powi(2) * 0.10;
        let shade = (0.20 + 0.80 * diffuse) * if back_face { 0.76 } else { 1.0 };
        let red = (0.55 * shade + rim).clamp(0.0, 1.0);
        let green = (0.67 * shade + rim * 0.9).clamp(0.0, 1.0);
        let blue = (0.80 * shade + rim * 0.7).clamp(0.0, 1.0);

        let p0 = [half_width + a[0], half_height - a[1], a[2]];
        let p1 = [half_width + b[0], half_height - b[1], b[2]];
        let p2 = [half_width + c[0], half_height - c[1], c[2]];
        rasterize(
            &mut color,
            &mut depth,
            render_width,
            render_height,
            [p0, p1, p2],
            [
                (red * 255.0).round() as u8,
                (green * 255.0).round() as u8,
                (blue * 255.0).round() as u8,
            ],
        );
    }

    {
        let mut viewport = Viewport {
            pixels: &mut color,
            depth: &depth,
            width: render_width,
            height: render_height,
        };
        draw_ground(&mut viewport, &projection, radius, camera.zoom);
        draw_world_axes(&mut viewport, &projection, radius, camera.zoom);
    }
    draw_axis_gizmo(&mut color, render_width, render_height, camera);
    downsample(&color, render_width, render_height, width, height)
}

struct Projection {
    center: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    toward_viewer: [f32; 3],
    scale: f32,
    half_width: f32,
    half_height: f32,
}

impl Projection {
    /// Projects into scaled view coordinates with the depth axis last.
    fn view(&self, world: [f32; 3]) -> [f32; 3] {
        let relative = sub(world, self.center);
        [
            dot(relative, self.right) * self.scale,
            dot(relative, self.up) * self.scale,
            dot(relative, self.toward_viewer) * self.scale,
        ]
    }

    /// Projects into screen coordinates: x right, y down, depth toward viewer.
    fn screen(&self, world: [f32; 3]) -> [f32; 3] {
        let view = self.view(world);
        [
            self.half_width + view[0],
            self.half_height - view[1],
            view[2],
        ]
    }
}

struct Viewport<'a> {
    pixels: &'a mut [u8],
    depth: &'a [f32],
    width: u32,
    height: u32,
}

impl Viewport<'_> {
    /// Draws a world-space line, clipped to the viewport, with a depth test
    /// against the mesh. Lines do not write depth so the ground stays under
    /// the model without fighting coplanar faces.
    fn world_line(
        &mut self,
        projection: &Projection,
        from: [f32; 3],
        to: [f32; 3],
        radius: f32,
        color: [u8; 3],
    ) {
        let from = projection.screen(from);
        let to = projection.screen(to);
        if !from.iter().chain(to.iter()).all(|value| value.is_finite()) {
            return;
        }
        let Some((from, to)) = clip_segment(from, to, self.width, self.height) else {
            return;
        };
        let dx = to[0] - from[0];
        let dy = to[1] - from[1];
        let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as u32;
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            self.depth_disc(
                [from[0] + dx * t, from[1] + dy * t],
                from[2] + (to[2] - from[2]) * t,
                radius,
                color,
            );
        }
    }

    fn depth_disc(&mut self, center: [f32; 2], depth: f32, radius: f32, color: [u8; 3]) {
        if !depth.is_finite() {
            return;
        }
        let min_x = (center[0] - radius).floor().max(0.0) as u32;
        let max_x = (center[0] + radius)
            .ceil()
            .min(self.width as f32 - 1.0)
            .max(0.0) as u32;
        let min_y = (center[1] - radius).floor().max(0.0) as u32;
        let max_y = (center[1] + radius)
            .ceil()
            .min(self.height as f32 - 1.0)
            .max(0.0) as u32;
        let radius_squared = radius * radius;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let dx = x as f32 + 0.5 - center[0];
                let dy = y as f32 + 0.5 - center[1];
                if dx * dx + dy * dy > radius_squared {
                    continue;
                }
                let index = y as usize * self.width as usize + x as usize;
                // A small bias keeps coplanar grid lines behind mesh faces.
                if depth <= self.depth[index] + 0.05 {
                    continue;
                }
                let pixel = index * 4;
                self.pixels[pixel] = color[2];
                self.pixels[pixel + 1] = color[1];
                self.pixels[pixel + 2] = color[0];
                self.pixels[pixel + 3] = 255;
            }
        }
    }
}

/// Liang-Barsky clip that also interpolates the depth at both new ends.
fn clip_segment(
    from: [f32; 3],
    to: [f32; 3],
    width: u32,
    height: u32,
) -> Option<([f32; 3], [f32; 3])> {
    let deltas = [to[0] - from[0], to[1] - from[1]];
    let mut range = [0.0f32, 1.0f32];
    for (p, q) in [
        (-deltas[0], from[0]),
        (deltas[0], width as f32 - 1.0 - from[0]),
        (-deltas[1], from[1]),
        (deltas[1], height as f32 - 1.0 - from[1]),
    ] {
        if p.abs() < 1e-6 {
            if q < 0.0 {
                return None;
            }
            continue;
        }
        let t = q / p;
        if p < 0.0 {
            if t > range[1] {
                return None;
            }
            range[0] = range[0].max(t);
        } else {
            if t < range[0] {
                return None;
            }
            range[1] = range[1].min(t);
        }
    }
    let depth = to[2] - from[2];
    Some((
        [
            from[0] + deltas[0] * range[0],
            from[1] + deltas[1] * range[0],
            from[2] + depth * range[0],
        ],
        [
            from[0] + deltas[0] * range[1],
            from[1] + deltas[1] * range[1],
            from[2] + depth * range[1],
        ],
    ))
}

fn draw_ground(viewport: &mut Viewport, projection: &Projection, radius: f32, zoom: f32) {
    let step = nice_grid_step(radius.max(1e-4) / zoom.max(0.1) / 8.0);
    let cells = 20i32;
    let extent = step * cells as f32;
    const MINOR: [u8; 3] = [0x2C, 0x31, 0x38];
    const MAJOR: [u8; 3] = [0x42, 0x48, 0x52];
    for index in -cells..=cells {
        if index == 0 {
            continue;
        }
        let offset = index as f32 * step;
        let (color, line_width) = if index % 10 == 0 {
            (MAJOR, 0.9)
        } else {
            (MINOR, 0.65)
        };
        viewport.world_line(
            projection,
            [offset, -extent, 0.0],
            [offset, extent, 0.0],
            line_width,
            color,
        );
        viewport.world_line(
            projection,
            [-extent, offset, 0.0],
            [extent, offset, 0.0],
            line_width,
            color,
        );
    }
}

fn draw_world_axes(viewport: &mut Viewport, projection: &Projection, radius: f32, zoom: f32) {
    let step = nice_grid_step(radius.max(1e-4) / zoom.max(0.1) / 8.0);
    let extent = step * 20.0;
    const NEGATIVE_X: [u8; 3] = [0x78, 0x2A, 0x30];
    const NEGATIVE_Y: [u8; 3] = [0x42, 0x6B, 0x38];
    const NEGATIVE_Z: [u8; 3] = [0x31, 0x55, 0x82];
    viewport.world_line(projection, [-extent, 0.0, 0.0], [0.0; 3], 1.0, NEGATIVE_X);
    viewport.world_line(projection, [0.0, -extent, 0.0], [0.0; 3], 1.0, NEGATIVE_Y);
    viewport.world_line(projection, [0.0, 0.0, -extent], [0.0; 3], 1.0, NEGATIVE_Z);
    for (to, color) in [
        ([extent, 0.0, 0.0], AXIS_X),
        ([0.0, extent, 0.0], AXIS_Y),
        ([0.0, 0.0, extent], AXIS_Z),
    ] {
        viewport.world_line(projection, [0.0; 3], to, 2.0, GIZMO_INK);
        viewport.world_line(projection, [0.0; 3], to, 1.2, color);
    }
}

fn nice_grid_step(value: f32) -> f32 {
    if !value.is_finite() || value <= 0.0 {
        return 1.0;
    }
    let base = 10f32.powf(value.log10().floor());
    let fraction = value / base;
    let nice = if fraction <= 1.0 {
        1.0
    } else if fraction <= 2.0 {
        2.0
    } else if fraction <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * base
}

const AXIS_X: [u8; 3] = [0xE0, 0x4D, 0x57];
const AXIS_Y: [u8; 3] = [0x7A, 0xC7, 0x66];
const AXIS_Z: [u8; 3] = [0x5C, 0xA1, 0xF2];
const GIZMO_INK: [u8; 3] = [0x10, 0x12, 0x16];
const GIZMO_HUB: [u8; 3] = [0xC8, 0xCE, 0xD6];

/// Draws a Blender-style orientation gizmo in the lower-left corner. The axes
/// rotate with the camera but are always visible, independent of the mesh.
fn draw_axis_gizmo(pixels: &mut [u8], width: u32, height: u32, camera: &OrbitCamera) {
    if width < 32 || height < 32 {
        return;
    }
    let (sin_yaw, cos_yaw) = camera.yaw.sin_cos();
    let (sin_pitch, cos_pitch) = camera.pitch.sin_cos();
    let right = [-sin_yaw, cos_yaw, 0.0];
    let up = [-sin_pitch * cos_yaw, -sin_pitch * sin_yaw, cos_pitch];
    let shortest = width.min(height) as f32;
    let center = [shortest * 0.15, height as f32 - shortest * 0.15];
    let length = shortest * 0.10;
    let scale = (shortest / 270.0).round().clamp(3.0, 6.0) as u32;
    let axes = [
        ([1.0, 0.0, 0.0], AXIS_X, b'X'),
        ([0.0, 1.0, 0.0], AXIS_Y, b'Y'),
        ([0.0, 0.0, 1.0], AXIS_Z, b'Z'),
    ];

    fill_disc(pixels, width, height, center, 7.0, GIZMO_INK);
    fill_disc(pixels, width, height, center, 4.5, GIZMO_HUB);
    for (axis, color, label) in axes {
        let dx = dot(axis, right);
        let dy = -dot(axis, up);
        let end = [center[0] + dx * length, center[1] + dy * length];
        draw_line(pixels, width, height, center, end, 3.0, GIZMO_INK);
        draw_line(pixels, width, height, center, end, 1.8, color);
        fill_disc(pixels, width, height, end, 4.5, GIZMO_INK);
        fill_disc(pixels, width, height, end, 2.8, color);

        let direction = (dx * dx + dy * dy).sqrt();
        let (label_dx, label_dy) = if direction > 1e-4 {
            (dx / direction, dy / direction)
        } else {
            (0.0, -1.0)
        };
        let label_center = [
            end[0] + label_dx * (scale as f32 * 5.0),
            end[1] + label_dy * (scale as f32 * 5.0),
        ];
        draw_label(pixels, width, height, label_center, label, scale, color);
    }
}

fn draw_label(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    center: [f32; 2],
    label: u8,
    scale: u32,
    color: [u8; 3],
) {
    let glyph_width = 5 * scale;
    let glyph_height = 7 * scale;
    let left = (center[0] - glyph_width as f32 * 0.5)
        .clamp(1.0, (width as f32 - glyph_width as f32 - 1.0).max(1.0));
    let top = (center[1] - glyph_height as f32 * 0.5)
        .clamp(1.0, (height as f32 - glyph_height as f32 - 1.0).max(1.0));
    for (offset_x, offset_y) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
        draw_glyph(
            pixels,
            width,
            height,
            label,
            [left + offset_x as f32, top + offset_y as f32],
            scale,
            GIZMO_INK,
        );
    }
    draw_glyph(pixels, width, height, label, [left, top], scale, color);
}

fn draw_glyph(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    label: u8,
    origin: [f32; 2],
    scale: u32,
    color: [u8; 3],
) {
    let rows = match label {
        b'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        b'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        b'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        _ => return,
    };
    let left = origin[0].round().max(0.0) as u32;
    let top = origin[1].round().max(0.0) as u32;
    for (row, bits) in rows.into_iter().enumerate() {
        for column in 0..5 {
            if bits & (1 << (4 - column)) == 0 {
                continue;
            }
            for y in 0..scale {
                for x in 0..scale {
                    put_rgb(
                        pixels,
                        width,
                        height,
                        left + column as u32 * scale + x,
                        top + row as u32 * scale + y,
                        color,
                    );
                }
            }
        }
    }
}

fn draw_line(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    from: [f32; 2],
    to: [f32; 2],
    radius: f32,
    color: [u8; 3],
) {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as u32;
    for step in 0..=steps {
        let t = step as f32 / steps as f32;
        fill_disc(
            pixels,
            width,
            height,
            [from[0] + dx * t, from[1] + dy * t],
            radius,
            color,
        );
    }
}

fn fill_disc(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    center: [f32; 2],
    radius: f32,
    color: [u8; 3],
) {
    let min_x = (center[0] - radius).floor().max(0.0) as u32;
    let max_x = (center[0] + radius).ceil().min(width as f32 - 1.0).max(0.0) as u32;
    let min_y = (center[1] - radius).floor().max(0.0) as u32;
    let max_y = (center[1] + radius)
        .ceil()
        .min(height as f32 - 1.0)
        .max(0.0) as u32;
    let radius_squared = radius * radius;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let dx = x as f32 + 0.5 - center[0];
            let dy = y as f32 + 0.5 - center[1];
            if dx * dx + dy * dy <= radius_squared {
                put_rgb(pixels, width, height, x, y, color);
            }
        }
    }
}

fn put_rgb(pixels: &mut [u8], width: u32, height: u32, x: u32, y: u32, color: [u8; 3]) {
    if x >= width || y >= height {
        return;
    }
    let index = (y as usize * width as usize + x as usize) * 4;
    pixels[index] = color[2];
    pixels[index + 1] = color[1];
    pixels[index + 2] = color[0];
    pixels[index + 3] = 255;
}

fn fill_background(pixels: &mut [u8], width: u32, height: u32) {
    // A neutral studio gradient keeps the model readable in both themes.
    let top = [0x24u8, 0x28, 0x2e];
    let bottom = [0x0d, 0x0f, 0x12];
    for y in 0..height {
        let t = y as f32 / (height.saturating_sub(1)).max(1) as f32;
        let red = lerp_channel(top[0], bottom[0], t);
        let green = lerp_channel(top[1], bottom[1], t);
        let blue = lerp_channel(top[2], bottom[2], t);
        for x in 0..width {
            let index = (y as usize * width as usize + x as usize) * 4;
            pixels[index] = blue;
            pixels[index + 1] = green;
            pixels[index + 2] = red;
            pixels[index + 3] = 255;
        }
    }
}

fn lerp_channel(a: u8, b: u8, t: f32) -> u8 {
    (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8
}

fn rasterize(
    color: &mut [u8],
    depth: &mut [f32],
    width: u32,
    height: u32,
    triangle: [[f32; 3]; 3],
    shade: [u8; 3],
) {
    let [a, b, c] = triangle;
    let area = edge(a, b, c);
    if !area.is_finite() || area.abs() < 1e-6 {
        return;
    }
    let min_x = a[0].min(b[0]).min(c[0]);
    let max_x = a[0].max(b[0]).max(c[0]);
    let min_y = a[1].min(b[1]).min(c[1]);
    let max_y = a[1].max(b[1]).max(c[1]);
    if max_x < 0.0 || max_y < 0.0 || min_x >= width as f32 || min_y >= height as f32 {
        return;
    }
    let start_x = min_x.floor().max(0.0) as u32;
    let end_x = (max_x.ceil().min(width as f32) as u32).max(start_x);
    let start_y = min_y.floor().max(0.0) as u32;
    let end_y = (max_y.ceil().min(height as f32) as u32).max(start_y);
    for y in start_y..end_y {
        for x in start_x..end_x {
            let point = [x as f32 + 0.5, y as f32 + 0.5, 0.0];
            let w0 = edge(b, c, point);
            let w1 = edge(c, a, point);
            let w2 = edge(a, b, point);
            if !same_side(w0, area) || !same_side(w1, area) || !same_side(w2, area) {
                continue;
            }
            let z = (w0 * a[2] + w1 * b[2] + w2 * c[2]) / area;
            let index = y as usize * width as usize + x as usize;
            if z <= depth[index] {
                continue;
            }
            depth[index] = z;
            let pixel = index * 4;
            color[pixel] = shade[2];
            color[pixel + 1] = shade[1];
            color[pixel + 2] = shade[0];
            color[pixel + 3] = 255;
        }
    }
}

fn edge(a: [f32; 3], b: [f32; 3], point: [f32; 3]) -> f32 {
    (point[0] - a[0]) * (b[1] - a[1]) - (point[1] - a[1]) * (b[0] - a[0])
}

fn same_side(value: f32, area: f32) -> bool {
    if area > 0.0 {
        value >= 0.0
    } else {
        value <= 0.0
    }
}

fn downsample(
    pixels: &[u8],
    width: u32,
    height: u32,
    target_width: u32,
    target_height: u32,
) -> DecodedTexture {
    let mut output = vec![0u8; target_width as usize * target_height as usize * 4];
    let sample_width = width / target_width.max(1);
    let sample_height = height / target_height.max(1);
    let samples = u32::max(1, sample_width.saturating_mul(sample_height));
    for y in 0..target_height {
        for x in 0..target_width {
            let mut sums = [0u32; 4];
            for sample_y in 0..sample_height.max(1) {
                for sample_x in 0..sample_width.max(1) {
                    let source_x = (x * sample_width + sample_x).min(width - 1);
                    let source_y = (y * sample_height + sample_y).min(height - 1);
                    let source = (source_y as usize * width as usize + source_x as usize) * 4;
                    for channel in 0..4 {
                        sums[channel] += u32::from(pixels[source + channel]);
                    }
                }
            }
            let target = (y as usize * target_width as usize + x as usize) * 4;
            for channel in 0..4 {
                output[target + channel] = (sums[channel] / samples) as u8;
            }
        }
    }
    DecodedTexture {
        width: target_width,
        height: target_height,
        pixels: output,
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(value: [f32; 3]) -> [f32; 3] {
    let length = dot(value, value).sqrt();
    if length <= 1e-8 {
        [0.0, 0.0, 1.0]
    } else {
        [value[0] / length, value[1] / length, value[2] / length]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> WdrMesh {
        WdrMesh {
            positions: vec![
                [-1.0, -1.0, 0.0],
                [1.0, -1.0, 0.0],
                [1.0, 1.0, 0.0],
                [-1.0, 1.0, 0.0],
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
            bounds_min: [-1.0, -1.0, 0.0],
            bounds_max: [1.0, 1.0, 0.0],
        }
    }

    #[test]
    fn renders_visible_pixels_for_a_mesh() {
        let image = render_at(&square(), &OrbitCamera::default(), 80, 60);
        assert_eq!((image.width, image.height), (80, 60));
        assert_eq!(image.pixels.len(), 80 * 60 * 4);
        assert!(
            image
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[3] == 255)
        );
        let center = (30 * 80 + 40) * 4;
        let background = fill_background_pixel(40, 30, 80, 60);
        assert_ne!(&image.pixels[center..center + 3], &background[..]);
    }

    fn fill_background_pixel(x: u32, y: u32, width: u32, height: u32) -> [u8; 4] {
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        fill_background(&mut pixels, width, height);
        let index = (y as usize * width as usize + x as usize) * 4;
        pixels[index..index + 4].try_into().unwrap()
    }

    fn test_projection() -> Projection {
        let (sin_yaw, cos_yaw) = 0.7f32.sin_cos();
        let (sin_pitch, cos_pitch) = 0.35f32.sin_cos();
        Projection {
            center: [0.0; 3],
            right: [-sin_yaw, cos_yaw, 0.0],
            up: [-sin_pitch * cos_yaw, -sin_pitch * sin_yaw, cos_pitch],
            toward_viewer: [cos_pitch * cos_yaw, cos_pitch * sin_yaw, sin_pitch],
            scale: 90.0,
            half_width: 100.0,
            half_height: 75.0,
        }
    }

    #[test]
    fn draws_the_xyz_axis_gizmo() {
        let image = render_at(&square(), &OrbitCamera::default(), 200, 150);
        let mut red = false;
        let mut green = false;
        let mut blue = false;
        for y in 75..150 {
            for x in 0..100 {
                let index = (y as usize * 200 + x as usize) * 4;
                let pixel = &image.pixels[index..index + 4];
                let (b, g, r) = (pixel[0], pixel[1], pixel[2]);
                red |= r > 150 && r > g.saturating_add(40) && r > b.saturating_add(40);
                green |= g > 150 && g > r.saturating_add(40) && g > b.saturating_add(40);
                blue |= b > 180 && b > g.saturating_add(40) && b > r.saturating_add(40);
            }
        }
        assert!(red, "the X axis is missing");
        assert!(green, "the Y axis is missing");
        assert!(blue, "the Z axis is missing");
    }

    #[test]
    fn draws_the_ground_grid() {
        let (width, height) = (200, 150);
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let depth = vec![f32::NEG_INFINITY; width as usize * height as usize];
        let mut viewport = Viewport {
            pixels: &mut pixels,
            depth: &depth,
            width,
            height,
        };
        draw_ground(&mut viewport, &test_projection(), 1.0, 1.0);
        let visible = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[0] != 0 || pixel[1] != 0 || pixel[2] != 0)
            .count();
        assert!(visible > 100, "the ground grid drew {visible} pixels");
    }

    #[test]
    fn draws_world_xyz_axes() {
        let (width, height) = (200, 150);
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let depth = vec![f32::NEG_INFINITY; width as usize * height as usize];
        let mut viewport = Viewport {
            pixels: &mut pixels,
            depth: &depth,
            width,
            height,
        };
        draw_world_axes(&mut viewport, &test_projection(), 1.0, 1.0);
        let mut red = false;
        let mut green = false;
        let mut blue = false;
        for pixel in pixels.as_chunks::<4>().0 {
            let (b, g, r) = (pixel[0], pixel[1], pixel[2]);
            red |= r > 180 && r > g.saturating_add(80) && r > b.saturating_add(80);
            green |= g > 150 && g > r.saturating_add(70) && g > b.saturating_add(70);
            blue |= b > 180 && b > g.saturating_add(70) && b > r.saturating_add(90);
        }
        assert!(red, "the world X axis is missing");
        assert!(green, "the world Y axis is missing");
        assert!(blue, "the world Z axis is missing");
    }

    #[test]
    fn grid_steps_use_round_decimal_sizes() {
        for (value, expected) in [(0.09, 0.1), (0.9, 1.0), (1.7, 2.0), (4.0, 5.0), (9.0, 10.0)] {
            assert!(
                (nice_grid_step(value) - expected).abs() < 1e-6,
                "{value} produced {}",
                nice_grid_step(value)
            );
        }
        assert!(clip_segment([-5.0, 10.0, 0.0], [50.0, 10.0, 0.0], 20, 20).is_some());
        assert!(clip_segment([-5.0, -5.0, 0.0], [-2.0, -2.0, 0.0], 20, 20).is_none());
    }

    #[test]
    fn camera_orbit_and_zoom_stay_bounded() {
        let mut camera = OrbitCamera::default();
        camera.orbit(10_000.0, 10_000.0);
        assert!((0.0..std::f32::consts::TAU).contains(&camera.yaw));
        assert_eq!(camera.pitch, 1.45);
        camera.zoom_by(1_000.0);
        assert_eq!(camera.zoom, OrbitCamera::MAX_ZOOM);
        camera.zoom_by(-1_000.0);
        assert_eq!(camera.zoom, OrbitCamera::MIN_ZOOM);
        camera.reset();
        assert_eq!(camera, OrbitCamera::default());
    }
}
