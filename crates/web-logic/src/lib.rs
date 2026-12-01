//! The Rust logic the browser runs, as one wasm module
//! (`docs/web-port.md` §3): the Markdown rules the preview and the copy
//! flavors follow, so a preview in the browser is the desktop's preview
//! rather than an approximation of it.
//!
//! The rule for what may be depended on here: **gpui-free crates only**.
//! `gpui` wants a window server, so anything reaching it breaks the
//! `wasm32-unknown-unknown` build. That is the same set of crates the
//! headless server is limited to — `markup`, `draftmux-core`,
//! `draftmux-agent`, `draftmux-storage` and friends — which is what keeps the
//! three frontends sharing one implementation. CI enforces the rule by
//! checking this crate for the wasm target:
//!
//! ```text
//! cargo check -j 2 -p draftmux-web-logic --target wasm32-unknown-unknown
//! ```

use wasm_bindgen::prelude::*;

/// The module's own version, so the browser can show which build of the logic
/// it is running, and so a JS call proves the module loaded.
#[wasm_bindgen]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// The Rich text copy flavor's HTML for `markdown`, as GitHub Markdown. This
/// is the call that proves `markup` reaches the browser; A2.4 grows it into
/// the preview and copy surface the desktop has.
#[wasm_bindgen]
pub fn rich_text_html(markdown: &str) -> String {
    markup::rich_text::html(&markup::github::parse(markdown))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_module_reports_its_version() {
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn rich_text_html_renders_the_markdown_it_was_given() {
        let html = rich_text_html("# Short\n\nAsk *pi*.\n");
        assert!(html.contains(">Short<"), "{html}");
        assert!(html.contains("<i>pi</i>"), "{html}");
    }
}
