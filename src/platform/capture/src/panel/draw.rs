// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a panel looks like. The typefaces are the system's own.

use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontWeight, GenericFamily, Layout,
    LayoutContext, LineHeight, OverflowWrap, PositionedLayoutItem, StyleProperty,
};
use swash::{
    FontRef,
    scale::{Render, ScaleContext, Source, StrikeWith, image::Content},
};

use super::{Area, Card, opaque};
use crate::{Bitmap, Error};

/// Red, green and blue.
type Paint = [u8; 3];

const BACK: Paint = [0x24, 0x26, 0x2b];
const EDGE: Paint = [0x4a, 0x4d, 0x55];
const TEXT: Paint = [0xf1, 0xf3, 0xf5];
const DIM: Paint = [0xa6, 0xa9, 0xb0];
const BUTTON: Paint = [0x3b, 0x3e, 0x46];
const FIRST: Paint = [0x1c, 0x6d, 0xc9];

/// At a scale of 100 %.
const WIDEST: f32 = 400.0;
const WIDEST_BAR: f32 = 640.0;
const PADDING: f32 = 20.0;
const BAR_PADDING: f32 = 9.0;
const SIZE: f32 = 14.0;
const TITLE_SIZE: f32 = 16.0;
const SMALL: f32 = 12.0;
const BUTTON_HEIGHT: f32 = 32.0;
const BAR_BUTTON_HEIGHT: f32 = 24.0;

pub struct Pen {
    fonts: FontContext,
    layouts: LayoutContext<()>,
    glyphs: ScaleContext,
}

pub struct Drawn {
    pub bitmap: Bitmap,
    pub buttons: Vec<Area>,
}

/// To the next whole pixel.
#[allow(clippy::cast_possible_truncation)]
pub fn whole(v: f32) -> i32 {
    v.ceil() as i32
}

#[allow(clippy::cast_precision_loss)]
fn real(v: i32) -> f32 {
    v as f32
}

/// A text with the room it takes.
struct Text {
    layout: Layout<()>,
    width: i32,
    height: i32,
}

impl Pen {
    pub fn new() -> Result<Self, Error> {
        let mut fonts = FontContext::new();
        if fonts.collection.family_names().next().is_none() {
            return Err(Error::Failed("this device has no typeface".into()));
        }
        Ok(Self {
            fonts,
            layouts: LayoutContext::new(),
            glyphs: ScaleContext::new(),
        })
    }

