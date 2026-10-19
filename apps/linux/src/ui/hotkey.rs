//! Global hotkey for the quick terminal through the xdg-desktop-portal GlobalShortcuts portal
//! (GNOME 48+, KDE Plasma 5.27+, Hyprland; not wlroots/Sway). The desktop asks the user to
//! approve the binding and owns the final key; we only suggest one. Where the portal is missing,
//! users bind `kukka --toggle-quick-terminal` as a custom shortcut instead (see docs/linux.md).

use adw::prelude::*;
use ashpd::WindowIdentifier;
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;
use gtk::glib;

use super::app::KukkaApplication;
use super::keys;

const QUICK_TERMINAL: &str = "quick-terminal";
/// Binds `hotkey.shortcut` (core syntax, e.g. `ctrl+grave`) through the portal and toggles
/// the quick terminal when it fires. Aborting the returned handle drops the session.
pub fn spawn(app: &KukkaApplication, shortcut: &str) -> glib::JoinHandle<()> {
    app.set_hotkey_status("Connecting to the desktop portal");
    let app = app.downgrade();
    let trigger = keys::xdg_trigger(shortcut);
    glib::spawn_future_local(async move {
        if let Err(err) = listen(&app, trigger.as_deref()).await
            && let Some(app) = app.upgrade()
        {
            app.set_hotkey_status(format!("Unavailable: {err}"));
        }
    })
}

async fn listen(app: &glib::WeakRef<KukkaApplication>, trigger: Option<&str>) -> ashpd::Result<()> {
    let portal = GlobalShortcuts::new().await?;
    let session = portal.create_session(Default::default()).await?;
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
        app.set_hotkey_status(format!("Active: {trigger}"));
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
