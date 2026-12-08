//! Efectos de transición entre dos fotos del visor.

use eframe::egui::{
    self, emath::Rot2, load::SizedTexture, pos2, vec2, Color32, Painter, Rect, TextureHandle, Vec2,
};
use serde::{Deserialize, Serialize};
use std::f32::consts::FRAC_PI_2;
use std::time::Instant;

use crate::util::splitmix;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum TransitionKind {
    None,
    Fade,
    FadeBlack,
    Slide,
    SlideUp,
    Cover,
    Zoom,
    Wipe,
    Blinds,
    Box,
    Mosaic,
    Swirl,
    Flip,
    Random,
}

impl TransitionKind {
    pub const ALL: [TransitionKind; 14] = [
        TransitionKind::None,
        TransitionKind::Fade,
        TransitionKind::FadeBlack,
        TransitionKind::Slide,
        TransitionKind::SlideUp,
        TransitionKind::Cover,
        TransitionKind::Zoom,
        TransitionKind::Wipe,
        TransitionKind::Blinds,
        TransitionKind::Box,
        TransitionKind::Mosaic,
        TransitionKind::Swirl,
        TransitionKind::Flip,
        TransitionKind::Random,
    ];

    /// Los efectos reales (lo que puede salir en «Aleatoria»).
    pub const EFFECTS: [TransitionKind; 12] = [
        TransitionKind::Fade,
        TransitionKind::FadeBlack,
        TransitionKind::Slide,
        TransitionKind::SlideUp,
        TransitionKind::Cover,
        TransitionKind::Zoom,
        TransitionKind::Wipe,
        TransitionKind::Blinds,
        TransitionKind::Box,
        TransitionKind::Mosaic,
        TransitionKind::Swirl,
        TransitionKind::Flip,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TransitionKind::None => "Ninguna",
            TransitionKind::Fade => "Fundido",
            TransitionKind::FadeBlack => "Fundido a negro",
            TransitionKind::Slide => "Deslizar",
            TransitionKind::SlideUp => "Deslizar vertical",
            TransitionKind::Cover => "Cubrir",
            TransitionKind::Zoom => "Zoom",
            TransitionKind::Wipe => "Cortinilla",
            TransitionKind::Blinds => "Persianas",
            TransitionKind::Box => "Abrir desde el centro",
            TransitionKind::Mosaic => "Mosaico",
            TransitionKind::Swirl => "Remolino",
            TransitionKind::Flip => "Voltear",
            TransitionKind::Random => "🔀 Aleatoria",
        }
    }

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|&k| k == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

/// Una foto tal como se pintó en pantalla.
#[derive(Clone)]
pub struct Frame {
    pub tex: TextureHandle,
    /// Rectángulo sin rotar (la rotación se aplica alrededor de su centro).
    pub rect: Rect,
    /// Giros de 90° a la derecha.
    pub rot: u8,
}

pub struct Transition {
    pub from: Frame,
    /// Ya resuelta: nunca `None` ni `Random`.
    pub kind: TransitionKind,
    /// 1 = hacia delante, -1 = hacia atrás.
    pub dir: f32,
    pub seed: u64,
    pub start: Instant,
    pub secs: f32,
}

