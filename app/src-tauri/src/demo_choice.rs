//! The vehicle pack chosen for the next demo connection.

use std::sync::Mutex;

static CHOICE: Mutex<(Option<String>, Option<String>)> = Mutex::new((None, None));
static RESOLVED: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn set(pack: Option<String>, seed: Option<String>) {
    let mut slot = CHOICE.lock().unwrap_or_else(|e| e.into_inner());
    *slot = (
        pack.filter(|s| !s.is_empty()),
        seed.filter(|s| !s.is_empty()),
    );
}

pub(crate) fn get() -> (Option<String>, Option<String>) {
    CHOICE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub(crate) fn set_resolved(seed: Option<u64>) {
    *RESOLVED.lock().unwrap_or_else(|e| e.into_inner()) = seed.map(|n| n.to_string());
}

pub(crate) fn resolved() -> Option<String> {
    RESOLVED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
