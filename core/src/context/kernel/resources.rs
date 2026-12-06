//! Resources in the kernel (spec 05.6, 06.4): `RESOURCE_CREATE`, `RESOURCE_DESTROY`,
//! `RESOURCE_WRITE`, load jobs for the context and their results as `RESOURCE_READY` or
//! `RESOURCE_FAILED`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::{Event, Payload};
use crate::nodes::Slot;
use crate::parser::{Batch, Record, utf8};
use crate::resource::{self, CursorImage, Image, LoadError, Loaded};
use crate::schema::enums::{resource_flags, resource_kind};
use crate::schema::{ENUMS, NodeId, event_type, prop};

/// Resources at the same time (spec 05.7).
const MAX_RESOURCES: usize = 1 << 20;

/// Where the data of a resource comes from.
#[derive(Clone, Debug)]
pub enum Source {
    /// Bytes copied from the command buffer.
    Bytes(Arc<[u8]>),
    /// A path, relative to `resource_root` unless absolute (`data_is_path`).
    Path(String),
    /// A URL (`data_is_url`); natively only `file:`.
    Url(String),
}

/// Work for the context's loader: read and decode one resource off the frame.
#[derive(Clone, Debug)]
pub struct LoadJob {
    /// Resource ID.
    pub id: u32,
    /// Distinguishes a resource from an earlier one with the same ID.
    pub generation: u64,
    /// Enum `ResourceKind`.
    pub kind: u32,
    /// The data.
    pub source: Source,
    /// Keep the bytes read for a recording (spec 27.5 entry kind 4).
    pub keep_bytes: bool,
    /// A hot reload (spec 27.4), which a recording does not keep.
    pub reload: bool,
}

/// What the loader reports back.
#[derive(Clone, Debug)]
pub struct LoadResult {
    /// Resource ID.
    pub id: u32,
    /// Generation of the job.
    pub generation: u64,
    /// The outcome.
    pub result: Result<Loaded, LoadError>,
    /// For a job with `keep_bytes` and a path or URL: that path or URL and the bytes read,
    /// `None` when they could not be read.
    pub read: Option<(String, Option<Arc<[u8]>>)>,
}

#[derive(Clone, Debug)]
enum State {
    Loading,
    Ready(Loaded),
    Failed,
}

/// One registered resource.
#[derive(Clone, Debug)]
pub(super) struct Entry {
    generation: u64,
    state: State,
    /// Pixel format of `RESOURCE_WRITE`; `None` until the first write.
    write_format: Option<u32>,
    /// Created without data or from pixel data, so writes are allowed (spec 06.4).
    writable: bool,
    /// Enum `ResourceKind`.
    kind: u32,
    /// The path or URL it was loaded from, for hot reload (spec 27.4).
    path: Option<Source>,
}

/// Resource bookkeeping of a kernel.
#[derive(Clone, Debug, Default)]
pub(super) struct Resources {
    entries: HashMap<u32, Entry>,
    next_generation: u64,
    jobs: Vec<LoadJob>,
    /// Nodes that show a resource in `image`, and the resource each node shows.
    users: HashMap<u32, HashSet<u32>>,
    user_of: HashMap<u32, u32>,
    /// Hot reload is on (debug mode, spec 27.4).
    hot: bool,
    /// Resources loading again after a change on disk: a failure keeps the old content.
    reloading: HashSet<u32>,
}

