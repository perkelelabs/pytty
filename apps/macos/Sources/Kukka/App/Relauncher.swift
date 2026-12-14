import AppKit
import Darwin

/// Launches the installed `Kukka.app` after this process exits, for Relaunch to Update.
/// Spawns a detached waiter via `posix_spawn` with `POSIX_SPAWN_SETSID` (never `fork()`,
/// ADR 0015) that waits for this PID to exit and then invokes `/usr/bin/open -n`.
enum Relauncher {
    /// `<sys/spawn.h>`: `#define POSIX_SPAWN_SETSID 0x0400`.
    private static let posixSpawnSetSid: Int16 = 0x0400

    /// Starts the detached waiter. Call at the end of `applicationWillTerminate`, after
    /// `saveOnQuit()` and `shutdown()` have written `session.toml` and closed the daemon
    /// connection.
    static func spawnWaiter() {
        let bundlePath = Bundle.main.bundlePath
        let pid = getpid()

        let script: String
        var args: [String]
        if bundlePath.hasSuffix(".app") {
            script = """
            pid="$1"; bundle="$2"; shift 2
            i=0
            while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 600 ]; do
              sleep 0.05
              i=$((i + 1))
            done
            sleep 0.1
            exec /usr/bin/open -n "$@" "$bundle"
            """
            args = ["/bin/sh", "-c", script, "kukka-relaunch", "\(pid)", bundlePath]
            if FocusPolicy.isSmokeTest {
                args.append(contentsOf: smokeOpenEnvArgs())
            }
        } else if let exe = Bundle.main.executablePath {
            script = """
            pid="$1"; exe="$2"
            i=0
            while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 600 ]; do
              sleep 0.05
              i=$((i + 1))
            done
            exec "$exe"
            """
            args = ["/bin/sh", "-c", script, "kukka-relaunch", "\(pid)", exe]
        } else {
            NSLog("kukka: relaunch skipped, no bundle or executable path")
            return
        }

        var attr: posix_spawnattr_t?
        guard posix_spawnattr_init(&attr) == 0 else {
            NSLog("kukka: relaunch posix_spawnattr_init failed")
            return
        }
        defer { posix_spawnattr_destroy(&attr) }

        let flags = Int16(POSIX_SPAWN_CLOEXEC_DEFAULT) | posixSpawnSetSid
        guard posix_spawnattr_setflags(&attr, flags) == 0 else {
            NSLog("kukka: relaunch posix_spawnattr_setflags failed")
            return
        }

        var actions: posix_spawn_file_actions_t?
        guard posix_spawn_file_actions_init(&actions) == 0 else {
            NSLog("kukka: relaunch posix_spawn_file_actions_init failed")
            return
        }
        defer { posix_spawn_file_actions_destroy(&actions) }

        // Detach stdio so the waiter never holds pipes open after Kukka exits.
        _ = posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0)
        _ = posix_spawn_file_actions_addopen(&actions, 1, "/dev/null", O_WRONLY, 0)
        _ = posix_spawn_file_actions_addopen(&actions, 2, "/dev/null", O_WRONLY, 0)

        let cArgs = args.map { strdup($0) } + [nil]
        defer { cArgs.forEach { free($0) } }

        let envPairs = ProcessInfo.processInfo.environment.map { "\($0.key)=\($0.value)" }
        let cEnv = envPairs.map { strdup($0) } + [nil]
        defer { cEnv.forEach { free($0) } }

        var child: pid_t = 0
        let rc = posix_spawn(&child, "/bin/sh", &actions, &attr, cArgs, cEnv)
        if rc != 0 {
            NSLog("kukka: relaunch waiter failed to spawn: errno \(rc)")
        }
    }

    /// In automated VM checks (`FocusPolicy.isSmokeTest`), forward the isolated test
    /// environment to `/usr/bin/open -n` via `--env` so the relaunched app uses the same
    /// config and state directory and runs `KUKKA_RELAUNCH_DEBUG_SCRIPT` if provided.
    private static func smokeOpenEnvArgs() -> [String] {
        let env = ProcessInfo.processInfo.environment
        var out: [String] = []
        for key in ["KUKKA_SMOKE_KEYBOARD", "KUKKA_STATE_DIR", "KUKKA_CONFIG", "KUKKA_ITERM2_DIR",
                    "KUKKA_ALLOW_HOST_GUI", "KUKKA_TRACE_EVENTS"] {
            if let value = env[key] {
                out.append("--env")
                out.append("\(key)=\(value)")
            }
        }
        if let nextScript = env["KUKKA_RELAUNCH_DEBUG_SCRIPT"] {
            out.append("--env")
            out.append("KUKKA_DEBUG_SCRIPT=\(nextScript)")
        }
        return out
    }
}
