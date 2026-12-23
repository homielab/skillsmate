//! Installing a newer SkillsMate from inside the app: the signed update file
//! of the latest GitHub release replaces the copy that is running.
//!
//! Only in the builds people download (feature `self-update`), and only for
//! a copy the app can replace: the .app on macOS, the AppImage on Linux, the
//! installed program on Windows. Everything else gets a link to the release
//! page (a .deb is updated by apt, a store build by its store).

use std::path::PathBuf;

/// How the new version starts once it is in place.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(feature = "self-update"), allow(dead_code))]
pub enum Restart {
    /// Start the app again from where it is.
    App,
    /// Start this file (the AppImage).
    File(PathBuf),
}

/// Whether the copy at `exe` is one the app can replace. `appimage` is the
/// AppImage a program runs from and `appdir` where it is mounted, if any.
fn replaceable(
    exe: &str,
    appimage: Option<&std::path::Path>,
    appdir: Option<&std::path::Path>,
) -> bool {
    if cfg!(target_os = "macos") {
        // Not a copy macOS runs from a random read-only place (opened in
        // Downloads or from the disk image).
        exe.contains(".app/Contents/MacOS/")
            && !exe.contains("/AppTranslocation/")
            && !exe.starts_with("/Volumes/")
    } else if cfg!(windows) {
        // Scoop keeps its own record of what it installed.
        !exe.to_lowercase().contains("\\scoop\\")
    } else {
        // Started from inside another program's AppImage, the app inherits
        // that one's variables: only its own mounted copy counts.
        appimage.is_some_and(std::path::Path::is_file)
            && appdir.is_some_and(|dir| std::path::Path::new(exe).starts_with(dir))
    }
}

/// Whether this copy can install an update itself.
pub fn can_install() -> bool {
    if !cfg!(feature = "self-update") || cfg!(any(feature = "app-store", feature = "ms-store")) {
        return false;
    }
    let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
    let appdir = std::env::var_os("APPDIR").map(PathBuf::from);
    std::env::current_exe().is_ok_and(|exe| {
        replaceable(
            &exe.to_string_lossy(),
            appimage.as_deref(),
            appdir.as_deref(),
        )
    })
}

/// Whether a signature (the text of a minisign `.sig` file) was made for
/// this version's file at `url`: the release signs "SkillsMate <version>
/// <file>" along with the bytes, so an older or another system's signed file
/// can't be passed off as this one.
#[cfg_attr(not(feature = "self-update"), allow(dead_code))]
fn signed_for(signature: &str, version: &str, url: &str) -> bool {
    let file = url.rsplit('/').next().unwrap_or_default();
    let file = file.split(['?', '#']).next().unwrap_or_default();
    let wanted = format!("SkillsMate {version} {file}");
    !file.is_empty()
        && signature
            .lines()
            .filter_map(|line| line.strip_prefix("trusted comment: "))
            .any(|comment| comment.trim_end() == wanted)
}

#[cfg(feature = "self-update")]
mod updater {
    use std::path::PathBuf;
    use std::time::Duration;

    use cargo_packager_updater::semver::Version;
    use cargo_packager_updater::url::Url;
    use cargo_packager_updater::{
        Config, Update, UpdaterBuilder, WindowsConfig, WindowsUpdateInstallMode,
    };
    use skills_core::app_update::{download_prefix, github_repo, latest_manifest_url};

    use super::{signed_for, Restart};
    use crate::data::state::blocking;

    /// The public half of the key that signs update files (minisign; the
    /// base64 of the `.pub` file). The secret half signs them in the release
    /// workflow (`packaging/update-manifest.sh`).
    const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXkgQkZGNkQ1MjU0MTc4OUM1QQpSV1JhbkhoQkpkWDJ2eTV3NVNaVlh0ZTdlK1NIQVlBdEVjMXZqMkRZb3pUZzhua3ZURHNYdnIwbgo=";

    /// An update that is downloaded and checked against its signature.
    pub struct Downloaded {
        update: Update,
        bytes: Vec<u8>,
    }

    impl Downloaded {
        /// The version this file installs.
        pub fn version(&self) -> &str {
            &self.update.version
        }
    }

    /// Where the update file is and where its downloads may come from.
    /// A debug build can be pointed at a test server.
    fn source() -> Result<(Url, String, String), String> {
        if cfg!(debug_assertions) {
            if let (Ok(url), Ok(key)) = (
                std::env::var("SKILLSMATE_UPDATE_URL"),
                std::env::var("SKILLSMATE_UPDATE_PUBKEY"),
            ) {
                let prefix = url.rsplit_once('/').map_or("", |(dir, _)| dir).to_owned();
                let url = Url::parse(&url).map_err(|e| e.to_string())?;
                return Ok((url, prefix, key));
            }
        }
        let repo = github_repo(env!("CARGO_PKG_REPOSITORY"))
            .ok_or_else(|| t!("Update checks aren't set up for this build.").to_owned())?;
        let url = Url::parse(&latest_manifest_url(&repo)).map_err(|e| e.to_string())?;
        Ok((url, download_prefix(&repo), PUBKEY.to_owned()))
    }

