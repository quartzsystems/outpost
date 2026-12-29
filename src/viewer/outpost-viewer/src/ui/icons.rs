// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The icons of the toolbar: Tabler's, like the web UI's.

use std::sync::OnceLock;

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke};
use kurbo::{BezPath, PathEl, flatten};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    DeviceDesktop,
    Tools,
    Maximize,
    ChartLine,
    Keyboard,
    Plus,
    Minus,
    ExternalLink,
    ArrowBackUp,
    Minimize,
    MouseOff,
    KeyboardOff,
    DeviceDesktopOff,
    Coffee,
    Clipboard,
    ClipboardTypography,
    Refresh,
}

const ALL: [Icon; 17] = [
    Icon::DeviceDesktop,
    Icon::Tools,
    Icon::Maximize,
    Icon::ChartLine,
    Icon::Keyboard,
    Icon::Plus,
    Icon::Minus,
    Icon::ExternalLink,
    Icon::ArrowBackUp,
    Icon::Minimize,
    Icon::MouseOff,
    Icon::KeyboardOff,
    Icon::DeviceDesktopOff,
    Icon::Coffee,
    Icon::Clipboard,
    Icon::ClipboardTypography,
    Icon::Refresh,
];

/// Tabler draws on 24 by 24, with lines 2 wide.
const SIZE: f32 = 24.0;

