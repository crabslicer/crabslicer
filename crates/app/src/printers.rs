// SPDX-License-Identifier: AGPL-3.0-only

//! The printers that prints can be sent to. Only on the desktop: a page on https can't reach most of them.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{SystemTime, UNIX_EPOCH};

use crabprint::{Connection, Info, blocking};
use eframe::egui::Context;
use serde_json::{Value, json};

/// The program that answers for a printer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Moonraker,
    OctoPrint,
}

impl Kind {
    pub const ALL: [Self; 2] = [Self::Moonraker, Self::OctoPrint];

    pub fn name(self) -> &'static str {
        match self {
            Self::Moonraker => "Klipper (Moonraker)",
            Self::OctoPrint => "OctoPrint",
        }
    }

    /// What it is called where printers are kept.
    fn id(self) -> &'static str {
        match self {
            Self::Moonraker => "moonraker",
            Self::OctoPrint => "octoprint",
        }
    }
}

/// A printer as it is kept for the next time. Its key is not here, but in the keychain under its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub address: String,
    pub has_key: bool,

    /// The profiles that prints for it are sliced with: the brand's file, and the name of the printer in it.
    pub brand: String,
    pub profile: String,
}

impl Machine {
    /// The address of the page that the printer shows to a browser.
    pub fn page(&self) -> Option<String> {
        let (scheme, rest) = self.address.split_once("://").unwrap_or(("http", &self.address));

        // Anything else is not meant to be opened.
        if !["http", "https"].contains(&scheme) || rest.contains('@') {
            return None;
        }

        // Moonraker itself has no page. Mainsail and Fluidd are at the usual port.
        let rest = rest.trim_end_matches('/');
        let rest = if self.kind == Kind::Moonraker { rest.strip_suffix(":7125").unwrap_or(rest) } else { rest };

        Some(format!("{scheme}://{rest}/"))
    }

    fn read(value: &Value) -> Option<Self> {
        let text = |name: &str| value[name].as_str().map(str::to_owned);

        Some(Self {
            id: text("id")?,
            name: text("name")?,
            kind: Kind::ALL.into_iter().find(|kind| value["kind"] == kind.id())?,
            address: text("address")?,
            has_key: value["has_key"].as_bool()?,
            brand: text("brand").unwrap_or_default(),
            profile: text("profile").unwrap_or_default(),
        })
    }
}

pub fn to_text(machines: &[Machine]) -> String {
    let values = machines.iter().map(|machine| {
        json!({
            "id": machine.id,
            "name": machine.name,
            "kind": machine.kind.id(),
            "address": machine.address,
            "has_key": machine.has_key,
            "brand": machine.brand,
            "profile": machine.profile,
        })
    });

    Value::Array(values.collect()).to_string()
}

/// Leaves out what it can't read.
pub fn from_text(text: &str) -> Vec<Machine> {
    let values: Vec<Value> = serde_json::from_str(text).unwrap_or_default();

    values.iter().filter_map(Machine::read).collect()
}

/// An id that no printer has had, so that none finds another one's key.
pub fn new_id() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();

    format!("printer-{:x}", now.as_nanos())
}

/// Where keys are kept, by the id of their printer. The system may ask the user first, so these can take long.
pub trait Keys: Send + Sync {
    fn get(&self, id: &str) -> Result<String, String>;
    fn set(&self, id: &str, key: &str) -> Result<(), String>;

    /// Does nothing when there is none.
    fn remove(&self, id: &str) -> Result<(), String>;
}

/// The system's own: Keychain on a Mac, Credential Manager on Windows, and the Secret Service on Linux.
pub struct Keychain;

impl Keychain {
    fn entry(id: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new("CrabSlicer", id).map_err(|error| in_words(&error))
    }
}

impl Keys for Keychain {
    fn get(&self, id: &str) -> Result<String, String> {
        Self::entry(id)?.get_password().map_err(|error| in_words(&error))
    }

    fn set(&self, id: &str, key: &str) -> Result<(), String> {
        Self::entry(id)?.set_password(key).map_err(|error| in_words(&error))
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        match Self::entry(id)?.delete_credential() {
            Err(keyring::Error::NoEntry) => Ok(()),
            result => result.map_err(|error| in_words(&error)),
        }
    }
}

fn in_words(error: &keyring::Error) -> String {
    match error {
        keyring::Error::NoEntry => "The printer's key is no longer in the keychain. Type it again.".into(),
        _ => format!("The system's keychain can't be used: {error}"),
    }
}

/// The key to use for a printer.
#[derive(Clone, PartialEq, Eq)]
pub enum Key {
    None,

    /// The one in the keychain for the printer with this id.
    Kept(String),
    Typed(String),
}

/// To a printer that is followed.
#[derive(Clone)]
pub struct Line {
    pub calls: blocking::Printer,

