//! Keyed diffing (spec 23.4): the difference between what the core shows and a new view,
//! written into one batch.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use strata_binding::Batch;
use strata_binding::ids::{event_type, node_type, window_action};

use crate::element::{Element, HandlerFn, Key, ParamFn, ParamHandler};
use crate::error::Error;
use crate::value::PropValue;
use crate::widget::{ParamInfo, Templates, WidgetInfo};

/// Spec 05.2: app node IDs.
const LAST_ID: u32 = 0x7FFF_FFFF;

/// What the core shows for one element.
#[derive(Clone, Debug)]
pub(crate) struct Mounted {
    pub(crate) node: u32,
    pub(crate) kind: u32,
    pub(crate) widget: Option<Rc<str>>,
    pub(crate) key: Option<Key>,
    /// The slot of the parent widget.
    pub(crate) slot: u32,
    pub(crate) props: Vec<(u16, u32, PropValue)>,
    /// Parameters by ID, as written.
    pub(crate) params: Vec<(u16, PropValue)>,
    pub(crate) events: u32,
    pub(crate) children: Vec<Mounted>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum MatchKey {
    Key(Key),
    Position(usize, u32),
}

fn match_key(key: Option<&Key>, kind: u32, index: usize) -> MatchKey {
    key.map_or(MatchKey::Position(index, kind), |k| {
        MatchKey::Key(k.clone())
    })
}

pub(crate) type Handlers<M> = HashMap<u32, Vec<(u16, HandlerFn<M>)>>;

/// Writes the difference between the mounted tree and a new view into one batch.
pub(crate) struct Reconciler<'a, M> {
    pub(crate) batch: Batch,
    pub(crate) next_id: &'a mut u32,
    pub(crate) handlers: &'a mut Handlers<M>,
    /// The widget of every mounted instance, for the values of its events.
    pub(crate) instances: &'a mut HashMap<u32, Rc<WidgetInfo>>,
    pub(crate) templates: &'a Templates,
    pub(crate) destroyed: Vec<u32>,
}

fn param_error(widget: &str, p: &ParamInfo, value: &PropValue) -> Error {
    Error::ParamType {
        widget: widget.to_owned(),
        param: p.name.clone(),
        expected: p.kind,
        got: value.type_name(),
    }
}

impl<M: 'static> Reconciler<'_, M> {
    fn allocate(&mut self) -> Result<u32, Error> {
        let node = *self.next_id;
        if node > LAST_ID {
            return Err(Error::IdsExhausted);
        }
        *self.next_id += 1;
        Ok(node)
    }

    /// The widget of `element`; render registered every template the view uses.
    fn info(&self, element: &Element<M>) -> Result<Option<Rc<WidgetInfo>>, Error> {
        match &element.widget {
            None if element.params.is_empty() && element.param_handlers.is_empty() => Ok(None),
            None => Err(Error::NotAWidget),
            Some(name) => self
                .templates
                .get(name)
                .cloned()
                .map(Some)
                .ok_or_else(|| Error::UnknownWidget(name.to_string())),
        }
    }

    /// The parameters of `element` by ID, typed through the widget's `ParamList`.
    fn params(
        info: Option<&WidgetInfo>,
        element: &Element<M>,
    ) -> Result<Vec<(u16, PropValue)>, Error> {
        let Some(info) = info else {
            return Ok(Vec::new());
        };
        element
            .params
            .iter()
            .map(|(name, value)| {
                let p = info.param(name).ok_or_else(|| Error::UnknownParam {
                    widget: info.name.clone(),
                    param: name.to_string(),
                })?;
                let typed = p
                    .kind
                    .coerce(value)
                    .ok_or_else(|| param_error(&info.name, p, value))?;
                Ok((p.id, typed))
            })
            .collect()
    }