    fn failed(e: impl std::fmt::Display) -> String {
        t!("Couldn't download the update: {}", e)
    }

    /// Downloads the latest release for this system. The file is only
    /// returned when its signature is ours.
    pub async fn download() -> Result<Downloaded, String> {
        blocking(|| {
            let (endpoint, prefix, pubkey) = source()?;
            let config = Config {
                endpoints: vec![endpoint],
                pubkey,
                windows: Some(WindowsConfig {
                    installer_args: None,
                    install_mode: Some(WindowsUpdateInstallMode::Passive),
                }),
            };
            let current = Version::parse(env!("CARGO_PKG_VERSION")).map_err(failed)?;
            let update = UpdaterBuilder::new(current, config)
                .timeout(Duration::from_secs(900))
                .build()
                .map_err(failed)?
                .check()
                .map_err(failed)?
                .ok_or_else(|| t!("You're on the latest version").to_owned())?;
            if !update.download_url.as_str().starts_with(&prefix) {
                return Err(failed(t!("the file isn't on the release page")));
            }
            // Checks the bytes and the signed comment against the key.
            let bytes = update.download().map_err(failed)?;
            let signature = base64::Engine::decode(
                &base64::engine::general_purpose::STANDARD,
                update.signature.trim(),
            )
            .map_err(failed)?;
            let signature = String::from_utf8_lossy(&signature);
            if !signed_for(&signature, &update.version, update.download_url.as_str()) {
                return Err(failed(t!("the file was signed for another version")));
            }
            Ok(Downloaded { update, bytes })
        })
        .await?
    }

    /// Puts the downloaded version in place of the running one. On Windows
    /// the installer takes over and this never returns.
    pub async fn install(downloaded: Downloaded) -> Result<Restart, String> {
        blocking(move || {
            let restart = match std::env::var_os("APPIMAGE") {
                Some(file) if cfg!(target_os = "linux") => Restart::File(PathBuf::from(file)),
                _ => Restart::App,
            };
            downloaded
                .update
                .install(downloaded.bytes)
                .map_err(|e| t!("Couldn't install the update: {}", e))?;
            Ok(restart)
        })
        .await?
    }
}

#[cfg(not(feature = "self-update"))]
mod updater {
    use super::Restart;

    /// Never made in this build.
    pub struct Downloaded;

    impl Downloaded {
        pub fn version(&self) -> &str {
            ""
        }
    }

    pub async fn download() -> Result<Downloaded, String> {
        Err(t!("Update checks aren't set up for this build.").to_owned())
    }

    pub async fn install(_: Downloaded) -> Result<Restart, String> {
        Err(t!("Update checks aren't set up for this build.").to_owned())
    }
}

pub use updater::{download, install, Downloaded};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_names_its_version_and_file() {
        let sig = "untrusted comment: x\nRUQ=\ntrusted comment: SkillsMate 0.7.0 SkillsMate_0.7.0_x86_64.AppImage\nabc=\n";
        let url = "https://example.com/v0.7.0/SkillsMate_0.7.0_x86_64.AppImage";
        assert!(signed_for(sig, "0.7.0", url));
        // An older signed file offered as a newer version, another system's
        // file, or a comment that is not the signed one.
        assert!(!signed_for(sig, "0.8.0", url));
        assert!(!signed_for(
            sig,
            "0.7.0",
            "https://example.com/SkillsMate_0.7.0_x64-setup.exe"
        ));
        let untrusted = sig.replace("trusted comment", "untrusted comment");
        assert!(!signed_for(&untrusted, "0.7.0", url));
        assert!(!signed_for("", "0.7.0", url));
    }

    #[test]
    fn only_an_installed_copy_is_replaced() {
        if cfg!(target_os = "macos") {
            let app = "/Applications/SkillsMate.app/Contents/MacOS/skillsmate";
            assert!(replaceable(app, None, None));
            assert!(!replaceable(
                "/Users/me/code/target/debug/skillsmate",
                None,
                None
            ));
            assert!(!replaceable(
                &format!("/Volumes/SkillsMate{app}"),
                None,
                None
            ));
            let moved = "/private/var/folders/x/AppTranslocation/1/d/SkillsMate.app/Contents/MacOS/skillsmate";
            assert!(!replaceable(moved, None, None));
        } else if cfg!(windows) {
            assert!(replaceable(
                "C:\\Users\\me\\AppData\\Local\\SkillsMate\\skillsmate.exe",
                None,
                None
            ));
            assert!(!replaceable(
                "C:\\Users\\me\\scoop\\apps\\skillsmate\\current\\skillsmate.exe",
                None,
                None
            ));
        } else {
            let here = std::env::current_exe().expect("exe");
            let mounted = std::path::Path::new("/tmp/.mount_x");
            let own = "/tmp/.mount_x/usr/bin/skillsmate";
            assert!(replaceable(own, Some(&here), Some(mounted)));
            assert!(!replaceable("/usr/bin/skillsmate", None, None));
            // The .deb copy started from another program's AppImage.
            assert!(!replaceable(
                "/usr/bin/skillsmate",
                Some(&here),
                Some(mounted)
            ));
        }
    }
}
