//! Ledge's fluid glass.
//!
//! Each glass surface (the dock, the panel, the previews) is three windows
//! stacked with Windows' own ownership, so they always move together:
//!
//! 1. *frost* — a plain window Windows blurs (acrylic). It is a little smaller
//!    than the glass, so its squarish corners never show.
//! 2. *lens* — a per-pixel-alpha window drawn here: the thick, clear edge of the
//!    glass. It bends the desktop just outside the glass into the rim, splits the
//!    colours slightly like a real lens, and catches light along the edge.
//! 3. the web page with the actual content, see-through where it has none.
//!
//! The edge is liquid: a row of springs along the glass swells toward the
//! pointer, dents and ripples when pressed, and sloshes when it slides in.
//!
//! What the rim needs lies *outside* the glass, so it can be read from the
//! screen while the glass is showing, without ever seeing itself. Both threads
//! here sleep while no glass is on screen, and drawing stops once the liquid is
//! still and nothing behind it has changed.

use crate::config;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND, DwmFlush, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BitBlt, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GWLP_HWNDPARENT, GetCursorPos, HWND_TOPMOST, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SetWindowLongPtrW, SetWindowPos, ShowWindow, ULW_ALPHA, UPDATELAYEREDWINDOWINFO, UpdateLayeredWindowIndirect, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

/// The glass surfaces.
pub const DOCK: usize = 0;
pub const PANEL: usize = 1;
pub const PREVIEW: usize = 2;
pub const VOICE: usize = 3;
const PANES: usize = 4;

/// All lengths below are in DIPs.
/// How far the frost sits inside the glass's edge.
const INSET: f32 = 6.0;
/// Windows rounds the frost's corners by this much.
const FROST_R: f32 = 8.0;
/// Room around the glass for its edge to swell into.
const SWELL: f32 = 7.0;
/// How far the clear rim reaches into the glass.
const RIM: f32 = 9.0;
/// How far outside the glass the rim can see.
const REACH: f32 = 16.0;
/// Springs along the glass.
const NODES: usize = 120;

/// Corner radius for panels (a pill's is half its height).
pub const PANEL_R: f32 = 22.0;

// ---------- shape ----------

/// One pixel of the lens that can ever be visible.
struct Px {
    at: u32,
    x: u16,
    y: u16,
    /// Depth inside the resting edge, px (negative: outside).
    s: f32,
    /// Outward direction.
    nx: f32,
    ny: f32,
    /// How solid the lens is here: 1 where no frost lies under it.
    solid: f32,
}

/// The parts of the drawing that only depend on the glass's size.
struct Shape {
    scale: f32,
    /// Glass size, px.
    w: i32,
    h: i32,
    /// Lens margin around the glass (less below, near the screen edge).
    pad: i32,
    lw: i32,
    lh: i32,
    /// Ordered by column, so a ripple redraws only the columns it touches.
    px: Vec<Px>,
    /// Where each column starts in `px` (one more at the end).
    col: Vec<u32>,
}

