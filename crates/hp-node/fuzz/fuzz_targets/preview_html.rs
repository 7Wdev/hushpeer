#![no_main]
//! M3 spec §10.8, Q2: the link-preview HTML scanner on arbitrary input (capped at 1 MB by the
//! scanner itself). The results are bounded and valid UTF-8 by type.
use hp_wire::consts::{PREVIEW_DESC_MAX, PREVIEW_TITLE_MAX};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let (t, d) = hp_node::preview::scan_html(data);
    assert!(t.len() <= PREVIEW_TITLE_MAX);
    assert!(d.len() <= PREVIEW_DESC_MAX);
    assert!(!t.starts_with(' ') && !t.ends_with(' '));
});
