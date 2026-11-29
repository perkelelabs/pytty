# Skip the faulty entries of the config file

Status: accepted. ADR 0008 says that a TOML syntax error still blocks the writer.

An unknown key or a value of the wrong type made the whole config file fail: at start kukka
used the defaults for all settings, so one stale key (such as `[hotkey] size`, which a new
version removed) took away every setting of the user. Now kukka skips only the entries that it
cannot use, applies the rest of the file and shows each skipped entry in the config problem
banner until the file is correct.

## Decision

- Only a TOML syntax error stops the whole file. Then kukka keeps the previous config (at
  start: the defaults), as before.
- Each other fault skips its entry: an unknown key or section, a value of the wrong type, a
  number outside the range of its option, a value that the kind of its option does not take.
  The option has its default (a field of a profile: the general setting). This is also true
  at a reload when the previous file had a good value: the config is always the file as it
  is now, never a mix with an earlier file.
- An item of a list of tables (`[[triggers]]`, `[[links.rules]]`, `profiles.<name>.when`) with
  a fault goes as a whole.
- All faults of a file come from one load, each with its line and column and a message for
  a person who does not know TOML. They are one list with the warnings that existed before
  (invalid colours, shortcuts, scheme and profile names): the skipped entries first.
- The check is one module (`config/check.rs`) with no list of keys of its own. The structs
  keep `deny_unknown_fields`; serde reads each entry alone, and the schema gives the ranges
  and the words of a problem.
- The settings windows write while the file has skipped entries and keep them as written. A
  new value or a reset of an option replaces the skipped entries in that option. A reset
  button shows for a skipped value (`Config::is_set`).
- After a failed load, the core keeps the problem first in later warnings until a load
  succeeds, so the banner does not lose it.

## Considered Options

- Fail the whole file (the rule before): typos never pass, but one stale key resets every
  setting, and the settings window cannot write any option until the file is corrected.
- Skip unknown keys with no notice (serde without `deny_unknown_fields`): a typo does nothing
  and nobody sees why.
- Keep the previous value of a skipped option at a reload: a start and a reload of the same
  file would give different configs.
- Skip only the faulty field of a list item: a trigger or a rule without one of its fields
  does something else than its author wrote, and a rule can match more panes.
- A schema walker that knows each struct: a second description of every struct that can
  drift from the serde one.

## Consequences

- A file can have entries that do nothing. The banner stays until they are gone, and
  `kukka doctor` lists them.
- The words of three problems come from the text of serde's errors ("unknown field",
  "invalid type", "unknown variant"); the tests of each kind of fault show a change.
- A write of a whole value replaces its skipped parts: a variable of `env` that is not text,
  a rule of `when` with an unknown key.
- A file with very many faults is read again for each entry of the tables that have a fault:
  1000 faults take about 0.3 s in a debug build.
