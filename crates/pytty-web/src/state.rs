//! The state of the window as JSON for the page.

use pytty_core::frame_types::Attrs;
use pytty_core::{
    Action, AgentPaneState, AgentsListRow, CellPoint, Config, ConfigOption, ConfigValue, Frame,
    KeyChord, LinkTarget, MachineLink, MouseShape, OptionKind, PaletteItem, PaletteKind, PaneId,
    ProgramState, Progress, Rect, Session, TabId, TabSnapshot, WindowId, Workspace,
};
use serde_json::{Map, Value, json};

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn mark(state: Option<AgentPaneState>) -> Value {
    json!(state.map(AgentPaneState::id))
}

/// The indicator of a tab, from its panes: the most urgent one.
fn tab_mark(ws: &Workspace, panes: &[PaneId]) -> Option<&'static str> {
    panes
        .iter()
        .filter_map(|pane| {
            let status = ws.session(*pane)?.status();
            Some(
                match (status.attention().map(|r| r.state), status.progress) {
                    (Some(ProgramState::Blocked), _) => (0, "blocked"),
                    (Some(ProgramState::Error), _) | (_, Some(Progress::Error(_))) => (1, "error"),
                    (Some(ProgramState::Done), _) => (2, "done"),
                    (Some(ProgramState::Working), _) | (_, Some(_)) => (3, "working"),
                    _ => return None,
                },
            )
        })
        .min()
        .map(|(_, name)| name)
}

/// The panes of a tab from left to right and from top to bottom.
fn panes(ws: &Workspace, tab: &TabSnapshot) -> Vec<PaneId> {
    let rects = ws.tab_rects(tab.id, Rect::new(0.0, 0.0, 1000.0, 1000.0), 0.0, 0.0);
    rects
        .map(|r| r.panes.iter().map(|p| p.pane).collect())
        .unwrap_or_default()
}

/// A pane in the row of a phone.
pub struct Place {
    pub pane: PaneId,
    tab: TabId,
    space: String,
}

/// Every pane of the machine on screen in one order, for a phone: a swipe goes to the next one.
pub fn row(ws: &Workspace, window: WindowId) -> Vec<Place> {
    let Some(all) = ws.spaces(window) else {
        return Vec::new();
    };
    let machine = all.spaces.get(all.active_space).map(|s| &s.machine);
    let mut row = Vec::new();
    for space in all.spaces.iter().filter(|s| Some(&s.machine) == machine) {
        for tab in &space.tabs {
            row.extend(panes(ws, tab).into_iter().map(|pane| Place {
                pane,
                tab: tab.id,
                space: space.name.clone(),
            }));
        }
    }
    row
}

/// The machine whose spaces the window shows; `None` for this computer.
pub fn machine(ws: &Workspace, window: WindowId) -> Option<String> {
    let all = ws.spaces(window)?;
    all.spaces.get(all.active_space)?.machine.clone()
}

/// The machine that the program of `pane` runs on; `None` for this computer. The machine of its
/// space can be another one: `pytty new-tab --host` in a window without a machines list.
pub fn machine_of(ws: &Workspace, pane: PaneId) -> Option<String> {
    let (host, _) = ws.session(pane)?.tyttyy_identity()?;
    (host != "local").then_some(host)
}