impl Kernel {
    /// `RESOURCE_CREATE` (spec 06.4).
    pub(super) fn resource_create(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        if !NodeId(r.node).is_app_assignable() {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!("resource {}: id outside the app range (spec 05.2)", r.node),
            ));
        }
        if self.resources.entries.contains_key(&r.node) {
            return Err(diag(
                D::NodeExists,
                r.node,
                format!("resource {}: id already in use", r.node),
            ));
        }
        if self.resources.entries.len() >= MAX_RESOURCES {
            return Err(diag(
                D::LimitExceeded,
                r.node,
                "too many resources (spec 05.7)",
            ));
        }
        let known = ENUMS
            .iter()
            .find(|e| e.name == "ResourceKind")
            .is_some_and(|e| (e.start..e.start + e.count).contains(&r.a));
        if !known {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!("resource {}: unknown kind {}", r.node, r.a),
            ));
        }
        let bytes = batch.data(r.data_ref()).map_err(|_| {
            diag(
                D::DataOutOfRange,
                r.node,
                format!("resource {}: data reaches past the data area", r.node),
            )
        })?;
        let text = |bytes: &[u8]| {
            utf8(bytes).map(str::to_owned).map_err(|_| {
                diag(
                    D::MalformedData,
                    r.node,
                    format!("resource {}: path is not UTF-8", r.node),
                )
            })
        };
        let writable = r.a == resource_kind::IMAGE && bytes.is_empty();
        let source = if r.b & resource_flags::DATA_IS_PATH != 0 {
            Source::Path(text(bytes)?)
        } else if r.b & resource_flags::DATA_IS_URL != 0 {
            Source::Url(text(bytes)?)
        } else {
            Source::Bytes(Arc::from(bytes))
        };
        self.resources.next_generation += 1;
        let generation = self.resources.next_generation;
        let path = match &source {
            Source::Path(_) | Source::Url(_) => Some(source.clone()),
            Source::Bytes(_) => None,
        };
        self.resources.entries.insert(
            r.node,
            Entry {
                generation,
                state: State::Loading,
                write_format: None,
                writable,
                kind: r.a,
                path,
            },
        );
        // an image without data waits for RESOURCE_WRITE
        if !writable {
            self.resources.jobs.push(LoadJob {
                id: r.node,
                generation,
                kind: r.a,
                source,
                keep_bytes: false,
                reload: false,
            });
        }
        Ok(())
    }

    /// `RESOURCE_DESTROY` (spec 05.6 step 5).
    pub(super) fn resource_destroy(&mut self, r: Record) -> Result<(), Diagnostic> {
        // a reload in flight belongs to this resource, not to one created with its ID later
        self.resources.reloading.remove(&r.node);
        let Some(entry) = self.resources.entries.remove(&r.node) else {
            return Err(diag(
                D::UnknownResource,
                r.node,
                format!("resource {}: unknown resource", r.node),
            ));
        };
        // spec 05.6 step 5: a destroyed font is no longer found
        if matches!(entry.state, State::Ready(Loaded::Font(_))) {
            self.text_font_removed(r.node);
        }
        // nodes that still use it behave as with resource 0
        self.resource_changed(r.node);
        Ok(())
    }

    /// `RESOURCE_WRITE` (spec 06.4).
    pub(super) fn resource_write(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        let Some(entry) = self.resources.entries.get_mut(&r.node) else {
            return Err(diag(
                D::UnknownResource,
                r.node,
                format!("resource {}: unknown resource", r.node),
            ));
        };
        if !entry.writable {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!(
                    "resource {}: RESOURCE_WRITE needs an image created without data",
                    r.node
                ),
            ));
        }
        if entry.write_format.is_some_and(|f| f != r.a) {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!(
                    "resource {}: every write must use the same pixel format",
                    r.node
                ),
            ));
        }
        let data = batch.data(r.data_ref()).map_err(|_| {
            diag(
                D::DataOutOfRange,
                r.node,
                format!("resource {}: PixelWrite reaches past the data area", r.node),
            )
        })?;
        // the image moves out of the table, so that the write changes it in place
        let previous = std::mem::replace(&mut entry.state, State::Loading);
        let mut image = match previous {
            State::Ready(Loaded::Image(img, _)) => Some(img),
            other => {
                entry.state = other;
                None
            }
        };
        let first = entry.write_format.is_none();
        let result = resource::write(&mut image, r.a, data);
        if let Some(img) = image.clone() {
            entry.state = State::Ready(Loaded::Image(img, false));
        }
        result.map_err(|e| match e {
            LoadError::Limit => diag(
                D::LimitExceeded,
                r.node,
                format!("resource {}: image larger than spec 05.7 allows", r.node),
            ),
            LoadError::Decode(m) | LoadError::Unsupported(m) | LoadError::Template(m) => diag(
                D::MalformedData,
                r.node,
                format!("resource {}: {m}", r.node),
            ),
        })?;
        entry.write_format = Some(r.a);
        // an image without data is ready with its first write
        if first && let Some(img) = image {
            self.events
                .push(ready_event(r.node, [img.width, img.height]));
        }
        self.resource_changed(r.node);
        Ok(())
    }

    /// Records that `node` shows resource `id` in `image` (0 = none).
    pub(super) fn resource_used(&mut self, node: u32, id: u32) {
        self.resource_unused(node);
        if id != 0 {
            self.resources.users.entry(id).or_default().insert(node);
            self.resources.user_of.insert(node, id);
        }
    }

    /// A node no longer shows a resource (another one, or it was destroyed).
    pub(super) fn resource_unused(&mut self, node: u32) {
        if let Some(old) = self.resources.user_of.remove(&node)
            && let Some(users) = self.resources.users.get_mut(&old)
        {
            users.remove(&node);
            if users.is_empty() {
                self.resources.users.remove(&old);
            }
        }
    }

    /// The nodes showing resource `id` are laid out and drawn again; a mouse cursor may show
    /// it now or no longer (spec 13.6).
    fn resource_changed(&mut self, id: u32) {
        self.cursor_dirty = true;
        let users: Vec<u32> = self
            .resources
            .users
            .get(&id)
            .map(|u| u.iter().copied().collect())
            .unwrap_or_default();
        for node in users {
            if let Some(slot) = self.nodes.slot(NodeId(node)) {
                self.layout_touch(slot, Some(prop::IMAGE));
            }
        }
    }

    /// Load jobs since the last call, for the context's loader.
    pub fn take_load_jobs(&mut self) -> Vec<LoadJob> {
        std::mem::take(&mut self.resources.jobs)
    }

    /// A load finished (spec 05.6 step 4); results of destroyed or replaced resources are
    /// dropped.
    pub fn finish_load(&mut self, done: LoadResult) {
        // a tray may show this image (spec 17.5)
        self.shell_touched();
        let Some(entry) = self.resources.entries.get_mut(&done.id) else {
            return;
        };
        if entry.generation != done.generation {
            return;
        }
        match done.result {
            Ok(loaded) => {
                let mut e = Event::new(event_type::RESOURCE_READY);
                e.node = done.id;
                // spec 08: the natural size of images and cursors
                if let Loaded::Cursor(c) = &loaded {
                    e = ready_event(done.id, [c.width, c.height]);
                }
                if let Loaded::Image(img, scaled) = &loaded {
                    e = ready_event(done.id, [img.width, img.height]);
                    if *scaled {
                        let d = diag(
                            D::UnsupportedOnPlatform,
                            done.id,
                            format!(
                                "resource {}: image scaled down to {} px per edge (spec 05.7)",
                                done.id,
                                resource::MAX_IMAGE_EDGE
                            ),
                        );
                        self.push_load_diag(&d);
                    }
                }
                if let Loaded::Font(data) = &loaded
                    && !self.text_font(done.id, data)
                {
                    // the signature looked right, but no face could be read
                    self.load_failed(
                        done.id,
                        LoadError::Decode("no font face could be read".into()),
                    );
                    return;
                }
                // a template is usable from TEMPLATE_REGISTERED with its parameters on
                // (spec 21.1), which takes the place of RESOURCE_READY
                if let Loaded::Template(file) = &loaded {
                    e = registered_event(done.id, file);
                }
                let template = matches!(loaded, Loaded::Template(_));
                if let Some(entry) = self.resources.entries.get_mut(&done.id) {
                    entry.state = State::Ready(loaded);
                }
                self.events.push(e);
                let reloaded = self.resources.reloading.remove(&done.id);
                // instances created while it loaded are built now (spec 06); after a hot
                // reload every instance is built again with its parameters (spec 27.4)
                if template && reloaded {
                    self.instances_rebuild(done.id);
                } else if template {
                    self.template_registered(done.id);
                }
                self.resource_changed(done.id);
            }
            Err(err) => self.load_failed(done.id, err),
        }
    }

    /// Turns hot reload on (debug mode, spec 27.4).
    pub fn set_hot_reload(&mut self, on: bool) {
        self.resources.hot = on;
    }

    /// Templates and styles loaded by path or URL, which hot reload watches (spec 27.4).
    #[must_use]
    pub fn watched_resources(&self) -> Vec<(u32, Source)> {
        if !self.resources.hot {
            return Vec::new();
        }
        let mut out: Vec<(u32, Source)> = self
            .resources
            .entries
            .iter()
            .filter(|(_, e)| matches!(e.kind, resource_kind::TEMPLATE | resource_kind::STYLE))
            .filter(|(_, e)| matches!(e.state, State::Ready(_)))
            .filter_map(|(id, e)| Some((*id, e.path.clone()?)))
            .collect();
        out.sort_by_key(|(id, _)| *id);
        out
    }

    /// The file of a watched resource changed: it loads again (spec 27.4).
    pub fn reload_resource(&mut self, id: u32) {
        self.resources.next_generation += 1;
        let generation = self.resources.next_generation;
        let Some(entry) = self.resources.entries.get_mut(&id) else {
            return;
        };
        let Some(source) = entry.path.clone() else {
            return;
        };
        entry.generation = generation;
        self.resources.reloading.insert(id);
        self.resources.jobs.push(LoadJob {
            id,
            generation,
            kind: entry.kind,
            source,
            keep_bytes: false,
            reload: true,
        });
    }

    /// Whether resource `id` exists.
    pub(super) fn resource_exists(&self, id: u32) -> bool {
        self.resources.entries.contains_key(&id)
    }

    /// Whether resource `id` is a template or may still become one (loading).
    pub(super) fn resource_may_be_template(&self, id: u32) -> bool {
        self.resources
            .entries
            .get(&id)
            .is_some_and(|e| matches!(e.state, State::Loading | State::Ready(Loaded::Template(_))))
    }

    /// What a resource loaded, once it is ready.
    pub(super) fn resource_loaded(&self, id: u32) -> Option<&Loaded> {
        match &self.resources.entries.get(&id)?.state {
            State::Ready(loaded) => Some(loaded),
            _ => None,
        }
    }

    /// The compiled file of a registered template resource.
    pub(super) fn template_file(&self, id: u32) -> Option<Arc<resource::template::TemplateFile>> {
        match &self.resources.entries.get(&id)?.state {
            State::Ready(Loaded::Template(f)) => Some(Arc::clone(f)),
            _ => None,
        }
    }

    /// The registered template resource with the lowest ID whose file defines template
    /// `name` (spec 21.1: nested templates of other files).
    pub(super) fn template_providing(
        &self,
        name: &str,
    ) -> Option<(u32, Arc<resource::template::TemplateFile>)> {
        self.resources
            .entries
            .iter()
            .filter_map(|(id, e)| match &e.state {
                State::Ready(Loaded::Template(f)) if f.templates.iter().any(|t| t.name == name) => {
                    Some((*id, Arc::clone(f)))
                }
                _ => None,
            })
            .min_by_key(|(id, _)| *id)
    }

    /// `RESOURCE_FAILED` (spec 05.6 step 4).
    fn load_failed(&mut self, id: u32, err: LoadError) {
        // spec 27.4: a file saved half-way through an edit keeps what was loaded before
        if self.resources.reloading.remove(&id) {
            let message = match err {
                LoadError::Decode(m) | LoadError::Template(m) | LoadError::Unsupported(m) => m,
                LoadError::Limit => "resource larger than spec 05.7 allows".to_owned(),
            };
            self.push_load_diag(&diag(
                D::ResourceDecodeFailed,
                id,
                format!("resource {id}: reload failed, the previous content stays: {message}"),
            ));
            return;
        }
        if let Some(entry) = self.resources.entries.get_mut(&id) {
            entry.state = State::Failed;
        }
        self.template_failed(id);
        {
            {
                let (code, message) = match err {
                    LoadError::Decode(m) => (D::ResourceDecodeFailed, m),
                    LoadError::Template(m) => (D::TemplateError, m),
                    LoadError::Unsupported(m) => (D::UnsupportedOnPlatform, m),
                    LoadError::Limit => (
                        D::LimitExceeded,
                        "resource larger than spec 05.7 allows".to_owned(),
                    ),
                };
                // spec 08: b diagnostic code, v.u32[2..3] DataRef to the message
                let mut e = Event::new(event_type::RESOURCE_FAILED);
                e.node = id;
                e.b = code as u32;
                e.data = Some(Payload::plain(message.as_bytes()));
                self.events.push(e);
            }
        }
    }

    pub(super) fn push_load_diag(&mut self, d: &Diagnostic) {
        let mut e = Event::new(event_type::DIAGNOSTIC);
        let severity = if d.warning {
            crate::schema::enums::severity::WARNING
        } else {
            d.code.severity()
        };
        e.sub = u16::try_from(severity).unwrap_or(0);
        e.node = d.node;
        e.b = d.code as u32;
        e.data = Some(Payload::plain(d.message.as_bytes()));
        self.events.push(e);
    }

    /// The keyframes of a ready `keyframes` resource.
    pub(super) fn keyframes_of(&self, id: u32) -> Option<&resource::Keyframes> {
        match &self.resources.entries.get(&id)?.state {
            State::Ready(Loaded::Keyframes(k)) => Some(k),
            _ => None,
        }
    }

    /// The ready image of resource `id`, if it is one.
    pub(super) fn resource_image(&self, id: u32) -> Option<&Image> {
        match &self.resources.entries.get(&id)?.state {
            State::Ready(Loaded::Image(img, _)) => Some(img),
            _ => None,
        }
    }

    /// The ready mouse cursor of resource `id`, if it is one (spec 13.6).
    pub(super) fn resource_cursor(&self, id: u32) -> Option<&CursorImage> {
        match &self.resources.entries.get(&id)?.state {
            State::Ready(Loaded::Cursor(c)) => Some(c),
            _ => None,
        }
    }

    /// The ready image a node shows, if any.
    pub(super) fn image_of(&self, slot: Slot) -> Option<&Image> {
        let id = self.words(slot, prop::IMAGE)[0];
        match &self.resources.entries.get(&id)?.state {
            State::Ready(Loaded::Image(img, _)) => Some(img),
            _ => None,
        }
    }
}

