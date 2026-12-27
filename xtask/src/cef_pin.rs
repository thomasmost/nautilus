//! `ci/cef/pin.toml` names the CEF that `ci/cef/build.py` builds for the
//! stable channel. The `cef` crate in `Cargo.lock` names the CEF whose
//! headers the bindings were generated from. They must be one version.

use std::fs;
use std::path::Path;

/// `cef_version` of the pin under `root`, read as the one line it is
/// (xtask has no TOML parser and needs none for this).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn pinned_cef_version(root: &Path) -> Option<String> {
    let pin = fs::read_to_string(root.join("ci/cef/pin.toml")).ok()?;
    pin.lines().find_map(|line| {
        let value = line.trim().strip_prefix("cef_version")?.trim_start();
        let value = value.strip_prefix('=')?.trim();
        Some(value.strip_prefix('"')?.strip_suffix('"')?.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundle_mac::cef_version;

    #[test]
    fn the_pins_version_is_read_from_its_line() {
        let dir = std::env::temp_dir().join(format!("nautilus-xtask-pin-{}", std::process::id()));
        fs::create_dir_all(dir.join("ci/cef")).unwrap();
        fs::write(
            dir.join("ci/cef/pin.toml"),
            "# a comment\ncef_version = \"154.0.34\"\ncef_commit = \"abc\"\n",
        )
        .unwrap();
        assert_eq!(pinned_cef_version(&dir).as_deref(), Some("154.0.34"));
        fs::remove_dir_all(&dir).unwrap();
        // No pin: nothing, not a panic.
        assert_eq!(pinned_cef_version(&dir), None);
    }

    /// A CEF bump moves the `cef` crate; this fails until the pin moves
    /// with it, since the pin is what cef.yml builds. A push to `main` that
    /// changes `ci/cef/pin.toml` or `ci/cef/patches/` starts that build
    /// (cef.yml's `on:`), so a changed pin starts one by itself once it is
    /// on `main`.
    #[test]
    fn the_cef_pin_names_the_cef_the_bindings_were_made_for() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let locked = cef_version(root).expect("Cargo.lock names the cef crate");
        let pinned = pinned_cef_version(root).expect("ci/cef/pin.toml names cef_version");
        assert_eq!(
            pinned, locked,
            "ci/cef/pin.toml builds CEF {pinned}, but the cef crate in Cargo.lock is for {locked}: \
             set cef_version, cef_commit, branch, chromium and automate_git_blob in the pin, and recipe = 1"
        );
    }
}