    /// The same printer. An upload can only be canceled without waiting for it.
    pub uploads: crabprint::Printer,
}

/// All it takes to talk to a printer.
#[derive(Clone, PartialEq, Eq)]
pub struct Way {
    pub kind: Kind,
    pub address: String,
    pub key: Key,
}

impl Way {
    pub fn to(machine: &Machine) -> Self {
        let key = if machine.has_key { Key::Kept(machine.id.clone()) } else { Key::None };

        Self { kind: machine.kind, address: machine.address.clone(), key }
    }

    fn connection(&self, keys: &dyn Keys) -> Result<Connection, String> {
        let connection = match self.kind {
            Kind::Moonraker => Connection::moonraker(&self.address),
            Kind::OctoPrint => Connection::octoprint(&self.address),
        };

        Ok(match &self.key {
            Key::None => connection,
            Key::Kept(id) => connection.key(keys.get(id)?),
            Key::Typed(key) => connection.key(key),
        })
    }

    /// Sends nothing yet, but fails when the address or the key can't be right.
    pub fn open(&self, keys: &dyn Keys) -> Result<blocking::Printer, String> {
        blocking::Printer::new(self.connection(keys)?).map_err(|error| sentence(&error.to_string()))
    }

    /// The same for all there is to do, which reads the key only once.
    pub fn line(&self, keys: &dyn Keys) -> Result<Line, String> {
        let connection = self.connection(keys)?;
        let in_words = |error: crabprint::Error| sentence(&error.to_string());

        Ok(Line {
            calls: blocking::Printer::new(connection.clone()).map_err(in_words)?,
            uploads: crabprint::Printer::new(connection).map_err(in_words)?,
        })
    }

    /// Asks the printer who it is.
    pub fn test(&self, keys: &dyn Keys) -> Result<Info, String> {
        self.open(keys)?.info().map_err(|error| sentence(&error.to_string()))
    }
}

/// Changes what the keychain has for the printer, once it is clear that the printer can be used.
pub fn keep(way: &Way, id: &str, had_key: bool, keys: &dyn Keys) -> Result<(), String> {
    if let Key::Kept(_) = way.key {
        // The key is not read, for which the system might ask. It was good before.
        return Way { key: Key::None, ..way.clone() }.open(keys).map(drop);
    }

    way.open(keys)?;

    match &way.key {
        Key::Typed(key) => keys.set(id, key),
        _ if had_key => keys.remove(id),
        _ => Ok(()),
    }
}

/// With a capital and a full stop.
pub fn sentence(text: &str) -> String {
    let mut letters = text.trim_end_matches('.').chars();
    let first = letters.next().map(|letter| letter.to_uppercase().to_string()).unwrap_or_default();

    format!("{first}{}.", letters.as_str())
}

/// Work on a thread of its own, so that the window does not wait for it. Nobody hears of it once this is dropped.
pub struct Job<T>(Receiver<T>);

impl<T: Send + 'static> Job<T> {
    pub fn start(context: &Context, keys: &Arc<dyn Keys>, work: impl FnOnce(&dyn Keys) -> T + Send + 'static) -> Self {
        let keys = keys.clone();

        Self::run(context, move || work(&*keys))
    }

    /// For work that needs no keys.
    pub fn run(context: &Context, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (sender, result) = channel();
        let context = context.clone();

        std::thread::spawn(move || {
            let _ = sender.send(work());
            context.request_repaint();
        });

        Self(result)
    }

    /// What came of it, once it is done. Only the first time.
    pub fn result(&self) -> Option<T> {
        self.0.try_recv().ok()
    }
}

#[cfg(test)]
pub mod tests {
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;

    use super::*;

    /// Keys that are only in memory. It can also be locked.
    #[derive(Default)]
    pub struct Pocket {
        pub keys: Mutex<HashMap<String, String>>,
        pub is_locked: bool,
    }

    impl Pocket {
        fn check(&self) -> Result<(), String> {
            if self.is_locked { Err("The system's keychain can't be used: locked".into()) } else { Ok(()) }
        }
    }

    impl Keys for Pocket {
        fn get(&self, id: &str) -> Result<String, String> {
            self.check()?;

            self.keys.lock().unwrap().get(id).cloned().ok_or_else(|| in_words(&keyring::Error::NoEntry))
        }

        fn set(&self, id: &str, key: &str) -> Result<(), String> {
            self.check()?;
            self.keys.lock().unwrap().insert(id.into(), key.into());

            Ok(())
        }

        fn remove(&self, id: &str) -> Result<(), String> {
            self.check()?;
            self.keys.lock().unwrap().remove(id);

            Ok(())
        }
    }