    fn write_param(&mut self, node: u32, id: u16, value: &PropValue) {
        if let Some(words) = value.words() {
            self.batch.set(node, id, 0, words);
        } else {
            let [offset, len] = self.batch.data(value.bytes());
            self.batch.set_data(node, id, 0, [offset, len, 0, 0]);
        }
    }

    /// The handlers of `element`, its parameter handlers folded into one `VALUE_CHANGED`
    /// handler that decodes the value by the parameter's type.
    fn handlers(
        info: Option<&Rc<WidgetInfo>>,
        mut handlers: Vec<(u16, HandlerFn<M>)>,
        params: Vec<ParamHandler<M>>,
    ) -> Result<Vec<(u16, HandlerFn<M>)>, Error> {
        let Some(info) = info.filter(|_| !params.is_empty()) else {
            return Ok(handlers);
        };
        let mut by_id: Vec<(u32, ParamInfo, ParamFn<M>)> = Vec::with_capacity(params.len());
        for h in params {
            let p = info.param(&h.name).ok_or_else(|| Error::UnknownParam {
                widget: info.name.clone(),
                param: h.name.to_string(),
            })?;
            if !(h.accepts)(p.kind) {
                return Err(Error::ParamType {
                    widget: info.name.clone(),
                    param: p.name.clone(),
                    expected: p.kind,
                    got: h.ty,
                });
            }
            by_id.push((u32::from(p.id), p.clone(), h.f));
        }
        let other = handlers
            .iter()
            .position(|(e, _)| *e == event_type::VALUE_CHANGED)
            .map(|i| handlers.remove(i).1);
        let combined: HandlerFn<M> =
            Rc::new(move |e| match by_id.iter().find(|(id, _, _)| *id == e.a) {
                Some((_, p, f)) => f(&p.kind.decode(e)),
                None => other.as_ref().and_then(|h| h(e)),
            });
        handlers.push((event_type::VALUE_CHANGED, combined));
        Ok(handlers)
    }

    pub(crate) fn mount(&mut self, element: Element<M>, slot: u32) -> Result<Mounted, Error> {
        let info = self.info(&element)?;
        let params = Self::params(info.as_deref(), &element)?;
        let node = self.allocate()?;
        match &info {
            Some(info) => {
                self.batch.template_instantiate(node, info.resource);
                self.instances.insert(node, Rc::clone(info));
            }
            None => {
                self.batch.create(node, element.kind);
            }
        }
        for (id, state, value) in &element.props {
            self.batch
                .set_property(node, *id, value.as_value(), *state)?;
        }
        for (id, value) in &params {
            self.write_param(node, *id, value);
        }
        let events = element.event_mask();
        if events != 0 {
            self.batch.set_events(node, events, 0);
        }
        let handlers = Self::handlers(info.as_ref(), element.handlers, element.param_handlers)?;
        self.set_handlers(node, handlers);
        let slots = Self::slots(info.as_deref(), &element.children)?;
        let mut children = Vec::with_capacity(element.children.len());
        for (child, slot) in element.children.into_iter().zip(slots) {
            let mounted = self.mount(child, slot)?;
            self.batch.append(node, mounted.node, slot);
            children.push(mounted);
        }
        if element.kind == node_type::WINDOW {
            self.batch.window_action(node, window_action::SHOW);
        }
        Ok(Mounted {
            node,
            kind: element.kind,
            widget: element.widget,
            key: element.key,
            slot,
            props: element.props,
            params,
            events,
            children,
        })
    }

    /// The slot index of each child (spec 21.2: `APPEND` `b`).
    fn slots(info: Option<&WidgetInfo>, children: &[Element<M>]) -> Result<Vec<u32>, Error> {
        children
            .iter()
            .map(|c| match (&c.slot, info) {
                // spec 21.2: APPEND b selects a slot; a widget without slots takes no child
                (None, Some(info)) if info.slots.is_empty() => {
                    Err(Error::NoSlots(info.name.clone()))
                }
                (None, _) => Ok(0),
                (Some(name), Some(info)) => info.slot(name).ok_or_else(|| Error::UnknownSlot {
                    widget: info.name.clone(),
                    slot: name.to_string(),
                }),
                (Some(name), None) => Err(Error::UnknownSlot {
                    widget: String::new(),
                    slot: name.to_string(),
                }),
            })
            .collect()
    }

