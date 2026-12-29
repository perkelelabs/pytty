# Recipes for the app for Garmin watches (`just garmin <recipe>`). The builds and the simulator run
# in containers (scripts/garmin.sh, docs/garmin.md).

# The same settings as in the justfile: a module does not inherit them.
set shell := ["bash", "-euo", "pipefail", "-c"]
set positional-arguments

# Build the app for the pytty at an address -> build/garmin/pytty-<watch>.prg (`store`: pytty.iq)
build address watch="fenix847mm":
    scripts/garmin.sh build "$1" "$2"

# Use the app in the simulator with the pytty of `just web build` and a false agent
test watch="fenix847mm":
    scripts/garmin.sh test "$1"

# Show the app in the simulator in a browser, until `just garmin stop`
show watch="fenix847mm":
    scripts/garmin.sh show "$1"

# End the simulator
stop:
    scripts/garmin.sh stop
