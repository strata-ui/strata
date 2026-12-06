//! A value that may only be used on the thread that created it.
//!
//! Native window handles and the winit event loop are not `Send`, but the context that owns
//! them is shared with submitting threads (spec 02.2). This wrapper makes the owner `Send` and
//! `Sync` and checks the thread on every access.
#![expect(
    unsafe_code,
    reason = "N5: platform is one of the two places where unsafe is allowed"
)]

use std::mem::ManuallyDrop;
use std::thread::{self, ThreadId};

/// Holds `T` for one thread.
pub(crate) struct ThreadBound<T> {
    owner: ThreadId,
    value: ManuallyDrop<T>,
}

impl<T> ThreadBound<T> {
    /// Binds `value` to the current thread.
    pub(crate) fn new(value: T) -> Self {
        Self {
            owner: thread::current().id(),
            value: ManuallyDrop::new(value),
        }
    }

    /// The value, if called on the owning thread.
    pub(crate) fn get(&self) -> Option<&T> {
        (thread::current().id() == self.owner).then_some(&*self.value)
    }

    /// The value, if called on the owning thread.
    pub(crate) fn get_mut(&mut self) -> Option<&mut T> {
        (thread::current().id() == self.owner).then_some(&mut *self.value)
    }

    /// Takes the value out, if called on the owning thread.
    ///
    /// # Errors
    ///
    /// Returns the wrapper unchanged on any other thread.
    pub(crate) fn into_inner(mut self) -> Result<T, Self> {
        if thread::current().id() == self.owner {
            // SAFETY: `self` is forgotten right after, so the value is taken exactly once and
            // never dropped through `self`.
            let value = unsafe { ManuallyDrop::take(&mut self.value) };
            std::mem::forget(self);
            Ok(value)
        } else {
            Err(self)
        }
    }
}

// No derive: a derived `Debug` would format `T` through `&self` on any thread.
impl<T> std::fmt::Debug for ThreadBound<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadBound")
            .field("owner", &self.owner)
            .finish_non_exhaustive()
    }
}

impl<T> Drop for ThreadBound<T> {
    fn drop(&mut self) {
        // A value dropped on a foreign thread is leaked instead: dropping native handles there
        // is undefined behavior on some platforms.
        if thread::current().id() == self.owner {
            // SAFETY: drop runs once and the value is not used afterwards.
            unsafe { ManuallyDrop::drop(&mut self.value) };
        }
    }
}

// SAFETY: the value is only reachable through `get`, `get_mut` and `into_inner`, which check that the
// caller is the owning thread, `Drop` never drops it elsewhere and `Debug` does not touch it.
// The field is private, so moving the wrapper between threads never lets another thread touch
// `T`.
unsafe impl<T> Send for ThreadBound<T> {}
// SAFETY: the only `&self` access to the value is `get`, which hands it out on the owning thread
// alone, so other threads never see `T` (`Debug` prints only the owner).
unsafe impl<T> Sync for ThreadBound<T> {}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    #[test]
    fn only_the_owner_gets_the_value() {
        let mut bound = ThreadBound::new(Rc::new(5));
        assert_eq!(bound.get_mut().map(|v| **v), Some(5));
        let bound = thread::spawn(move || {
            let mut b = bound;
            assert!(b.get_mut().is_none());
            b
        })
        .join()
        .unwrap();
        assert_eq!(bound.into_inner().map(|v| *v).ok(), Some(5));
    }

    #[test]
    fn debug_does_not_show_the_value() {
        let bound = ThreadBound::new(Rc::new("secret"));
        assert!(!format!("{bound:?}").contains("secret"));
    }

    #[test]
    fn a_foreign_drop_leaks_instead_of_dropping() {
        let witness = std::sync::Arc::new(());
        let bound = ThreadBound::new(std::sync::Arc::clone(&witness));
        thread::spawn(move || drop(bound)).join().unwrap();
        // the clone inside was leaked, not dropped on the foreign thread
        assert_eq!(std::sync::Arc::strong_count(&witness), 2);
    }
}
