/* SPDX-License-Identifier: MIT */
#define _GNU_SOURCE
#include <security/pam_appl.h>
#include <stdlib.h>
#include <sys/socket.h>
#include "fingerprint-state.h"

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
        return 0;
    pam_handle_t *pam = NULL;
    const struct pam_conv conv = {password_conversation, password};
    int result = pam_start("enzimos-lock", user, &conv, &pam);
    if (result != PAM_SUCCESS)
        return 0;
    result = pam_authenticate(pam, PAM_DISALLOW_NULL_AUTHTOK);
    pam_end(pam, result);
    return result == PAM_SUCCESS;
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
    enum fp_status status = FP_NEEDS_PASSWORD;
    if (request[0] == 'P' && length > 1) {
        struct fp_account current;
        if (verify_password(account.name, request + 1) && fp_account(NULL, uid, &current) &&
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
