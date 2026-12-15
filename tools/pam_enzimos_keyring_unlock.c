/* SPDX-License-Identifier: MIT */
#define _GNU_SOURCE
#define PAM_SM_AUTH
#define PAM_SM_SESSION
#include <errno.h>
#include <poll.h>
#include <security/pam_modules.h>
#include <signal.h>
#include <stdlib.h>
#include <sys/pidfd.h>
#include <sys/wait.h>
#include <systemd/sd-login.h>
#include "fingerprint-state.h"

#define HELPER "/usr/lib/enzimos-native/enzimos-keyring-unlock"
#define PROTOCOL "/usr/lib/oo7-enzimos/tpm-login-credential-v5"
#define PASSWORD_SERVICE "enzimos-greeter"
#define FINGERPRINT_SERVICE "enzimos-greeter-fingerprint"
#define FACE_SERVICE "enzimos-greeter-face"
#define BEGUN "enzui-keyring-account"
#define CAPTURED "enzui-keyring-captured"
#define MATCHED "enzui-keyring-fingerprint-confirmed"
#ifndef AUTOMATIC_LOGIN_GRANT
#define AUTOMATIC_LOGIN_GRANT "/run/enzimos-automatic-login/grant"
#endif
#ifndef BOOT_ID
#define BOOT_ID "/proc/sys/kernel/random/boot_id"
#endif
#define MAX_PASSWORD 1024
#define TIMEOUT_MS 18000

struct verified_account {
    struct fp_account fingerprint;
    char home[4160];
};

struct captured {
    struct verified_account account;
    size_t size;
    char password[MAX_PASSWORD];
};

static void free_data(pam_handle_t *pam, void *data, int status)
{
    (void)pam;
    (void)status;
    free(data);
}

static void free_secret(pam_handle_t *pam, void *data, int status)
{
    if (data)
        explicit_bzero(data, sizeof(struct captured));
    free_data(pam, data, status);
}

static int home_identity(struct verified_account *account)
{
    struct passwd entry, *found;
    char buffer[16384];
    struct statx info;
    if (getpwnam_r(account->fingerprint.name, &entry, buffer, sizeof(buffer), &found) ||
        !found || entry.pw_uid != account->fingerprint.uid ||
        statx(AT_FDCWD, entry.pw_dir, AT_SYMLINK_NOFOLLOW, STATX_BASIC_STATS | STATX_BTIME, &info) ||
        !S_ISDIR(info.stx_mode) || info.stx_uid != account->fingerprint.uid)
        return 0;
    uint64_t generation = 0;
    if ((info.stx_mask & STATX_BTIME) && info.stx_btime.tv_sec >= 0)
        generation = (uint64_t)info.stx_btime.tv_sec * 1000000000 + info.stx_btime.tv_nsec;
    int length = snprintf(account->home, sizeof(account->home), "%s:%llu:%llu", entry.pw_dir,
                          (unsigned long long)info.stx_ino, (unsigned long long)generation);
    return length > 0 && (size_t)length < sizeof(account->home);
}

// Fingerprint delivery needs the fingerprint opt-in. Password sealing and
// automatic login rely on keyring consent and their own grants.
static int local_account(pam_handle_t *pam, const char *service, struct verified_account *account)
{
    const void *current, *remote;
    const char *user;
    if (geteuid() != 0 ||
        pam_get_item(pam, PAM_SERVICE, &current) != PAM_SUCCESS || !current ||
        strcmp(current, service) ||
        pam_get_item(pam, PAM_RHOST, &remote) != PAM_SUCCESS ||
        (remote && *(const char *)remote) ||
        pam_get_user(pam, &user, NULL) != PAM_SUCCESS || !user ||
        !strcmp(user, "greeter"))
        return 0;
    return fp_account(user, 0, &account->fingerprint) &&
           (strcmp(service, FINGERPRINT_SERVICE) || fp_opted_in(&account->fingerprint)) &&
           (strcmp(service, FACE_SERVICE) || face_uses(&account->fingerprint) & FACE_GREETER) &&
           access(PROTOCOL, R_OK) == 0 && access(HELPER, X_OK) == 0 && home_identity(account);
}

static int same_account(const struct verified_account *left, const struct verified_account *right)
{
    return left->fingerprint.uid == right->fingerprint.uid &&
           !strcmp(left->fingerprint.name, right->fingerprint.name) &&
           !strcmp(left->fingerprint.verifier, right->fingerprint.verifier) &&
           !strcmp(left->home, right->home);
}

