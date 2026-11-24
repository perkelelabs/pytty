//! Global hotkey for the quick terminal. First choice: the xdg-desktop-portal GlobalShortcuts
//! portal (GNOME 48+, KDE Plasma 5.27+, Hyprland; not wlroots/Sway). The desktop asks the user
//! to approve the binding and owns the final key; we only suggest one. Without the portal, on
//! GNOME (46 and older) kukka keeps a custom shortcut of GNOME Settings that runs the toggle
//! command ([`gnome_keys::set_hotkey`]), when the config file sets the shortcut (the user
//! recorded it). Elsewhere users bind [`toggle_command`] by hand (see docs/linux.md).

use std::path::{Path, PathBuf};

use adw::prelude::*;
use ashpd::WindowIdentifier;
use ashpd::desktop::Session;
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;
use gtk::{gio, glib};
use kukka_core::{KeyChord, Platform};

use super::app::{KukkaApplication, TOGGLE_QUICK};
use super::{gnome_keys, keys};
use crate::APP_ID;

const QUICK_TERMINAL: &str = "quick-terminal";
/// Registers `hotkey.shortcut` (core syntax, e.g. `ctrl+grave`; empty turns it off) and
/// toggles the quick terminal when it fires. `chosen`: the config file sets the shortcut;
/// only then kukka changes GNOME's settings. The status of the preferences says which way
/// it is active, or why not. Aborting the returned handle drops the portal session.
pub fn spawn(app: &KukkaApplication, shortcut: &str, chosen: bool) -> glib::JoinHandle<()> {
    let off = shortcut.trim().is_empty();
    app.set_hotkey_status(if off {
        "Off (hotkey.shortcut is empty)"
    } else {
        "Connecting to the desktop portal"
    });
    let app = app.downgrade();
    let trigger = keys::xdg_trigger(shortcut);
    let chord = shortcut.parse::<KeyChord>().ok();
    glib::spawn_future_local(async move {
        let status = if off {
            match remove_gnome_hotkey().await {
                Ok(()) => return,
                Err(err) => format!("Off, but the GNOME custom shortcut stays: {err}"),
            }
        } else {
            match connect().await {
                Ok((portal, session)) => {
                    // A GNOME custom shortcut from before the portal would take the key twice.
                    let _ = remove_gnome_hotkey().await;
                    match listen(&app, portal, session, trigger.as_deref()).await {
                        Ok(()) => return,
                        Err(err) => format!("Unavailable: {err}"),
                    }
                }
                Err(err) => without_portal(chord, chosen, err).await,
            }
        };
        if let Some(app) = app.upgrade() {
            app.set_hotkey_status(status);
        }
    })
}

/// Whether the hotkey `status` (the Status row of the preferences) says that the hotkey
/// works: the hotkey window is enabled.
pub fn is_active(status: &str) -> bool {
    status.starts_with("Active:")
}

/// The portal and a session; fails where the desktop has no GlobalShortcuts portal.
async fn connect() -> ashpd::Result<(GlobalShortcuts, Session<GlobalShortcuts>)> {
    let portal = GlobalShortcuts::new().await?;
    let session = portal.create_session(Default::default()).await?;
    Ok((portal, session))
}

async fn listen(
    app: &glib::WeakRef<KukkaApplication>,
    portal: GlobalShortcuts,
    session: Session<GlobalShortcuts>,
    trigger: Option<&str>,
) -> ashpd::Result<()> {
    let parent = match app.upgrade().and_then(|a| a.active_window()) {
        Some(win) => WindowIdentifier::from_native(&win).await,
        None => None,
    };
    let shortcut = NewShortcut::new(QUICK_TERMINAL, "Show or hide the kukka quick terminal")
        .preferred_trigger(trigger);
    let bound = portal
        .bind_shortcuts(&session, &[shortcut], parent.as_ref(), Default::default())
        .await?
        .response()?;
    let trigger = bound
        .shortcuts()
        .iter()
        .find(|s| s.id() == QUICK_TERMINAL)
        .map(|s| s.trigger_description().to_owned())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "not assigned".into());
    if let Some(app) = app.upgrade() {
        app.set_hotkey_status(format!(
            "Active: {trigger} through the desktop's GlobalShortcuts portal"
        ));
    }

    let mut activated = portal.receive_activated().await?;
    while let Some(event) = activated.next().await {
        if event.shortcut_id() != QUICK_TERMINAL {
            continue;
        }
        let Some(app) = app.upgrade() else { break };
        let token = event
            .options()
            .get("activation_token")
            .and_then(|v| String::try_from(v.try_clone().ok()?).ok());
        app.toggle_quick_terminal(token.as_deref());
    }
    drop(session);
    Ok(())
}

