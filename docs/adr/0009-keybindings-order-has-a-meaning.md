# The order of the entries in the keybindings table has a meaning

Status: accepted.

An action can have more than one shortcut, and menus show one. The entries of
`[keybindings]` apply in the order of the file: a later entry comes before an earlier
one and before the defaults, so the menu shows the shortcut that was set last. The
shortcut editor replaces only the shortcut that it shows and writes the new entry at the
end of the table.

## Considered Options

- One shortcut for each action: to record a shortcut removed the other shortcuts of the
  action. The user rejected this.
- The sorted order of the parsed table: the order of the file was lost.

## Consequences

- A TOML table has no order. The core reads the file a second time with `toml_edit` to
  get the order.
- To move a line in `[keybindings]` can change the shortcut that a menu shows.
