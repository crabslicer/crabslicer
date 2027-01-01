// SPDX-License-Identifier: AGPL-3.0-only

//! Follows what the printers are doing, each on a thread of its own.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crabprint::{State, Status, blocking};
use eframe::egui::Context;

use crate::printers::{Keys, Line, Way, sentence};

/// Between two looks at a printer.
pub const EVERY: Duration = Duration::from_secs(2);

/// How many times longer it waits for a printer that does not answer.
const PATIENCE: u32 = 5;

/// How far back the temperatures are kept.
pub const REMEMBERED: Duration = Duration::from_secs(600);

/// What a printer said, or why it said nothing.
pub type News = Result<Status, String>;

#[derive(Clone, Copy, Default, PartialEq)]
enum Wish {
    #[default]
    None,

    /// To look now, and not only when it is time.
    Look,
    End,
}

/// Reaches the thread also while it waits.
#[derive(Default)]
struct Bell {
    wish: Mutex<Wish>,
    rung: Condvar,
}

impl Bell {
    fn ring(&self, wish: Wish) {
        *self.wish.lock().unwrap() = wish;
        self.rung.notify_all();
    }

    /// Waits, and then gives whether to end.
    fn wait(&self, time: Duration) -> bool {
        let wish = self.wish.lock().unwrap();
        let mut wish = self.rung.wait_timeout_while(wish, time, |wish| *wish == Wish::None).unwrap().0;

        if *wish == Wish::Look {
            *wish = Wish::None;
        }

        *wish == Wish::End
    }
}

/// The temperatures at a moment, in degrees Celsius.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub at: Instant,
    pub nozzle: Option<f64>,
    pub bed: Option<f64>,
}

/// The one that is under way, or else the last.
#[derive(Clone, Debug, PartialEq)]
pub struct Print {
    /// Of all that were seen here, so that the same file is another print the next time.
    pub number: u64,
    pub file: String,

    /// How many bytes of the file the printer has read. None when it does not tell.
    pub position: Option<u64>,

    /// From 0 to 1, for when there is no position.
    pub progress: f64,
}

/// A printer that is followed until this is dropped.
pub struct Followed {
    arrived: Receiver<(Instant, News)>,
    bell: Arc<Bell>,
    line: Arc<OnceLock<Line>>,

    /// Whether a print was under way the last time that the printer answered.
    was_busy: bool,

    pub print: Option<Print>,

    /// The latest, once there is any.
    pub news: Option<News>,

    /// From old to new.
    pub samples: VecDeque<Sample>,
}

impl Followed {
    pub fn start(context: &Context, keys: &Arc<dyn Keys>, way: Way, every: Duration) -> Self {
        let (sender, arrived) = channel();
        let bell = Arc::<Bell>::default();
        let opened = Arc::<OnceLock<_>>::default();
        let (context, keys, heard, shared) = (context.clone(), keys.clone(), bell.clone(), opened.clone());

        std::thread::spawn(move || {
            let printer = match way.line(&*keys) {
                Ok(line) => &shared.get_or_init(|| line).calls,
                Err(error) => {
                    // Trying again could make the system ask for the keychain again and again.
                    let _ = sender.send((Instant::now(), Err(error)));
                    context.request_repaint();

                    return;
                }
            };

            loop {
                let news = printer.status().map_err(|error| sentence(&error.to_string()));
                let pause = if news.is_ok() { every } else { every * PATIENCE };

                if sender.send((Instant::now(), news)).is_err() {
                    return;
                }

                context.request_repaint();

                if heard.wait(pause) {
                    return;
                }
            }
        });

        Self { arrived, bell, line: opened, was_busy: false, print: None, news: None, samples: VecDeque::new() }
    }

    /// Takes what has come since the last time.
    pub fn receive(&mut self) {
        while let Ok((at, news)) = self.arrived.try_recv() {
            if let Ok(status) = &news {
                let now = |temperature: Option<crabprint::Temperature>| temperature.map(|temperature| temperature.now);
                self.print = self.print_now(status);
                self.was_busy = status.state.is_busy();
                self.samples.push_back(Sample { at, nozzle: now(status.nozzle), bed: now(status.bed) });
            }

            while self.samples.front().is_some_and(|sample| at.duration_since(sample.at) > REMEMBERED) {
                self.samples.pop_front();
            }

            self.news = Some(news);
        }
    }

