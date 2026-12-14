// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

//! What `sven rc` prints of the server's and the model's words, made safe
//! to print on a terminal ([`printable`]), and a call's id bounded.

pub use sven_frontend::printable::printable;

/// The longest call id a line carries; the model chooses it.
const ID_CHARS: usize = 64;

/// A call's id as a line names it: made safe to print and bounded.
pub(crate) fn call_id(id: &str) -> String {
    let id: String = id.chars().take(ID_CHARS).collect();
    printable(&id).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_chosen_call_id_is_bounded_and_safe_to_print() {
        assert_eq!(call_id(&"x".repeat(500)).len(), ID_CHARS);
        assert_eq!(call_id("a\u{1b}[2Ab"), "a\\u{1b}[2Ab");
    }
}