/// `RESOURCE_READY` for an image or cursor: `v` is the natural size in pixels, 1 image pixel
/// = 1 logical px (spec 11.3).
fn ready_event(id: u32, [width, height]: [u32; 2]) -> Event {
    let mut e = Event::new(event_type::RESOURCE_READY);
    e.node = id;
    #[expect(clippy::cast_precision_loss, reason = "image edges are at most 16384")]
    let size = [width as f32, height as f32];
    e.v = [size[0].to_bits(), size[1].to_bits(), 0, 0];
    e
}

/// The data of the `template_info` query: the `ParamList` registration reports.
pub(super) fn template_info(id: u32, file: &resource::template::TemplateFile) -> Option<Payload> {
    registered_event(id, file).data
}

/// `TEMPLATE_REGISTERED` with the `ParamList` of the file's first template (spec 04.4).
fn registered_event(id: u32, file: &resource::template::TemplateFile) -> Event {
    let mut e = Event::new(event_type::TEMPLATE_REGISTERED);
    e.node = id;
    if let Some(t) = file.templates.first() {
        e.data = Some(param_list(t));
    }
    e
}

/// A `ParamList` (spec 04.4): counts, slot names, then per parameter its ID and kind, its
/// name and its fixed default (zero for strings and data, whose default the template
/// holds).
pub(super) fn param_list(t: &resource::template::Template) -> Payload {
    use crate::resource::template::Fixed;
    let mut w = crate::context::events::PayloadWriter::default();
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    w.u32(count(t.params.len())).u32(count(t.slots.len()));
    let mut names = count(t.slots.len()).to_le_bytes().to_vec();
    for s in &t.slots {
        names.extend(count(s.len()).to_le_bytes());
        names.extend(s.as_bytes());
        names.resize(names.len().next_multiple_of(4), 0);
    }
    w.data_ref(&names);
    for p in &t.params {
        w.u32(u32::from(p.id) | (u32::from(p.ty.kind()) << 16));
        w.data_ref(p.name.as_bytes());
        let words = match &p.default {
            Fixed::Words(words) => *words,
            Fixed::Bytes(_) | Fixed::Token(_) => [0; 4],
        };
        for word in words {
            w.u32(word);
        }
        w.u32(0);
    }
    w.finish()
}
