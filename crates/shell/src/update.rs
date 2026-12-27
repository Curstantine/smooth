//! Updating via Velopack against GitHub Releases for `Curstantine/smooth`.
//! When running as a non-Velopack build (for example, `cargo run` or a standalone executable),
//! `UpdateManager::new` returns `Err(Error::NotInstalled)` and update checks cleanly report nothing.
use crate::jobs::{Link, Msg};
use smooth_core::i18n::tr;
use smooth_core::release::{self, Release, REPO_URL};
use smooth_platform::util::thread;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use velopack::{sources, UpdateCheck, UpdateManager};

/// What came of looking for a new version.
pub enum Answer {
    Newest(Release),
    /// There is no release, or none this program could use.
    Nothing,
    Silence,
}

/// What is remembered between two runs.
pub fn memory_file() -> PathBuf {
    crate::app::file("update.json")
}
/// Once nobody needs old update files any more. Velopack cleans old packages during startup.
pub fn clean() {}
/// Removes legacy self-updater temp files beside an executable, if any remain.
pub fn clean_beside(exe: &Path) {
    for f in [exe.with_extension("new.exe"), exe.with_extension("old.exe")] {
        let _ = std::fs::remove_file(f);
    }
}

fn github_manager() -> Result<UpdateManager, velopack::Error> {
    let source = sources::GithubSource::new(REPO_URL, None, false);
    UpdateManager::new(source, None, None)
}

fn local_manager() -> Result<UpdateManager, velopack::Error> {
    UpdateManager::new(sources::NoneSource {}, None, None)
}

pub fn look(link: &Link) {
    let link = link.clone();
    thread("update", move || {
        let Ok(um) = github_manager() else {
            link.send(Msg::Release(Answer::Nothing));
            return;
        };
        let answer = match um.check_for_updates() {
            Ok(UpdateCheck::UpdateAvailable(info)) => {
                let a = &info.TargetFullRelease;
                match release::Version::parse(&a.Version) {
                    Some(version) => Answer::Newest(Release {
                        version,
                        notes: release::notes(&a.NotesMarkdown),
                        url: String::new(),
                        api: String::new(),
                        size: a.Size,
                        sum: a.SHA256.to_lowercase(),
                        page: format!("{REPO_URL}/releases/tag/v{version}"),
                    }),
                    None => Answer::Nothing,
                }
            }
            Ok(UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty) => Answer::Nothing,
            Err(_) => Answer::Silence,
        };
        link.send(Msg::Release(answer));
    });
}

/// Download the newest Velopack package. Once `Msg::Updated(Ok(()))` arrives, the caller saves
/// state, calls [`apply`], and exits so Velopack can swap in the update and relaunch.
pub fn fetch(link: &Link, _r: Release, _trial: bool) {
    let link = link.clone();
    thread("update", move || {
        let done = download(&link);
        link.send(Msg::Updated(done));
    });
}

fn download(link: &Link) -> Result<(), String> {
    let um = github_manager().map_err(|_| tr("Smooth was not installed via Setup").to_string())?;
    let info = match um.check_for_updates().map_err(|e| e.to_string())? {
        UpdateCheck::UpdateAvailable(info) => info,
        UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty => {
            return Err(tr("This is the newest version").into());
        }
    };
    let (tx, rx) = mpsc::channel::<i16>();
    let progress_link = link.clone();
    let forward = std::thread::spawn(move || {
        let mut last = -1;
        while let Ok(p) = rx.recv() {
            let p = p.clamp(0, 100);
            if p >= last + 2 || p == 100 {
                last = p;
                progress_link.send(Msg::Fetched(p as f32 / 100.0));
            }
        }
    });
    let res = um.download_updates(&info, Some(tx)).map_err(|e| e.to_string());
    let _ = forward.join();
    res
}

/// Schedule Velopack's updater to apply the downloaded package once this process exits and relaunch.
pub fn apply(trial: bool) -> Result<(), String> {
    let um = local_manager().map_err(|e| e.to_string())?;
    let Some(asset) = um.get_update_pending_restart() else {
        return Err(tr("No downloaded update is waiting to be applied").into());
    };
    let args: Vec<&str> = if trial { vec!["--try"] } else { vec![] };
    um.wait_exit_then_apply_updates(&asset, false, true, args).map_err(|e| e.to_string())
}