    /// What the stand-in prints.
    const GCODE: &str = "G28\nM83\n;LAYER_CHANGE\nG1 Z0.2\nG1 X100 Y100 F6000\n;TYPE:Outer wall\nG1 X120 E1\n\
                         ;LAYER_CHANGE\nG1 Z0.4\n;TYPE:Outer wall\nG1 X100 E1\n";

    /// What the stand-in for a printer says.
    #[derive(Debug)]
    pub struct Stand {
        pub state: &'static str,
        pub progress: f64,
        pub nozzle: f64,
        pub is_broken: bool,

        /// How often it was asked for its status.
        pub asked: usize,

        /// What it was told to do, in order.
        pub commands: Vec<String>,

        /// It takes its time to read a file.
        pub is_slow: bool,

        /// It goes away when it is to start a print, and may do it all the same.
        pub is_silent: bool,
        pub starts_anyway: bool,
    }

    impl Default for Stand {
        fn default() -> Self {
            Self {
                state: "standby",
                progress: 0.0,
                nozzle: 21.5,
                is_broken: false,
                asked: 0,
                commands: Vec::new(),
                is_slow: false,
                is_silent: false,
                starts_anyway: false,
            }
        }
    }

    impl Stand {
        fn status(&self) -> String {
            json!({ "result": { "status": {
                "webhooks": { "state": "ready", "state_message": "" },
                "print_stats": {
                    "state": self.state,
                    "filename": if self.state == "standby" { "" } else { "crab.gcode" },
                    "print_duration": 1200.0,
                    "message": if self.state == "error" { "Move out of range" } else { "" },
                },
                "virtual_sdcard": { "progress": self.progress, "file_position": (self.progress * GCODE.len() as f64) as u64 },
                "extruder": { "temperature": self.nozzle, "target": 210.0 },
                "heater_bed": { "temperature": 60.1, "target": 0.0 },
            }}})
            .to_string()
        }
    }

    impl Stand {
        /// Does what it is told. Gives whether it answers.
        fn obey(&mut self, command: &str) -> bool {
            self.commands.push(command.into());
            let is_silent = self.is_silent && command == "start";

            self.state = match command {
                "start" if is_silent && !self.starts_anyway => self.state,
                "start" | "resume" => "printing",
                "pause" => "paused",
                "cancel" => "cancelled",
                _ => self.state,
            };

            !is_silent
        }
    }

    /// Answers as an idle Moonraker does, for as long as the test runs. Gives its address.
    pub fn moonraker(key: &'static str) -> String {
        stand(key).0
    }