    /// Where the print is, which stays as it was when it is over.
    fn print_now(&self, status: &Status) -> Option<Print> {
        static NEXT: AtomicU64 = AtomicU64::new(0);

        let is_done = status.state == State::Finished;

        let Some(file) = status.file.clone().filter(|_| is_done || status.state.is_busy()) else {
            return self.print.clone();
        };

        let position = if is_done { Some(u64::MAX) } else { status.position };

        let is_same = |print: &&Print| {
            let goes_on = self.was_busy && print.position <= position;

            print.file == file && (goes_on || (is_done && !self.was_busy))
        };

        let number = self.print.as_ref().filter(is_same).map(|print| print.number);

        Some(Print {
            number: number.unwrap_or_else(|| NEXT.fetch_add(1, Ordering::Relaxed)),
            file,
            position,
            progress: status.progress.unwrap_or(0.0),
        })
    }

    /// To ask it for more, on another thread. None until it is asked for the first time.
    pub fn printer(&self) -> Option<blocking::Printer> {
        self.line.get().map(|line| line.calls.clone())
    }

    /// The same, also for uploads.
    pub fn line(&self) -> Option<Line> {
        self.line.get().cloned()
    }

    /// Looks at the printer now, for something has been done to it.
    pub fn look(&self) {
        self.bell.ring(Wish::Look);
    }

    pub fn status(&self) -> Option<&Status> {
        self.news.as_ref()?.as_ref().ok()
    }

    /// How much of the print is done, in percent. None when nothing is printing.
    pub fn percent(&self) -> Option<u32> {
        self.status().filter(|status| status.state.is_busy()).and_then(percent)
    }

    /// Whether somebody should go and look.
    pub fn needs_help(&self) -> bool {
        self.status().is_some_and(|status| matches!(status.state, State::Failed | State::NeedsAttention))
    }
}

impl Drop for Followed {
    fn drop(&mut self) {
        self.bell.ring(Wish::End);
    }
}

/// Rounded down, so that only a print that is done has 100.
pub fn percent(status: &Status) -> Option<u32> {
    status.progress.map(|progress| (progress.clamp(0.0, 1.0) * 100.0) as u32)
}

pub fn words(state: State) -> &'static str {
    match state {
        State::Idle => "Ready",
        State::Starting => "Starting",
        State::Printing => "Printing",
        State::Paused => "Paused",
        State::Finished => "Finished",
        State::Canceled => "Canceled",
        State::Failed => "Failed",
        State::Occupied => "Busy",
        State::NeedsAttention => "Needs attention",
        _ => "In a state that CrabSlicer does not know",
    }
}