    fn set_handlers(&mut self, node: u32, handlers: Vec<(u16, HandlerFn<M>)>) {
        if handlers.is_empty() {
            self.handlers.remove(&node);
        } else {
            self.handlers.insert(node, handlers);
        }
    }

    /// `element` where `mounted` was; the caller made sure kind and widget match.
    fn patch(&mut self, mut mounted: Mounted, element: Element<M>) -> Result<Mounted, Error> {
        let node = mounted.node;
        let info = self.info(&element)?;
        let params = Self::params(info.as_deref(), &element)?;
        for (id, state, value) in &element.props {
            let before = mounted
                .props
                .iter()
                .find(|(p, s, _)| p == id && s == state)
                .map(|(_, _, v)| v);
            if !before.is_some_and(|b| b.same(value)) {
                self.batch
                    .set_property(node, *id, value.as_value(), *state)?;
            }
        }
        for (id, state, _) in &mounted.props {
            if !element.props.iter().any(|(p, s, _)| p == id && s == state) {
                self.batch.reset(node, *id, *state);
            }
        }
        for (id, value) in &params {
            let before = mounted.params.iter().find(|(p, _)| p == id);
            if !before.is_some_and(|(_, b)| b.same(value)) {
                self.write_param(node, *id, value);
            }
        }
        for (id, _) in &mounted.params {
            if !params.iter().any(|(p, _)| p == id) {
                self.batch.reset(node, *id, 0);
            }
        }
        let events = element.event_mask();
        if events != mounted.events {
            self.batch.set_events(node, events, 0);
        }
        let handlers = Self::handlers(info.as_ref(), element.handlers, element.param_handlers)?;
        self.set_handlers(node, handlers);
        let old = std::mem::take(&mut mounted.children);
        mounted.children = self.children(node, info.as_deref(), old, element.children)?;
        mounted.props = element.props;
        mounted.params = params;
        mounted.events = events;
        mounted.key = element.key;
        Ok(mounted)
    }

    /// Keyed diffing of the children of `parent` (0 for the top-level windows), slot by slot.
    pub(crate) fn children(
        &mut self,
        parent: u32,
        info: Option<&WidgetInfo>,
        old: Vec<Mounted>,
        new: Vec<Element<M>>,
    ) -> Result<Vec<Mounted>, Error> {
        let slots = Self::slots(info, &new)?;
        let mut by_slot: BTreeMap<u32, (Vec<Mounted>, Vec<Element<M>>)> = BTreeMap::new();
        for m in old {
            by_slot.entry(m.slot).or_default().0.push(m);
        }
        for (e, slot) in new.into_iter().zip(slots) {
            by_slot.entry(slot).or_default().1.push(e);
        }
        let mut out = Vec::new();
        for (slot, (old, new)) in by_slot {
            out.extend(self.list(parent, info.is_some(), slot, old, new)?);
        }
        Ok(out)
    }