/// Everything around the panes.
pub fn window(ws: &Workspace, window: WindowId) -> Map<String, Value> {
    let machines: Vec<Value> = ws
        .machines(window)
        .iter()
        .map(|m| {
            json!({
                "id": m.machine, "name": m.name, "active": m.active, "state": mark(m.state),
                "link": match m.link {
                    MachineLink::Here => "here",
                    MachineLink::Connected => "connected",
                    MachineLink::Connecting => "connecting",
                    MachineLink::Offline => "offline",
                    MachineLink::Refused => "refused",
                },
            })
        })
        .collect();
    let all = ws.spaces(window);
    let here = all.as_ref().and_then(|all| {
        let space = all.spaces.get(all.active_space)?;
        Some((space.id, space.machine.clone()))
    });
    let mut spaces = Vec::new();
    for space in all.iter().flat_map(|all| &all.spaces) {
        let on_screen = here.as_ref().is_some_and(|(id, _)| *id == space.id);
        if here.as_ref().is_some_and(|(_, m)| *m == space.machine) {
            spaces.push(json!({
                "id": space.id.get(), "name": space.name, "number": space.number,
                "active": on_screen, "state": mark(ws.space_state(window, space.id)),
            }));
        }
    }
    let row: Vec<Value> = row(ws, window)
        .iter()
        .map(|place| {
            json!({
                "pane": place.pane.get(), "tab": place.tab.get(), "space": place.space,
                "title": ws.pane_title(place.pane), "state": mark(ws.pane_state(place.pane)),
            })
        })
        .collect();
    let snapshot = ws.snapshot(window);
    let tabs: Vec<Value> = snapshot
        .iter()
        .flat_map(|w| w.tabs.iter().enumerate().map(move |(i, tab)| (w, i, tab)))
        .map(|(w, i, tab)| {
            json!({
                "id": tab.id.get(), "title": tab.title, "active": i == w.active_tab,
                "pane": tab.focused.get(), "state": tab_mark(ws, &panes(ws, tab)),
                "name": ws.tab_custom_title(tab.id), "zoomed": tab.zoomed,
            })
        })
        .collect();
    let agents: Vec<Value> = ws
        .agents_list(window)
        .iter()
        .map(|row| match row {
            AgentsListRow::Heading(h) => {
                json!({ "heading": h.title, "space": h.space.map(|s| s.get()) })
            }
            AgentsListRow::Agent(a) => json!({
                "pane": a.pane.get(), "tab": a.tab.map(|t| t.get()), "name": a.heading,
                "title": a.title, "place": a.place, "program": a.agent.name,
                "about": a.agent.subtitle(), "state": a.agent.state.id(),
                "urgent": a.agent.state.needs_attention(),
            }),
        })
        .collect();
    let choice = ws.sidebar_navigation(window).map(|n| format!("{n:?}"));
    object(json!({
        "machines": machines,
        "cluster_problem": ws.cluster_problem(),
        "spaces": spaces,
        "row": row,
        "tabs": tabs,
        "agents": agents,
        "sort": ws.agents_sort(window).label(),
        "sidebar": {
            "shown": ws.sidebar_shown(window), "width": ws.sidebar_width(window),
            "navigation": choice,
        },
        "focus": ws.focused_pane(window).map(|p| p.get()),
        // Only while the view is not at the end.
        "scroll": ws.focused_pane(window).and_then(|pane| ws.session(pane)).and_then(|session| {
            let bar = session.scrollbar();
            (bar.offset + bar.visible < bar.total)
                .then(|| json!([bar.offset, bar.total, bar.visible]))
        }),
        "sequence": ws.pending_sequence_label().filter(|_| ws.prefix_pending()),
        "look": look(ws, window),
    }))
}

/// What a watch shows: the agents of all spaces, the most urgent first, and the other terminals.
/// The commands are for the server and never leave it.
pub fn wrist(ws: &Workspace, window: WindowId) -> Map<String, Value> {
    let agents = ws.all_agents(window);
    let mut terminals = Vec::new();
    for space in ws.spaces(window).iter().flat_map(|all| &all.spaces) {
        for pane in space.tabs.iter().flat_map(|tab| panes(ws, tab)) {
            if !agents.iter().any(|agent| agent.pane == pane) {
                terminals.push(json!({
                    "pane": pane.get(), "name": ws.pane_title(pane), "place": space.name,
                }));
            }
        }
    }
    let agents: Vec<Value> = agents
        .into_iter()
        .map(|a| {
            let name = a.title.unwrap_or(a.heading);
            // The small screen has no room for the name of a tab twice.
            let place = a.place.strip_suffix(&format!(": {name}"));
            json!({
                "pane": a.pane.get(), "place": place.unwrap_or(&a.place), "name": name,
                "program": a.agent.name, "state": a.agent.state.id(),
                "since": ws.attention_number(a.pane),
            })
        })
        .collect();
    let web = &ws.config().web;
    object(json!({
        "agents": agents, "terminals": terminals,
        "speech": web.speech.trim(), "dictation": web.dictation.trim(),
    }))
}

/// The colours, the font and the settings that the page draws with.
fn look(ws: &Workspace, window: WindowId) -> Value {
    let look = ws.sidebar_look();
    let font = ws.font_config(window);
    let config = ws.config();
    let states: Map<String, Value> = [
        AgentPaneState::Blocked,
        AgentPaneState::Error,
        AgentPaneState::Done,
        AgentPaneState::Working,
        AgentPaneState::Idle,
        AgentPaneState::Unknown,
    ]
    .into_iter()
    .map(|state| {
        let about = json!({
            "color": look.state_color(state).to_hex(), "symbol": state.symbol(),
            "title": state.title(),
        });
        (state.id().to_owned(), about)
    })
    .collect();
    json!({
        "background": look.background.to_hex(), "foreground": look.foreground.to_hex(),
        "dim": look.dim.to_hex(), "selected": look.selected.to_hex(),
        "selected_foreground": look.selected_foreground.to_hex(),
        "sidebar_font": look.font_family, "sidebar_size": look.font_size,
        "states": states,
        "font": {
            "families": font.families, "size": font.size, "weight": font.weight,
            "bold": font.bold_weight, "features": font.features, "line": font.line_height,
            "cell": font.cell_width, "sprites": font.builtin_sprites,
            "others": [font.bold_family, font.italic_family, font.bold_italic_family],
        },
        "padding": config.window.padding, "inactive": config.window.dim_inactive_panes,
    })
}