    fn text(&mut self, text: &str, size: f32, bold: bool, widest: f32) -> Text {
        let fonts = &mut self.fonts;
        let mut how = self.layouts.ranged_builder(fonts, text, 1.0, true);
        let weight = if bold {
            FontWeight::SEMI_BOLD
        } else {
            FontWeight::NORMAL
        };
        for style in [
            StyleProperty::FontFamily(FontFamily::from(GenericFamily::SystemUi)),
            StyleProperty::FontSize(size),
            StyleProperty::FontWeight(weight),
            StyleProperty::LineHeight(LineHeight::Absolute((size * 1.45).ceil())),
            // Also within a word that has no room.
            StyleProperty::OverflowWrap(OverflowWrap::Anywhere),
        ] {
            how.push_default(style);
        }
        let mut layout = how.build(text);
        layout.set_alignment(Alignment::Left, AlignmentOptions::default());
        layout.break_all_lines(Some(widest));
        Text {
            width: whole(layout.width()),
            height: whole(layout.height()),
            layout,
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    fn write(&mut self, on: &mut Bitmap, text: &Text, (x, y): (i32, i32), paint: Paint) {
        let render = Render::new(&[
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
            Source::Outline,
        ]);
        for item in text.layout.lines().flat_map(|l| l.items()) {
            let PositionedLayoutItem::GlyphRun(glyphs) = item else {
                continue;
            };
            let run = glyphs.run();
            let font = run.font();
            let Some(face) = FontRef::from_index(font.data.as_ref(), font.index as usize) else {
                continue;
            };
            let mut scaler = self
                .glyphs
                .builder(face)
                .size(run.font_size())
                .hint(true)
                .normalized_coords(run.normalized_coords().iter().map(|c| c.to_bits()))
                .build();
            for glyph in glyphs.positioned_glyphs() {
                let id = u16::try_from(glyph.id).unwrap_or(0);
                let Some(image) = render.render(&mut scaler, id) else {
                    continue;
                };
                let at = image.placement;
                let left = x + glyph.x.round() as i32 + at.left;
                let top = y + glyph.y.round() as i32 - at.top;
                let row = (at.width as usize).max(1);
                let place = |i: usize| {
                    let (dx, dy) = (i32::try_from(i % row), i32::try_from(i / row));
                    (left + dx.unwrap_or(0), top + dy.unwrap_or(0))
                };
                match image.content {
                    Content::Mask => {
                        for (i, alpha) in image.data.iter().enumerate() {
                            let (px, py) = place(i);
                            mix(on, px, py, paint, *alpha);
                        }
                    }
                    Content::Color | Content::SubpixelMask => {
                        for (i, [r, g, b, a]) in image.data.as_chunks::<4>().0.iter().enumerate() {
                            let (px, py) = place(i);
                            mix(on, px, py, [*r, *g, *b], *a);
                        }
                    }
                }
            }
        }
    }

    /// Draws it with the seconds that are left.
    pub fn draw(&mut self, card: &Card, left: Option<u64>, scale: f32) -> Drawn {
        let s = |v: f32| whole(v * scale);
        let bar = card.is_bar;
        let padding = s(if bar { BAR_PADDING } else { PADDING });
        let gap = s(8.0);
        let widest = if bar { WIDEST_BAR } else { WIDEST } * scale;
        let high = s(if bar {
            BAR_BUTTON_HEIGHT
        } else {
            BUTTON_HEIGHT
        });

        let mut labels: Vec<(Text, i32)> = Vec::new();
        for label in &card.buttons {
            let size = if bar { SMALL } else { SIZE } * scale;
            let text = self.text(label, size, true, widest);
            let width = (text.width + s(24.0)).max(s(if bar { 0.0 } else { 88.0 }));
            labels.push((text, width));
        }
        let all_buttons: i32 = labels.iter().map(|(_, w)| w + gap).sum();
        let room = widest - real(2 * padding) - if bar { real(all_buttons) } else { 0.0 };

        let mut texts = Vec::new();
        if !card.title.is_empty() {
            texts.push((self.text(&card.title, TITLE_SIZE * scale, true, room), TEXT));
        }
        for line in card.lines.iter().filter(|l| !l.is_empty()) {
            texts.push((self.text(line, SIZE * scale, false, room), TEXT));
        }
        let seconds = card.left.as_ref().zip(left).map(|((what, _), left)| {
            let unit = if left == 1 { "second" } else { "seconds" };
            let said = format!("{what} {left} {unit}");
            let room = widest - real(2 * padding + all_buttons);
            self.text(&said, SMALL * scale, false, room)
        });

        let tall: i32 = texts.iter().map(|(t, _)| t.height + gap).sum::<i32>() - gap;
        let wide = texts.iter().map(|(t, _)| t.width).max().unwrap_or(0);
        let has_foot = !bar && (!labels.is_empty() || seconds.is_some());
        let foot = high.max(seconds.as_ref().map_or(0, |t| t.height));
        let (width, height) = if bar {
            let height = tall.max(if labels.is_empty() { 0 } else { high });
            (wide + all_buttons, height)
        } else {
            let below = if has_foot { s(16.0) + foot } else { 0 };
            (whole(widest) - 2 * padding, tall + below)
        };
        let (width, height) = (width + 2 * padding, height + 2 * padding);

        let mut on = Bitmap::new(width.cast_unsigned(), height.cast_unsigned());
        let whole_of = Area {
            x: 0,
            y: 0,
            width,
            height,
        };
        fill(&mut on, whole_of, 0.0, EDGE);
        let edge = s(1.0);
        let inside = Area {
            x: edge,
            y: edge,
            width: width - 2 * edge,
            height: height - 2 * edge,
        };
        fill(&mut on, inside, 0.0, BACK);
        let mut y = if bar { (height - tall) / 2 } else { padding };
        for (text, paint) in &texts {
            self.write(&mut on, text, (padding, y), *paint);
            y += text.height + gap;
        }
        let row = if bar {
            (height - high) / 2
        } else {
            height - padding - high
        };
        if let Some(text) = &seconds {
            let at = (padding, row + (high - text.height) / 2);
            self.write(&mut on, text, at, DIM);
        }
        let mut buttons = Vec::new();
        let mut x = width - padding + gap - all_buttons;
        for (i, (text, width)) in labels.into_iter().enumerate() {
            let area = Area {
                x,
                y: row,
                width,
                height: high,
            };
            let paint = if i == 0 { FIRST } else { BUTTON };
            fill(&mut on, area, 4.0 * scale, paint);
            let at = (x + (width - text.width) / 2, row + (high - text.height) / 2);
            self.write(&mut on, &text, at, TEXT);
            buttons.push(area);
            x += width + gap;
        }
        Drawn {
            bitmap: opaque(on),
            buttons,
        }
    }
}

fn mix(on: &mut Bitmap, x: i32, y: i32, paint: Paint, alpha: u8) {
    let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
        return;
    };
    if x >= on.width || y >= on.height {
        return;
    }
    let at = (y as usize * on.width as usize + x as usize) * 4;
    let [r, g, b] = paint;
    for (to, from) in on.data[at..at + 3].iter_mut().zip([b, g, r]) {
        let a = u32::from(alpha);
        let mixed = (u32::from(from) * a + u32::from(*to) * (255 - a)) / 255;
        *to = u8::try_from(mixed).unwrap_or(u8::MAX);
    }
}

/// With round corners.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn fill(on: &mut Bitmap, area: Area, round: f32, paint: Paint) {
    // How far a pixel's middle is beyond where the corner's round begins.
    let beyond = |v: i32, size: i32| {
        let v = real(v) + 0.5;
        (round - v).max(v - (real(size) - round)).max(0.0)
    };
    for y in 0..area.height {
        for x in 0..area.width {
            let far = beyond(x, area.width).hypot(beyond(y, area.height));
            let covered = (round - far + 0.5).clamp(0.0, 1.0);
            let alpha = if round > 0.0 { covered * 255.0 } else { 255.0 };
            mix(on, area.x + x, area.y + y, paint, alpha as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::Instant;

    use super::{super::Place, *};

    fn card(is_bar: bool, message: &str) -> Card {
        Card {
            title: if is_bar { "" } else { "Acme Help" }.into(),
            lines: vec![
                "Alex Example would like to see and control this screen.".into(),
                message.into(),
            ],
            buttons: vec!["Allow".into(), "Deny".into()],
            left: Some(("Denied in".into(), Instant::now())),
            place: Place::Middle,
            is_bar,
        }
    }

    #[test]
    fn all_of_it_has_room_at_every_scale() {
        // A container for tests may have no typeface.
        let Ok(mut pen) = Pen::new() else { return };
        let long = "Please save your work. ".repeat(9);
        for scale in [1.0, 1.5, 2.25] {
            for bar in [false, true] {
                let short = pen.draw(&card(bar, ""), Some(30), scale);
                let drawn = pen.draw(&card(bar, long.trim()), Some(1), scale);
                assert!(drawn.bitmap.height > short.bitmap.height);
                let widest = if bar { WIDEST_BAR } else { WIDEST } * scale;
                assert!(drawn.bitmap.width.cast_signed() <= whole(widest));
                assert_eq!(drawn.buttons.len(), 2);
                let [first, second] = drawn.buttons[..] else {
                    return;
                };
                assert!(first.x + first.width < second.x);
                let (w, h) = (drawn.bitmap.width, drawn.bitmap.height);
                assert!(second.x + second.width < w.cast_signed());
                assert!(second.y + second.height < h.cast_signed());
                // The button and what is written on it.
                let row = (first.y + first.height / 2) as usize * w as usize;
                let pixels = drawn.bitmap.data.as_chunks::<4>().0;
                let on = &pixels[row..][first.x as usize..][..first.width as usize];
                assert_eq!(on[on.len() / 16][..3], [FIRST[2], FIRST[1], FIRST[0]]);
                assert!(on.iter().any(|p| p[0] > 230 && p[2] > 200), "no label");
                assert!(pixels.iter().all(|p| p[3] == 255));
            }
        }
        // For whoever wants to see it.
        if let Ok(dir) = std::env::var("OUTPOST_SHOW_PANEL") {
            for (name, bar) in [("question", false), ("banner", true)] {
                let png = pen
                    .draw(&card(bar, "Call 100. 你好 שלום 🔒"), Some(27), 1.5)
                    .bitmap;
                let path = std::path::Path::new(&dir).join(format!("{name}.png"));
                std::fs::write(path, png.to_png().unwrap()).unwrap();
            }
        }
    }
}
