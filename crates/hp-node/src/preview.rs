//! The sender's link-preview fetcher (HLD §6.5; M3 spec §5.9). Placeholder until the fetcher lands
//! in this milestone: every fetch fails with "not built".

/// The socket hook (M3 spec §5.10) the fetcher goes through.
pub struct OsNet;

#[derive(Debug)]
pub struct PreviewError(pub &'static str);

impl std::fmt::Display for PreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

/// `(title, description)` of `url`.
pub async fn fetch(url: &str, _net: &OsNet) -> Result<(String, String), PreviewError> {
    let _ = url;
    Err(PreviewError("not built"))
}
