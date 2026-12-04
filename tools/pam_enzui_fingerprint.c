/* SPDX-License-Identifier: MIT */
#define _GNU_SOURCE
#define PAM_SM_AUTH
#include <fcntl.h>
#include <openssl/sha.h>
#include <pwd.h>
#include <security/pam_ext.h>
#include <security/pam_modules.h>
#include <shadow.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static int opted_in(const char *user)
{
    struct passwd entry;
    struct passwd *found = NULL;
    char buffer[16384];
    if (getpwnam_r(user, &entry, buffer, sizeof(buffer), &found) ||
        !found || entry.pw_uid == 0) {
        return 0;
    }
    uid_t uid = entry.pw_uid;
    struct spwd shadow;
    struct spwd *account = NULL;
    if (getspnam_r(user, &shadow, buffer, sizeof(buffer), &account) ||
        !account || !shadow.sp_pwdp || !*shadow.sp_pwdp ||
        shadow.sp_pwdp[0] == '!' || shadow.sp_pwdp[0] == '*') {
        return 0;
    }
    // A reused UID and name must not inherit fingerprint sign-in from an old account.
    unsigned char digest[SHA256_DIGEST_LENGTH];
    if (!SHA256((const unsigned char *)shadow.sp_pwdp, strlen(shadow.sp_pwdp), digest)) {
        return 0;
    }

    char path[128];
    snprintf(path, sizeof(path), "/var/lib/enzimos-fingerprint-sign-in/%lu",
             (unsigned long)uid);
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0) {
        return 0;
    }
    struct stat status;
    char saved[256];
    ssize_t size = -1;
    if (!fstat(fd, &status) && S_ISREG(status.st_mode) && status.st_uid == 0 &&
        !(status.st_mode & (S_IRWXG | S_IRWXO))) {
        size = read(fd, saved, sizeof(saved));
    }
    close(fd);
    char expected[sizeof(saved)];
    int user_size = snprintf(expected, sizeof(expected), "%s\n", user);
    if (user_size < 0 || (size_t)user_size >= sizeof(expected) - sizeof(digest) * 2 - 1) {
        return 0;
    }
    const char hex[] = "0123456789abcdef";
    for (size_t i = 0; i < sizeof(digest); i++) {
        expected[user_size + i * 2] = hex[digest[i] >> 4];
        expected[user_size + i * 2 + 1] = hex[digest[i] & 15];
    }
    size_t expected_size = (size_t)user_size + sizeof(digest) * 2;
    expected[expected_size++] = '\n';
    return size >= 0 && (size_t)size == expected_size &&
           !memcmp(saved, expected, expected_size);
}

PAM_EXTERN int pam_sm_authenticate(pam_handle_t *pam, int flags, int argc,
                                   const char **argv)
{
    (void)flags;
    (void)argc;
    (void)argv;
    const void *service = NULL;
    const void *remote = NULL;
    const char *user = NULL;
    if (geteuid() != 0 ||
        pam_get_item(pam, PAM_SERVICE, &service) != PAM_SUCCESS ||
        !service || strcmp(service, "enzui-greetd") ||
        pam_get_item(pam, PAM_RHOST, &remote) != PAM_SUCCESS ||
        (remote && *(const char *)remote) ||
        pam_get_user(pam, &user, NULL) != PAM_SUCCESS || !user || !opted_in(user)) {
        return PAM_IGNORE;
    }

    char *choice = NULL;
    int result = pam_prompt(pam, PAM_PROMPT_ECHO_ON, &choice, "%s",
                            "enzui-greeter-auth-method");
    int fingerprint = result == PAM_SUCCESS && choice && !strcmp(choice, "fingerprint");
    free(choice);
    return fingerprint ? PAM_SUCCESS : PAM_IGNORE;
}

PAM_EXTERN int pam_sm_setcred(pam_handle_t *pam, int flags, int argc,
                             const char **argv)
{
    (void)pam;
    (void)flags;
    (void)argc;
    (void)argv;
    return PAM_IGNORE;
}
