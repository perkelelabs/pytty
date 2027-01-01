//! The USB devices that `ubik` (<https://github.com/perkelelabs/ubik>) brings from one machine to
//! another: where each one is, and how it gets to another place. Each machine is asked with its own
//! `ubik`, so pytty has no connection to its services.

use std::collections::BTreeMap;
use std::sync::Arc;

use pytty_pty::tyttyy::TyttyyConnection;
use serde::Serialize;

/// Who has a device that pytty brought: each project can take it over.
const ANYONE: &str = "anyone";
const NOT_FOUND: i32 = 127;

/// A device, as all machines together know it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct UsbDevice {
    pub name: String,
    /// What the device says that it is. It can be empty.
    pub what: String,
    /// The machine where it is plugged in, when that one answers itself.
    pub home: Option<String>,
    /// The machine that uses it from afar. `None`: it is at home.
    pub at: Option<String>,
    /// The project that uses it there.
    pub who: Option<String>,
    /// Its path in `/dev` there.
    pub path: Option<String>,
    /// It is plugged in, and its computer answers: it can go to another machine.
    pub ready: bool,
    pub plugged: bool,
}

/// What the machines said.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct UsbDevices {
    pub devices: Vec<UsbDevice>,
    /// The machines that can use a device from afar.
    pub machines: Vec<String>,
    /// What did not work, for people.
    pub problem: Option<String>,
}

/// The connections to the machines that answer, by name.
pub type Machines = Vec<(String, Arc<TyttyyConnection>)>;

/// Merges what `ubik ls --plain` says on each machine.
fn merge(answers: &[(String, String)]) -> UsbDevices {
    let mut devices: BTreeMap<&str, UsbDevice> = BTreeMap::new();
    let mut machines = Vec::new();
    for (machine, text) in answers {
        // Only the computer with the devices says where it connects to.
        let notes = || text.lines().filter_map(|line| line.strip_prefix("# "));
        let is_home = notes()
            .any(|note| note.starts_with("connected:") || note.starts_with("not connected:"));
        if !is_home {
            machines.push(machine.clone());
        }
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let mut cells = line.split('\t');
            let (Some(name), Some(state)) = (cells.next(), cells.next()) else {
                continue;
            };
            // A device that may not leave.
            if name == "-" {
                continue;
            }
            let (what, who) = (cells.next().unwrap_or_default(), cells.next());
            let device = devices.entry(name).or_default();
            name.clone_into(&mut device.name);
            if device.what.is_empty() {
                what.clone_into(&mut device.what);
            }
            if is_home {
                device.home = Some(machine.clone());
                device.plugged |= state != "not plugged in";
            } else if let Some(path) = state.strip_prefix("in use") {
                device.at = Some(machine.clone());
                device.who = who.filter(|who| *who != ANYONE).map(str::to_owned);
                let path = path.trim_start_matches([',', ' ']);
                device.path = (!path.is_empty()).then(|| path.to_owned());
                (device.plugged, device.ready) = (true, true);
            } else if state == "free" {
                (device.plugged, device.ready) = (true, true);
            }
        }
    }
    UsbDevices {
        devices: devices.into_values().collect(),
        machines,
        problem: None,
    }
}

fn ubik(connection: &Arc<TyttyyConnection>, words: &[&str]) -> Result<Option<String>, String> {
    let command: Vec<&str> = ["ubik"].iter().chain(words).copied().collect();
    match connection.run(&command) {
        Ok((0, output)) => Ok(Some(output)),
        Ok((NOT_FOUND, _)) => Ok(None),
        Ok((2, _)) => Err("its ubik is too old".to_owned()),
        Ok((_, output)) => Err(output.trim().trim_start_matches("ubik: ").to_owned()),
        Err(err) => Err(err.to_string()),
    }
}

