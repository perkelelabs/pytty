// QEMU as a library in this process: an app on iOS cannot start another process.
#pragma once
#include <stdbool.h>

/// A debugger is attached and holds the breakpoint that QEMU uses to get executable memory.
bool pytty_debugger_attached(void);

/// Loads the QEMU framework at `path` and runs it on a thread of its own. `exited` runs on that
/// thread when QEMU ends, also when it ends itself with exit(). NULL on success, else the
/// reason (static). One time in the life of the process: QEMU does not clean up its globals.
const char *pytty_qemu_start(const char *path, int argc, const char *const *argv,
                             void (*exited)(int status));
