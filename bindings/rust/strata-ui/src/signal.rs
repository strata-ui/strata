//! Qt-like signals (spec 23.5: widget events as signals or callbacks).

use std::fmt;

type Slot<T> = Box<dyn FnMut(&T)>;

/// A list of slots called in connection order with one value.
pub struct Signal<T> {
    slots: Vec<(u64, Slot<T>)>,
    next: u64,
}

impl<T> Signal<T> {
    /// A signal without slots.
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            next: 0,
        }
    }

    /// Calls `slot` on every [`Signal::emit`]; the returned number disconnects it again.
    pub fn connect(&mut self, slot: impl FnMut(&T) + 'static) -> u64 {
        let id = self.next;
        self.next += 1;
        self.slots.push((id, Box::new(slot)));
        id
    }

    /// Removes a connection; `false` if it was not connected.
    pub fn disconnect(&mut self, id: u64) -> bool {
        let before = self.slots.len();
        self.slots.retain(|(slot, _)| *slot != id);
        self.slots.len() != before
    }

    /// Calls the slots in connection order.
    pub fn emit(&mut self, value: &T) {
        for (_, slot) in &mut self.slots {
            slot(value);
        }
    }

    /// The number of connections.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Whether nothing is connected.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
}

impl<T> Default for Signal<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> fmt::Debug for Signal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signal")
            .field("connections", &self.slots.len())
            .field("next", &self.next)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::Signal;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn slots_run_in_order_until_disconnected() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let mut signal = Signal::new();
        let first = {
            let seen = Rc::clone(&seen);
            signal.connect(move |v: &i32| seen.borrow_mut().push(("first", *v)))
        };
        {
            let seen = Rc::clone(&seen);
            signal.connect(move |v: &i32| seen.borrow_mut().push(("second", *v)));
        }
        signal.emit(&1);
        assert!(signal.disconnect(first));
        assert!(!signal.disconnect(first));
        signal.emit(&2);
        assert_eq!(*seen.borrow(), [("first", 1), ("second", 1), ("second", 2)]);
        assert_eq!(signal.len(), 1);
    }
}