/// Signed depth inside a rounded rectangle and its outward normal at (x, y) from its top left.
fn depth(x: f32, y: f32, w: f32, h: f32, r: f32) -> (f32, f32, f32) {
    let (px, py) = (x - w / 2.0, y - h / 2.0);
    let (qx, qy) = (px.abs() - (w / 2.0 - r), py.abs() - (h / 2.0 - r));
    let (sx, sy) = (px.signum(), py.signum());
    if qx > 0.0 && qy > 0.0 {
        let l = (qx * qx + qy * qy).sqrt().max(1e-4);
        (r - l, qx / l * sx, qy / l * sy)
    } else if qx > qy {
        (r - qx, sx, 0.0)
    } else {
        (r - qy, 0.0, sy)
    }
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Shape {
    fn new(w: i32, h: i32, scale: f32, radius: f32, room_below: i32) -> Self {
        let r = (radius * scale).min(h as f32 / 2.0).min(w as f32 / 2.0);
        let pad = (SWELL * scale).ceil() as i32 + 1;
        let pad_b = pad.min(room_below.max(0));
        let (lw, lh) = (w + 2 * pad, h + pad + pad_b);
        let inset = INSET * scale;
        let (fw, fh) = (w as f32 - 2.0 * inset, h as f32 - 2.0 * inset);
        let keep = (RIM + SWELL) * scale;
        let mut px = Vec::with_capacity(((lw + lh) as f32 * 2.0 * keep) as usize);
        let mut col = Vec::with_capacity(lw as usize + 1);
        for x in 0..lw {
            col.push(px.len() as u32);
            for y in 0..lh {
                let (gx, gy) = ((x - pad) as f32 + 0.5, (y - pad) as f32 + 0.5);
                let (s, nx, ny) = depth(gx, gy, w as f32, h as f32, r);
                if s < -(SWELL + 1.0) * scale || s > keep {
                    continue;
                }
                let (f, ..) = depth(gx - inset, gy - inset, fw, fh, FROST_R * scale);
                let solid = 1.0 - smooth(0.0, 5.0 * scale, f);
                px.push(Px { at: (y * lw + x) as u32, x: x as u16, y: y as u16, s, nx, ny, solid });
            }
        }
        col.push(px.len() as u32);
        Shape { scale, w, h, pad, lw, lh, px, col }
    }
}

// ---------- the desktop behind ----------

/// A copy of the screen around (and, from before it appeared, under) the glass.
#[derive(Default)]
struct Backdrop {
    /// Screen position of its top left.
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    px: Vec<u32>,
    /// The same picture, one pixel for every `CELL` × `CELL`. The rim reads this
    /// one: glass this thick softens what it bends, and sharp text would look doubled.
    soft: Vec<u32>,
}

const CELL: usize = 3;

impl Backdrop {
    fn new((x, y, w, h): (i32, i32, i32, i32), px: Vec<u32>) -> Self {
        let mut b = Backdrop { x, y, w, h, px, soft: Vec::new() };
        b.soften();
        b
    }

    /// How bright it is on the whole, 0–255.
    fn luma(&self) -> f32 {
        let sum: u64 = self.soft.iter().map(|p| (54 * ((p >> 16) & 255) + 183 * ((p >> 8) & 255) + 19 * (p & 255)) as u64).sum();
        if self.soft.is_empty() { 60.0 } else { sum as f32 / 256.0 / self.soft.len() as f32 }
    }

    /// Size of the soft picture.
    fn cells(&self) -> (usize, usize) {
        ((self.w as usize).div_ceil(CELL), (self.h as usize).div_ceil(CELL))
    }

    fn soften(&mut self) {
        let (w, h) = (self.w as usize, self.h as usize);
        let (cw, ch) = self.cells();
        self.soft.clear();
        self.soft.reserve(cw * ch);
        for cy in 0..ch {
            for cx in 0..cw {
                let (mut r, mut g, mut b, mut n) = (0, 0, 0, 0);
                for y in cy * CELL..((cy + 1) * CELL).min(h) {
                    for p in &self.px[y * w + cx * CELL..y * w + ((cx + 1) * CELL).min(w)] {
                        r += (p >> 16) & 255;
                        g += (p >> 8) & 255;
                        b += p & 255;
                        n += 1;
                    }
                }
                self.soft.push((r / n) << 16 | (g / n) << 8 | b / n);
            }
        }
    }

    /// One colour (`sh` = 16 red, 8 green, 0 blue) at a point, blended between pixels.
    fn sample(&self, x: f32, y: f32, sh: u32) -> f32 {
        let (w, h) = self.cells();
        let x = (x / CELL as f32 - 0.5).clamp(0.0, (w - 1) as f32);
        let y = (y / CELL as f32 - 0.5).clamp(0.0, (h - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let v = |x: usize, y: usize| ((self.soft[y * w + x] >> sh) & 255) as f32;
        let top = v(x0, y0) + (v(x1, y0) - v(x0, y0)) * fx;
        let bot = v(x0, y1) + (v(x1, y1) - v(x0, y1)) * fx;
        top + (bot - top) * fy
    }

    /// Takes a fresh grab of the same area. `hole` (left, top, right, bottom,
    /// radius on screen) is the glass itself: whatever was there before stays.
    /// Returns whether anything outside it changed.
    fn update(&mut self, fresh: &[u32], hole: Option<(f32, f32, f32, f32, f32)>) -> bool {
        let w = self.w as usize;
        let mut changed = false;
        let mut take = |old: &mut [u32], new: &[u32]| {
            if old != new {
                old.copy_from_slice(new);
                changed = true;
            }
        };
        for y in 0..self.h as usize {
            let (old, new) = (&mut self.px[y * w..(y + 1) * w], &fresh[y * w..(y + 1) * w]);
            let cy = self.y as f32 + y as f32 + 0.5;
            let span = hole.and_then(|(l, t, r, b, rad)| {
                if cy <= t || cy >= b {
                    return None;
                }
                // How far the round corners pull the edge in on this row.
                let dy = (t + rad - cy).max(cy - (b - rad)).max(0.0);
                let cut = rad - (rad * rad - dy * dy).max(0.0).sqrt();
                let a = ((l + cut).floor() as i32 - self.x).clamp(0, self.w) as usize;
                let z = ((r - cut).ceil() as i32 - self.x).clamp(0, self.w) as usize;
                (z > a).then_some((a, z))
            });
            match span {
                Some((a, z)) => {
                    take(&mut old[..a], &new[..a]);
                    take(&mut old[z..], &new[z..]);
                }
                None => take(old, new),
            }
        }
        if changed {
            self.soften();
        }
        changed
    }
}

// ---------- the liquid ----------

/// The edge's height along the glass, in DIPs (positive: bulging out).
struct Liquid {
    u: [f32; NODES],
    v: [f32; NODES],
    /// 0–1: how much the pointer is drawing the surface out.
    pull: f32,
    /// Where along the glass (0–1); trails the pointer.
    at: f32,
}

impl Default for Liquid {
    fn default() -> Self {
        Liquid { u: [0.0; NODES], v: [0.0; NODES], pull: 0.0, at: 0.5 }
    }
}

fn bell(d: f32) -> f32 {
    if d.abs() > 2.7 { 0.0 } else { (-d * d).exp() }
}

impl Liquid {
    /// Advances by `dt` seconds. `hover` is the pointer (0–1 along the glass) and
    /// how strongly it pulls. `reach` is the width of that pull, as a share of the glass.
    /// Returns whether it is still moving.
    fn step(&mut self, dt: f32, hover: Option<(f32, f32)>, reach: f32) -> bool {
        const STEPS: usize = 6;
        const SPREAD: f32 = 9000.0;
        const STIFF: f32 = 210.0;
        const DRAG: f32 = 10.5;
        const LIFT: f32 = 3.4;
        let (goal, x) = hover.map_or((0.0, self.at), |(x, k)| (k, x));
        if self.pull < 0.02 && goal > 0.0 {
            self.at = x; // arrives where the pointer is, instead of sweeping across
        }
        self.pull += (goal - self.pull) * (1.0 - (-dt * 11.0).exp());
        self.at += (x - self.at) * (1.0 - (-dt * 20.0).exp());
        let mut want = [0.0; NODES];
        for (i, w) in want.iter_mut().enumerate() {
            *w = LIFT * self.pull * bell((i as f32 / (NODES - 1) as f32 - self.at) / reach);
        }
        let h = dt.min(0.04) / STEPS as f32;
        for _ in 0..STEPS {
            // Everything is measured from the wanted shape, so that's exactly where it comes to rest.
            let off: [f32; NODES] = std::array::from_fn(|i| self.u[i] - want[i]);
            for i in 0..NODES {
                let l = off[i.saturating_sub(1)];
                let r = off[(i + 1).min(NODES - 1)];
                let a = SPREAD * (l - 2.0 * off[i] + r) - STIFF * off[i] - DRAG * self.v[i];
                self.v[i] += a * h;
            }
            for i in 0..NODES {
                self.u[i] = (self.u[i] + self.v[i] * h).clamp(-3.0, SWELL - 0.5);
            }
        }
        (goal - self.pull).abs() > 0.01
            || (self.pull > 0.02 && (x - self.at).abs() > 0.0008)
            || self.u.iter().zip(&want).any(|(u, w)| (u - w).abs() > 0.05)
            || self.v.iter().any(|v| v.abs() > 0.8)
    }

    /// A push at `at` (0–1), `width` wide: negative dents, positive swells. DIPs a second.
    fn push(&mut self, at: f32, width: f32, speed: f32) {
        for (i, v) in self.v.iter_mut().enumerate() {
            *v += speed * bell((i as f32 / (NODES - 1) as f32 - at) / width);
        }
    }

    fn height(&self, t: f32) -> f32 {
        let p = t.clamp(0.0, 1.0) * (NODES - 1) as f32;
        let i = (p as usize).min(NODES - 2);
        // A smooth curve through the springs (Catmull-Rom), so the edge has no corners.
        let (a, b) = (self.u[i.saturating_sub(1)], self.u[i]);
        let (c, d) = (self.u[i + 1], self.u[(i + 2).min(NODES - 1)]);
        let f = p - i as f32;
        b + 0.5 * f * (c - a + f * (2.0 * a - 5.0 * b + 4.0 * c - d + f * (3.0 * (b - c) + d - a)))
    }

    fn peak(&self) -> f32 {
        self.u.iter().fold(0.0, |a: f32, &b| a.max(b))
    }
}

// ---------- drawing ----------

#[derive(Clone, Copy, PartialEq)]
struct Look {
    tint: [f32; 3],
    /// 0–1.
    amount: f32,
}

impl Look {
    /// From the frost's 0xAABBGGRR tint. The clear rim wants a little more of it than the frost.
    fn from_abgr(c: u32) -> Self {
        let ch = |s: u32| ((c >> s) & 255) as f32;
        Look { tint: [ch(0), ch(8), ch(16)], amount: (0.05 + ch(24) / 255.0 * 0.85).min(0.5) }
    }
}

/// How one column of the edge looks: height, slope, and light from the pointer.
type Column = (f32, f32, f32);

/// Draws the lens into `out` (premultiplied BGRA, `lw` × `lh`, already clear
/// except for pixels in `shape.px`). `origin` is the lens's top left on screen.
/// Columns that look the same as in `last` are left alone; an empty `last`
/// draws everything. Returns the range of columns drawn.
fn draw(shape: &Shape, back: &Backdrop, origin: (i32, i32), liq: &Liquid, look: Look, last: &mut Vec<Column>, out: &mut [u32]) -> Option<(i32, i32)> {
    let sc = shape.scale;
    let pad = shape.pad as f32;
    let (ox, oy) = ((origin.0 - back.x) as f32, (origin.1 - back.y) as f32);
    let rim = RIM * sc;
    // Below the dock there are only a few pixels of screen left to look at.
    let below = (back.y + back.h - (origin.1 + shape.pad + shape.h)) as f32;
    let reach_down = (REACH * sc).min(below - 1.0).max(1.0);
    let glint_x = pad + liq.at * shape.w as f32;
    let glint_w = 70.0 * sc;
    let have = !back.px.is_empty();
    let all = last.len() != shape.lw as usize;
    if all {
        last.clear();
        last.resize(shape.lw as usize, (0.0, 0.0, 0.0));
    }
    let mut range: Option<(i32, i32)> = None;
    for x in 0..shape.lw {
        let t = |x: f32| (x - pad) / shape.w as f32;
        let fx = x as f32 + 0.5;
        let h = liq.height(t(fx)) * sc;
        let slope = (liq.height(t(fx + 2.0)) - liq.height(t(fx - 2.0))) * sc / 4.0;
        let near = liq.pull * bell((fx - glint_x) / glint_w);
        let was = &mut last[x as usize];
        // Smaller changes than these can't be seen.
        if !all && (h - was.0).abs() < 0.04 && (slope - was.1).abs() < 0.01 && (near - was.2).abs() < 0.015 {
            continue;
        }
        *was = (h, slope, near);
        range = Some((range.map_or(x, |r| r.0), x + 1));
        for p in &shape.px[shape.col[x as usize] as usize..shape.col[x as usize + 1] as usize] {
            let (up, down) = ((-p.ny).max(0.0), p.ny.max(0.0));
            let s = p.s + h * (up + 0.45 * down);
            let cover = (s + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                out[p.at as usize] = 0;
                continue;
            }
            // The swelling tilts the edge.
            let nx = p.nx + slope * (up - 0.45 * down);
            let ny = p.ny;
            let t = (1.0 - s.max(0.0) / rim).clamp(0.0, 1.0);

            // Refraction: the rim looks past the edge, further the closer it is to it.
            let reach = if down > 0.3 { reach_down } else { REACH * sc };
            let bend = 1.0 + (reach - 1.0) * t * t.sqrt();
            let (bx, by) = (ox + p.x as f32 + 0.5, oy + p.y as f32 + 0.5);
            let look_at = |k: f32| {
                let d = s.max(0.0) + bend * k;
                (bx + nx * d, by + ny * d)
            };
            let mut c = [24.0, 24.0, 28.0];
            if have && p.solid > 0.0 {
                // Red bends least and blue most: a thin fringe of colour, as in real glass.
                for (v, (k, sh)) in c.iter_mut().zip([(0.88, 16), (1.0, 8), (1.12, 0)]) {
                    let (x, y) = look_at(k);
                    *v = back.sample(x, y, sh);
                }
            }
            // Thick glass is a touch deeper at the edge, plus the style's tint.
            let deep = 1.0 - 0.2 * t * t;
            for (v, tint) in c.iter_mut().zip(look.tint) {
                *v = (*v * (1.0 - look.amount) + tint * look.amount) * deep;
            }

            // Light, from the upper left: a crisp line on the edge, a faint one opposite, and
            // a soft caustic where the rim meets the frost.
            let lit = (-0.42 * nx - 0.91 * ny).clamp(-1.0, 1.0);
            let edge = 0.2 + if lit > 0.0 { 0.5 * lit * lit.sqrt() } else { 0.26 * lit * lit };
            let line = bell((s - 0.7 * sc) / (0.75 * sc)) * (edge + 0.38 * near);
            let inner = bell((s - (rim - 2.0 * sc)) / (2.2 * sc)) * (0.05 + 0.07 * down + 0.1 * near);
            let light = (line + inner).min(0.95);

            let body = p.solid;
            let a = cover * (light + body * (1.0 - light));
            let mut o = ((a * 255.0 + 0.5) as u32) << 24;
            for (v, sh) in c.iter().zip([16, 8, 0]) {
                let v = cover * (255.0 * light + v * body * (1.0 - light));
                o |= ((v.min(a * 255.0) + 0.5) as u32) << sh;
            }
            out[p.at as usize] = o;
        }
    }
    range
}

// ---------- windows ----------

#[derive(Default)]
struct Pane {
    frost: isize,
    lens: isize,
    /// The frost's tint now, 0xAABBGGRR.
    tint: u32,
    radius: f32,
    /// The glass on screen: left, top, width, height (px).
    rect: (i32, i32, i32, i32),
    scale: f32,
    shown: bool,
    shape: Option<Shape>,
    back: Backdrop,
    liquid: Liquid,
    /// Needs drawing in full, even if the liquid is still.
    dirty: bool,
    /// How each column was last drawn.
    drawn: Vec<Column>,
    pressed: bool,
    /// When it last moved: while it slides, it keeps the picture `prepare` took.
    moved: Option<Instant>,
}

static STATE: Mutex<Vec<Pane>> = Mutex::new(Vec::new());
static CHANGED: Condvar = Condvar::new();
/// The dock's tint, 0xAABBGGRR (set by the dock page from the chosen style).
static TINT: AtomicU32 = AtomicU32::new(0x0E1C1818);
/// The colour of the light in the room, 0xRRGGBB: the wallpaper's, softened.
static AMBIENT: AtomicU32 = AtomicU32::new(0x6E7890);

/// The frost's tint for what's behind it, 0xAABBGGRR. A fixed dark tint turns
/// glass over a dark app into a black slab. Real glass catches the light of the
/// room, so over dark things it takes on the wallpaper's colour, over bright
/// things it turns smoky enough for white text, and in between it stays clear.
fn mood(kind: usize, behind: f32) -> u32 {
    let chosen = TINT.load(Ordering::SeqCst);
    // A style (or your own opacity) that asks for a solid tint gets it.
    if kind == DOCK && chosen >> 24 > 0x40 {
        return chosen;
    }
    let dark = 1.0 - smooth(50.0, 140.0, behind);
    let bright = smooth(110.0, 215.0, behind);
    let amount = 0.08 + 0.24 * dark + 0.44 * bright;
    let room = AMBIENT.load(Ordering::SeqCst);
    let mix = |sh: u32, smoke: f32| (((room >> sh) & 255) as f32 * (1.0 - bright) + smoke * bright) as u32;
    ((amount * 255.0) as u32) << 24 | mix(0, 30.0) << 16 | mix(8, 22.0) << 8 | mix(16, 22.0)
}

/// Brings a wallpaper's average colour to the brightness of soft light, a
/// little more vivid (averages come out greyish).
fn room_light(rgb: [f32; 3]) -> u32 {
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let l = luma(rgb).max(1.0);
    let vivid = rgb.map(|v| (v / l * 118.0 - 118.0) * 1.35 + 118.0);
    // A pale cool grey for wallpapers without colour, and as a leaven for all.
    let out: Vec<u32> = vivid.iter().zip([108.0, 118.0, 140.0]).map(|(v, g)| (v * 0.75 + g * 0.25).clamp(40.0, 190.0) as u32).collect();
    out[0] << 16 | out[1] << 8 | out[2]
}

/// Reads the wallpaper's colour, now and every few minutes (it may be a slideshow).
fn watch_wallpaper() {
    let _ = std::thread::Builder::new().name("ledge-light".into()).spawn(|| loop {
        let colour = crate::shell::wallpaper_colour();
        if let Some(c) = colour {
            AMBIENT.store(room_light(c), Ordering::SeqCst);
        }
        // Right after sign-in Windows may not have the picture ready yet.
        std::thread::sleep(Duration::from_secs(if colour.is_some() { 180 } else { 5 }));
    });
}

/// The tint for a window with its own frost (banners, the voice card).
pub fn tint_at(x: i32, y: i32, w: i32, h: i32) -> u32 {
    let behind = Grab::new(w, h).map(|mut g| {
        g.take(x, y);
        Backdrop::new((x, y, w, h), g.pixels().to_vec()).luma()
    });
    mood(PANEL, behind.unwrap_or(60.0))
}

/// Retints a pane's frost if what's behind it now calls for it. Returns what to
/// apply once the lock is released.
fn retint(kind: usize, p: &mut Pane) -> Option<(isize, u32)> {
    let want = mood(kind, p.back.luma());
    let far = [0, 8, 16, 24].iter().any(|sh| ((want >> sh) & 255).abs_diff((p.tint >> sh) & 255) > 5);
    far.then(|| {
        p.tint = want;
        p.dirty = true;
        (p.frost, want)
    })
}

fn apply_tint(todo: Option<(isize, u32)>) {
    if let Some((frost, color)) = todo {
        crate::flyout::blur_behind(HWND(frost as *mut _), 4, color);
    }
}

fn state() -> MutexGuard<'static, Vec<Pane>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

unsafe extern "system" fn plain_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

fn window(layered: bool, owner: Option<HWND>) -> Option<HWND> {
    unsafe {
        let inst = GetModuleHandleW(None).ok()?;
        let class = w!("LedgeGlass");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(plain_proc),
            hInstance: inst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let mut ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST;
        if layered {
            ex |= WS_EX_LAYERED;
        }
        CreateWindowExW(ex, class, w!(""), WS_POPUP, 0, 0, 10, 10, owner, None, Some(inst.into()), None).ok()
    }
}

/// Puts glass behind `content`. Call on the content window's own thread.
pub fn attach(kind: usize, content: HWND, radius: f32) {
    let Some(frost) = window(false, None) else { return };
    let Some(lens) = window(true, Some(frost)) else { return };
    let tint = mood(kind, 60.0);
    crate::flyout::blur_behind(frost, 4, tint);
    unsafe {
        let set = |h: HWND, corner: windows::Win32::Graphics::Dwm::DWM_WINDOW_CORNER_PREFERENCE| {
            let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, size_of_val(&corner) as u32);
            let none = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR, &none as *const _ as *const _, size_of_val(&none) as u32);
        };
        // The frost keeps Windows' rounded corners and soft shadow; the lens draws its own edge.
        set(frost, DWMWCP_ROUND);
        set(lens, DWMWCP_DONOTROUND);
        set(content, DWMWCP_DONOTROUND);
        SetWindowLongPtrW(content, GWLP_HWNDPARENT, lens.0 as isize);
    }
    let mut st = state();
    if st.is_empty() {
        st.resize_with(PANES, Pane::default);
        start();
    }
    st[kind] = Pane { tint, frost: frost.0 as isize, lens: lens.0 as isize, radius, scale: 1.0, ..Default::default() };
}

/// Retints the dock (live while you try styles in Settings).
pub fn tint(color: u32) {
    if TINT.swap(color, Ordering::SeqCst) == color {
        return;
    }
    let todo = {
        let mut st = state();
        let Some(p) = st.get_mut(DOCK) else { return };
        retint(DOCK, p)
    };
    apply_tint(todo);
    CHANGED.notify_all();
}

/// Moves the glass to a rectangle on screen (px) and shows it. The content
/// window is moved by its owner; ownership keeps the three stacked.
pub fn place(kind: usize, x: i32, y: i32, w: i32, h: i32, scale: f64) {
    let scale = scale as f32;
    let (frost, lens, pad) = {
        let mut st = state();
        let Some(p) = st.get_mut(kind).filter(|p| p.lens != 0) else { return };
        if (p.rect.2, p.rect.3) != (w, h) || p.scale != scale {
            p.shape = None;
        }
        if !p.shown || p.rect != (x, y, w, h) || p.shape.is_none() {
            p.dirty = true;
        }
        if (p.rect.0, p.rect.1) != (x, y) {
            p.moved = Some(Instant::now());
        }
        p.rect = (x, y, w, h);
        p.scale = scale;
        p.shown = true;
        (p.frost, p.lens, (SWELL * scale).ceil() as i32 + 1)
    };
    // Outside the lock: moving a window calls into the thread that owns it.
    let i = (INSET * scale).round() as i32;
    unsafe {
        let hw = |h: isize| HWND(h as *mut _);
        let show = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        let _ = SetWindowPos(hw(frost), Some(HWND_TOPMOST), x + i, y + i, (w - 2 * i).max(1), (h - 2 * i).max(1), show);
        let _ = SetWindowPos(hw(lens), Some(HWND_TOPMOST), x - pad, y - pad, 0, 0, show | SWP_NOSIZE);
    }
    CHANGED.notify_all();
}

pub fn hide(kind: usize) {
    let (frost, lens) = {
        let mut st = state();
        let Some(p) = st.get_mut(kind).filter(|p| p.shown) else { return };
        p.shown = false;
        p.liquid = Liquid::default();
        (p.frost, p.lens)
    };
    for h in [lens, frost] {
        unsafe {
            let _ = ShowWindow(HWND(h as *mut _), SW_HIDE);
        }
    }
}

/// The area the rim can see: the glass and `REACH` around it, inside the monitor.
fn view(x: i32, y: i32, w: i32, h: i32, scale: f32) -> (i32, i32, i32, i32) {
    let m = (REACH * scale * 1.15).ceil() as i32 + 1;
    let (mon, _) = crate::appbar::monitor();
    let (l, t) = ((x - m).max(mon.left), (y - m).max(mon.top));
    let (r, b) = ((x + w + m).min(mon.right), (y + h + m).min(mon.bottom));
    (l, t, (r - l).max(1), (b - t).max(1))
}

/// Looks at the desktop before the glass covers it, and draws the lens for
/// where it's about to be. Call just before showing it.
pub fn prepare(kind: usize, x: i32, y: i32, w: i32, h: i32, scale: f64) {
    let v = view(x, y, w, h, scale as f32);
    let Some(mut g) = Grab::new(v.2, v.3) else { return };
    g.take(v.0, v.1);
    let todo = {
        let mut st = state();
        let Some(p) = st.get_mut(kind).filter(|p| p.lens != 0) else { return };
        p.back = Backdrop::new(v, g.pixels().to_vec());
        p.dirty = true;
        retint(kind, p)
    };
    apply_tint(todo);
}

/// The glass just arrived: let it slosh.
pub fn splash(kind: usize) {
    if calm() {
        return;
    }
    if let Some(p) = state().get_mut(kind) {
        p.liquid.push(0.5, 0.42, 58.0);
        p.dirty = true;
    }
    CHANGED.notify_all();
}

/// "Reduce motion" keeps the glass, without the liquid.
fn calm() -> bool {
    config::get().appearance.motion == "reduced"
}

// ---------- GDI surfaces ----------

/// A bitmap we can both draw on and hand to GDI.
struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Surface {
    fn new(w: i32, h: i32) -> Option<Self> {
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top row first
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            let old = SelectObject(dc, HGDIOBJ(bmp.0));
            Some(Surface { dc, bmp, old, bits: bits as *mut u32, w, h })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

struct Grab(Surface);

impl Grab {
    fn new(w: i32, h: i32) -> Option<Self> {
        Surface::new(w, h).map(Grab)
    }

    fn take(&mut self, x: i32, y: i32) {
        unsafe {
            let screen = GetDC(None);
            let _ = BitBlt(self.0.dc, 0, 0, self.0.w, self.0.h, Some(screen), x, y, SRCCOPY);
            let _ = GdiFlush();
            ReleaseDC(None, screen);
        }
    }

    fn pixels(&mut self) -> &[u32] {
        self.0.pixels()
    }
}

// ---------- threads ----------

fn start() {
    std::thread::Builder::new().name("ledge-glass".into()).spawn(render_loop).expect("spawn glass");
    watch_wallpaper();
    std::thread::Builder::new().name("ledge-glass-eye".into()).spawn(watch_loop).expect("spawn glass eye");
}

/// Waits until some glass is on screen.
fn wait_shown() {
    let g = state();
    let _g = CHANGED.wait_while(g, |s| !s.iter().any(|p| p.shown)).unwrap_or_else(|e| e.into_inner());
}

/// Keeps each pane's picture of the desktop fresh: ~15 times a second while
/// things move behind it, down to 4 once it has been still for a while.
fn watch_loop() {
    let mut grabs: [Option<Grab>; PANES] = Default::default();
    let mut quiet = 0u32;
    loop {
        wait_shown();
        let mut changed = false;
        for kind in 0..PANES {
            let todo = {
                let st = state();
                let p = &st[kind];
                let still = p.moved.is_none_or(|t| t.elapsed() > Duration::from_millis(60));
                (p.shown && still).then(|| view(p.rect.0, p.rect.1, p.rect.2, p.rect.3, p.scale))
            };
            let Some(v) = todo else { continue };
            if grabs[kind].as_ref().is_none_or(|g| (g.0.w, g.0.h) != (v.2, v.3)) {
                grabs[kind] = Grab::new(v.2, v.3);
            }
            let Some(g) = grabs[kind].as_mut() else { continue };
            g.take(v.0, v.1); // waits for the next frame, so not under the lock
            let mut st = state();
            let p = &mut st[kind];
            let (x, y, w, h) = p.rect;
            if !p.shown || view(x, y, w, h, p.scale) != v {
                continue; // it moved meanwhile
            }
            let same = (p.back.x, p.back.y, p.back.w, p.back.h) == v;
            if !same {
                p.back = Backdrop::new(v, g.pixels().to_vec());
            }
            let out = (p.liquid.peak() + 1.0) * p.scale + 1.0;
            let r = (p.radius * p.scale).min(h as f32 / 2.0) + out;
            let hole = (x as f32 - out, y as f32 - out, (x + w) as f32 + out, (y + h) as f32 + out, r);
            if !same || p.back.update(g.pixels(), Some(hole)) {
                p.dirty = true;
                changed = true;
                let todo = retint(kind, p);
                drop(st);
                apply_tint(todo);
            }
        }
        if changed {
            CHANGED.notify_all();
            quiet = 0;
        } else {
            quiet += 1;
        }
        std::thread::sleep(Duration::from_millis(if quiet > 20 { 230 } else { 48 }));
    }
}

fn render_loop() {
    let mut surfaces: [Option<Surface>; PANES] = Default::default();
    let mut last = Instant::now();
    loop {
        wait_shown();
        let dt = last.elapsed().as_secs_f32().clamp(0.001, 0.04);
        last = Instant::now();
        let mut pt = POINT::default();
        let down = unsafe {
            let _ = GetCursorPos(&mut pt);
            GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0
        };
        let calm = calm();
        let mut moving = false;
        for kind in 0..PANES {
            let (lens, range) = {
                let mut st = state();
                let p = &mut st[kind];
                if !p.shown {
                    continue;
                }
                if p.shape.is_none() {
                    let (mon, _) = crate::appbar::monitor();
                    let room = mon.bottom - (p.rect.1 + p.rect.3);
                    p.shape = Some(Shape::new(p.rect.2, p.rect.3, p.scale, p.radius, room));
                    p.dirty = true;
                    surfaces[kind] = None;
                }
                let alive = !calm && stir(p, kind, pt, down, dt);
                moving |= alive;
                if !alive && !p.dirty {
                    continue;
                }
                if std::mem::take(&mut p.dirty) {
                    p.drawn.clear();
                }
                let shape = p.shape.as_ref().unwrap();
                let slot = &mut surfaces[kind];
                if slot.as_ref().is_none_or(|s| (s.w, s.h) != (shape.lw, shape.lh)) {
                    *slot = Surface::new(shape.lw, shape.lh);
                    p.drawn.clear();
                }
                let Some(s) = slot.as_mut() else { continue };
                let origin = (p.rect.0 - shape.pad, p.rect.1 - shape.pad);
                let Some(range) = draw(shape, &p.back, origin, &p.liquid, Look::from_abgr(p.tint), &mut p.drawn, s.pixels()) else { continue };
                (p.lens, range)
            };
            if let Some(s) = &surfaces[kind] {
                present(HWND(lens as *mut _), s, range);
            }
        }
        if moving {
            unsafe {
                let _ = DwmFlush(); // once per screen refresh
            }
        } else {
            let g = state();
            let _ = CHANGED.wait_timeout_while(g, Duration::from_millis(33), |s| !s.iter().any(|p| p.shown && p.dirty));
        }
    }
}

/// Feeds the pointer into the liquid and moves it on. Returns whether it's moving.
fn stir(p: &mut Pane, kind: usize, pt: POINT, down: bool, dt: f32) -> bool {
    let (x, y, w, h) = p.rect;
    let near = 14.0 * p.scale;
    let (px, py) = (pt.x as f32, pt.y as f32);
    let inside = px > x as f32 - near && px < (x + w) as f32 + near && py > y as f32 - near && py < (y + h) as f32 + near;
    let along = ((px - x as f32) / w as f32).clamp(0.0, 1.0);
    // The dock is thin, so the whole pill answers; a tall panel only near its top edge.
    let k = if kind == DOCK { 1.0 } else { bell((py - y as f32) / (46.0 * p.scale)) };
    let hover = (inside && k > 0.05).then_some((along, k));
    let width_dip = w as f32 / p.scale;
    if inside && down && !p.pressed {
        p.liquid.push(along, 30.0 / width_dip, -105.0 * k.max(0.25));
    }
    p.pressed = down;
    p.liquid.step(dt, hover, 58.0 / width_dip)
}

/// Shows the columns that were redrawn.
fn present(lens: HWND, s: &Surface, (left, right): (i32, i32)) {
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
    let size = SIZE { cx: s.w, cy: s.h };
    let from = POINT::default();
    unsafe {
        let _ = GdiFlush();
        let dirty = RECT { left, top: 0, right, bottom: s.h };
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            psize: &size,
            hdcSrc: s.dc,
            pptSrc: &from,
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: &dirty,
            ..Default::default()
        };
        let _ = UpdateLayeredWindowIndirect(lens, &info);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stripes(w: i32, h: i32) -> Backdrop {
        let px = (0..w * h).map(|i| if (i % w) / 6 % 2 == 0 { 0xFF3060C0 } else { 0xFFF0D090 }).collect();
        Backdrop::new((0, 0, w, h), px)
    }

    fn drawn(liq: &Liquid) -> (Shape, Vec<u32>) {
        let shape = Shape::new(400, 54, 1.0, 27.0, 8);
        let mut out = vec![0; (shape.lw * shape.lh) as usize];
        draw(&shape, &stripes(440, 90), (12, 12), liq, Look::from_abgr(0x0E1C1818), &mut Vec::new(), &mut out);
        (shape, out)
    }

    #[test]
    fn rim_is_solid_where_there_is_no_frost_and_clear_in_the_middle() {
        let (s, out) = drawn(&Liquid::default());
        let a = |x: i32, y: i32| out[(((y + s.pad) * s.lw) + x + s.pad) as usize] >> 24;
        assert_eq!(a(200, 3), 255, "top band");
        assert_eq!(a(200, 51), 255, "bottom band");
        assert_eq!(a(2, 27), 255, "round end");
        assert_eq!(a(200, 27), 0, "the frost shows through the middle");
        assert_eq!(a(200, -4), 0, "nothing outside a resting edge");
        assert_eq!(a(1, 1), 0, "the corners are round");
    }

    /// Redrawing only what moved must give the same picture as redrawing it all.
    #[test]
    fn partial_redraws_match_a_full_one() {
        let mut l = Liquid::default();
        let (shape, back) = (Shape::new(900, 54, 1.0, 27.0, 8), stripes(940, 90));
        let look = Look::from_abgr(0x0E1C1818);
        let (mut last, mut part) = (Vec::new(), vec![0; (shape.lw * shape.lh) as usize]);
        assert_eq!(draw(&shape, &back, (12, 12), &l, look, &mut last, &mut part), Some((0, shape.lw)));
        assert_eq!(draw(&shape, &back, (12, 12), &l, look, &mut last, &mut part), None, "still water costs nothing");
        let mut widest = 0;
        for i in 0..60 {
            l.step(1.0 / 60.0, Some((0.3 + i as f32 * 0.002, 1.0)), 58.0 / 900.0);
            if let Some((a, b)) = draw(&shape, &back, (12, 12), &l, look, &mut last, &mut part) {
                widest = widest.max(b - a);
            }
        }
        assert!(widest < shape.lw * 2 / 3, "a swell stays local: {widest}");
        let mut full = vec![0; part.len()];
        draw(&shape, &back, (12, 12), &l, look, &mut Vec::new(), &mut full);
        let off = |a: u32, b: u32| [24, 16, 8, 0].iter().map(|s| ((a >> s) & 255).abs_diff((b >> s) & 255)).max().unwrap();
        let worst = part.iter().zip(&full).map(|(a, b)| off(*a, *b)).max().unwrap();
        assert!(worst <= 24, "off by {worst}");
    }

    #[test]
    fn frost_is_never_black_and_white_text_always_reads() {
        // What the frost looks like in the end over a plain backdrop of brightness `b`.
        for kind in [DOCK, PANEL] {
            let seen = |b: f32| {
                let t = mood(kind, b);
                let a = (t >> 24) as f32 / 255.0;
                b * (1.0 - a) + ((t >> 8) & 255) as f32 * a
            };
            assert!(seen(0.0) > 28.0, "over black: {}", seen(0.0));
            assert!(seen(255.0) < 165.0, "over white: {}", seen(255.0));
            assert!((seen(100.0) - 100.0).abs() < 12.0, "clear in between: {}", seen(100.0));
        }
        // A dark blue wallpaper gives a soft blue light, a grey one a cool grey.
        let c = room_light([10.0, 20.0, 60.0]);
        assert!(c & 255 > (c >> 16) + 40, "{c:06x}");
    }

    #[test]
    fn colours_never_exceed_their_alpha() {
        let mut l = Liquid::default();
        l.push(0.3, 0.1, 90.0);
        l.step(0.03, Some((0.3, 1.0)), 0.1);
        for p in drawn(&l).1 {
            let a = p >> 24;
            assert!([16, 8, 0].iter().all(|s| (p >> s) & 255 <= a), "{p:08x}");
        }
    }

    #[test]
    fn the_edge_swells_to_the_pointer_and_comes_to_rest() {
        let mut l = Liquid::default();
        for _ in 0..200 {
            l.step(1.0 / 60.0, Some((0.25, 1.0)), 0.1);
        }
        assert!(l.height(0.25) > 2.0 && l.height(0.8).abs() < 0.3);
        let (s, out) = drawn(&l);
        let above = out[((s.pad - 2) * s.lw + s.pad + 100) as usize] >> 24;
        assert!(above > 200, "the glass itself reaches out: {above}");
        let mut frames = 0;
        while l.step(1.0 / 60.0, None, 0.1) {
            frames += 1;
            assert!(frames < 240, "still moving after 4 s");
        }
        assert!(l.peak() < 0.1);
    }

    #[test]
    fn stays_calm_at_any_frame_rate() {
        for dt in [0.001f32, 0.016, 0.04, 0.5] {
            let mut l = Liquid::default();
            l.push(0.5, 0.05, -400.0);
            // Four seconds, however long a frame takes (one never counts for more than 0.04 s).
            for _ in 0..(4.0 / dt.min(0.04)) as usize {
                l.step(dt, Some((0.9, 1.0)), 0.05);
                assert!(l.u.iter().all(|u| u.is_finite() && u.abs() <= SWELL));
            }
            assert!(l.v.iter().all(|v| v.abs() < 0.8), "settles at dt {dt}");
        }
    }

    #[test]
    fn the_glass_never_sees_itself() {
        let mut b = stripes(100, 60);
        let before = b.px.clone();
        let fresh = vec![0xFF00FF00; 6000];
        assert!(b.update(&fresh, Some((20.0, 20.0, 80.0, 50.0, 10.0))));
        assert_eq!(b.px[35 * 100 + 50], before[35 * 100 + 50], "inside keeps what was there");
        assert_eq!(b.px[10 * 100 + 50], 0xFF00FF00, "outside is fresh");
        assert_eq!(b.px[20 * 100 + 21], 0xFF00FF00, "so are the round corners");
        assert!(!b.update(&fresh, Some((20.0, 20.0, 80.0, 50.0, 10.0))), "no change, no redraw");
    }

    /// Draws the dock and a panel over a colourful picture, to look at.
    /// `cargo test --lib live_glass -- --ignored --nocapture` (LEDGE_OUT = folder)
    #[test]
    #[ignore]
    fn live_glass_picture() {
        let dir = std::env::var("LEDGE_OUT").expect("LEDGE_OUT");
        let sc = 2.0f32;
        for (name, w, h, r, hover) in [("dock", 900, 54, 27.0, true), ("rest", 900, 54, 27.0, false), ("panel", 380, 300, PANEL_R, false)] {
            let (pw, ph) = ((w as f32 * sc) as i32, (h as f32 * sc) as i32);
            let m = 60;
            let (bw, bh) = (pw + 2 * m, ph + 2 * m);
            let px: Vec<u32> = (0..bw * bh)
                .map(|i| {
                    let (x, y) = ((i % bw) as f32, (i / bw) as f32);
                    let v = |f: f32, o: f32| ((x * f + y * f * 0.7 + o).sin() * 0.5 + 0.5) * 255.0;
                    let text = (y as i32 / 14) % 3 == 0 && (x as i32 / 5 + (y as i32 / 14) * 7) % 4 != 0;
                    let k = if text { 0.25 } else { 1.0 };
                    let (r, g, b) = (v(0.006, 0.0) * k, v(0.004, 2.0) * k, v(0.007, 4.0) * k);
                    0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32
                })
                .collect();
            let back = Backdrop::new((0, 0, bw, bh), px);
            let mut l = Liquid::default();
            if hover {
                for _ in 0..90 {
                    l.step(1.0 / 60.0, Some((0.35, 1.0)), 58.0 / w as f32);
                }
                l.push(0.7, 0.04, -160.0);
                for _ in 0..5 {
                    l.step(1.0 / 60.0, Some((0.35, 1.0)), 58.0 / w as f32);
                }
            }
            let shape = Shape::new(pw, ph, sc, r, m);
            let mut out = vec![0u32; (shape.lw * shape.lh) as usize];
            let t = Instant::now();
            for _ in 0..50 {
                draw(&shape, &back, (m - shape.pad, m - shape.pad), &l, Look::from_abgr(mood(if name == "panel" { PANEL } else { DOCK }, back.luma())), &mut Vec::new(), &mut out);
            }
            println!("{name}: {:.2} ms a frame, {} px", t.elapsed().as_secs_f64() * 20.0, shape.px.len());
            // Stand-in for the frost: a crude blur of the same picture.
            let mut img = back.px.clone();
            let i = (INSET * sc) as i32;
            for y in 0..ph - 2 * i {
                for x in 0..pw - 2 * i {
                    if depth(x as f32, y as f32, (pw - 2 * i) as f32, (ph - 2 * i) as f32, FROST_R * sc).0 < 0.0 {
                        continue;
                    }
                    let (cx, cy) = (x + i + m, y + i + m);
                    let mut c = [0u32; 3];
                    for dy in -4..=4 {
                        for dx in -4..=4 {
                            let p = back.px[((cy + dy * 6).clamp(0, bh - 1) * bw + (cx + dx * 6).clamp(0, bw - 1)) as usize];
                            for (o, s) in c.iter_mut().zip([16, 8, 0]) {
                                *o += (p >> s) & 255;
                            }
                        }
                    }
                    img[(cy * bw + cx) as usize] = 0xFF00_0000 | (c[0] / 81) << 16 | (c[1] / 81) << 8 | c[2] / 81;
                }
            }
            for y in 0..shape.lh {
                for x in 0..shape.lw {
                    let s = out[(y * shape.lw + x) as usize];
                    let d = &mut img[((y + m - shape.pad) * bw + x + m - shape.pad) as usize];
                    let inv = 255 - (s >> 24);
                    let mut o = 0xFF00_0000;
                    for sh in [16, 8, 0] {
                        o |= (((s >> sh) & 255) + ((*d >> sh) & 255) * inv / 255).min(255) << sh;
                    }
                    *d = o;
                }
            }
            let rgb: Vec<u8> = img.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            let f = std::fs::File::create(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
            let mut e = png::Encoder::new(std::io::BufWriter::new(f), bw as u32, bh as u32);
            e.set_color(png::ColorType::Rgb);
            e.set_depth(png::BitDepth::Eight);
            e.write_header().unwrap().write_image_data(&rgb).unwrap();
        }
    }
}
