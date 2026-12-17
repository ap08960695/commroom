//! One window per user (L7). An exclusive lock file decides who is first; a unix socket next to it lets a
//! second launch say "raise" before it exits. Any I/O trouble fails open: the app still starts.
//! macOS: Finder, Dock and `open` re-activate a running Commroom.app themselves (no second process), so this
//! path only runs for `open -n` or a direct start of the binary. A socket path over 103 bytes (very long home
//! folder) cannot be bound: the second launch then still exits after ~1 s but the first window is not raised.
//! Windows: not guarded yet (`acquire` is inert); a named mutex would need the `windows-sys` crate.
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub type Waker = Arc<dyn Fn() + Send + Sync>;

pub enum Acquired {
    /// We own the app. Keep the guard alive for the whole run.
    First(Guard),
    /// Another instance runs and was asked to raise its window. Exit now.
    Other,
}

pub struct Guard {
    raised: Arc<AtomicBool>,
    waker: Arc<Mutex<Option<Waker>>>,
    _lock: Option<std::fs::File>,
}

impl Guard {
    /// A guard that guards nothing (no config dir, or the lock could not be made).
    pub fn inert() -> Self { Self { raised: Default::default(), waker: Default::default(), _lock: None } }
    /// Repaint hook, called from the listener thread when a second launch asks us to raise.
    pub fn set_waker(&self, w: Waker) { *self.waker.lock().unwrap() = Some(w); }
    /// True once per request.
    pub fn take_raise(&self) -> bool { self.raised.swap(false, Ordering::SeqCst) }
}

#[cfg(unix)]
pub fn acquire(dir: Option<&Path>) -> Acquired {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    let Some(dir) = dir else { return Acquired::First(Guard::inert()) };
    if std::fs::create_dir_all(dir).is_err() { return Acquired::First(Guard::inert()); }
    let (lock_path, sock_path) = (dir.join("commroom.lock"), dir.join("commroom.sock"));
    let Ok(lock) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path) else { return Acquired::First(Guard::inert()) };
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            // The owner may still be binding its socket: retry for a moment.
            for _ in 0..20 {
                if let Ok(mut s) = UnixStream::connect(&sock_path) { let _ = s.write_all(b"raise\n"); return Acquired::Other; }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            return Acquired::Other; // locked but silent: still do not open a second window
        }
        Err(_) => return Acquired::First(Guard::inert()),
    }
    let g = Guard { raised: Default::default(), waker: Default::default(), _lock: Some(lock) };
    let _ = std::fs::remove_file(&sock_path); // stale file of a dead instance (we hold the lock)
    if let Ok(l) = UnixListener::bind(&sock_path) {
        let (raised, waker) = (g.raised.clone(), g.waker.clone());
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut buf = [0u8; 16];
                let _ = c.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                if c.read(&mut buf).is_ok_and(|n| buf[..n].starts_with(b"raise")) {
                    raised.store(true, Ordering::SeqCst);
                    if let Some(w) = waker.lock().unwrap().as_ref() { w(); }
                }
            }
        });
    }
    Acquired::First(g)
}

#[cfg(not(unix))]
pub fn acquire(_dir: Option<&Path>) -> Acquired { Acquired::First(Guard::inert()) }

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    fn tmp(n: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("commroom-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }
    #[test]
    fn second_launch_exits_and_first_is_asked_to_raise() {
        let d = tmp("single");
        let Acquired::First(g) = acquire(Some(&d)) else { panic!("first must own") };
        let woke = Arc::new(AtomicBool::new(false));
        let w = woke.clone();
        g.set_waker(Arc::new(move || w.store(true, Ordering::SeqCst)));
        assert!(matches!(acquire(Some(&d)), Acquired::Other));
        // Generous waits: other tests spawn processes, and a fork briefly shares open files (and the lock) with the child.
        for _ in 0..250 { if woke.load(Ordering::SeqCst) { break; } std::thread::sleep(std::time::Duration::from_millis(20)); }
        assert!(woke.load(Ordering::SeqCst), "waker not called");
        assert!(g.take_raise());
        assert!(!g.take_raise()); // consumed
        drop(g); // owner quits: the lock is free again
        let free = (0..50).any(|_| matches!(acquire(Some(&d)), Acquired::First(_)) || { std::thread::sleep(std::time::Duration::from_millis(20)); false });
        assert!(free);
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn stale_socket_file_does_not_block_start() {
        let d = tmp("stale");
        std::fs::create_dir_all(&d).unwrap();
        drop(std::os::unix::net::UnixListener::bind(d.join("commroom.sock")).unwrap()); // leaves the file, nobody listens
        assert!(matches!(acquire(Some(&d)), Acquired::First(_)));
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn no_config_dir_fails_open() {
        assert!(matches!(acquire(None), Acquired::First(_)));
    }
}
