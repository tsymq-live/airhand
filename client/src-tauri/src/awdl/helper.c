#include <CoreFoundation/CoreFoundation.h>
#include <Security/Security.h>
#include <bsm/libbsm.h>
#include <errno.h>
#include <fcntl.h>
#include <launch.h>
#include <net/if.h>
#include <os/log.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/sockio.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#define GREETING "airhand-plus-awdl 1\n"
#define ALLOWED_BUNDLE_ID "app.airhandplus.client"
#define IFNAME "awdl0"
#define MAX_CLIENTS 16
#define MAX_LISTENERS 4
#define IDLE_EXIT_MS (30 * 1000)
#define SILENT_MS (10 * 1000)
#define RECHECK_MS 2000
#define MAX_LOWER_PER_SEC 20

struct client {
    int fd;
    bool holds;
    long long since;
    size_t len;
    char buf[16];
};

static os_log_t logger;
static int ioc_fd = -1;
static int route_fd = -1;
static int sig_pipe[2] = {-1, -1};
static bool daemon_mode = false;
static bool holding;
static bool was_up;
static long long window_start;
static int lowered_in_window;
static unsigned long lowered_total;
static struct client clients[MAX_CLIENTS];
static int nclients;

static long long now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (long long)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static void prepare_fd(int fd) {
    fcntl(fd, F_SETFD, FD_CLOEXEC);
    fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
}

static int get_flags(short *flags) {
    struct ifreq r;
    memset(&r, 0, sizeof r);
    strlcpy(r.ifr_name, IFNAME, sizeof r.ifr_name);
    if (ioctl(ioc_fd, SIOCGIFFLAGS, &r) < 0) return -1;
    *flags = r.ifr_flags;
    return 0;
}

static int set_up(bool up) {
    struct ifreq r;
    memset(&r, 0, sizeof r);
    strlcpy(r.ifr_name, IFNAME, sizeof r.ifr_name);
    if (ioctl(ioc_fd, SIOCGIFFLAGS, &r) < 0) return errno == ENXIO ? 0 : errno;
    if (((r.ifr_flags & IFF_UP) != 0) == up) return 0;
    if (up) {
        r.ifr_flags |= IFF_UP;
    } else {
        r.ifr_flags &= ~IFF_UP;
    }
    if (ioctl(ioc_fd, SIOCSIFFLAGS, &r) < 0) return errno;
    return 0;
}

static int keep_down(void) {
    short flags;
    if (get_flags(&flags) < 0) return errno == ENXIO ? 0 : errno;
    if (!(flags & IFF_UP)) return 0;
    long long t = now_ms();
    if (t - window_start >= 1000) {
        window_start = t;
        lowered_in_window = 0;
    }
    if (lowered_in_window >= MAX_LOWER_PER_SEC) return 0;
    lowered_in_window++;
    int e = set_up(false);
    if (e == 0) {
        lowered_total++;
        os_log_debug(logger, "awdl0 was brought up again, took it down (%lu so far)", lowered_total);
    } else {
        os_log_error(logger, "can't take awdl0 down: %{public}s", strerror(e));
    }
    return e;
}

static int start_hold(void) {
    short flags;
    was_up = get_flags(&flags) == 0 && (flags & IFF_UP);
    lowered_total = 0;
    int e = keep_down();
    if (e != 0) {
        return e;
    }
    route_fd = socket(PF_ROUTE, SOCK_RAW, AF_UNSPEC);
    if (route_fd >= 0) {
        prepare_fd(route_fd);
    } else {
        os_log_error(logger, "can't open a routing socket: %{public}s", strerror(errno));
    }
    holding = true;
    os_log(logger, "pausing AWDL (awdl0 was %{public}s)", was_up ? "up" : "down");
    return 0;
}

static void stop_hold(void) {
    if (!holding) return;
    holding = false;
    if (route_fd >= 0) {
        close(route_fd);
        route_fd = -1;
    }
    int e = was_up ? set_up(true) : 0;
    if (e == 0) {
        os_log(logger, "AWDL resumed (took awdl0 down %lu times)", lowered_total);
    } else {
        os_log_error(logger, "can't bring awdl0 back up: %{public}s", strerror(e));
    }
}

