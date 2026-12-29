// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the viewer looks like: the web UI's dark theme, as
//! `src/web/app/src/theme.ts` and Mantine have it. All of it is here, to be
//! kept in step.

use std::{fs, sync::Arc};

use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Shadow, Stroke,
    TextStyle, Visuals,
};

/// Outpost green, `quartz.5`.
pub const ACCENT: Color32 = Color32::from_rgb(0x00, 0xd9, 0x92);
/// What is written on it.
pub const ON_ACCENT: Color32 = Color32::BLACK;
/// Mantine's `red.6`, as the web UI writes what went wrong.
pub const TROUBLE: Color32 = Color32::from_rgb(0xfa, 0x52, 0x52);
/// Mantine's `dark.0`: text.
pub const TEXT: Color32 = Color32::from_rgb(0xc9, 0xc9, 0xc9);
/// `dark.2`: text that is less important.
pub const DIMMED: Color32 = Color32::from_rgb(0x82, 0x82, 0x82);
/// `dark.4`: borders, and what the pointer is on.
pub const BORDER: Color32 = Color32::from_rgb(0x42, 0x42, 0x42);
/// `dark.5`.
pub const RAISED: Color32 = Color32::from_rgb(0x3b, 0x3b, 0x3b);
/// `dark.6`: menus and cards.
pub const SURFACE: Color32 = Color32::from_rgb(0x2e, 0x2e, 0x2e);
/// `dark.7`: the page.
pub const PAGE: Color32 = Color32::from_rgb(0x24, 0x24, 0x24);
/// `dark.8`: around the picture.
pub const AROUND: Color32 = Color32::from_rgb(0x1f, 0x1f, 0x1f);

/// `defaultRadius: "xs"`.
pub const RADIUS: CornerRadius = CornerRadius::same(2);
/// Mantine's spacing, `xs`, `sm` and `md`.
pub const XS: f32 = 10.0;
pub const SM: f32 = 12.0;
pub const MD: f32 = 16.0;
/// Its font sizes, `xs`, `sm` and `lg`.
pub const SMALL: f32 = 12.0;
pub const NORMAL: f32 = 14.0;
pub const LARGE: f32 = 18.0;

pub const SHADOW: Shadow = Shadow {
    offset: [0, 4],
    blur: 6,
    spread: 0,
    color: Color32::from_black_alpha(77),
};

/// Semibold, for titles.
pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// The system's own typeface, as the web UI has it: Outpost brings none.
fn fonts() -> Result<FontDefinitions, String> {
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let windows = |name: &str| format!("{system}\\Fonts\\{name}");
    let normal = [
        windows("segoeui.ttf"),
        windows("arial.ttf"),
        "/System/Library/Fonts/Helvetica.ttc".into(),
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf".into(),
    ];
    let semibold = [
        windows("seguisb.ttf"),
        windows("segoeuib.ttf"),
        windows("arialbd.ttf"),
    ];
    let first = |of: &[String]| of.iter().find_map(|path| fs::read(path).ok());
    let normal = first(&normal).ok_or("This system has none of the typefaces the viewer knows.")?;
    let semibold = first(&semibold).unwrap_or_else(|| normal.clone());
    let mut fonts = FontDefinitions::empty();
    for (name, data) in [("normal", normal), ("bold", semibold)] {
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_owned(data)));
    }
    for (family, names) in [
        (FontFamily::Proportional, vec!["normal".into()]),
        (FontFamily::Monospace, vec!["normal".into()]),
        (bold(), vec!["bold".into(), "normal".into()]),
    ] {
        fonts.families.insert(family, names);
    }
    Ok(fonts)
}

/// Dresses the interface.
pub fn apply(context: &Context) -> Result<(), String> {
    context.set_fonts(fonts()?);
    context.set_theme(egui::Theme::Dark);
    let mut visuals = Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.panel_fill = PAGE;
    visuals.window_fill = SURFACE;
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.window_corner_radius = RADIUS;
    visuals.window_shadow = SHADOW;
    visuals.popup_shadow = SHADOW;
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0, ON_ACCENT);
    context.set_visuals_of(egui::Theme::Dark, visuals);
    context.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, SMALL),
            (TextStyle::Body, NORMAL),
            (TextStyle::Button, NORMAL),
            (TextStyle::Monospace, NORMAL),
        ]
        .into_iter()
        .map(|(text, size)| (text, FontId::proportional(size)))
        .chain([(TextStyle::Heading, FontId::new(LARGE, bold()))])
        .collect();
        style.spacing.item_spacing = egui::vec2(XS, XS);
        style.interaction.selectable_labels = false;
    });
    Ok(())
}
