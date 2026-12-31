// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the viewer looks like: the web UI's dark theme, as
//! `src/web/app/src/theme.ts` and Mantine have it. All of it is here, to be
//! kept in step.

#[cfg(target_os = "macos")]
use std::path::Path;
use std::{fs, path::PathBuf, sync::Arc};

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

/// A typeface: its file, and which of those in it.
type Face = (PathBuf, u32);

/// The system's own typefaces, normal and semibold, the best first.
#[cfg(windows)]
fn faces() -> [Vec<Face>; 2] {
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let all = |names: &[&str]| {
        let path = |name| (format!("{system}\\Fonts\\{name}").into(), 0);
        names.iter().map(path).collect()
    };
    [
        all(&["segoeui.ttf", "arial.ttf"]),
        all(&["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf"]),
    ]
}

#[cfg(target_os = "macos")]
fn faces() -> [Vec<Face>; 2] {
    let fonts = Path::new("/System/Library/Fonts");
    let all = |of: [(&str, u32); 2]| of.map(|(name, i)| (fonts.join(name), i)).to_vec();
    [
        all([("HelveticaNeue.ttc", 0), ("Helvetica.ttc", 0)]),
        all([("HelveticaNeue.ttc", 1), ("Helvetica.ttc", 1)]),
    ]
}

/// Distributions keep them in folders of their own, and not all have the same.
#[cfg(target_os = "linux")]
fn faces() -> [Vec<Face>; 2] {
    const KNOWN: [&str; 6] = [
        "NotoSans",
        "DejaVuSans",
        "OpenSans",
        "LiberationSans",
        "Cantarell",
        "Ubuntu",
    ];
    let mut there = Vec::new();
    let mut left = vec![
        PathBuf::from("/usr/share/fonts"),
        "/usr/local/share/fonts".into(),
    ];
    while let Some(directory) = left.pop() {
        for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                left.push(path);
            } else {
                there.push(path);
            }
        }
    }
    there.sort();
    pick(&there, &KNOWN)
}

/// Those of `there` that are in one of these typefaces, in this order, and then
/// whatever else has Latin letters without a slant.
#[cfg(any(target_os = "linux", test))]
fn pick(there: &[PathBuf], known: &[&str]) -> [Vec<Face>; 2] {
    let of = |weights: &[&str]| {
        let mut found: Vec<Face> = Vec::new();
        for (name, weight) in known
            .iter()
            .flat_map(|n| weights.iter().map(move |w| (n, w)))
        {
            let is = |path: &&PathBuf| {
                let stem = path.file_stem().map(|s| s.to_string_lossy());
                let ending = path.extension().map(|e| e.to_ascii_lowercase());
                let plain = |s: &str| s.replace(['-', '_'], "");
                stem.is_some_and(|s| plain(&s) == format!("{name}{weight}"))
                    && ending.is_some_and(|e| e == "ttf" || e == "otf")
            };
            found.extend(there.iter().filter(is).map(|path| (path.clone(), 0)));
        }
        found
    };
    let mut normal = of(&["Regular", "", "[wght]", "[wdth,wght]", "VF", "R"]);
    let any = there.iter().filter(|p| {
        let name = p.to_string_lossy();
        name.ends_with("Sans-Regular.ttf") || name.ends_with("Sans.ttf")
    });
    normal.extend(any.map(|path| (path.clone(), 0)));
    [normal, of(&["SemiBold", "Semibold", "Bold", "B"])]
}

/// The system's own typeface, as the web UI has it: Outpost brings none.
fn fonts() -> Result<FontDefinitions, String> {
    let first = |of: &[Face]| {
        let read = |(path, index): &Face| {
            let mut font = FontData::from_owned(fs::read(path).ok()?);
            font.index = *index;
            Some(font)
        };
        of.iter().find_map(read)
    };
    let [normal, semibold] = faces();
    let normal = first(&normal).ok_or("This system has none of the typefaces the viewer knows.")?;
    let semibold = first(&semibold).unwrap_or_else(|| normal.clone());
    let mut fonts = FontDefinitions::empty();
    for (name, data) in [("normal", normal), ("bold", semibold)] {
        fonts.font_data.insert(name.into(), Arc::new(data));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typeface_is_found_wherever_a_distribution_has_it() {
        let there = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        let known = ["NotoSans", "DejaVuSans"];
        let debian = there(&[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        ]);
        let [normal, bold] = pick(&debian, &known);
        assert_eq!(normal[0].0, debian[1]);
        assert_eq!(bold, [(debian[0].clone(), 0)]);
        let fedora = there(&[
            "/usr/share/fonts/google-noto-vf/NotoSans-Italic[wght].ttf",
            "/usr/share/fonts/google-noto-vf/NotoSans[wght].ttf",
        ]);
        let [normal, bold] = pick(&fedora, &known);
        assert_eq!(normal, [(fedora[1].clone(), 0)]);
        assert!(bold.is_empty());
        let other = there(&[
            "/usr/share/fonts/x/PT_Sans.ttf",
            "/usr/share/fonts/x/a.pcf.gz",
        ]);
        assert_eq!(pick(&other, &known)[0], [(other[0].clone(), 0)]);
    }

    #[test]
    fn this_system_has_one() {
        let known = faces().concat();
        // A server may have none.
        assert!(fonts().is_ok() || !known.iter().any(|(path, _)| path.exists()));
    }
}
