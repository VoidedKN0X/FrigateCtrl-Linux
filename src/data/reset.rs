// SPDX-License-Identifier: GPL-3.0-only
//! "Forgot PIN?": the login and what is kept from the server go first, the app lock last.
//!
//! That a reset has started is written down before anything else, in a file that survives the app
//! being killed. The lock only comes off when the rest is done, and a reset that was cut off is
//! finished at the next start, before a window shows (main.rs).

use std::path::PathBuf;

use crate::data::{guard, lock, prefs, session};

fn marker() -> PathBuf {
    prefs::data_dir().join("reset-started")
}

/// Makes a file made or removed next to the marker survive a power cut.
fn sync_dir() {
    if let Some(d) = marker().parent().and_then(|d| std::fs::File::open(d).ok()) {
        let _ = d.sync_all();
    }
}

/// A reset was started and not finished.
pub fn pending() -> bool {
    marker().exists()
}

/// Writes down that a reset has started. False: it can't be, so nothing may be deleted yet.
pub fn begin() -> bool {
    let ok = guard::write_private(&marker(), b"1").is_ok();
    sync_dir();
    if ok {
        test_kill("started");
    }
    ok
}

/// The right PIN was given after all (a reset that couldn't delete everything): what is left stays.
pub fn cancel() {
    if pending() {
        let _ = std::fs::remove_file(marker());
        sync_dir();
    }
}

/// Test builds: CTRL_TEST_RESET_KILL=<step> ends the app on the spot at that step.
fn test_kill(step: &str) {
    if crate::test_env("CTRL_TEST_RESET_KILL").as_deref() == Ok(step) {
        std::process::abort();
    }
}

/// Does the whole reset. False: something couldn't be deleted (or the start couldn't be written
/// down); the lock is still on.
pub async fn run() -> bool {
    if !begin() {
        return false;
    }
    if !session::forget().await {
        return false;
    }
    // (With the copies of files that couldn't be read.)
    if !(crate::intact::forget(&prefs::config_dir()) & crate::intact::forget(&prefs::data_dir())) {
        return false;
    }
    prefs::reset_for_logout();
    crate::notify::forget_seen();
    let _ = tokio::task::spawn_blocking(|| crate::data::clips::cleanup(true)).await;
    test_kill("erased");
    if !lock::disable().await {
        return false;
    }
    lock::forget();
    test_kill("unlocked");
    cancel();
    true
}
