//! What a preview shows: the templates of a `widgets.kdl` (spec 22.1 style packages) or of a
//! single template file, each with sample values, in one window per theme mode.

use std::path::{Path, PathBuf};

use strata::resource::kdl;
use strata::resource::template::{self, Fixed, ParamType};
use strata::schema::enums::{
    align_items, flex_direction, node_type, resource_flags, resource_kind, unit, window_action,
};
use strata::schema::prop;
use strata_binding::Batch;

/// String parameters that get their own name as sample text.
const SHOWN: [&str; 8] = [
    "label",
    "title",
    "text",
    "value",
    "placeholder",
    "description",
    "initials",
    "message",
];

/// The colors of one mode's window: background and text (`bg/canvas`, `text/primary`).
pub(crate) type Colors = ([f32; 4], [f32; 4]);

/// One template to show.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    /// Its name.
    pub(crate) name: String,
    /// The template file.
    pub(crate) file: PathBuf,
    /// Sample values: parameter ID and either words or text.
    pub(crate) samples: Vec<(u16, Sample)>,
}

/// A sample value of a parameter.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Sample {
    /// Text, for `string` parameters: the parameter's name, so it shows.
    Text(String),
}

/// The entries of `path`: a `strata-widgets` list names template files, any other file is a
/// template file itself.
///
/// # Errors
///
/// A message when a file cannot be read or compiled.
pub(crate) fn entries(path: &Path, notes: &mut Vec<String>) -> Result<Vec<Entry>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let nodes = kdl::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    if nodes.first().is_some_and(|n| n.name == "strata-widgets") {
        let mut out = Vec::new();
        for n in nodes.iter().filter(|n| n.name == "widget") {
            let (Some(name), Some(file)) = (
                n.args.first().and_then(kdl::Value::as_str),
                n.prop("file").and_then(kdl::Value::as_str),
            ) else {
                continue;
            };
            let file = dir.join(file);
            let (first, others) = of_file(&file)?;
            match first {
                Some(e) if e.name == name => out.push(e),
                _ if others.iter().any(|o| o == name) => notes.push(format!(
                    "{name}: not the first template of {}; TEMPLATE_INSTANTIATE builds only \
                     the first (spec 21.1)",
                    file.display()
                )),
                _ => notes.push(format!("{name}: no such template in {}", file.display())),
            }
        }
        return limit(out);
    }
    let (first, others) = of_file(path)?;
    if !others.is_empty() {
        notes.push(format!(
            "{}: only its first template shows (spec 21.1); not shown: {}",
            path.display(),
            others.join(", ")
        ));
    }
    limit(first.into_iter().collect())
}

/// Most templates one preview lists (each window has room for 1023 rows).
const MAX_ENTRIES: usize = 1000;

fn limit(entries: Vec<Entry>) -> Result<Vec<Entry>, String> {
    if entries.len() > MAX_ENTRIES {
        return Err(format!(
            "{} templates; a preview lists at most {MAX_ENTRIES}",
            entries.len()
        ));
    }
    Ok(entries)
}

/// The first template of a file (`TEMPLATE_INSTANTIATE` builds the first, spec 21.1) and
/// the names of the others.
fn of_file(file: &Path) -> Result<(Option<Entry>, Vec<String>), String> {
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let compiled = template::compile(&bytes).map_err(|e| format!("{}: {}", file.display(), e.0))?;
    let others = compiled
        .templates
        .iter()
        .skip(1)
        .map(|t| t.name.clone())
        .collect();
    let first = compiled.templates.first().map(|t| Entry {
        name: t.name.clone(),
        file: file.to_path_buf(),
        samples: t
                .params
                .iter()
                .filter(|p| p.ty == ParamType::String && p.default == Fixed::Bytes(Vec::new()))
                // texts that show content, not states such as `error`
                .filter(|p| SHOWN.contains(&p.name.as_str()))
                .map(|p| (p.id, Sample::Text(p.name.clone())))
                .collect(),
    });
    Ok((first, others))
}

/// The first node ID of window `w`'s nodes; each window has room for 4096.
fn base(w: usize) -> u32 {
    u32::try_from(w + 1).unwrap_or(1) << 12
}

fn px(v: f32) -> [u32; 4] {
    [v.to_bits(), unit::PX, 0, 0]
}

