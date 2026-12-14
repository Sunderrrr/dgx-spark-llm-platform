//! One lock for the tests that touch the PROCESS environment.
//!
//! `cargo test` runs a binary's tests in parallel threads of ONE process, so a
//! test that does `set_var` changes what every other test sees. Measured on this
//! project: `secretbox` latches a process-wide key on first use, and the image and
//! voice route tests each set their own `*_URL` — a suite that passed three times
//! in a row failed once in the pre-push gate with "214 passed, 1 failed", and the
//! failing test was never the same one.
//!
//! A test that mutates the environment takes this guard for the whole
//! set/use/restore window. It costs nothing at runtime: `cfg!(test)` only.

#[cfg(test)]
pub fn take() -> std::sync::MutexGuard<'static, ()> {
    use std::sync::{Mutex, OnceLock};
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let m = LOCK.get_or_init(|| Mutex::new(()));
    // A test that panicked while holding it must not poison every later test.
    match m.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}
