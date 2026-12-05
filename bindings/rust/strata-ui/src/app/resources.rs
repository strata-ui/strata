//! The app's resources: the templates of its widgets (spec 21.1), the style and the theme
//! mode (spec 22), and the parameter values of `VALUE_CHANGED` (spec 21.2).

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use strata_binding::ids::{event_type, prop, resource_kind};
use strata_binding::{Batch, Event, Value};

use super::{App, Application};
use crate::error::Error;
use crate::settings::SystemSettings;
use crate::style::{Style, ThemeMode};
use crate::widget::{Templates, WidgetInfo, widget_info};

/// Spec 05.2: the app node.
const APP_NODE: u32 = 0xFFFF_FFFF;
/// How long a render waits for the core to compile the templates it needs.
const TEMPLATE_TIMEOUT: Duration = Duration::from_secs(30);

/// Makes the data of each `SYSTEM_SETTINGS` in `events` (spec 04.4) self-contained while the
/// data area of `buf` its strings point into is at hand: the structure followed by its locale
/// and font family ([`SystemSettings::inline`]). An unreadable one keeps its data.
pub(super) fn inline_settings(buf: &[u8], events: &mut [Event]) {
    let word = |at: usize| {
        buf.get(at..at + 4)
            .map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
    };
    // header: data area offset and length (spec 03.1)
    let area = match (usize::try_from(word(12)), usize::try_from(word(16))) {
        (Ok(offset), Ok(len)) => buf.get(offset..offset.saturating_add(len)),
        _ => None,
    }
    .unwrap_or_default();
    for e in events
        .iter_mut()
        .filter(|e| e.ty == event_type::SYSTEM_SETTINGS)
    {
        if let Some(data) = e
            .data
            .as_deref()
            .and_then(|bytes| SystemSettings::inline(bytes, area))
        {
            e.data = Some(data);
        }
    }
}

impl<A: Application> App<A> {
    /// Writes `app_style` and `app_style_mode` when they change; the style resource it
    /// created, if any.
    pub(super) fn appearance(
        &mut self,
        batch: &mut Batch,
        style: Style,
        mode: &ThemeMode,
    ) -> Result<Option<(Style, u32)>, Error> {
        let mut created = None;
        if style != self.style {
            let id = match (style.source(), self.style_resources.get(&style)) {
                (None, _) => 0,
                (Some(_), Some(id)) => *id,
                (Some(source), None) => {
                    let id = self.next_resource;
                    self.next_resource += 1;
                    let [offset, len] = batch.data(source);
                    batch.resource_create(id, resource_kind::STYLE, 0, [offset, len, 0, 0]);
                    created = Some((style, id));
                    id
                }
            };
            batch.set_property(APP_NODE, prop::APP_STYLE, Value::U32(id), 0)?;
        }
        if *mode != self.theme_mode {
            batch.set_property(
                APP_NODE,
                prop::APP_STYLE_MODE,
                Value::Text(mode.as_str()),
                0,
            )?;
        }
        Ok(created)
    }

    /// Activates an official style (spec 22.6) and renders. A model whose
    /// [`Application::style`] answers `Some` overrides it.
    ///
    /// # Errors
    ///
    /// What [`App::render`] reports.
    pub fn set_style(&mut self, style: Style) -> Result<(), Error> {
        self.chosen_style = style;
        self.render()
    }

    /// Sets the theme mode (`app_style_mode`, spec 22.2) and renders. A model whose
    /// [`Application::theme_mode`] answers `Some` overrides it.
    ///
    /// # Errors
    ///
    /// What [`App::render`] reports.
    pub fn set_theme_mode(&mut self, mode: ThemeMode) -> Result<(), Error> {
        self.chosen_mode = mode;
        self.render()
    }

    /// The style the core shows.
    pub fn style(&self) -> Style {
        self.style
    }

    /// The theme mode the core uses.
    pub fn theme_mode(&self) -> &ThemeMode {
        &self.theme_mode
    }

    /// Adds a template widget of the app's own (spec 21.1: a KDL `strata-template`, whose
    /// first template is the widget); views use it as `Element::widget(name)`. A name a
    /// standard widget has (or its alias, spec 21.4) is replaced. False when `name` is
    /// registered already; a template the core rejected may be added again.
    pub fn add_template(&mut self, name: &str, source: impl Into<Vec<u8>>) -> bool {
        self.templates.add(name, source.into())
    }