/// Asks all `machines` at the same time. It waits for them: not on the UI thread.
pub fn look(machines: &Machines) -> UsbDevices {
    let answers: Vec<_> = std::thread::scope(|scope| {
        let asked: Vec<_> = machines
            .iter()
            .map(|(name, connection)| (name, scope.spawn(|| ubik(connection, &["ls", "--plain"]))))
            .collect();
        let answer = |thread: std::thread::ScopedJoinHandle<'_, _>| {
            thread
                .join()
                .unwrap_or_else(|_| Err("no answer".to_owned()))
        };
        (asked.into_iter())
            .map(|(name, thread)| (name.clone(), answer(thread)))
            .collect()
    });
    let mut known = Vec::new();
    let mut problems = Vec::new();
    for (name, answer) in answers {
        match answer {
            Ok(Some(text)) => known.push((name, text)),
            Ok(None) => {}
            Err(why) => problems.push(format!("{name}: {why}")),
        }
    }
    let mut all = merge(&known);
    all.problem = (!problems.is_empty()).then(|| problems.join("\n"));
    all
}

/// Brings the device `name` to the machine `to`, or home without one, and looks again. It waits:
/// not on the UI thread.
pub fn bring(machines: &Machines, name: &str, to: Option<&str>) -> UsbDevices {
    let before = look(machines);
    let on = |machine: &str, words: &[&str]| {
        let connection = machines.iter().find(|(name, _)| name == machine);
        let (_, connection) = connection.ok_or_else(|| "it does not answer".to_owned())?;
        ubik(connection, words)?.ok_or_else(|| "it has no ubik".to_owned())
    };
    let device = before.devices.iter().find(|device| device.name == name);
    let at = device.and_then(|device| device.at.as_deref());
    let home = device.and_then(|device| device.home.as_deref());
    let moved = || -> Result<(), String> {
        if at == to && (at.is_some() || device.is_some_and(|device| device.ready)) {
            return Ok(());
        }
        if let Some(from) = at.or(home.filter(|_| to.is_none())) {
            on(from, &["release", name]).map_err(|why| format!("{from}: {why}"))?;
        }
        if let Some(to) = to {
            let words = ["take", name, "--for", ANYONE];
            on(to, &words).map_err(|why| format!("{to}: {why}"))?;
        }
        Ok(())
    }();
    let mut after = look(machines);
    if let Err(why) = moved {
        after.problem = Some(why);
    }
    after
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(machine: &str, text: &str) -> (String, String) {
        (machine.to_owned(), text.to_owned())
    }

    #[test]
    fn two_machines_tell_about_one_device() {
        let all = merge(&[
            said(
                "main",
                "board\tin use, /dev/serial/by-id/usb-1\tESP32\t/home/me/lamp\nreader\tfree\tGoodix\n# connected\n",
            ),
            said(
                "x",
                "board\tlent\tESP32\nreader\there\tGoodix\n-\tnever lent\tHub (1d6b:0002)\n# connected: ssh main\n",
            ),
        ]);
        assert_eq!(all.machines, ["main"]);
        let [board, reader] = &all.devices[..] else {
            panic!("{all:?}");
        };
        assert_eq!(board.at.as_deref(), Some("main"));
        assert_eq!(board.home.as_deref(), Some("x"));
        assert_eq!(board.who.as_deref(), Some("/home/me/lamp"));
        assert_eq!(board.path.as_deref(), Some("/dev/serial/by-id/usb-1"));
        assert!(reader.at.is_none() && reader.ready && reader.what == "Goodix");
    }

    #[test]
    fn a_computer_that_sleeps_keeps_its_devices() {
        let note = "# the computer with the devices is not connected\n";
        let all = merge(&[said("main", &format!("board\taway\t\n{note}"))]);
        assert_eq!(all.machines, ["main"]);
        assert!(!all.devices[0].ready && all.devices[0].home.is_none());
    }

    #[test]
    fn a_device_of_pytty_has_no_project() {
        let all = merge(&[said("main", "board\tin use, \t\tanyone\n# connected\n")]);
        assert_eq!((&all.devices[0].who, &all.devices[0].path), (&None, &None));
    }
}
