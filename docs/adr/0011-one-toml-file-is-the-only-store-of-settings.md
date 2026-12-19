# One TOML file is the only store of settings

Status: accepted.

iTerm2 keeps its settings in a binary plist that a user cannot read, compare or put in
version control. pytty keeps each setting in one TOML file with hot reload. The native
settings window of each frontend is made from the option schema of the core
(`Config::options()`, `OptionKind`) and writes to the same file through the core.

## Decision

- A basic user can do each settings task in the settings window. To edit the file is
  for power users.
- A thing that was possible only in the file becomes a core option or a core API, not
  code of one frontend.
- State that is not a setting (a one-time "declined" flag, the state of a menu item, the
  session) can be in the store of the platform or in the state directory.

## Consequences

- `OptionKind` is in the C ABI. A new kind changes each frontend.
- Colour schemes are files in `themes/` next to the config file. They are not settings.
  The three colour override sections (`[colors]`, `[dark_colors]`, `[light_colors]`) stay
  in the file and have no page in a settings window: a user changes colours through
  colour schemes.