static void drain_route(void) {
    char buf[2048];
    for (;;) {
        ssize_t n = read(route_fd, buf, sizeof buf);
        if (n > 0) continue;
        if (n < 0 && errno == EINTR) continue;
        break;
    }
}

static bool anyone_holds(void) {
    for (int i = 0; i < nclients; i++) {
        if (clients[i].holds) return true;
    }
    return false;
}

static void drop_client(int i) {
    close(clients[i].fd);
    clients[i] = clients[--nclients];
    if (holding && !anyone_holds()) stop_hold();
}

static void say(int fd, const char *s) {
    (void)!write(fd, s, strlen(s));
}

#ifndef AIRHAND_APPLE_TEAM_ID
static CFStringRef copy_self_team_id(void) {
    SecCodeRef self_code = NULL;
    SecStaticCodeRef static_self = NULL;
    CFDictionaryRef info = NULL;
    CFStringRef team = NULL;
    if (SecCodeCopySelf(kSecCSDefaultFlags, &self_code) != errSecSuccess || !self_code) {
        return NULL;
    }
    if (SecCodeCopyStaticCode(self_code, kSecCSDefaultFlags, &static_self) == errSecSuccess &&
        static_self) {
        if (SecCodeCopySigningInformation(static_self, kSecCSSigningInformation, &info) ==
                errSecSuccess &&
            info) {
            CFTypeRef val = CFDictionaryGetValue(info, kSecCodeInfoTeamIdentifier);
            if (val && CFGetTypeID(val) == CFStringGetTypeID()) {
                team = (CFStringRef)CFRetain(val);
            }
            CFRelease(info);
        }
        CFRelease(static_self);
    }
    CFRelease(self_code);
    return team;
}
#endif

static bool peer_authorized(int fd) {
    if (!daemon_mode) {
        uid_t uid = (uid_t)-1;
        gid_t gid = (gid_t)-1;
        return getpeereid(fd, &uid, &gid) == 0 && uid == geteuid();
    }

    audit_token_t token;
    socklen_t token_len = sizeof token;
    if (getsockopt(fd, SOL_LOCAL, LOCAL_PEERTOKEN, &token, &token_len) != 0 ||
        token_len != sizeof token) {
        os_log_error(logger, "rejecting peer without audit token");
        return false;
    }

    bool ok = false;
    CFDataRef token_data = NULL;
    CFDictionaryRef attrs = NULL;
    SecCodeRef guest = NULL;
    SecStaticCodeRef static_guest = NULL;
    CFDictionaryRef info = NULL;
    CFStringRef expected_team = NULL;
    CFTypeRef id_val = NULL;
    CFTypeRef team_val = NULL;

    token_data = CFDataCreate(kCFAllocatorDefault, (const UInt8 *)&token, sizeof token);
    if (!token_data) goto cleanup;

    const void *keys[] = {kSecGuestAttributeAudit};
    const void *vals[] = {token_data};
    attrs = CFDictionaryCreate(
        kCFAllocatorDefault, keys, vals, 1,
        &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    if (!attrs) goto cleanup;

    if (SecCodeCopyGuestWithAttributes(NULL, attrs, kSecCSDefaultFlags, &guest) != errSecSuccess ||
        !guest) {
        os_log_error(logger, "rejecting peer: SecCodeCopyGuestWithAttributes failed");
        goto cleanup;
    }
    if (SecCodeCheckValidity(guest, kSecCSDefaultFlags, NULL) != errSecSuccess) {
        os_log_error(logger, "rejecting peer: invalid code signature");
        goto cleanup;
    }
    if (SecCodeCopyStaticCode(guest, kSecCSDefaultFlags, &static_guest) != errSecSuccess ||
        !static_guest) {
        goto cleanup;
    }
    if (SecCodeCopySigningInformation(static_guest, kSecCSSigningInformation, &info) !=
            errSecSuccess ||
        !info) {
        goto cleanup;
    }

    id_val = CFDictionaryGetValue(info, kSecCodeInfoIdentifier);
    if (!id_val || CFGetTypeID(id_val) != CFStringGetTypeID() ||
        CFStringCompare((CFStringRef)id_val, CFSTR(ALLOWED_BUNDLE_ID), 0) != kCFCompareEqualTo) {
        os_log_error(logger, "rejecting peer: bundle identifier mismatch");
        goto cleanup;
    }

#ifdef AIRHAND_APPLE_TEAM_ID
    expected_team = CFSTR(AIRHAND_APPLE_TEAM_ID);
    CFRetain(expected_team);
#else
    expected_team = copy_self_team_id();
#endif
    if (expected_team) {
        team_val = CFDictionaryGetValue(info, kSecCodeInfoTeamIdentifier);
        if (!team_val || CFGetTypeID(team_val) != CFStringGetTypeID() ||
            CFStringCompare((CFStringRef)team_val, expected_team, 0) != kCFCompareEqualTo) {
            os_log_error(logger, "rejecting peer: team identifier mismatch");
            goto cleanup;
        }
    }

    ok = true;

cleanup:
    if (expected_team) CFRelease(expected_team);
    if (info) CFRelease(info);
    if (static_guest) CFRelease(static_guest);
    if (guest) CFRelease(guest);
    if (attrs) CFRelease(attrs);
    if (token_data) CFRelease(token_data);
    return ok;
}

static void accept_client(int listener) {
    int fd = accept(listener, NULL, NULL);
    if (fd < 0) return;
    if (!peer_authorized(fd)) {
        close(fd);
        return;
    }
    if (nclients == MAX_CLIENTS) {
        close(fd);
        return;
    }
    prepare_fd(fd);
    int on = 1;
    setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on);
    uid_t uid = (uid_t)-1;
    gid_t gid;
    getpeereid(fd, &uid, &gid);
    os_log_debug(logger, "connection from uid %d", (int)uid);
    clients[nclients++] = (struct client){.fd = fd, .since = now_ms()};
    say(fd, GREETING);
}