static int graphical_seat(uid_t uid)
{
    char *session = NULL, *type = NULL, *seat = NULL, *class = NULL;
    uid_t owner;
    int allowed = sd_pid_get_session(0, &session) >= 0 &&
                  sd_session_get_uid(session, &owner) >= 0 && owner == uid &&
                  sd_session_is_remote(session) == 0 &&
                  sd_session_get_seat(session, &seat) >= 0 && !strcmp(seat, "seat0") &&
                  sd_session_get_type(session, &type) >= 0 &&
                  (!strcmp(type, "wayland") || !strcmp(type, "x11")) &&
                  sd_session_get_class(session, &class) >= 0 && !strcmp(class, "user");
    free(class);
    free(seat);
    free(type);
    free(session);
    return allowed;
}

// Automatic login opens the session without authentication. Its sessions are
// local seat0 sessions of class user; the type follows the session command.
static int local_seat(uid_t uid)
{
    char *session = NULL, *seat = NULL, *class = NULL;
    uid_t owner;
    int allowed = sd_pid_get_session(0, &session) >= 0 &&
                  sd_session_get_uid(session, &owner) >= 0 && owner == uid &&
                  sd_session_is_remote(session) == 0 &&
                  sd_session_get_seat(session, &seat) >= 0 && !strcmp(seat, "seat0") &&
                  sd_session_get_class(session, &class) >= 0 && !strcmp(class, "user");
    free(class);
    free(seat);
    free(session);
    return allowed;
}

// The boot-time greetd configuration grants one unauthenticated session after
// the native policy verified that the TPM alone unlocked the disk this boot.
static int automatic_login_granted(pam_handle_t *pam, const struct verified_account *account)
{
    const void *token = NULL;
    char grant[512], boot[64], name[256], verifier[sizeof(account->fingerprint.verifier)];
    char boot_id[37];
    unsigned long uid;
    if (pam_get_item(pam, PAM_AUTHTOK, &token) != PAM_SUCCESS || token)
        return 0;
    int fd = open(BOOT_ID, O_RDONLY | O_CLOEXEC);
    ssize_t size = fd >= 0 ? read(fd, boot, sizeof(boot) - 1) : -1;
    if (fd >= 0)
        close(fd);
    if (size < 36)
        return 0;
    boot[36] = '\0';
    fd = open(AUTOMATIC_LOGIN_GRANT, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0)
        return 0;
    size = fp_owned(fd) ? read(fd, grant, sizeof(grant) - 1) : -1;
    close(fd);
    if (size <= 0)
        return 0;
    grant[size] = '\0';
    if (sscanf(grant, "%lu %255s %64s %36s", &uid, name, verifier, boot_id) != 4 ||
        uid != (unsigned long)account->fingerprint.uid || strcmp(name, account->fingerprint.name) ||
        strcmp(verifier, account->fingerprint.verifier) || strcmp(boot_id, boot))
        return 0;
    // One grant opens one session; later sessions of this boot sign in normally.
    return unlink(AUTOMATIC_LOGIN_GRANT) == 0;
}

static int consent_exists(uid_t uid)
{
    char path[128];
    struct stat status;
    snprintf(path, sizeof(path), "/var/lib/enzimos-keyring-unlock/consent/%lu", (unsigned long)uid);
    return !lstat(path, &status) && S_ISREG(status.st_mode) && status.st_uid == 0 &&
           !(status.st_mode & 077);
}

static void wait_for_helper(pid_t pid)
{
    int pidfd = pidfd_open(pid, 0);
    if (pidfd >= 0) {
        struct pollfd ready = {pidfd, POLLIN, 0};
        if (poll(&ready, 1, TIMEOUT_MS) <= 0)
            pidfd_send_signal(pidfd, SIGKILL, NULL, 0);
        close(pidfd);
    } else {
        kill(pid, SIGKILL);
    }
    // If exit is still pending, the PAM worker's exit leaves reaping to the
    // service manager. A task in an uninterruptible wait can outlive SIGKILL.
    (void)waitpid(pid, NULL, WNOHANG);
}

static void request(const struct verified_account *account, const char *action,
                    const void *input, size_t size)
{
    char number[16];
    snprintf(number, sizeof(number), "%lu", (unsigned long)account->fingerprint.uid);
    char *const argv[] = {HELPER, (char *)action, "--uid", number, NULL};
    char *const envp[] = {"PATH=/usr/bin", "LANG=C.UTF-8", NULL};
    int channel[2];
    if (pipe2(channel, O_CLOEXEC | O_NONBLOCK))
        return;
    size_t home_length = strlen(account->home) + 1;
    if (write(channel[1], account->fingerprint.verifier,
              sizeof(account->fingerprint.verifier)) != sizeof(account->fingerprint.verifier) ||
        write(channel[1], account->home, home_length) != (ssize_t)home_length ||
        (size && write(channel[1], input, size) != (ssize_t)size)) {
        close(channel[0]);
        close(channel[1]);
        return;
    }
    close(channel[1]);
    pid_t pid = fork();
    if (pid == 0) {
        sigset_t empty;
        sigemptyset(&empty);
        sigprocmask(SIG_SETMASK, &empty, NULL);
        int null = open("/dev/null", O_WRONLY | O_CLOEXEC);
        if (null < 0 || dup2(channel[0], STDIN_FILENO) < 0 ||
            dup2(null, STDOUT_FILENO) < 0 || dup2(null, STDERR_FILENO) < 0)
            _exit(127);
        closefrom(STDERR_FILENO + 1);
        execve(HELPER, argv, envp);
        _exit(127);
    }
    close(channel[0]);
    if (pid < 0)
        return;
    wait_for_helper(pid);
}