    /// Keyed diffing of one child list (spec 23.4).
    fn list(
        &mut self,
        parent: u32,
        instance: bool,
        slot: u32,
        old: Vec<Mounted>,
        new: Vec<Element<M>>,
    ) -> Result<Vec<Mounted>, Error> {
        let by_key: HashMap<MatchKey, usize> = old
            .iter()
            .enumerate()
            .map(|(i, m)| (match_key(m.key.as_ref(), m.kind, i), i))
            .collect();
        let mut old: Vec<Option<Mounted>> = old.into_iter().map(Some).collect();
        let mut result = Vec::with_capacity(new.len());
        // per new child the index it had, or None for a new node
        let mut previous: Vec<Option<usize>> = Vec::with_capacity(new.len());
        for (i, element) in new.into_iter().enumerate() {
            // a different widget is a new instance (spec 21.2)
            let found = by_key
                .get(&match_key(element.key.as_ref(), element.kind, i))
                .copied()
                .filter(|&j| {
                    old[j]
                        .as_ref()
                        .is_some_and(|m| m.kind == element.kind && m.widget == element.widget)
                });
            if let Some(j) = found
                && let Some(before) = old[j].take()
            {
                result.push(self.patch(before, element)?);
                previous.push(Some(j));
            } else {
                result.push(self.mount(element, slot)?);
                previous.push(None);
            }
        }
        for mounted in old.into_iter().flatten() {
            self.unmount(&mounted);
        }
        if parent != 0 {
            self.place(parent, instance, slot, &result, &previous);
        }
        Ok(result)
    }

    /// Moves the new and moved children of one list into place.
    fn place(
        &mut self,
        parent: u32,
        instance: bool,
        slot: u32,
        result: &[Mounted],
        previous: &[Option<usize>],
    ) {
        let kept: Vec<usize> = (0..result.len())
            .filter(|&i| previous[i].is_some())
            .collect();
        let order: Vec<usize> = kept.iter().filter_map(|&i| previous[i]).collect();
        let stay: HashSet<usize> = longest_increasing(&order)
            .into_iter()
            .map(|k| kept[k])
            .collect();
        // from the end: each child that is new or moved goes before the one after it
        let mut following = 0;
        for i in (0..result.len()).rev() {
            if !stay.contains(&i) {
                if following == 0 && instance {
                    // the end of this slot (spec 21.2: APPEND b selects it)
                    self.batch.append(parent, result[i].node, slot);
                } else {
                    // reference 0 appends at the end (spec 06: INSERT_BEFORE)
                    self.batch.insert_before(parent, result[i].node, following);
                }
            }
            following = result[i].node;
        }
    }

    /// One `DESTROY` for the subtree; its handlers go too.
    fn unmount(&mut self, mounted: &Mounted) {
        self.batch.destroy(mounted.node);
        self.forget(mounted);
    }

    fn forget(&mut self, mounted: &Mounted) {
        self.handlers.remove(&mounted.node);
        self.instances.remove(&mounted.node);
        self.destroyed.push(mounted.node);
        for child in &mounted.children {
            self.forget(child);
        }
    }
}

/// The widget names a view uses, each once.
pub(crate) fn widgets_of<M>(elements: &[Element<M>], out: &mut Vec<Rc<str>>) {
    for e in elements {
        if let Some(w) = &e.widget
            && !out.contains(w)
        {
            out.push(Rc::clone(w));
        }
        widgets_of(&e.children, out);
    }
}

/// Positions (into `values`) of one longest strictly increasing subsequence.
fn longest_increasing(values: &[usize]) -> Vec<usize> {
    let mut tails: Vec<usize> = Vec::new();
    let mut previous = vec![usize::MAX; values.len()];
    for (i, &value) in values.iter().enumerate() {
        let at = tails.partition_point(|&t| values[t] < value);
        if at > 0 {
            previous[i] = tails[at - 1];
        }
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut out = Vec::with_capacity(tails.len());
    let mut i = tails.last().copied().unwrap_or(usize::MAX);
    while i != usize::MAX {
        out.push(i);
        i = previous[i];
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::longest_increasing;

    #[test]
    fn the_longest_increasing_subsequence_keeps_the_most_nodes_in_place() {
        assert_eq!(longest_increasing(&[]), Vec::<usize>::new());
        assert_eq!(longest_increasing(&[2, 0, 1]), [1, 2]);
        assert_eq!(longest_increasing(&[0, 1, 2]), [0, 1, 2]);
        assert_eq!(longest_increasing(&[3, 2, 1, 0]).len(), 1);
    }
}
