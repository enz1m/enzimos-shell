/* SPDX-License-Identifier: MIT */
#define _GNU_SOURCE
#include <security/pam_appl.h>
#include <stdlib.h>
#include <dlfcn.h>
#include <sys/socket.h>
#include "admin-fingerprint.h"

static int password_conversation(int count, const struct pam_message **messages,
                                 struct pam_response **responses, void *data)
{
    if (count < 1 || count > PAM_MAX_NUM_MSG)
        return PAM_CONV_ERR;
    struct pam_response *reply = calloc((size_t)count, sizeof(*reply));
    if (!reply)
        return PAM_BUF_ERR;
    for (int i = 0; i < count; i++) {
        switch (messages[i]->msg_style) {
        case PAM_PROMPT_ECHO_OFF:
            reply[i].resp = strdup(data);
            if (!reply[i].resp)
                goto fail;
            break;
        case PAM_TEXT_INFO:
        case PAM_ERROR_MSG:
            break;
        default:
            goto fail;
        }
    }
    *responses = reply;
    return PAM_SUCCESS;
fail:
    for (int i = 0; i < count; i++)
        free(reply[i].resp);
    free(reply);
    return PAM_CONV_ERR;
}

static int verify_password(const char *user, char *password)
{
    if (!*password)
        return PAM_AUTH_ERR;
    pam_handle_t *pam = NULL;
    const struct pam_conv conv = {password_conversation, password};
    int result = pam_start("enzimos-lock", user, &conv, &pam);
    if (result != PAM_SUCCESS)
        return result;
    result = pam_authenticate(pam, PAM_DISALLOW_NULL_AUTHTOK);
    pam_end(pam, result);
    return result;
}

static int save_admin(const struct fp_account *account, int enabled)
{
    if (mkdir(ADMIN_DIRECTORY, 0700) && errno != EEXIST)
        return 0;
    char path[128], temporary[] = ADMIN_DIRECTORY "/.choice.XXXXXX";
    snprintf(path, sizeof(path), ADMIN_DIRECTORY "/%lu", (unsigned long)account->uid);
    int fd = mkstemp(temporary);
    if (fd < 0)
        return 0;
    int ok = dprintf(fd, "%s\n%s\n", account->name, enabled ? account->verifier : "off") > 0;
    if (close(fd) || !ok || rename(temporary, path)) {
        unlink(temporary);
        return 0;
    }
    return 1;
}

int main(void)
{
    struct ucred peer;
    socklen_t size = sizeof(peer);
    if (geteuid() || getsockopt(STDIN_FILENO, SOL_SOCKET, SO_PEERCRED, &peer, &size))
        return 1;

    char request[1026];
    size_t length = 0;
    while (length < sizeof(request)) {
        ssize_t got = read(STDIN_FILENO, request + length, sizeof(request) - length);
        if (got < 0)
            return 1;
        if (!got)
            break;
        length += (size_t)got;
    }
    if (length == 0 || length == sizeof(request) || memchr(request, '\0', length))
        return 1;
    request[length] = '\0';

    uid_t uid = peer.uid;
    if ((request[0] == 'G' || request[0] == 'H') && length > 1) {
        struct passwd *greeter = getpwnam("greeter");
        if (!greeter || greeter->pw_uid != peer.uid)
            return 1;
        char *end;
        unsigned long value = strtoul(request + 1, &end, 10);
        if (*end || !value || (uid_t)value != value)
            return 1;
        uid = (uid_t)value;
    }
    struct fp_account account;
    if (!fp_account(NULL, uid, &account))
        return 1;
    if (request[0] == 'R' && length == 1) {
        // The saved choice alone, without asking the reader.
        int value = admin_preference(&account);
        return value < 0 || fputc(value, stdout) == EOF;
    }
    if (request[0] == 'Q' && length == 1) {
        // Resolve dependencies in this short-lived process before opening a scan conversation.
        void *module = dlopen("/usr/lib/enzimos-desktop/pam_enzimos_admin.so", RTLD_NOW | RTLD_LOCAL);
        if (!module || !dlsym(module, "pam_sm_authenticate") || !dlsym(module, "pam_sm_setcred"))
            return 1;
        dlclose(module);
        int value = admin_preference(&account);
        if (value > '0' && enrollment(&account) == 0)
            value = '0';
        return value < 0 || fputc(value, stdout) == EOF;
    }
    if (request[0] == 'D' && length == 1) {
        if (enrollment(&account) != 1)
            return 1;
        if (mkdir(ADMIN_DIRECTORY, 0700) && errno != EEXIST)
            return 1;
        char path[128];
        snprintf(path, sizeof(path), ADMIN_DIRECTORY "/%lu", (unsigned long)uid);
        // Never overwrite a choice made in Settings while the notification was posted.
        int fd = open(path, O_WRONLY | O_CLOEXEC | O_CREAT | O_EXCL, 0600);
        if (fd < 0)
            return 1;
        close(fd);
        return fputc('1', stdout) == EOF;
    }
    if ((request[0] == 'Y' && length > 1) || (request[0] == 'N' && length == 1)) {
        struct fp_account current;
        int enable = request[0] == 'Y';
        int password = enable ? verify_password(account.name, request + 1) : PAM_SUCCESS;
        int ok = password == PAM_SUCCESS && (!enable || enrollment(&account) == 1) &&
            fp_account(NULL, uid, &current) && !strcmp(account.name, current.name) &&
            !strcmp(account.verifier, current.verifier) && save_admin(&account, enable);
        explicit_bzero(request, sizeof(request));
        // Only a refused password answers 2.
        return fputc(ok ? '1' : password == PAM_AUTH_ERR ? '2' : '0', stdout) == EOF;
    }
    enum fp_status status = FP_NEEDS_PASSWORD;
    if (request[0] == 'P' && length > 1) {
        struct fp_account current;
        if (verify_password(account.name, request + 1) == PAM_SUCCESS && fp_account(NULL, uid, &current) &&
            !strcmp(account.name, current.name) && !strcmp(account.verifier, current.verifier))
            status = fp_receipt(&current, FP_PASSWORD);
    } else if (request[0] == 'O' && length == 1) {
        status = fp_opted_in(&account) ? FP_READY : FP_NEEDS_PASSWORD;
    } else if (request[0] == 'G' && fp_opted_in(&account)) {
        status = fp_receipt(&account, FP_STATUS);
    } else if (request[0] == 'H' && (face_uses(&account) & FACE_GREETER)) {
        status = fp_receipt(&account, FP_STATUS);
    } else if (request[0] == 'A' && length == 1) {
        // The face unlock uses, as a digit: enabled 1, lock screen 2, sign-in screen 4.
        explicit_bzero(request, sizeof(request));
        return fputc('0' + face_uses(&account), stdout) == EOF;
    } else if (request[0] == 'S' && length == 1) {
        status = fp_receipt(&account, FP_STATUS);
    } else if (request[0] == 'F' && length == 1) {
        status = fp_receipt(&account, FP_MISMATCH);
    }
    explicit_bzero(request, sizeof(request));
    return fputc('0' + status, stdout) == EOF;
}