/// The web links on screen in `pane`, each with its cells as `[row, first, last]`. A phone has no
/// Ctrl-click, so the page puts real links over them.
fn links(session: &Session, frame: &Frame) -> Value {
    let mut found: Vec<Value> = Vec::new();
    // The end of the last link: the cells before it are done.
    let mut done = (0, 0);
    for (row, cells) in frame.rows.iter().enumerate() {
        let row = row as u16;
        for (col, pair) in cells.cells.windows(2).enumerate() {
            let col = col as u16;
            let starts = pair[0].style.attrs.contains(Attrs::HYPERLINK)
                || (pair[0].text == "/" && pair[1].text == "/")
                || (pair[0].text == "w" && pair[1].text == "w");
            if !starts || (row, col) < done {
                continue;
            }
            let Some(hit) = session.hit_test(CellPoint { col, row }) else {
                continue;
            };
            let Some(LinkTarget::Url(url)) = &hit.target else {
                continue;
            };
            // A link can begin above the screen and end below it.
            let first = session
                .to_viewport(hit.start)
                .map_or((0, 0), |p| (p.row, p.col));
            let end = (frame.rows.len() as u16 - 1, frame.cols.saturating_sub(1));
            let last = session.to_viewport(hit.end).map_or(end, |p| (p.row, p.col));
            done = (last.0, last.1 + 1);
            let cells: Vec<[u16; 3]> = (first.0..=last.0)
                .map(|row| {
                    let from = if row == first.0 { first.1 } else { 0 };
                    let to = if row == last.0 { last.1 } else { end.1 };
                    [row, from, to]
                })
                .collect();
            found.push(json!({ "url": url, "cells": cells }));
        }
    }
    found.into()
}

/// What the page has to know of a pane on screen. `frame` is its contents when the page needs the
/// links in them.
pub fn pane(ws: &Workspace, pane: PaneId, frame: Option<&Frame>) -> Value {
    let agent = ws.agent_pane(pane);
    let mut out = json!({
        "id": pane.get(), "title": ws.pane_title(pane), "pinned": ws.action_info(Action::PinPane, pane).checked,
        "agent": agent.as_ref().map(|a| &a.name), "state": mark(ws.pane_state(pane)),
    });
    if let Some(session) = ws.session(pane) {
        // Another view can give the pane its size.
        let size = session.size();
        out["machine"] = json!(machine_of(ws, pane));
        // The same after a restart, unlike the id of the pane.
        out["session"] = json!(session.tyttyy_connection().map(|(_, id)| id));
        out["grid"] = json!([size.cols, size.rows]);
        if let Some(frame) = frame {
            out["links"] = links(session, frame);
        }
        out["blinks"] = json!(session.cursor_blinking());
        out["selected"] = json!(session.has_selection());
        out["full"] = json!(session.is_full_screen());
        out["mouse"] = json!(session.wheel_reported());
        out["pointer"] = json!(match session.mouse_shape() {
            MouseShape::Text => "text",
            MouseShape::Pointer => "pointer",
            MouseShape::Crosshair => "crosshair",
            MouseShape::Wait => "wait",
            MouseShape::Progress => "progress",
            MouseShape::Help => "help",
            MouseShape::NotAllowed => "not-allowed",
            MouseShape::Grab => "grab",
            MouseShape::Grabbing => "grabbing",
            MouseShape::Move => "move",
            MouseShape::ColResize => "col-resize",
            MouseShape::RowResize => "row-resize",
            MouseShape::Default | MouseShape::Other => "default",
        });
    }
    out
}

/// Each action by its id, for the menus.
pub fn actions(ws: &Workspace, pane: PaneId) -> Value {
    let label = |chord: &KeyChord| chord.label(ws.platform());
    ws.actions(pane)
        .into_iter()
        .map(|a| {
            let keys = a.shortcuts.first().map(label);
            let keys = keys.or_else(|| {
                a.sequences
                    .first()
                    .map(|s| s.label(ws.platform(), ws.keybindings().prefix()))
            });
            let about = json!({
                "title": a.title, "on": a.enabled, "checked": a.checked, "keys": keys,
            });
            (a.id, about)
        })
        .collect::<Map<_, _>>()
        .into()
}

