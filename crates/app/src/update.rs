// SPDX-License-Identifier: AGPL-3.0-only

//! Tells when a newer version can be downloaded. Only in the packages, as others are built or fetched anew anyway.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{self, Align2, Context, OpenUrl, RichText, Ui, vec2};
use serde_json::Value as Json;
use tokio::runtime::Builder;

use crate::printers::{Job, sentence};
use crate::theme::{self, Look};

/// What GitHub answers moves along with the repository, if that gets another name or owner.
const LATEST: &str = "https://api.github.com/repos/crabslicer/crabslicer/releases/latest";

/// Where the downloads have to be.
const GITHUB: &str = "https://github.com/";

/// Another address to ask, for trying this out. With it, a build that is no package asks too.
const ELSEWHERE: &str = "CRABSLICER_UPDATES";

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const AFTER_FAILURE: Duration = Duration::from_secs(60 * 60);
const LONGEST_WAIT: Duration = Duration::from_secs(15);

/// "Remind me later" is in so many days.
const LATER: Duration = Duration::from_secs(3 * DAY.as_secs());

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version([u32; 3]);

impl Version {
    /// Of a tag such as `v0.2.0`. Nothing else is a release.
    fn of(tag: &str) -> Option<Self> {
        let mut numbers = tag.strip_prefix('v').unwrap_or(tag).split('.').map(|number| number.parse().ok());
        let version = [numbers.next()??, numbers.next()??, numbers.next()??];

        numbers.next().is_none().then_some(Self(version))
    }

    fn own() -> Self {
        Self::of(env!("CARGO_PKG_VERSION")).unwrap_or(Self([0; 3]))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [major, minor, patch] = self.0;

        write!(f, "{major}.{minor}.{patch}")
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Release {
    version: Version,

    /// Tells what is new.
    page: String,

    /// The package like this one, or the page where there is none.
    download: String,
}

impl Release {
    fn read(answer: &[u8], package: &str) -> Result<Self, String> {
        let answer: Json = serde_json::from_slice(answer).map_err(|_| "GitHub's answer could not be read")?;
        let on_github =
            |address: &Json| address.as_str().filter(|address| address.starts_with(GITHUB)).map(str::to_owned);
        let version = answer["tag_name"].as_str().and_then(Version::of).ok_or("the latest release has no version")?;
        let page = on_github(&answer["html_url"]).ok_or("the latest release has no page")?;
        let files = answer["assets"].as_array().map(Vec::as_slice).unwrap_or_default();
        let file = files.iter().find(|file| file["name"] == package);
        let download = file.and_then(|file| on_github(&file["browser_download_url"])).unwrap_or_else(|| page.clone());

        Ok(Self { version, page, download })
    }
}

/// The name of the package that the program came in. They are in the scripts in packaging/.
fn package() -> &'static str {
    if cfg!(target_os = "macos") {
        return "crabslicer-macos-universal.dmg";
    }

    if cfg!(not(windows)) {
        return "crabslicer-linux-x86_64.AppImage";
    }

    let program = std::env::current_exe().unwrap_or_default();
    let is_installed = std::env::var_os("ProgramFiles").is_some_and(|folder| program.starts_with(folder));

    if is_installed { "crabslicer-windows-x64.msi" } else { "crabslicer-windows-x64-portable.zip" }
}

/// Nothing, if there is no release yet.
fn ask(address: &str) -> Result<Option<Release>, String> {
    let runtime = Builder::new_current_thread().enable_all().build().map_err(|error| error.to_string())?;

    let answer = runtime.block_on(async {
        // Neither the version nor anything else about this computer.
        let client = reqwest::Client::builder().user_agent("CrabSlicer-update-check").timeout(LONGEST_WAIT).build()?;
        let answer = client.get(address).header("Accept", "application/vnd.github+json").send().await?;

        if answer.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }

        answer.error_for_status()?.bytes().await.map(Some)
    });

    match answer {
        Ok(Some(answer)) => Release::read(&answer, package()).map(Some),
        Ok(None) => Ok(None),
        Err(error) if error.is_status() => Err("GitHub does not answer such questions right now".into()),
        Err(_) => Err("GitHub could not be reached".into()),
    }
}