    /// The parameters and slots the core reported for `name`, once a view used it.
    pub fn widget_info(&self, name: &str) -> Option<Rc<WidgetInfo>> {
        self.templates.get(name).cloned()
    }

    /// Registers the templates of `names` the core does not know yet (spec 21.1) and waits
    /// for `TEMPLATE_REGISTERED`; other events are kept for the next [`App::step`]. Every
    /// answer of the batch is awaited, so one failure does not lose the others; a rejected
    /// template is remembered and fails later renders without being registered again.
    pub(super) fn register(&mut self, names: &[Rc<str>]) -> Result<(), Error> {
        let mut batch = Batch::new(0, 0);
        let mut waiting: HashMap<u32, String> = HashMap::new();
        for name in names {
            let canonical = Templates::canonical(name);
            if let Some(message) = self.templates.failure(name) {
                return Err(Error::Template {
                    widget: canonical.to_owned(),
                    message: message.to_owned(),
                });
            }
            if self.templates.get(name).is_some() || waiting.values().any(|w| w == canonical) {
                continue;
            }
            let source = self
                .templates
                .source(name)
                .ok_or_else(|| Error::UnknownWidget(name.to_string()))?;
            let id = self.next_resource;
            self.next_resource += 1;
            let [offset, len] = batch.data(&source);
            batch.resource_create(id, resource_kind::TEMPLATE, 0, [offset, len, 0, 0]);
            waiting.insert(id, canonical.to_owned());
        }
        if waiting.is_empty() {
            return Ok(());
        }
        batch.batch_id = self.next_batch;
        self.next_batch = self.next_batch.wrapping_add(1);
        self.context.submit(&batch.finish())?;
        let deadline = Instant::now() + TEMPLATE_TIMEOUT;
        let mut failed = None;
        while !waiting.is_empty() {
            if Instant::now() > deadline {
                return Err(failed.unwrap_or(Error::NoAnswer));
            }
            for event in self.frame(10)? {
                let ours = waiting.get(&event.node).cloned();
                let failure = match (event.ty, ours) {
                    (event_type::TEMPLATE_REGISTERED, Some(widget)) => {
                        waiting.remove(&event.node);
                        match widget_info(&widget, &event) {
                            Some(info) => {
                                self.templates.insert(info);
                                None
                            }
                            None => Some((widget, "unreadable ParamList".to_owned())),
                        }
                    }
                    (event_type::RESOURCE_FAILED, Some(widget)) => {
                        waiting.remove(&event.node);
                        let message = event.data.as_deref().unwrap_or_default();
                        Some((widget, String::from_utf8_lossy(message).into_owned()))
                    }
                    _ => {
                        if !self.answer(&event) {
                            self.pending.push(event);
                        }
                        None
                    }
                };
                if let Some((widget, message)) = failure {
                    self.templates.fail(&widget, &message);
                    failed.get_or_insert(Error::Template { widget, message });
                }
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// A `SYSTEM_SETTINGS` with the self-contained `data` of [`inline_settings`] is
    /// dispatched: its settings become the app's and go to
    /// [`Application::on_system_settings`].
    pub(super) fn settings_changed(&mut self, data: Option<&[u8]>) {
        let Some(settings) = data.and_then(|bytes| SystemSettings::read(bytes, bytes)) else {
            return;
        };
        if let Some(msg) = self.model.on_system_settings(&settings) {
            self.model.update(msg);
            self.dirty = true;
        }
        self.system_settings = Some(settings);
    }

    /// Layer 1 cannot know the type of a parameter: the data of a `VALUE_CHANGED` of a string
    /// or data parameter (spec 21.2, a `DataRef` in `v[2..3]`) is read here.
    pub(super) fn param_data(&self, buf: &[u8], events: &mut [Event]) {
        let word = |at: usize| {
            buf.get(at..at + 4)
                .map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
        };
        // header: record count, data area offset, data area length (spec 03.1)
        let Ok(area) = usize::try_from(word(12)) else {
            return;
        };
        for e in events
            .iter_mut()
            .filter(|e| e.ty == event_type::VALUE_CHANGED)
        {
            let data = self
                .instances
                .get(&e.node)
                .and_then(|w| w.param_by_id(e.a))
                .is_some_and(|p| p.kind.is_data());
            if data && let (Ok(start), Ok(len)) = (usize::try_from(e.v[2]), usize::try_from(e.v[3]))
            {
                let start = area.saturating_add(start);
                e.data = buf
                    .get(start..start.saturating_add(len))
                    .map(<[u8]>::to_vec);
            }
        }
    }
}
