//! M4 spec §15.19 (orch's review of 2026-12-08, finding 1): the crash gate around the GPU probe.
//! Release builds abort on a panic, so a GPU driver that panics, or takes the process down, while
//! the GPU minter is probed would end the app at every start. A marker file is written before the
//! probe and removed after it. A marker found at the next start means that the probe did not
//! finish: GPU minting is then off for this install until the node's version changes.
//!
//! Both files lie beside the data directory, not in it: `<dir>.gpu-probe` (the marker) and
//! `<dir>.gpu-off` (the version it was turned off at). The probe runs before an account may
//! exist, and the store creates the data directory itself, only if it does not exist yet.
#![cfg_attr(not(feature = "gpu-mint"), allow(dead_code))]

use std::path::{Path, PathBuf};

/// The marker and the "off" file for the data directory `dir`.
fn files(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let name = dir.file_name()?.to_str()?;
    let parent = dir.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    Some((parent.join(format!("{name}.gpu-probe")), parent.join(format!("{name}.gpu-off"))))
}

/// What the gate decides at start.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Gate {
    /// Probe the GPU: the marker is written; call `probe_done` when the probe returns.
    Probe,
    /// A probe of this version did not finish: no GPU.
    Off,
    /// The marker could not be written, so the gate cannot work: no GPU.
    NoMarker,
}

/// The gate's decision for a node of `version` whose data directory is `dir`.
pub(crate) fn before_probe(dir: &Path, version: &str) -> Gate {
    let Some((marker, off)) = files(dir) else { return Gate::NoMarker };
    match std::fs::read_to_string(&off) {
        Ok(v) if v == version => return Gate::Off,
        // a new version tries again
        Ok(_) => {
            let _ = std::fs::remove_file(&off);
        }
        Err(_) => {}
    }
    if marker.exists() {
        // the last probe did not finish; the marker stays until the decision is on disk
        if std::fs::write(&off, version).is_ok() {
            let _ = std::fs::remove_file(&marker);
        }
        return Gate::Off;
    }
    if std::fs::write(&marker, version).is_err() {
        return Gate::NoMarker;
    }
    Gate::Probe
}

/// The probe returned (with a GPU or without one).
pub(crate) fn probe_done(dir: &Path) {
    if let Some((marker, _)) = files(dir) {
        let _ = std::fs::remove_file(marker);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A probe that returns leaves nothing behind. One that does not (the marker is still there at
    /// the next start) turns GPU minting off for this version, and a new version tries again. The
    /// data directory itself is never created (the store requires that it does not exist yet).
    #[test]
    fn a_probe_that_did_not_finish_turns_the_gpu_off_until_the_version_changes() {
        let root = std::env::temp_dir().join(format!("hp-node-gpu-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dir = root.join("account");
        let (marker, _) = files(&dir).unwrap();
        // a fresh install, whose data directory does not exist yet
        assert_eq!(before_probe(&dir, "1.0"), Gate::Probe);
        assert!(marker.exists());
        probe_done(&dir);
        assert!(!marker.exists());
        // this probe does not return (the process ends inside it)
        assert_eq!(before_probe(&dir, "1.0"), Gate::Probe);
        assert_eq!(before_probe(&dir, "1.0"), Gate::Off, "the marker was found");
        assert!(!marker.exists());
        assert_eq!(before_probe(&dir, "1.0"), Gate::Off, "off for this version");
        assert_eq!(before_probe(&dir, "1.1"), Gate::Probe, "a new version tries again");
        probe_done(&dir);
        assert_eq!(before_probe(&dir, "1.1"), Gate::Probe);
        probe_done(&dir);
        assert!(!dir.exists(), "the data directory was not created");
        assert_eq!(std::fs::read_dir(&root).map(|d| d.count()).unwrap_or(1), 0, "nothing left behind");
        let _ = std::fs::remove_dir_all(&root);
    }
}