/// What is kept for the next time.
#[derive(Clone, Debug, PartialEq)]
struct Kept {
    is_on: bool,
    skipped: Option<Version>,

    /// No notice before this, in seconds since 1970.
    quiet_until: u64,
}

impl Kept {
    fn read(text: &str) -> Self {
        let mut lines = text.lines();

        Self {
            is_on: lines.next() != Some("off"),
            skipped: lines.next().and_then(Version::of),
            quiet_until: lines.next().and_then(|time| time.parse().ok()).unwrap_or(0),
        }
    }

    fn write(&self) -> String {
        let is_on = if self.is_on { "on" } else { "off" };
        let skipped = self.skipped.map(|version| version.to_string()).unwrap_or_default();

        format!("{is_on}\n{skipped}\n{}", self.quiet_until)
    }

    fn wants_notice(&self, version: Version, now: u64) -> bool {
        self.skipped != Some(version) && now >= self.quiet_until
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

pub struct Updates {
    kept: Kept,

    /// Where to ask, if this is a program that asks.
    address: Option<String>,
    asking: Option<Job<Result<Option<Release>, String>>>,

    /// When to ask again.
    next: Instant,
    answer: Option<Result<Option<Release>, String>>,
    shows_window: bool,
}

impl Updates {
    pub fn new(kept: &str) -> Self {
        // Only packages are built with the profiles in them.
        let is_package = option_env!("CRABSLICER_BUILD_PROFILES").is_some() && !cfg!(test);

        Self {
            kept: Kept::read(kept),
            address: std::env::var(ELSEWHERE).ok().or_else(|| is_package.then(|| LATEST.into())),
            asking: None,
            next: Instant::now(),
            answer: None,
            shows_window: false,
        }
    }

    pub fn kept(&self) -> String {
        self.kept.write()
    }

    /// Asks when it is time, and hears the answer.
    pub fn follow(&mut self, context: &Context) {
        if let Some(answer) = self.asking.as_ref().and_then(Job::result) {
            self.asking = None;
            self.next = Instant::now() + if answer.is_ok() { DAY } else { AFTER_FAILURE };
            self.answer = Some(answer);
        }

        if self.address.is_none() || !self.kept.is_on || self.asking.is_some() {
            return;
        }

        let wait = self.next.saturating_duration_since(Instant::now());

        if wait.is_zero() {
            self.ask(context);
        } else {
            context.request_repaint_after(wait);
        }
    }

    fn ask(&mut self, context: &Context) {
        if let Some(address) = self.address.clone() {
            self.asking = Some(Job::run(context, move || ask(&address)));
        }
    }

    fn newer(&self) -> Option<&Release> {
        let release = self.answer.as_ref()?.as_ref().ok()?.as_ref()?;

        (release.version > Version::own()).then_some(release)
    }

    /// The notice, in the bar at the top.
    pub fn show_notice(&mut self, ui: &mut Ui, look: &Look) {
        let Some(version) = self.newer().map(|release| release.version) else { return };

        if self.kept.wants_notice(version, now()) {
            let text = RichText::new(format!("Update to {version}")).color(look.on_accent);

            if ui.add(egui::Button::new(text).fill(look.accent)).clicked() {
                self.shows_window ^= true;
            }
        }
    }

    pub fn show_window(&mut self, context: &Context, look: &Look) {
        let Some(release) = self.newer().cloned() else { return };
        let mut is_open = self.shows_window;
        let mut is_done = false;

        egui::Window::new("A new version")
            .open(&mut is_open)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(context, |ui| {
                ui.label(format!("CrabSlicer {} is out. You have {}.", release.version, Version::own()));
                ui.hyperlink_to("See what is new", &release.page);
                ui.add_space(6.0);
                ui.label(
                    "The download opens in your browser. Close CrabSlicer before you put the new one in its place.",
                );
                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    if theme::main_button(ui, look, "Download").clicked() {
                        context.open_url(OpenUrl::new_tab(&release.download));
                        is_done = true;
                    }

                    if ui.button("Remind me later").on_hover_text("In three days").clicked() {
                        self.kept.quiet_until = now() + LATER.as_secs();
                        is_done = true;
                    }

                    if ui.button("Skip this version").clicked() {
                        self.kept.skipped = Some(release.version);
                        is_done = true;
                    }
                });
            });

        self.shows_window = is_open && !is_done;
    }

