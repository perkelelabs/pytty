/*
 * kukka-ctty-exec PROGRAM ARGV0 [ARG...]
 *
 * Runs PROGRAM (an absolute path) as ARGV0 with the terminal on stdin as its controlling
 * terminal. kukka starts it with posix_spawn in a new session, stdin to stderr on the
 * terminal. macOS's posix_spawn opens those before it starts the session, so the terminal
 * never becomes the session's controlling terminal by itself: without this, Ctrl-C and job
 * control do not reach the program.
 */
#include <stdio.h>
#include <sys/ioctl.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc < 3) {
        fputs("usage: kukka-ctty-exec PROGRAM ARGV0 [ARG...]\n", stderr);
        return 127;
    }
    if (ioctl(STDIN_FILENO, TIOCSCTTY, 0) == -1) {
        perror("kukka: no controlling terminal");
    }
    execv(argv[1], argv + 2);
    perror(argv[1]);
    return 127;
}
