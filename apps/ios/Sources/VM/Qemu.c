#include "Qemu.h"

#include <dlfcn.h>
#include <pthread.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/sysctl.h>
#include <unistd.h>

static int (*qemu_init_fn)(int, const char *const *, const char *const *);
static void (*qemu_main_loop_fn)(void);
static void (*qemu_cleanup_fn)(void);
static void (*exited_fn)(int);
static const char **args;
static int arg_count;
static pthread_t qemu_thread;
static bool started;

bool pytty_debugger_attached(void) {
    struct kinfo_proc info;
    memset(&info, 0, sizeof info);
    size_t size = sizeof info;
    int mib[4] = {CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()};
    return sysctl(mib, 4, &info, &size, NULL, 0) == 0 && (info.kp_proc.p_flag & P_TRACED) != 0;
}

/// QEMU reports a wrong argument with exit(1). Only its thread must end then, not the app.
static void at_exit(void) {
    if (started && pthread_equal(pthread_self(), qemu_thread)) {
        exited_fn(1);
        pthread_exit(NULL);
    }
}

static void *run(void *unused) {
    (void)unused;
    pthread_setname_np("qemu");
    static const char *const environment[] = {NULL};
    int status = qemu_init_fn(arg_count, args, environment);
    if (status == 0) {
        qemu_main_loop_fn();
        qemu_cleanup_fn();
    }
    exited_fn(status);
    return NULL;
}

const char *pytty_qemu_start(const char *path, int argc, const char *const *argv,
                             void (*exited)(int status)) {
    if (started) return "QEMU ran already";
    void *library = dlopen(path, RTLD_LOCAL | RTLD_NOW);
    if (!library) return dlerror();
    qemu_init_fn = dlsym(library, "qemu_init");
    qemu_main_loop_fn = dlsym(library, "qemu_main_loop");
    qemu_cleanup_fn = dlsym(library, "qemu_cleanup");
    if (!qemu_init_fn || !qemu_main_loop_fn || !qemu_cleanup_fn) return "not a QEMU library";
    signal(SIGPIPE, SIG_IGN);
    args = calloc((size_t)argc + 1, sizeof *args);
    for (int i = 0; i < argc; i++) args[i] = strdup(argv[i]);
    arg_count = argc;
    exited_fn = exited;
    atexit(at_exit);
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_set_qos_class_np(&attr, QOS_CLASS_USER_INITIATED, 0);
    pthread_attr_setstacksize(&attr, 8 << 20);
    started = true;
    int error = pthread_create(&qemu_thread, &attr, run, NULL);
    pthread_attr_destroy(&attr);
    if (error) {
        started = false;
        return strerror(error);
    }
    return NULL;
}