pub fn palette_item(item: &PaletteItem) -> Value {
    json!({
        "id": item.id, "title": item.title, "about": item.subtitle, "keys": item.shortcut_label,
        "matched": item.matched, "on": item.enabled,
        "action": item.kind == PaletteKind::Action,
    })
}

pub fn shortcuts(ws: &Workspace) -> Value {
    ws.shortcuts_overlay()
        .iter()
        .map(|group| {
            let items: Vec<Value> = group
                .items
                .iter()
                .map(|i| json!({ "title": i.title, "chords": i.chords, "sequences": i.sequences }))
                .collect();
            json!({ "title": group.title, "items": items })
        })
        .collect::<Vec<_>>()
        .into()
}

fn config_value(value: &ConfigValue) -> Value {
    match value {
        ConfigValue::Unset => Value::Null,
        ConfigValue::Bool(v) => json!(v),
        ConfigValue::Integer(v) => json!(v),
        // The settings are `f32`: 0.6 must not show as 0.6000000238418579.
        ConfigValue::Float(v) => json!((v * 1e4).round() / 1e4),
        ConfigValue::Text(v) => json!(v),
        ConfigValue::List(v) => json!(v),
        ConfigValue::Table(_) => json!("…"),
    }
}

fn schemes(ws: &Workspace) -> Vec<String> {
    let folder = ws.config_path().map(Config::themes_dir);
    let schemes = pytty_core::config::color_schemes(folder.as_deref());
    schemes.into_iter().map(|scheme| scheme.name).collect()
}

/// The settings that a form can show, in sections, or those that match `query`.
pub fn options(ws: &Workspace, query: &str) -> Value {
    let config = ws.config();
    let options: Vec<ConfigOption> = if query.trim().is_empty() {
        config.options()
    } else {
        let found = config.search_options(query).into_iter();
        found
            .filter_map(|found| config.option(&found.key))
            .collect()
    };
    options
        .iter()
        .filter_map(|option| {
            let kind = match &option.kind {
                OptionKind::Bool => json!({ "type": "switch" }),
                OptionKind::Integer { min, max } => {
                    json!({ "type": "number", "min": min, "max": max, "step": 1 })
                }
                OptionKind::Float { min, max } => {
                    json!({ "type": "number", "min": min, "max": max, "step": "any" })
                }
                OptionKind::Choice(choices) => {
                    let choices: Vec<Value> = choices
                        .iter()
                        .map(|c| json!({ "value": c.value, "title": c.label }))
                        .collect();
                    json!({ "type": "choice", "choices": choices })
                }
                OptionKind::ColorScheme => json!({
                    "type": "choice",
                    "choices": schemes(ws).iter()
                        .map(|name| json!({ "value": name, "title": name })).collect::<Vec<_>>(),
                }),
                OptionKind::Color => json!({ "type": "color" }),
                OptionKind::TextList => json!({ "type": "list" }),
                OptionKind::Table | OptionKind::ColorList => return None,
                _ => json!({ "type": "text" }),
            };
            Some(json!({
                "key": option.key, "section": option.section_title, "title": option.title,
                "help": option.help, "kind": kind, "value": config_value(&option.value),
                "default": config_value(&option.default),
            }))
        })
        .collect::<Vec<_>>()
        .into()
}

/// Sets an option as the page writes it; `null` is the default.
pub fn set_option(ws: &mut Workspace, key: &str, value: &Value) -> Result<(), String> {
    let kind = ws.config().option(key).map(|option| option.kind);
    let value = match value {
        Value::Bool(v) => ConfigValue::Bool(*v),
        Value::Number(v) => match (v.as_i64(), v.as_f64()) {
            (Some(v), _) if !matches!(kind, Some(OptionKind::Float { .. })) => {
                ConfigValue::Integer(v)
            }
            (_, Some(v)) => ConfigValue::Float(v),
            _ => return Err("not a number".into()),
        },
        Value::String(v) => ConfigValue::Text(v.clone()),
        Value::Array(v) => {
            let items = v.iter().filter_map(Value::as_str).map(str::to_owned);
            ConfigValue::List(items.collect())
        }
        _ => ConfigValue::Unset,
    };
    ws.set_config(key, value).map_err(|err| err.to_string())
}
