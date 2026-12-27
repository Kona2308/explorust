//! UI language: German on a German Windows, English everywhere else.

use std::sync::OnceLock;

pub fn german() -> bool {
    static G: OnceLock<bool> = OnceLock::new();
    // the unit tests check the English texts
    *G.get_or_init(|| !cfg!(test) && crate::win::ui_is_german())
}

pub fn tr(en: &'static str, de: &'static str) -> &'static str {
    if german() {
        de
    } else {
        en
    }
}