    /// The same, and what it says can be changed.
    pub fn stand(key: &'static str) -> (String, Arc<Mutex<Stand>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let shelf = Arc::<Mutex<Stand>>::default();
        let shared = shelf.clone();

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (mut stream, mut asked, mut piece) = (stream.unwrap(), Vec::new(), [0; 1024]);

                // With what comes after the headers, or the answer may be lost.
                while !is_whole(&asked) {
                    if shared.lock().unwrap().is_slow && asked.starts_with(b"POST /server/files/upload") {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }

                    match stream.read(&mut piece) {
                        Ok(size) if size > 0 => asked.extend_from_slice(&piece[..size]),
                        _ => break,
                    }
                }

                // Who sent it is gone.
                if !is_whole(&asked) {
                    continue;
                }

                let asked = String::from_utf8_lossy(&asked).to_lowercase();
                let may = key.is_empty() || asked.contains(&format!("x-api-key: {key}\r\n"));
                let mut stand = shared.lock().unwrap();

                let command = asked.strip_prefix("post /printer/print/").and_then(|rest| rest.split(' ').next());

                if let Some(command) = command.filter(|_| may)
                    && !stand.obey(command)
                {
                    continue;
                }

                let (status, body) = match may {
                    false => ("401 Unauthorized", r#"{"error": {"code": 401, "message": "Unauthorized"}}"#.into()),
                    true if stand.is_broken => ("200 OK", "<html>A router</html>".into()),
                    true if asked.starts_with("get /server/info") => {
                        ("200 OK", r#"{"result": {"klippy_state": "ready", "moonraker_version": "v0.9.3"}}"#.into())
                    }
                    true if asked.starts_with("get /server/files/gcodes/crab.gcode") => ("200 OK", GCODE.into()),
                    true if asked.starts_with("post /printer/objects/query") => {
                        stand.asked += 1;

                        ("200 OK", stand.status())
                    }
                    true if asked.starts_with("post /server/files/upload") => {
                        stand.obey("upload");

                        ("201 Created", r#"{"result": {"item": {"path": "crab.gcode", "root": "gcodes"}}}"#.into())
                    }
                    true => ("200 OK", r#"{"result": {"state": "ready", "hostname": "voron"}}"#.into()),
                };

                drop(stand);

                let length = body.len();

                let _ =
                    write!(stream, "HTTP/1.1 {status}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}");
            }
        });

        (address, shelf)
    }

    fn is_whole(asked: &[u8]) -> bool {
        let Some(end) = asked.windows(4).position(|four| four == b"\r\n\r\n") else { return false };
        let headers = String::from_utf8_lossy(&asked[..end]).to_lowercase();
        let length = headers.lines().find_map(|line| line.strip_prefix("content-length: ")?.parse().ok());

        asked.len() - end - 4 >= length.unwrap_or(0)
    }

    pub fn machine() -> Machine {
        Machine {
            id: "printer-1".into(),
            name: "Workshop \"Voron\" é".into(),
            kind: Kind::OctoPrint,
            address: "octopi.local".into(),
            has_key: true,
            brand: "Voron".into(),
            profile: "Voron 2.4 0.4 nozzle".into(),
        }
    }

    #[test]
    fn printers_are_kept_as_text() {
        let machines = [machine(), Machine { id: "printer-2".into(), kind: Kind::Moonraker, ..machine() }];

        assert_eq!(from_text(&to_text(&machines)), machines);

        for nothing in ["", "{}", "hello", r#"[{"id": "x"}, 5]"#] {
            assert!(from_text(nothing).is_empty(), "{nothing}");
        }

        // Of a kind that only a later version knows.
        let text = to_text(&machines).replace("octoprint", "telepathy");

        assert_eq!(from_text(&text), machines[1..]);
    }

    #[test]
    fn tests_with_the_right_key() {
        let keys = Pocket::default();
        let way = |key| Way { kind: Kind::Moonraker, address: moonraker("s3cret"), key };

        let info = way(Key::Typed("s3cret".into())).test(&keys).unwrap();

        assert_eq!((info.name.as_deref(), info.ready), (Some("voron"), true));
        assert!(way(Key::None).test(&keys).unwrap_err().contains("wants a key"));
        assert!(way(Key::Typed("other".into())).test(&keys).unwrap_err().contains("wants a key"));
        assert!(way(Key::Kept("printer-1".into())).test(&keys).unwrap_err().contains("no longer in the keychain"));

        keys.set("printer-1", "s3cret").unwrap();

        assert!(way(Key::Kept("printer-1".into())).test(&keys).is_ok());
    }

    #[test]
    fn keeps_a_key_only_for_a_printer_that_can_be_used() {
        let keys = Pocket::default();
        let way = |address: &str, key| Way { kind: Kind::Moonraker, address: address.into(), key };
        let typed = || Key::Typed("s3cret".into());

        assert!(keep(&way("", typed()), "a", false, &keys).is_err());
        assert!(keep(&way("not an address", typed()), "a", false, &keys).is_err());
        assert!(keys.keys.lock().unwrap().is_empty());

        keep(&way("voron.local", typed()), "a", false, &keys).unwrap();
        keep(&way("other.local", Key::Kept("a".into())), "a", true, &keys).unwrap();

        assert_eq!(keys.get("a").unwrap(), "s3cret");

        keep(&way("voron.local", Key::None), "a", true, &keys).unwrap();

        assert!(keys.keys.lock().unwrap().is_empty());
    }

    #[test]
    fn knows_the_page_of_a_printer() {
        let page = |kind, address: &str| Machine { kind, address: address.into(), ..machine() }.page();

        for (kind, address, expected) in [
            (Kind::Moonraker, "voron.local", Some("http://voron.local/")),
            (Kind::Moonraker, "192.168.1.20:7125", Some("http://192.168.1.20/")),
            (Kind::Moonraker, "https://voron.local/", Some("https://voron.local/")),
            (Kind::OctoPrint, "octopi.local:5000", Some("http://octopi.local:5000/")),
            (Kind::OctoPrint, "file:///etc/passwd", None),
            (Kind::OctoPrint, "me:secret@octopi.local", None),
        ] {
            assert_eq!(page(kind, address).as_deref(), expected, "{address}");
        }
    }

    #[test]
    fn says_it_as_a_sentence() {
        assert_eq!(sentence("the address is empty"), "The address is empty.");
        assert_eq!(sentence("Done."), "Done.");
    }

    /// Writes to the real keychain, and cleans up: `cargo test -p crabslicer-app keychain -- --ignored`.
    #[test]
    #[ignore = "uses the system's keychain"]
    fn the_real_keychain() {
        let id = new_id();

        assert!(Keychain.get(&id).unwrap_err().contains("no longer in the keychain"));

        Keychain.set(&id, "s3cret é").unwrap();
        let kept = Keychain.get(&id);
        Keychain.remove(&id).unwrap();

        assert_eq!(kept.unwrap(), "s3cret é");
        assert!(Keychain.get(&id).is_err());

        Keychain.remove(&id).unwrap();
    }
}