static bool serve_client(struct client *c) {
    for (;;) {
        ssize_t n = read(c->fd, c->buf + c->len, sizeof c->buf - c->len);
        if (n == 0) return false;
        if (n < 0) return errno == EAGAIN || errno == EINTR;
        if (c->holds) return false;
        c->len += (size_t)n;
        char *nl = memchr(c->buf, '\n', c->len);
        if (!nl) {
            if (c->len == sizeof c->buf) return false;
            continue;
        }
        *nl = 0;
        if (strcmp(c->buf, "hold") != 0) return false;
        c->len = 0;
        int e = holding ? keep_down() : start_hold();
        if (e == 0) {
            c->holds = true;
            say(c->fd, "ok\n");
        } else {
            char line[32];
            snprintf(line, sizeof line, "error %d\n", e);
            say(c->fd, line);
        }
    }
}

static void on_signal(int sig) {
    (void)sig;
    int saved = errno;
    (void)!write(sig_pipe[1], "x", 1);
    errno = saved;
}

static int listen_at(const char *path) {
    struct sockaddr_un a;
    memset(&a, 0, sizeof a);
    a.sun_family = AF_UNIX;
    if (strlcpy(a.sun_path, path, sizeof a.sun_path) >= sizeof a.sun_path) return -1;
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    unlink(path);
    if (bind(fd, (struct sockaddr *)&a, sizeof a) < 0 || listen(fd, 8) < 0) {
        close(fd);
        return -1;
    }
    return fd;
}

