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
#define pam_get_item fixture_get_item
#define AUTOMATIC_LOGIN_GRANT grant_path
#define BOOT_ID boot_path
static char grant_path[64], boot_path[64];
#include "../pam_enzimos_keyring_unlock.c"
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

static const void *authtok;
static char handle_storage;
#define HANDLE ((pam_handle_t *)&handle_storage)

int fixture_get_item(const pam_handle_t *pam, int type, const void **item)
{
    assert(pam == HANDLE && type == PAM_AUTHTOK);
    *item = authtok;
    return PAM_SUCCESS;
}

static void write_file(const char *path, const char *text)
{
    FILE *file = fopen(path, "w");
    assert(file && fputs(text, file) >= 0 && fclose(file) == 0);
}

static int signalled, reaped;

int fixture_pidfd_open(pid_t pid, unsigned int flags)
{
    assert(pid == 42 && flags == 0);
    return open("/dev/null", O_RDONLY | O_CLOEXEC);
}

int fixture_poll(struct pollfd *fds, nfds_t count, int timeout)
{
    assert(count == 1 && timeout == TIMEOUT_MS);
    fds[0].revents = 0;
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

    // Automatic login sessions need seat0, a local user class, and the account's UID.
    class = "user";
    type = "tty";
    assert(local_seat(1000));
    assert(!local_seat(1001));
    remote = 1;
    assert(!local_seat(1000));
    remote = 0;
    seat = "seat1";
    assert(!local_seat(1000));
    seat = "seat0";
    class = "greeter";
    assert(!local_seat(1000));
    class = "user";

    // Only a root-owned private grant for this boot and account opens a session once.
    char directory[] = "/tmp/keyring-grant-XXXXXX";
    assert(mkdtemp(directory));
    snprintf(grant_path, sizeof(grant_path), "%s/grant", directory);
    snprintf(boot_path, sizeof(boot_path), "%s/boot_id", directory);
    write_file(boot_path, "0123456789abcdef0123456789abcdef0123\n");
    char grant[256];
    snprintf(grant, sizeof(grant), "1000 owner verifier 0123456789abcdef0123456789abcdef0123\n");
    write_file(grant_path, grant);
    chmod(grant_path, 0600);
    authtok = "typed";
    assert(!automatic_login_granted(HANDLE, &authenticated));
    authtok = NULL;
    // The probe runs unprivileged, so this grant has the wrong owner and stays in place.
    assert(!automatic_login_granted(HANDLE, &authenticated));
    assert(access(grant_path, F_OK) == 0);
    unlink(grant_path);
    assert(!automatic_login_granted(HANDLE, &authenticated));
    unlink(boot_path);
    rmdir(directory);
}
