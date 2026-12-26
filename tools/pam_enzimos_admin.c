/* SPDX-License-Identifier: MIT */
#define _GNU_SOURCE
#define PAM_SM_AUTH
#include <security/pam_modules.h>
#include <security/pam_ext.h>
#include <stdlib.h>
#include <poll.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <systemd/sd-bus.h>
#include <systemd/sd-login.h>
#include "admin-fingerprint.h"

static int unlocked(const char *session)
{
    sd_bus *bus = NULL;
    sd_bus_message *reply = NULL;
    const char *path;
    int locked = 1;
    int ok = sd_bus_open_system(&bus) >= 0 &&
        sd_bus_set_method_call_timeout(bus, 1500000) >= 0 &&
        sd_bus_call_method(bus, "org.freedesktop.login1", "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager", "GetSession", NULL, &reply, "s", session) >= 0 &&
        sd_bus_message_read(reply, "o", &path) > 0 &&
        sd_bus_get_property_trivial(bus, "org.freedesktop.login1", path,
            "org.freedesktop.login1.Session", "LockedHint", NULL, 'b', &locked) >= 0 && !locked;
    sd_bus_message_unref(reply);
    sd_bus_unref(bus);
    return ok;
}

static int absent(const char *pattern, uid_t uid)
{
    struct stat status;
    char path[128];
    snprintf(path, sizeof(path), pattern, (unsigned long)uid);
    return lstat(path, &status) < 0 && errno == ENOENT;
}

static int scan_socket(void)
{
    // An abstract peer name selects a conversation, never an identity or permission.
    static const char tag[] = "\0enzimos-fingerprint-";
    struct sockaddr_un address = {0};
    socklen_t length = sizeof(address);
    if (getuid() || geteuid() || getpeername(0, (struct sockaddr *)&address, &length) ||
        address.sun_family != AF_UNIX || memcmp(address.sun_path, tag, sizeof(tag) - 1))
        return 0;
    return 1;
}

// The installed desktop runs in a user unit outside the login scope.
// Resolve its display only for the live, installed client in that unit.
static int desktop_session(int pidfd, const struct ucred *peer, char **session)
{
    static const char prefix[] = "enzui-platform-desktop-";
    char path[64], *unit = NULL;
    struct stat client, installed;
    struct pollfd live = {.fd = pidfd, .events = POLLIN};
    uid_t owner;
    snprintf(path, sizeof(path), "/proc/%ld/exe", (long)peer->pid);
    int ok = sd_pidfd_get_owner_uid(pidfd, &owner) >= 0 && owner == peer->uid &&
        sd_pidfd_get_user_unit(pidfd, &unit) >= 0 &&
        !strncmp(unit, prefix, sizeof(prefix) - 1) &&
        strspn(unit + sizeof(prefix) - 1, "0123456789abcdef") == 16 &&
        !strcmp(unit + sizeof(prefix) - 1 + 16, ".service") &&
        !stat(path, &client) &&
        !stat("/usr/lib/enzimos-desktop/bin/enzimos-polkit-agent-service", &installed) &&
        installed.st_uid == 0 && !(installed.st_mode & 0022) &&
        client.st_dev == installed.st_dev && client.st_ino == installed.st_ino &&
        poll(&live, 1, 0) == 0 && sd_uid_get_display(owner, session) >= 0;
    free(unit);
    return ok;
}

// A per-user service cannot identify which of several logins owns a prompt.
static int unambiguous_login(uid_t uid, const char *display)
{
    char **sessions = NULL;
    int count = sd_uid_get_sessions(uid, 0, &sessions);
    int ok = count > 0, found = 0;
    for (int i = 0; i < count; ++i) {
        char *type = NULL;
        if (sd_session_is_remote(sessions[i]) != 0 ||
            sd_session_get_type(sessions[i], &type) < 0) {
            ok = 0;
        } else if (!strcmp(type, "wayland") || !strcmp(type, "x11") || !strcmp(type, "mir")) {
            if (found || strcmp(sessions[i], display))
                ok = 0;
            found = 1;
        }
        free(type);
        free(sessions[i]);
    }
    free(sessions);
    return ok && found;
}

static int eligible(pam_handle_t *pam)
{
    struct ucred peer;
    socklen_t length = sizeof(peer);
    const char *name;
    struct fp_account account;
    if (getsockopt(0, SOL_SOCKET, SO_PEERCRED, &peer, &length) ||
        pam_get_user(pam, &name, NULL) != PAM_SUCCESS || !name ||
        !fp_account(name, 0, &account) || account.uid != peer.uid ||
        admin_preference(&account) != '1' || enrollment(&account) != 1)
        return 0;
    int pidfd;
    length = sizeof(pidfd);
    if (getsockopt(0, SOL_SOCKET, SO_PEERPIDFD, &pidfd, &length))
        return 0;
    char *session = NULL, *type = NULL, *seat = NULL, *class = NULL;
    uid_t owner;
    int ok = desktop_session(pidfd, &peer, &session) &&
        sd_session_get_uid(session, &owner) >= 0 && owner == peer.uid &&
        unambiguous_login(owner, session) && sd_session_is_active(session) > 0 &&
        sd_session_get_seat(session, &seat) >= 0 && !strcmp(seat, "seat0") &&
        sd_session_get_type(session, &type) >= 0 && !strcmp(type, "wayland") &&
        sd_session_get_class(session, &class) >= 0 && !strcmp(class, "user") &&
        unlocked(session) &&
        absent("/run/enzimos-remote/sharing/%lu/grant.json", owner) &&
        absent("/run/enzimos-compositor-grants/enzimos-desktop-sharing@%lu.grant", owner);
    free(session);
    free(type);
    free(seat);
    free(class);
    close(pidfd);
    return ok;
}

PAM_EXTERN int pam_sm_authenticate(pam_handle_t *pam, int flags, int argc, const char **argv)
{
    (void)flags;
    if (!scan_socket())
        return PAM_IGNORE;
    if (argc != 1)
        return PAM_PERM_DENIED;
    if (!strcmp(argv[0], "gate"))
        return pam_info(pam, "enzimos-fingerprint-gate") == PAM_SUCCESS && eligible(pam)
            ? PAM_SUCCESS : PAM_PERM_DENIED;
    // A disconnected or superseded scan must not complete a still-live cookie.
    char *reply = NULL;
    int ok = !strcmp(argv[0], "confirm") &&
        pam_prompt(pam, PAM_PROMPT_ECHO_ON, &reply, "enzimos-confirm-fingerprint") == PAM_SUCCESS &&
        reply && !strcmp(reply, "continue") && eligible(pam);
    free(reply);
    return ok ? PAM_SUCCESS : PAM_AUTH_ERR;
}

PAM_EXTERN int pam_sm_setcred(pam_handle_t *pam, int flags, int argc, const char **argv)
{
    (void)pam;
    (void)flags;
    (void)argc;
    (void)argv;
    return PAM_IGNORE;
}
