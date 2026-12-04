/* SPDX-License-Identifier: MIT */
// Runs one greeter-style PAM transaction from a private configuration directory:
// probe CONFDIR SERVICE USER METHOD PASSWORD
#define _GNU_SOURCE
#include <security/pam_appl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct answers {
    const char *user;
    const char *method;
    const char *password;
};

static int conversation(int count, const struct pam_message **messages,
                        struct pam_response **out, void *data)
{
    const struct answers *answers = data;
    struct pam_response *responses = calloc((size_t)count, sizeof(*responses));
    if (!responses) {
        return PAM_BUF_ERR;
    }
    for (int i = 0; i < count; i++) {
        const char *answer = NULL;
        if (messages[i]->msg_style == PAM_PROMPT_ECHO_OFF) {
            answer = answers->password;
        } else if (messages[i]->msg_style == PAM_PROMPT_ECHO_ON) {
            answer = strcmp(messages[i]->msg, "enzui-greeter-auth-method") ? answers->user
                                                                          : answers->method;
        }
        if (answer && !(responses[i].resp = strdup(answer))) {
            for (int j = 0; j < i; j++) {
                free(responses[j].resp);
            }
            free(responses);
            return PAM_BUF_ERR;
        }
    }
    *out = responses;
    return PAM_SUCCESS;
}

int main(int argc, char **argv)
{
    if (argc != 6) {
        fprintf(stderr, "usage: %s CONFDIR SERVICE USER METHOD PASSWORD\n", argv[0]);
        return 2;
    }
    struct answers answers = {argv[3], argv[4], argv[5]};
    struct pam_conv conv = {conversation, &answers};
    pam_handle_t *pam = NULL;
    int status = pam_start_confdir(argv[2], argv[3], &conv, argv[1], &pam);
    if (status != PAM_SUCCESS) {
        fprintf(stderr, "pam_start_confdir: %d\n", status);
        return 1;
    }
    const char *step = "pam_authenticate";
    status = pam_authenticate(pam, 0);
    if (status == PAM_SUCCESS) {
        step = "pam_acct_mgmt";
        status = pam_acct_mgmt(pam, 0);
    }
    if (status == PAM_SUCCESS) {
        step = "pam_setcred";
        status = pam_setcred(pam, PAM_ESTABLISH_CRED);
    }
    printf("%s: %s\n", step, pam_strerror(pam, status));
    pam_end(pam, status);
    return status == PAM_SUCCESS ? 0 : 1;
}
