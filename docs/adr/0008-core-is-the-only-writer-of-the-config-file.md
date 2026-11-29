# The core is the only writer of the config file and edits it in place

Status: accepted. Extends ADR 0004: settings can be written while entries are skipped.

The settings windows of three frontends, the C ABI and scripting all change the same
TOML file that the user also edits by hand. One writer in the core (`ConfigFile::set`
and its siblings) edits the text of the file in place, so comments, order and unknown
keys stay, and it writes nothing unless the changed file still loads.

## Decision

- No frontend writes the config file.
- Profile fields use the same writer, through option keys `profiles.<name>.<field>`.
  There is no second writer.
- The writer refuses a value that refers to a profile or a colour scheme that does not
  exist.

## Considered Options

- Write the parsed config back with a serializer: comments and unknown keys go away.
- Accept each value and show a warning banner: a typing error in a settings window made
  a config with a problem.
- A typed writer for each feature: each frontend and the C ABI would need each one.

## Consequences

- While the file has a TOML syntax error, no settings window can change a setting: the
  writer never writes such a file. Entries that kukka skips (ADR 0004) do not block a
  write. They stay as they are, but for the entry of the changed option.
- Colour scheme files in `themes/` are an exception: an edit rewrites the file and loses
  its comments.
