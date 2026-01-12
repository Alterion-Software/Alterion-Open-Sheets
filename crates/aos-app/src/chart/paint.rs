//! Painting a laid out chart (`aos_core::chart::Prim`s) with gpui quads,
//! paths and shaped text, at a point of the window.

use aos_core::chart::{Align, Prim};
use gpui::{App, Bounds, PathBuilder, Pixels, Point, SharedString, TextAlign, TextRun, Window, point, px, size};

use crate::grid::rgb;

/// How long the dashes of a dashed line are, and the gaps between them.
const DASH: f32 = 5.0;
const GAP: f32 = 3.0;

fn stroke(pts: &[(f32, f32)], at: Point<Pixels>, width: f32, color: u32, window: &mut Window) {
    let mut path = PathBuilder::stroke(px(width.max(0.5)));
    let mut first = true;
    for &(x, y) in pts {
        let p = point(at.x + px(x), at.y + px(y));
        if first {
            path.move_to(p);
            first = false;
        } else {
            path.line_to(p);
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, rgb(color));
    }
}

/// A line broken into dashes along its length.
fn dashes(pts: &[(f32, f32)]) -> Vec<[(f32, f32); 2]> {
    let mut out = Vec::new();
    for pair in pts.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
        if len <= 0.0 {
            continue;
        }
        let (ux, uy) = ((x1 - x0) / len, (y1 - y0) / len);
        let mut d = 0.0;
        while d < len {
            let e = (d + DASH).min(len);
            out.push([(x0 + ux * d, y0 + uy * d), (x0 + ux * e, y0 + uy * e)]);
            d = e + GAP;
        }
    }
    out
}

/// Paint `prims` with their origin at `at` (window coordinates).
pub fn paint(prims: &[Prim], at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    for prim in prims {
        match prim {
            Prim::Rect { x, y, w, h, fill, stroke } => {
                let bounds = Bounds::new(point(at.x + px(*x), at.y + px(*y)), size(px(w.max(0.0)), px(h.max(0.0))));
                window.paint_quad(gpui::quad(
                    bounds,
                    px(0.0),
                    fill.map_or(gpui::transparent_black(), rgb),
                    px(if stroke.is_some() { 1.0 } else { 0.0 }),
                    stroke.map_or(gpui::transparent_black(), rgb),
                    gpui::BorderStyle::Solid,
                ));
            }
            Prim::Poly { pts, fill } => {
                let mut path = PathBuilder::fill();
                for (i, &(x, y)) in pts.iter().enumerate() {
                    let p = point(at.x + px(x), at.y + px(y));
                    if i == 0 {
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                }
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(*fill));
                }
            }
            Prim::Line { pts, color, width, dashed } => {
                if *dashed {
                    for dash in dashes(pts) {
                        stroke(&dash, at, *width, *color, window);
                    }
                } else {
                    stroke(pts, at, *width, *color, window);
                }
            }
            Prim::Dot { x, y, r, fill } => {
                let bounds = Bounds::new(point(at.x + px(x - r), at.y + px(y - r)), size(px(r * 2.0), px(r * 2.0)));
                window.paint_quad(gpui::quad(bounds, px(*r), rgb(*fill), px(0.0), gpui::transparent_black(), gpui::BorderStyle::Solid));
            }
            Prim::Text { x, y, text, size: font, color, align, bold } => {
                if text.is_empty() {
                    continue;
                }
                let mut face = gpui::font(crate::fonts::UI_FAMILY);
                if *bold {
                    face.weight = gpui::FontWeight::SEMIBOLD;
                }
                let run = TextRun {
                    len: text.len(),
                    font: face,
                    color: rgb(*color),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(SharedString::from(text.clone()), px(*font), &[run], None);
                let width = f32::from(line.width);
                let left = match align {
                    Align::Left => *x,
                    Align::Center => x - width / 2.0,
                    Align::Right => x - width,
                };
                let height = font * 1.25;
                let origin = point(at.x + px(left), at.y + px(y - height / 2.0));
                let _ = line.paint(origin, px(height), TextAlign::Left, None, window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::dashes;

    #[test]
    fn a_dashed_line_is_cut_into_dashes_and_gaps() {
        let d = dashes(&[(0.0, 0.0), (20.0, 0.0)]);
        assert_eq!(d.len(), 3);
        assert_eq!(d[0], [(0.0, 0.0), (5.0, 0.0)]);
        assert_eq!(d[1], [(8.0, 0.0), (13.0, 0.0)]);
        assert_eq!(d[2], [(16.0, 0.0), (20.0, 0.0)]);
    }
}
