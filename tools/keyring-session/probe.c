/* SPDX-License-Identifier: MIT */
#define sd_pid_get_session fixture_pid_get_session
#define sd_session_get_uid fixture_session_get_uid
#define sd_session_is_remote fixture_session_is_remote
#define sd_session_get_seat fixture_session_get_seat
#define sd_session_get_type fixture_session_get_type
#define sd_session_get_class fixture_session_get_class
#define pidfd_open fixture_pidfd_open
#define pidfd_send_signal fixture_pidfd_send_signal
#define poll fixture_poll
#define waitpid fixture_waitpid
#include "../pam_enzui_keyring_unlock.c"
#include <assert.h>

static int has_session = 1;
static uid_t owner = 1000;
static int remote;
static const char *seat = "seat0", *type = "wayland", *class = "user";

int fixture_pid_get_session(pid_t pid, char **session)
{
    assert(pid == 0);
    if (!has_session)
        return -ENODATA;
    *session = strdup("session");
    return 0;
}

int fixture_session_get_uid(const char *session, uid_t *uid)
{
    assert(!strcmp(session, "session"));
    *uid = owner;
    return 0;
}

int fixture_session_is_remote(const char *session)
{
    assert(!strcmp(session, "session"));
    return remote;
}

int fixture_session_get_seat(const char *session, char **value)
{
    assert(!strcmp(session, "session"));
    *value = strdup(seat);
    return 0;
}

int fixture_session_get_type(const char *session, char **value)
{
    assert(!strcmp(session, "session"));
    *value = strdup(type);
    return 0;
}

int fixture_session_get_class(const char *session, char **value)
{
    assert(!strcmp(session, "session"));
    if (!class)
        return -ENODATA;
    *value = strdup(class);
    return 0;
}

static int signalled, reaped;

int fixture_pidfd_open(pid_t pid, unsigned int flags)
{
    assert(pid == 42 && flags == 0);
    return open("/dev/null", O_RDONLY | O_CLOEXEC);
}

int fixture_poll(struct pollfd *fds, nfds_t count, int timeout)
{
    assert(fds[0].events == POLLIN && count == 1 && timeout == TIMEOUT_MS);
    return 0;
}

int fixture_pidfd_send_signal(int fd, int sig, siginfo_t *info, unsigned int flags)
{
    assert(fd >= 0 && sig == SIGKILL && info == NULL && flags == 0);
    ++signalled;
    return 0;
}

pid_t fixture_waitpid(pid_t pid, int *status, int options)
{
    assert(pid == 42 && status == NULL && options == WNOHANG);
    ++reaped;
    return 0; // The killed helper is still waiting in the kernel.
}

int main(void)
{
    wait_for_helper(42);
    assert(signalled == 1 && reaped == 1);
    struct verified_account authenticated = {
        .fingerprint = {.uid = 1000, .name = "owner", .verifier = "verifier"},
        .home = "/home/owner:12:34",
    };
    struct verified_account at_session = authenticated;
    assert(same_account(&authenticated, &at_session));
    at_session.fingerprint.uid = 1001;
    assert(!same_account(&authenticated, &at_session));
    at_session = authenticated;
    strcpy(at_session.fingerprint.verifier, "changed");
    assert(!same_account(&authenticated, &at_session));
    at_session = authenticated;
    strcpy(at_session.home, "/home/owner:56:78");
    assert(!same_account(&authenticated, &at_session));

    assert(graphical_seat(1000));
    assert(!graphical_seat(1001));
    has_session = 0;
    assert(!graphical_seat(1000));
    has_session = 1;
    remote = 1;
    assert(!graphical_seat(1000));
    remote = 0;
    seat = "seat1";
    assert(!graphical_seat(1000));
    seat = "seat0";
    type = "tty";
    assert(!graphical_seat(1000));
    type = "x11";
    assert(graphical_seat(1000));
    class = NULL;
    assert(!graphical_seat(1000));
    class = "greeter";
    assert(!graphical_seat(1000));
}
