# One ordered list selects the program that opens a link

Status: accepted.

Users want different programs for different links: one browser for some sites, a viewer for
images, a terminal program for Markdown. `[[links.open]]` is one ordered list of rules for
all kinds of links (web address, folder, image, file with a line, other file). The first rule
that matches a link selects what opens it, and a link without a rule opens as the default of
its kind. `[[links.rules]]` finds the text of links and selects no program.

## Decision

- Each link has one kind. A rule has one kind, an optional pattern and what opens the link.
- The core decides (`Config::open_with`) and starts the command, detached or in a new window or
  tab. A frontend opens only what needs the platform: the default application of the system and
  the file manager.
- Without a rule a folder opens in the file manager and an image in the default application
  of the system, also when `links.editor` is set. `links.editor` is for the other files.
- `links.handlers` keeps its form and its meaning: it is for OSC 8 hyperlinks only and comes
  before the list.
- Patterns are globs. The host and the path of an address match separately, so a `*` in the
  host never reaches the path: the text of a link is not trusted.
- A command is a list of arguments and never goes to a shell. Its program is always a word
  of the config, never a part of the link.
- The settings windows offer known programs that are installed, from a table in the core
  (`link_programs`), a program from a file chooser, or a custom command, as for `links.editor`.

## Considered Options

- More keys in `[[links.rules]]`: these rules find text with a regular expression, before
  kukka knows if the text is a file or a folder. A program for all web addresses needs a copy
  of the built-in expression for addresses, and an OSC 8 hyperlink has no rule.
- One key for the browser (and one for each other kind): no program for only some addresses
  or file names, and each new kind is a new key.
- A list of the desktop applications of the platform: the sandbox of the Flatpak does not see
  the applications of the host, each platform needs its own code and its own names in the
  file, and programs of the terminal are not in these lists.

## Consequences

- To move a rule in the file can change the program of a link.
- A rule with a problem is not used as a whole (ADR 0004). Then the next rule that matches, or
  the default, opens the link.
- A config file that computers share can name a program that a computer does not have. This
  was already so for `links.editor`.
