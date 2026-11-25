# The core keeps the desktop notifications of each pane

Status: accepted.

A desktop notification of a pane must go away when the user looks at the pane, when the pane
closes and when kukka quits. The core keeps the ids of the notifications of each pane and tells
the frontend when to remove them, because the core already knows the focus of each window, tab
and pane, so the rule is in one place for the three frontends.

## Decision

- "In view" is `Workspace::pane_in_view`: the window has the keyboard focus that the frontend
  reports (`set_window_focused`), the tab is selected and the pane is the focused pane of the
  tab. The frontends use it to choose between a desktop notification and a toast in the window
  (or nothing).
- Before the frontend posts a desktop notification about a pane, it gets an id from
  `Workspace::register_notification` and posts the notification with that id. Each
  notification has its own id, so a second one does not replace the first.
- The core sends `WorkspaceEvent::WithdrawNotifications` when a pane gets the keyboard focus or
  closes. When the app ends, the frontend removes the ids that
  `Workspace::take_notifications` gives: an app can end in ways that the core does not see
  (a signal, the end of the desktop session).
- A notification from `kukka notify` is about no pane. The core does not keep it.

## Considered Options

- Each frontend keeps its own ids and watches the focus itself: three copies of the rule that
  can go out of step. Before this decision, Linux (active window) and Windows (foreground
  window) already had different rules.
- The core also decides when to post and sends a request to post: the toast in the window and
  the fallbacks of the platforms (taskbar flash, Dock bounce) would move into the core too, a
  larger change of the event API with no gain now.

## Consequences

- `docs/architecture.md` lists notifications as platform UI. The frontends still post and
  remove them with the API of the platform; only the list and the time of the removal are in
  the core.
- The rule depends on the focus that each frontend reports. On Windows the find bar and the
  palette are popups of their own: the window reports itself as focused while one of them has
  the keyboard focus, so the pane stays "in view".
- Ids count from 1 in each process. A notification that a crashed process left stays until the
  user clears it, or until a new notification with the same id replaces it.
- macOS does not use this rule yet. Its frontend has its own check of the focus, posts with
  its own ids and removes no notification. The Swift part waits for a build and a test on
  a macOS host.
