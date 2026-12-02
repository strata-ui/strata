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
#[derive(Debug)]
pub struct ThreadBound<T> {
    owner: ThreadId,
    value: ManuallyDrop<T>,
}

impl<T> ThreadBound<T> {
    /// Binds `value` to the current thread.
    pub fn new(value: T) -> Self {
        Self {
            owner: thread::current().id(),
            value: ManuallyDrop::new(value),
        }
    }

    /// The value, if called on the owning thread.
    pub fn get_mut(&mut self) -> Option<&mut T> {
        (thread::current().id() == self.owner).then_some(&mut *self.value)
    }

    /// Takes the value out, if called on the owning thread.
    ///
    /// # Errors
    ///
    /// Returns the wrapper unchanged on any other thread.
    pub fn into_inner(mut self) -> Result<T, Self> {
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

// SAFETY: the value is only reachable through `get_mut` and `into_inner`, which check that the
// caller is the owning thread, and `Drop` never drops it elsewhere. Moving the wrapper between
// threads therefore never lets another thread touch `T`.
unsafe impl<T> Send for ThreadBound<T> {}
// SAFETY: there is no `&self` access to the value at all.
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
}