static void remember_account(pam_handle_t *pam, const char *key,
                             const struct verified_account *account)
{
    struct verified_account *copy = malloc(sizeof(*copy));
    if (copy) {
        *copy = *account;
        if (pam_set_data(pam, key, copy, free_data) != PAM_SUCCESS)
            free(copy);
    }
}

PAM_EXTERN int pam_sm_authenticate(pam_handle_t *pam, int flags, int argc, const char **argv)
{
    (void)flags;
    struct verified_account account;
    if (argc != 1)
        return PAM_IGNORE;
    if (!strcmp(argv[0], "confirm") && (local_account(pam, FINGERPRINT_SERVICE, &account) ||
                                         local_account(pam, FACE_SERVICE, &account))) {
        remember_account(pam, MATCHED, &account);
        return PAM_IGNORE;
    }
    if (!local_account(pam, PASSWORD_SERVICE, &account) || !consent_exists(account.fingerprint.uid))
        return PAM_IGNORE;
    if (!strcmp(argv[0], "begin")) {
        remember_account(pam, BEGUN, &account);
        return PAM_IGNORE;
    }

    const void *token, *started;
    if (strcmp(argv[0], "capture") ||
        pam_get_data(pam, BEGUN, &started) != PAM_SUCCESS || !started ||
        !same_account(&account, started) ||
        pam_get_item(pam, PAM_AUTHTOK, &token) != PAM_SUCCESS || !token)
        return PAM_IGNORE;
    size_t size = strlen(token);
    if (!size || size > MAX_PASSWORD)
        return PAM_IGNORE;
    struct captured *capture = calloc(1, sizeof(*capture));
    if (capture) {
        capture->account = account;
        capture->size = size;
        memcpy(capture->password, token, size);
        if (pam_set_data(pam, CAPTURED, capture, free_secret) != PAM_SUCCESS)
            free_secret(pam, capture, 0);
    }
    return PAM_IGNORE;
}

PAM_EXTERN int pam_sm_setcred(pam_handle_t *pam, int flags, int argc, const char **argv)
{
    (void)pam;
    (void)flags;
    (void)argc;
    (void)argv;
    return PAM_IGNORE;
}

PAM_EXTERN int pam_sm_open_session(pam_handle_t *pam, int flags, int argc, const char **argv)
{
    (void)flags;
    struct verified_account account;
    const void *data;
    if (argc != 1)
        return PAM_IGNORE;
    if (!strcmp(argv[0], "unseal") &&
        pam_get_data(pam, MATCHED, &data) == PAM_SUCCESS && data &&
        (local_account(pam, FINGERPRINT_SERVICE, &account) ||
         local_account(pam, FACE_SERVICE, &account)) &&
        same_account(&account, data) && consent_exists(account.fingerprint.uid) && graphical_seat(account.fingerprint.uid)) {
        request(&account, "deliver", NULL, 0);
    } else if (!strcmp(argv[0], "seal") &&
               local_account(pam, PASSWORD_SERVICE, &account) &&
               pam_get_data(pam, CAPTURED, &data) == PAM_SUCCESS && data &&
               same_account(&account, &((const struct captured *)data)->account) &&
               graphical_seat(account.fingerprint.uid)) {
        const struct captured *capture = data;
        pid_t child = fork();
        if (child == 0) {
            closefrom(STDERR_FILENO + 1);
            request(&capture->account, "enroll", capture->password, capture->size);
            _exit(0);
        }
        pam_set_data(pam, CAPTURED, NULL, NULL);
    } else if (!strcmp(argv[0], "seal") && local_account(pam, PASSWORD_SERVICE, &account) &&
               consent_exists(account.fingerprint.uid) && local_seat(account.fingerprint.uid) &&
               automatic_login_granted(pam, &account)) {
        // The same session line serves automatic login, which has no password to seal.
        request(&account, "deliver", NULL, 0);
    }
    return PAM_IGNORE;
}

PAM_EXTERN int pam_sm_close_session(pam_handle_t *pam, int flags, int argc, const char **argv)
{
    (void)flags;
    (void)pam;
    (void)argc;
    (void)argv;
    return PAM_IGNORE;
}
