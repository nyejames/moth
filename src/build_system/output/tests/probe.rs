//! Thread-local operation boundary for deterministic writer failures and cost accounting.

use std::cell::RefCell;
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Private,
    Stage(usize),
    CreateDirectory,
    Rename,
    Hold,
    Install,
    Undo,
    Discard,
    Capture,
}

type Observer = Box<dyn FnMut(Step, &Path) -> io::Result<()>>;

thread_local! {
    static OBSERVER: RefCell<Option<Observer>> = const { RefCell::new(None) };
}

pub(crate) fn observe<R>(
    callback: impl FnMut(Step, &Path) -> io::Result<()> + 'static,
    run: impl FnOnce() -> R,
) -> R {
    struct Restore(Option<Observer>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OBSERVER.set(self.0.take());
        }
    }
    let _restore = Restore(OBSERVER.replace(Some(Box::new(callback))));
    run()
}

pub(crate) fn before(step: Step, path: &Path) -> io::Result<()> {
    OBSERVER.with_borrow_mut(|observer| match observer {
        Some(observer) => observer(step, path),
        None => Ok(()),
    })
}

pub(crate) use super::publication::clear_quarantine;