impl Icon {
    fn outline(self) -> &'static str {
        match self {
            Self::DeviceDesktop => {
                "M3 5a1 1 0 0 1 1 -1h16a1 1 0 0 1 1 1v10a1 1 0 0 1 -1 1h-16a1 1 0 0 1 -1 -1v-10\
                 M7 20h10M9 16v4M15 16v4"
            }
            Self::Tools => {
                "M3 21h4l13 -13a1.5 1.5 0 0 0 -4 -4l-13 13v4M14.5 5.5l4 4M12 8l-5 -5l-4 4l5 5\
                 M7 8l-1.5 1.5M16 12l5 5l-4 4l-5 -5M16 17l-1.5 1.5"
            }
            Self::Maximize => {
                "M4 8v-2a2 2 0 0 1 2 -2h2M4 16v2a2 2 0 0 0 2 2h2M16 4h2a2 2 0 0 1 2 2v2\
                 M16 20h2a2 2 0 0 0 2 -2v-2"
            }
            Self::ChartLine => "M4 19l16 0M4 15l4 -6l4 2l4 -5l4 4",
            Self::Keyboard => {
                "M2 8a2 2 0 0 1 2 -2h16a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2l0 -8\
                 M6 10l0 .01M10 10l0 .01M14 10l0 .01M18 10l0 .01M6 14l0 .01M18 14l0 .01M10 14l4 .01"
            }
            Self::Plus => "M12 5l0 14M5 12l14 0",
            Self::Minus => "M5 12l14 0",
            Self::ExternalLink => {
                "M12 6h-6a2 2 0 0 0 -2 2v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2 -2v-6M11 13l9 -9M15 4h5v5"
            }
            Self::ArrowBackUp => "M9 14l-4 -4l4 -4M5 10h11a4 4 0 1 1 0 8h-1",
            Self::Minimize => {
                "M15 19v-2a2 2 0 0 1 2 -2h2M15 5v2a2 2 0 0 0 2 2h2M5 15h2a2 2 0 0 1 2 2v2\
                 M5 9h2a2 2 0 0 0 2 -2v-2"
            }
            Self::MouseOff => {
                "M7.733 3.704a3.982 3.982 0 0 1 2.267 -.704h4a4 4 0 0 1 4 4v7m-.1 3.895a4 4 0 0 1 -3.9 \
                 3.105h-4a4 4 0 0 1 -4 -4v-10c0 -.3 .033 -.593 .096 -.874M12 7v1M3 3l18 18"
            }
            Self::KeyboardOff => {
                "M18 18h-14a2 2 0 0 1 -2 -2v-8a2 2 0 0 1 2 -2h2m4 0h10a2 2 0 0 1 2 2v8c0 .554 -.226 \
                 1.056 -.59 1.418M6 10l0 .01M10 10l0 .01M14 10l0 .01M18 10l0 .01M6 14l0 .01\
                 M18 14l0 .01M10 14l4 0M3 3l18 18"
            }
            Self::DeviceDesktopOff => {
                "M8 4h12a1 1 0 0 1 1 1v10a1 1 0 0 1 -1 1m-4 0h-12a1 1 0 0 1 -1 -1v-10a1 1 0 0 1 1 -1\
                 M7 20h10M9 16v4M15 16v4M3 3l18 18"
            }
            Self::Clipboard => {
                "M9 5h-2a2 2 0 0 0 -2 2v12a2 2 0 0 0 2 2h10a2 2 0 0 0 2 -2v-12a2 2 0 0 0 -2 -2h-2\
                 M9 5a2 2 0 0 1 2 -2h2a2 2 0 0 1 2 2a2 2 0 0 1 -2 2h-2a2 2 0 0 1 -2 -2"
            }
            Self::ClipboardTypography => {
                "M9 5h-2a2 2 0 0 0 -2 2v12a2 2 0 0 0 2 2h10a2 2 0 0 0 2 -2v-12a2 2 0 0 0 -2 -2h-2\
                 M9 5a2 2 0 0 1 2 -2h2a2 2 0 0 1 2 2a2 2 0 0 1 -2 2h-2a2 2 0 0 1 -2 -2\
                 M9 12v-1h6v1M12 11v6M11 17h2"
            }
            Self::Refresh => {
                "M20 11a8.1 8.1 0 0 0 -15.5 -2m-.5 -4v4h4M4 13a8.1 8.1 0 0 0 15.5 2m.5 4v-4h-4"
            }
            Self::Coffee => {
                "M3 14c.83 .642 2.077 1.017 3.5 1c1.423 .017 2.67 -.358 3.5 -1c.83 -.642 2.077 -1.017 \
                 3.5 -1c1.423 -.017 2.67 .358 3.5 1M8 3a2.4 2.4 0 0 0 -1 2a2.4 2.4 0 0 0 1 2\
                 M12 3a2.4 2.4 0 0 0 -1 2a2.4 2.4 0 0 0 1 2\
                 M3 10h14v5a6 6 0 0 1 -6 6h-2a6 6 0 0 1 -6 -6v-5\
                 M16.746 16.726a3 3 0 1 0 .252 -5.555"
            }
        }
    }

    /// Its lines, each from point to point.
    fn lines(self) -> &'static [Vec<[f32; 2]>] {
        static LINES: OnceLock<Vec<Vec<Vec<[f32; 2]>>>> = OnceLock::new();
        let all = LINES.get_or_init(|| ALL.map(|icon| flat(icon.outline())).into());
        all.get(self as usize).map_or(&[], Vec::as_slice)
    }

    pub fn paint(self, painter: &Painter, rect: Rect, color: Color32) {
        let scale = rect.width().min(rect.height()) / SIZE;
        let start = rect.center() - egui::vec2(SIZE, SIZE) * scale / 2.0;
        let stroke = Stroke::new((1.75 * scale).max(1.0), color);
        for line in self.lines() {
            let points: Vec<Pos2> = line
                .iter()
                .map(|[x, y]| start + egui::vec2(*x, *y) * scale)
                .collect();
            // The ends are round.
            for end in points.first().into_iter().chain(points.last()) {
                painter.circle_filled(*end, stroke.width / 2.0, color);
            }
            painter.add(Shape::line(points, stroke));
        }
    }
}

#[allow(clippy::cast_possible_truncation)]
fn flat(outline: &str) -> Vec<Vec<[f32; 2]>> {
    let path = BezPath::from_svg(outline).unwrap_or_default();
    let mut lines: Vec<Vec<[f32; 2]>> = Vec::new();
    flatten(path, 0.05, |part| match part {
        PathEl::MoveTo(p) => lines.push(vec![[p.x as f32, p.y as f32]]),
        PathEl::LineTo(p) => {
            if let Some(line) = lines.last_mut() {
                line.push([p.x as f32, p.y as f32]);
            }
        }
        _ => {}
    });
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_has_its_lines() {
        for (i, icon) in ALL.into_iter().enumerate() {
            assert_eq!(icon as usize, i);
            let lines = icon.lines();
            let starts = icon.outline().matches(['M', 'm']).count();
            assert_eq!(lines.len(), starts, "{icon:?}");
            let points = lines.iter().flatten().flatten();
            assert!(points.into_iter().all(|v| (0.0..=SIZE).contains(v)));
        }
    }
}