impl Transition {
    pub fn progress(&self, now: Instant) -> f32 {
        (now.duration_since(self.start).as_secs_f32() / self.secs.max(0.01)).min(1.0)
    }
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn rand01(seed: u64, i: u64) -> f32 {
    (splitmix(seed ^ i.wrapping_mul(0x9e37_79b9)) >> 40) as f32 / (1u64 << 24) as f32
}

fn moved(r: Rect, scale: f32, offset: Vec2) -> Rect {
    Rect::from_center_size(r.center() + offset, r.size() * scale)
}

/// Encoge la foto en horizontal *en pantalla*, teniendo en cuenta si está girada.
fn squeezed_x(f: &Frame, s: f32) -> Rect {
    let size = if f.rot % 2 == 1 {
        vec2(f.rect.width(), f.rect.height() * s)
    } else {
        vec2(f.rect.width() * s, f.rect.height())
    };
    Rect::from_center_size(f.rect.center(), size)
}

pub fn paint_frame(p: &Painter, f: &Frame, rect: Rect, alpha: f32, angle: f32) {
    if alpha <= 0.0 {
        return;
    }
    let options = egui::ImageOptions {
        tint: Color32::WHITE.gamma_multiply(alpha.min(1.0)),
        rotation: Some((
            Rot2::from_angle(f.rot as f32 * FRAC_PI_2 + angle),
            Vec2::splat(0.5),
        )),
        ..Default::default()
    };
    egui::paint_texture_at(p, rect, &options, &SizedTexture::from_handle(&f.tex));
}

fn black(p: &Painter, r: Rect, alpha: f32) {
    if alpha > 0.0 {
        p.rect_filled(r, 0.0, Color32::from_black_alpha((alpha.min(1.0) * 255.0) as u8));
    }
}

/// Pinta la foto nueva solo dentro de `clip`, tapando lo que hubiera debajo.
fn reveal(p: &Painter, view: Rect, to: Option<&Frame>, clip: Rect, alpha: f32) {
    if alpha <= 0.0 || clip.width() <= 0.0 || clip.height() <= 0.0 {
        return;
    }
    let pc = p.with_clip_rect(clip);
    black(&pc, view, alpha);
    if let Some(to) = to {
        paint_frame(&pc, to, to.rect, alpha, 0.0);
    }
}

/// Pinta un fotograma de la transición. `to` es `None` si la foto nueva aún no ha cargado.
pub fn paint(p: &Painter, view: Rect, tr: &Transition, to: Option<&Frame>, t: f32) {
    let e = ease(t);
    let d = tr.dir;
    let from = &tr.from;
    let (w, h) = (view.width(), view.height());
    let paint_to = |rect_of: &dyn Fn(&Frame) -> Rect, alpha: f32, angle: f32| {
        if let Some(to) = to {
            paint_frame(p, to, rect_of(to), alpha, angle);
        }
    };
    // Al desvanecer la vieja más despacio, el punto medio no se oscurece.
    let fade_out = (2.0 * (1.0 - e)).min(1.0);

    match tr.kind {
        TransitionKind::Fade => {
            paint_frame(p, from, from.rect, fade_out, 0.0);
            paint_to(&|f| f.rect, e, 0.0);
        }
        TransitionKind::FadeBlack => {
            if e < 0.5 {
                paint_frame(p, from, from.rect, 1.0 - 2.0 * e, 0.0);
            } else {
                paint_to(&|f| f.rect, 2.0 * e - 1.0, 0.0);
            }
        }
        TransitionKind::Slide => {
            paint_frame(p, from, from.rect.translate(vec2(-d * w * e, 0.0)), 1.0, 0.0);
            paint_to(&|f| f.rect.translate(vec2(d * w * (1.0 - e), 0.0)), 1.0, 0.0);
        }
        TransitionKind::SlideUp => {
            paint_frame(p, from, from.rect.translate(vec2(0.0, -d * h * e)), 1.0, 0.0);
            paint_to(&|f| f.rect.translate(vec2(0.0, d * h * (1.0 - e))), 1.0, 0.0);
        }
        TransitionKind::Cover => {
            paint_frame(p, from, from.rect, 1.0, 0.0);
            black(p, view, 0.6 * e);
            // La nueva entra sobre un panel negro que tapa a la anterior.
            let off = vec2(d * w * (1.0 - e), 0.0);
            black(p, view.translate(off), 1.0);
            paint_to(&|f| f.rect.translate(off), 1.0, 0.0);
        }
        TransitionKind::Zoom => {
            paint_frame(p, from, moved(from.rect, 1.0 + 0.3 * e, Vec2::ZERO), fade_out, 0.0);
            paint_to(&|f| moved(f.rect, 0.7 + 0.3 * e, Vec2::ZERO), e, 0.0);
        }
        TransitionKind::Wipe => {
            paint_frame(p, from, from.rect, 1.0, 0.0);
            let clip = if d > 0.0 {
                Rect::from_min_max(view.min, pos2(view.left() + w * e, view.bottom()))
            } else {
                Rect::from_min_max(pos2(view.right() - w * e, view.top()), view.max)
            };
            reveal(p, view, to, clip, 1.0);
            // Borde suave en la línea de corte.
            let x = if d > 0.0 { clip.right() } else { clip.left() };
            if e < 1.0 {
                p.vline(
                    x,
                    view.y_range(),
                    egui::Stroke::new(2.0_f32, Color32::from_white_alpha(90)),
                );
            }
        }
        TransitionKind::Blinds => {
            paint_frame(p, from, from.rect, 1.0, 0.0);
            let n = 12;
            for i in 0..n {
                let y0 = view.top() + h * i as f32 / n as f32;
                let y1 = view.top() + h * (i + 1) as f32 / n as f32;
                let clip = Rect::from_min_max(
                    pos2(view.left(), y0),
                    pos2(view.right(), y0 + (y1 - y0) * e),
                );
                reveal(p, view, to, clip, 1.0);
            }
        }
        TransitionKind::Box => {
            paint_frame(p, from, from.rect, 1.0, 0.0);
            reveal(p, view, to, Rect::from_center_size(view.center(), view.size() * e), 1.0);
        }
        TransitionKind::Mosaic => {
            paint_frame(p, from, from.rect, 1.0, 0.0);
            let cols = 10usize;
            let rows = ((cols as f32 * h / w.max(1.0)).round() as usize).clamp(1, 20);
            for r in 0..rows {
                for c in 0..cols {
                    let delay = rand01(tr.seed, (r * cols + c) as u64) * 0.6;
                    let local = ease((t - delay) / 0.4);
                    // Bordes compartidos entre baldosas vecinas: sin rendijas.
                    let tile = Rect::from_min_max(
                        pos2(
                            view.left() + w * c as f32 / cols as f32,
                            view.top() + h * r as f32 / rows as f32,
                        ),
                        pos2(
                            view.left() + w * (c + 1) as f32 / cols as f32,
                            view.top() + h * (r + 1) as f32 / rows as f32,
                        ),
                    );
                    reveal(p, view, to, tile, local);
                }
            }
        }
        TransitionKind::Swirl => {
            paint_frame(p, from, moved(from.rect, 1.0 + 0.15 * e, Vec2::ZERO), fade_out, 0.0);
            paint_to(
                &|f| moved(f.rect, 0.3 + 0.7 * e, Vec2::ZERO),
                (1.5 * e).min(1.0),
                -d * (1.0 - e) * FRAC_PI_2,
            );
        }
        TransitionKind::Flip => {
            if e < 0.5 {
                paint_frame(p, from, squeezed_x(from, 1.0 - 2.0 * e), 1.0, 0.0);
            } else {
                paint_to(&|f| squeezed_x(f, 2.0 * e - 1.0), 1.0, 0.0);
            }
        }
        TransitionKind::None | TransitionKind::Random => paint_to(&|f| f.rect, 1.0, 0.0),
    }
}
