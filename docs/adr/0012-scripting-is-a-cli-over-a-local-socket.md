# Scripting is a CLI over a local socket

Status: accepted.

iTerm2 has a Python runtime for scripts. pytty has the `pytty` CLI, which talks to the
app over a Unix socket or a named pipe with versioned JSON lines, so each thing that can
run a program or write a line of JSON can control the app. There is no runtime and no
plugin API in the app.

## Consequences

- The protocol and the CLI are a public interface with a version.