/// Without the portal (`err` tells why): on GNOME, a custom shortcut of GNOME Settings runs
/// the toggle command, but only for a shortcut that the user has `chosen` (the file sets
/// it). For the default alone, kukka removes its own custom shortcut, if there is one, and
/// writes nothing. The text is the status.
async fn without_portal(chord: Option<KeyChord>, chosen: bool, err: ashpd::Error) -> String {
    if !on_gnome() {
        return format!(
            "Unavailable: {err}. Bind the toggle command below as a custom shortcut in the desktop's keyboard settings."
        );
    }
    if !chosen {
        let _ = remove_gnome_hotkey().await;
        return "Not active yet: GNOME has no GlobalShortcuts portal here. Record a shortcut below, and kukka adds it to GNOME Settings.".to_owned();
    }
    let Some((label, accel)) =
        chord.and_then(|c| Some((c.label(Platform::Linux), keys::accel(&c)?)))
    else {
        return "Unavailable: GNOME cannot use this shortcut. Record another one.".to_owned();
    };
    let command = gnome_command(in_flatpak(), &exe());
    match gio::spawn_blocking(move || gnome_keys::set_hotkey(&accel, &command)).await {
        Ok(Ok(())) => format!("Active: {label} through a GNOME custom shortcut"),
        Ok(Err(err)) => format!("Unavailable: cannot add the GNOME custom shortcut: {err}"),
        Err(_) => "Unavailable: the worker thread failed".to_owned(),
    }
}

/// Removes kukka's GNOME custom shortcut, on GNOME only.
async fn remove_gnome_hotkey() -> Result<(), String> {
    if !on_gnome() {
        return Ok(());
    }
    gio::spawn_blocking(gnome_keys::remove_hotkey)
        .await
        .unwrap_or_else(|_| Err("the worker thread failed".to_owned()))
}

fn on_gnome() -> bool {
    gnome_keys::is_gnome(std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref())
}

fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

fn exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("kukka"))
}

/// The command that toggles the hotkey window in this install, to bind by hand.
pub fn manual_command() -> String {
    toggle_command(in_flatpak(), &exe())
}

/// The command that toggles the hotkey window, to bind by hand in a desktop's keyboard
/// settings: `flatpak run` in the Flatpak, else this program (`exe`).
fn toggle_command(flatpak: bool, exe: &Path) -> String {
    if flatpak {
        format!("flatpak run {APP_ID} --toggle-quick-terminal")
    } else {
        native_command(exe)
    }
}

/// The command of the GNOME custom shortcut. In the Flatpak it asks the running kukka over
/// D-Bus (D-Bus activation starts it), which is much faster than a new sandbox per press.
fn gnome_command(flatpak: bool, exe: &Path) -> String {
    if flatpak {
        format!("gapplication action {APP_ID} {TOGGLE_QUICK}")
    } else {
        native_command(exe)
    }
}

fn native_command(exe: &Path) -> String {
    let path = exe.to_string_lossy();
    let plain = path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._+-".contains(c));
    let program = if plain {
        path.into_owned()
    } else {
        glib::shell_quote(exe).to_string_lossy().into_owned()
    };
    format!("{program} --toggle-quick-terminal")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_commands_for_each_install_type() {
        let packaged = Path::new("/usr/bin/kukka");
        assert_eq!(
            toggle_command(true, Path::new("/app/bin/kukka")),
            "flatpak run dev.kukka.Kukka --toggle-quick-terminal"
        );
        assert_eq!(
            gnome_command(true, Path::new("/app/bin/kukka")),
            "gapplication action dev.kukka.Kukka toggle-quick-terminal"
        );
        assert_eq!(
            toggle_command(false, packaged),
            "/usr/bin/kukka --toggle-quick-terminal"
        );
        assert_eq!(
            gnome_command(false, packaged),
            "/usr/bin/kukka --toggle-quick-terminal"
        );
        assert_eq!(
            gnome_command(false, Path::new("/home/me/my apps/kukka")),
            "'/home/me/my apps/kukka' --toggle-quick-terminal"
        );
    }
}