    /// The version, and whether to look for newer ones.
    pub fn show_settings(&mut self, ui: &mut Ui) {
        ui.label(format!("Version {}", Version::own()));

        if self.address.is_none() {
            return;
        }

        ui.checkbox(&mut self.kept.is_on, "Look for a new version every day")
            .on_hover_text("Asks GitHub for the latest release, and tells nothing about you or your models");

        ui.horizontal(|ui| {
            if ui.add_enabled(self.asking.is_none(), egui::Button::new("Look now")).clicked() {
                self.ask(ui.ctx());
            }

            let newer = self.newer().map(|release| release.version);

            match (&self.asking, &self.answer, newer) {
                (Some(_), ..) => drop(ui.label("Looking…")),
                (None, None, _) => {}
                (None, Some(Err(why)), _) => drop(ui.label(sentence(why))),
                (None, Some(Ok(_)), None) => drop(ui.label("This is the latest version.")),
                (None, Some(Ok(_)), Some(version)) => {
                    // Also of a version that was skipped.
                    if ui.link(format!("{version} is out")).clicked() {
                        self.shows_window = true;
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"{
        "tag_name": "v1.10.0",
        "html_url": "https://github.com/crabslicer/crabslicer/releases/tag/v1.10.0",
        "assets": [
            { "name": "a.zip", "browser_download_url": "https://github.com/crabslicer/a.zip" },
            { "name": "b.zip", "browser_download_url": "https://example.com/b.zip" }
        ]
    }"#;

    #[test]
    fn versions_are_compared_by_number() {
        assert!(Version::of("v0.10.0") > Version::of("0.9.1"));
        assert_eq!(Version::of("v0.2.0").unwrap().to_string(), "0.2.0");

        for other in ["v0.2", "v0.2.0-beta", "v0.2.0.1", "nightly", ""] {
            assert_eq!(Version::of(other), None, "{other}");
        }
    }

    #[test]
    fn finds_the_package() {
        let release = Release::read(ANSWER.as_bytes(), "a.zip").unwrap();

        assert_eq!(release.version, Version([1, 10, 0]));
        assert_eq!(release.download, "https://github.com/crabslicer/a.zip");
    }

    #[test]
    fn opens_the_page_without_a_package_on_github() {
        for package in ["b.zip", "c.zip"] {
            let release = Release::read(ANSWER.as_bytes(), package).unwrap();

            assert_eq!(release.download, release.page);
        }
    }

    #[test]
    fn other_answers_are_errors() {
        for answer in ["", "{}", r#"{"tag_name": "v1.0.0", "html_url": "https://example.com/"}"#] {
            assert!(Release::read(answer.as_bytes(), "a.zip").is_err(), "{answer}");
        }
    }

    #[test]
    fn remembers_what_was_chosen() {
        let first = Kept::read("");
        let kept = Kept { is_on: false, skipped: Some(Version([0, 2, 0])), quiet_until: 50 };

        assert!(first.is_on && first.wants_notice(Version([0, 2, 0]), 0));
        assert_eq!(Kept::read(&kept.write()), kept);
        assert_eq!(Kept::read(&first.write()), first);
    }

    #[test]
    fn gives_no_notice_of_what_was_skipped_or_is_for_later() {
        let kept = Kept { is_on: true, skipped: Some(Version([0, 2, 0])), quiet_until: 50 };

        assert!(!kept.wants_notice(Version([0, 2, 0]), 60));
        assert!(!kept.wants_notice(Version([0, 3, 0]), 40));
        assert!(kept.wants_notice(Version([0, 3, 0]), 50));
    }
}