/// In hours and minutes, as it is never exact.
pub fn about(time: Duration) -> String {
    let minutes = (time.as_secs() + 30) / 60;

    match (minutes / 60, minutes % 60) {
        (0, 0) => "less than a minute".into(),
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::printers::tests::{Pocket, Stand, moonraker, stand};
    use crate::printers::{Key, Kind};

    const QUICK: Duration = Duration::from_millis(20);

    fn follow(address: String, key: Key) -> Followed {
        let keys: Arc<dyn Keys> = Arc::new(Pocket::default());

        Followed::start(&Context::default(), &keys, Way { kind: Kind::Moonraker, address, key }, QUICK)
    }

    fn wait_until(followed: &mut Followed, reached: impl Fn(&Followed) -> bool) {
        let start = Instant::now();

        while !reached(followed) {
            assert!(start.elapsed() < Duration::from_secs(10), "still {:?}", followed.news);
            std::thread::sleep(Duration::from_millis(5));
            followed.receive();
        }
    }

    #[test]
    fn follows_a_print() {
        let (address, shelf) = stand("");
        let mut followed = follow(address, Key::None);
        wait_until(&mut followed, |followed| followed.status().is_some());

        assert_eq!((followed.status().unwrap().state, followed.percent()), (State::Idle, None));

        *shelf.lock().unwrap() = Stand { state: "printing", progress: 0.428, nozzle: 209.6, ..Stand::default() };
        wait_until(&mut followed, |followed| followed.percent().is_some());

        assert_eq!(followed.percent(), Some(42));
        assert!(!followed.needs_help());

        *shelf.lock().unwrap() = Stand { state: "error", ..Stand::default() };
        wait_until(&mut followed, Followed::needs_help);

        assert_eq!(followed.percent(), None);
        assert!(followed.samples.len() > 2);
        assert!(followed.samples.iter().any(|sample| sample.nozzle == Some(209.6)));
    }

    #[test]
    fn tells_one_print_from_the_next() {
        let (address, shelf) = stand("");
        let say = |state, progress| *shelf.lock().unwrap() = Stand { state, progress, ..Stand::default() };
        let mut followed = follow(address, Key::None);
        let number = |followed: &Followed| followed.print.as_ref().map(|print| print.number);
        wait_until(&mut followed, |followed| followed.status().is_some());

        assert_eq!(followed.print, None);

        say("printing", 0.5);
        wait_until(&mut followed, |followed| followed.print.is_some());
        let first = number(&followed);
        let place = followed.print.as_ref().unwrap().position;

        assert!(place.unwrap() > 0);

        say("paused", 0.5);
        wait_until(&mut followed, |followed| followed.status().unwrap().state == State::Paused);
        say("cancelled", 0.0);
        wait_until(&mut followed, |followed| followed.status().unwrap().state == State::Canceled);

        assert_eq!((number(&followed), followed.print.as_ref().unwrap().position), (first, place));

        say("printing", 0.9);
        wait_until(&mut followed, |followed| followed.percent().is_some());
        let second = number(&followed);

        assert_ne!(second, first);

        say("complete", 1.0);
        wait_until(&mut followed, |followed| followed.status().unwrap().state == State::Finished);

        assert_eq!((number(&followed), followed.print.as_ref().unwrap().position), (second, Some(u64::MAX)));
    }

    #[test]
    fn goes_on_after_an_error() {
        let (address, shelf) = stand("");
        shelf.lock().unwrap().is_broken = true;
        let mut followed = follow(address, Key::None);
        wait_until(&mut followed, |followed| matches!(followed.news, Some(Err(_))));

        assert!(followed.samples.is_empty());

        shelf.lock().unwrap().is_broken = false;
        wait_until(&mut followed, |followed| followed.status().is_some());
    }

    #[test]
    fn looks_at_once_when_asked() {
        let (address, shelf) = stand("");
        let keys: Arc<dyn Keys> = Arc::new(Pocket::default());
        let way = Way { kind: Kind::Moonraker, address, key: Key::None };
        let mut followed = Followed::start(&Context::default(), &keys, way, Duration::from_secs(600));
        wait_until(&mut followed, |followed| followed.status().is_some());
        shelf.lock().unwrap().state = "printing";
        followed.look();

        wait_until(&mut followed, |followed| followed.status().unwrap().state == State::Printing);
    }

    #[test]
    fn stops_when_nobody_listens() {
        let (address, shelf) = stand("");
        let mut followed = follow(address, Key::None);
        wait_until(&mut followed, |followed| followed.status().is_some());
        drop(followed);
        std::thread::sleep(QUICK * 5);
        let asked = shelf.lock().unwrap().asked;
        std::thread::sleep(QUICK * 10);

        assert_eq!(shelf.lock().unwrap().asked, asked);
    }

    #[test]
    fn does_not_ask_the_keychain_twice() {
        let mut followed = follow(moonraker("s3cret"), Key::Kept("nobody".into()));
        wait_until(&mut followed, |followed| followed.news.is_some());

        assert!(matches!(&followed.news, Some(Err(error)) if error.contains("no longer in the keychain")));

        std::thread::sleep(QUICK * 10);

        assert!(followed.arrived.try_recv().is_err());
    }

    #[test]
    fn says_about_how_long() {
        let texts = [10, 29, 60, 2_580, 3_600, 3_900, 90_060].map(|seconds| about(Duration::from_secs(seconds)));

        assert_eq!(
            texts,
            ["less than a minute", "less than a minute", "1 min", "43 min", "1 h", "1 h 5 min", "25 h 1 min"]
        );
    }
}