int main(int argc, char **argv) {
    logger = os_log_create("app.airhandplus.awdl", "helper");
    signal(SIGPIPE, SIG_IGN);

    int listeners[MAX_LISTENERS];
    size_t nlisteners = 0;
    const char *own_path = NULL;
    if (argc == 3 && strcmp(argv[1], "--socket") == 0) {
        daemon_mode = false;
        own_path = argv[2];
        int fd = listen_at(own_path);
        if (fd < 0) {
            fprintf(stderr, "can't listen at %s: %s\n", own_path, strerror(errno));
            return 1;
        }
        listeners[nlisteners++] = fd;
    } else if (argc == 1) {
        daemon_mode = true;
        int *fds = NULL;
        size_t n = 0;
        int e = launch_activate_socket("Listeners", &fds, &n);
        if (e != 0) {
            os_log_error(logger, "no socket from launchd: %{public}s", strerror(e));
            return 1;
        }
        for (size_t i = 0; i < n; i++) {
            if (nlisteners < MAX_LISTENERS) {
                listeners[nlisteners++] = fds[i];
            } else {
                close(fds[i]);
            }
        }
        free(fds);
    } else {
        fprintf(stderr, "usage: %s [--socket <path>]\n", argv[0]);
        return 2;
    }
    for (size_t i = 0; i < nlisteners; i++) prepare_fd(listeners[i]);

    ioc_fd = socket(AF_INET, SOCK_DGRAM, 0);
    if (ioc_fd < 0 || pipe(sig_pipe) < 0) {
        os_log_error(logger, "can't set up: %{public}s", strerror(errno));
        return 1;
    }
    prepare_fd(ioc_fd);
    prepare_fd(sig_pipe[0]);
    prepare_fd(sig_pipe[1]);
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = on_signal;
    sigemptyset(&sa.sa_mask);
    sigaction(SIGTERM, &sa, NULL);
    sigaction(SIGINT, &sa, NULL);
    sigaction(SIGHUP, &sa, NULL);

    long long last_activity = now_ms();
    long long last_check = last_activity;
    for (;;) {
        struct pollfd fds[2 + MAX_LISTENERS + MAX_CLIENTS];
        int n = 0;
        fds[n++] = (struct pollfd){.fd = sig_pipe[0], .events = POLLIN};
        int first_listener = n;
        for (size_t i = 0; i < nlisteners; i++) {
            fds[n++] = (struct pollfd){.fd = listeners[i], .events = POLLIN};
        }
        int route_at = -1;
        if (holding && route_fd >= 0) {
            route_at = n;
            fds[n++] = (struct pollfd){.fd = route_fd, .events = POLLIN};
        }
        int first_client = n;
        for (int i = 0; i < nclients; i++) {
            fds[n++] = (struct pollfd){.fd = clients[i].fd, .events = POLLIN};
        }

        long long t = now_ms();
        int timeout;
        if (holding) {
            timeout = (int)(last_check + RECHECK_MS - t);
        } else if (nclients > 0) {
            timeout = 1000;
        } else {
            timeout = (int)(last_activity + IDLE_EXIT_MS - t);
        }
        if (timeout < 0) timeout = 0;

        int ready = poll(fds, (nfds_t)n, timeout);
        if (ready < 0 && errno != EINTR) {
            os_log_error(logger, "poll: %{public}s", strerror(errno));
            break;
        }
        if (ready > 0 && fds[0].revents) break;
        t = now_ms();

        if (ready > 0) {
            for (int i = nclients - 1; i >= 0; i--) {
                short ev = fds[first_client + i].revents;
                if (ev && !serve_client(&clients[i])) drop_client(i);
            }
            for (size_t i = 0; i < nlisteners; i++) {
                if (fds[first_listener + (int)i].revents & POLLIN) accept_client(listeners[i]);
            }
            if (route_at >= 0 && holding && route_fd >= 0 && fds[route_at].revents) {
                drain_route();
                keep_down();
            }
        }
        for (int i = nclients - 1; i >= 0; i--) {
            if (!clients[i].holds && t - clients[i].since >= SILENT_MS) drop_client(i);
        }
        if (holding && t - last_check >= RECHECK_MS) {
            last_check = t;
            keep_down();
        }
        if (nclients > 0 || holding) {
            last_activity = t;
        } else if (t - last_activity >= IDLE_EXIT_MS) {
            break;
        }
    }
    stop_hold();
    if (own_path) unlink(own_path);
    return 0;
}