/// The batch that builds the preview: the style (if any), the template resources and one
/// window per mode with a labelled row per template.
pub(crate) fn batch(
    entries: &[Entry],
    style: Option<&Path>,
    modes: &[(String, Colors)],
    full_height: bool,
) -> Batch {
    let mut out = Batch::new(1, 0);
    let path_of = |batch: &mut Batch, p: &Path| {
        let r = batch.data(p.to_string_lossy().as_bytes());
        [r[0], r[1], 0, 0]
    };
    // resources from 1: the style, then one per template file
    if let Some(style) = style {
        let path_ref = path_of(&mut out, style);
        out.resource_create(
            1,
            resource_kind::STYLE,
            resource_flags::DATA_IS_PATH,
            path_ref,
        );
        out.set(
            strata::schema::NodeId::APP.0,
            prop::APP_STYLE,
            0,
            [1, 0, 0, 0],
        );
    }
    for (i, e) in entries.iter().enumerate() {
        let path_ref = path_of(&mut out, &e.file);
        let id = 2 + u32::try_from(i).unwrap_or(0);
        out.resource_create(
            id,
            resource_kind::TEMPLATE,
            resource_flags::DATA_IS_PATH,
            path_ref,
        );
    }
    let fallback = [(String::new(), ([1.0; 4], [0.0, 0.0, 0.0, 1.0]))];
    let modes = if modes.is_empty() {
        &fallback[..]
    } else {
        modes
    };
    for (w, (mode, (background, ink))) in modes.iter().enumerate() {
        let window = base(w);
        out.create(window, node_type::WINDOW);
        let title = if mode.is_empty() {
            "strata-preview".to_owned()
        } else {
            format!("strata-preview: {mode}")
        };
        let title_ref = out.data(title.as_bytes());
        out.set_data(window, prop::TITLE, 0, [title_ref[0], title_ref[1], 0, 0]);
        if !mode.is_empty() {
            let mode_ref = out.data(mode.as_bytes());
            out.set_data(
                window,
                prop::STYLE_MODE,
                0,
                [mode_ref[0], mode_ref[1], 0, 0],
            );
        }
        #[expect(clippy::cast_precision_loss, reason = "a handful of rows")]
        let height = 36.0 + 56.0 * entries.len() as f32;
        out.set(
            window,
            prop::WINDOW_SIZE,
            0,
            [
                480f32.to_bits(),
                (if full_height {
                    height.min(8000.0)
                } else {
                    height.min(900.0)
                })
                .to_bits(),
                0,
                0,
            ],
        );
        out.set(
            window,
            prop::FLEX_DIRECTION,
            0,
            [flex_direction::COLUMN, 0, 0, 0],
        );
        for p in [prop::PADDING_LEFT, prop::PADDING_TOP, prop::PADDING_RIGHT] {
            out.set(window, p, 0, px(12.0));
        }
        out.set(
            window,
            prop::BACKGROUND_COLOR,
            0,
            background.map(f32::to_bits),
        );
        out.set(window, prop::COLOR, 0, ink.map(f32::to_bits));
        // the rows scroll when they do not fit
        let list = window + 4095;
        let scroll = window + 4094;
        out.create(scroll, node_type::SCROLL);
        out.set(scroll, prop::FLEX_GROW, 0, [1f32.to_bits(), 0, 0, 0]);
        out.set(scroll, prop::MIN_HEIGHT, 0, px(0.0));
        out.append(window, scroll, 0);
        out.create(list, node_type::BOX);
        out.set(
            list,
            prop::FLEX_DIRECTION,
            0,
            [flex_direction::COLUMN, 0, 0, 0],
        );
        out.set(list, prop::GAP_ROW, 0, px(12.0));
        out.set(list, prop::PADDING_BOTTOM, 0, px(12.0));
        out.append(scroll, list, 0);
        for (i, e) in entries.iter().enumerate() {
            let k = u32::try_from(i).unwrap_or(0) * 4;
            let (row, label, text, instance) = (
                window + 1 + k,
                window + 2 + k,
                window + 3 + k,
                window + 4 + k,
            );
            out.create(row, node_type::BOX);
            out.set(row, prop::FLEX_DIRECTION, 0, [flex_direction::ROW, 0, 0, 0]);
            out.set(row, prop::ALIGN_ITEMS, 0, [align_items::CENTER, 0, 0, 0]);
            out.set(row, prop::GAP_COLUMN, 0, px(12.0));
            out.append(list, row, 0);
            out.create(label, node_type::BOX);
            out.set(label, prop::WIDTH, 0, px(140.0));
            out.set(label, prop::FLEX_SHRINK, 0, [0, 0, 0, 0]);
            out.append(row, label, 0);
            out.create(text, node_type::TEXT);
            let name_ref = out.data(e.name.as_bytes());
            out.set_data(text, prop::TEXT, 0, [name_ref[0], name_ref[1], 0, 0]);
            out.append(label, text, 0);
            out.template_instantiate(instance, 2 + u32::try_from(i).unwrap_or(0));
            for (param, sample) in &e.samples {
                let Sample::Text(s) = sample;
                let text_ref = out.data(s.as_bytes());
                out.set_data(instance, *param, 0, [text_ref[0], text_ref[1], 0, 0]);
            }
            out.append(row, instance, 0);
        }
        out.window_action(window, window_action::SHOW);
    }
    out
}

/// The window node of mode number `w`.
pub(crate) fn window_of(w: usize) -> u32 {
    base(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_standard_widgets_list_their_templates() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../styles/strata-standard/widgets.kdl");
        let mut notes = Vec::new();
        let list = entries(&path, &mut notes);
        let Ok(list) = list else {
            panic!("{list:?}");
        };
        let names: Vec<&str> = list.iter().map(|e| e.name.as_str()).collect();
        assert!(
            names.contains(&"Button") && names.contains(&"Checkbox"),
            "{names:?}"
        );
        // a Button's label shows its name
        let button = list.iter().find(|e| e.name == "Button");
        assert!(
            button.is_some_and(|b| b
                .samples
                .iter()
                .any(|(_, s)| *s == Sample::Text("label".into()))),
            "{button:?}"
        );
        let colors = ([1.0; 4], [0.0, 0.0, 0.0, 1.0]);
        let modes = vec![("light".to_owned(), colors), ("dark".to_owned(), colors)];
        let bytes = batch(&list, None, &modes, true).finish();
        assert_eq!(&bytes[..4], b"STRA");
    }
}
