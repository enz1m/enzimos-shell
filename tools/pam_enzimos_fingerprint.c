/* SPDX-License-Identifier: MIT */
#define _GNU_SOURCE
#define PAM_SM_AUTH
#include <security/pam_modules.h>
#include <stdlib.h>
#include "fingerprint-state.h"

static const char password_transaction;
#define PASSWORD_TRANSACTION "enzui-password-receipt"

PAM_EXTERN int pam_sm_authenticate(pam_handle_t *pam, int flags, int argc,
                                  const char **argv)
{
    (void)flags;
    if (argc != 1)
        return PAM_SERVICE_ERR;
    const int unavailable = !strcmp(argv[0], "record") || !strcmp(argv[0], "mismatch")
        ? PAM_IGNORE : PAM_AUTH_ERR;
    if (geteuid() != 0)
        return unavailable;

    const void *service, *remote;
    const char *user;
    if (pam_get_item(pam, PAM_SERVICE, &service) != PAM_SUCCESS || !service ||
        pam_get_item(pam, PAM_RHOST, &remote) != PAM_SUCCESS ||
        (remote && *(const char *)remote) ||
        pam_get_user(pam, &user, NULL) != PAM_SUCCESS || !user)
        return unavailable;

    if (!strcmp(argv[0], "record"))
        return pam_set_data(pam, PASSWORD_TRANSACTION, (void *)&password_transaction, NULL);
    const int face = !strcmp(service, "enzimos-greeter-face");
    if (!face && strcmp(service, "enzimos-greeter-fingerprint"))
        return unavailable;

    struct fp_account account;
    if (!fp_account(user, 0, &account))
        return unavailable;
    if (!strcmp(argv[0], "mismatch")) {
        fp_receipt(&account, FP_MISMATCH);
        return unavailable;
    }
    if (!(face ? face_uses(&account) & FACE_GREETER : fp_opted_in(&account)) ||
        fp_receipt(&account, FP_STATUS) != FP_READY)
        return unavailable;
    if (!strcmp(argv[0], "confirm"))
        return PAM_SUCCESS;
    if (strcmp(argv[0], "gate"))
        return PAM_IGNORE;

    // greetd uses a separate, single-threaded PAM worker for each transaction.
    return setenv("SYSTEMD_BUS_TIMEOUT", "1500ms", 1) ? PAM_AUTH_ERR : PAM_SUCCESS;
}

PAM_EXTERN int pam_sm_setcred(pam_handle_t *pam, int flags, int argc,
                             const char **argv)
{
    if (argc == 1 && (!strcmp(argv[0], "confirm") || !strcmp(argv[0], "gate")))
        return PAM_SUCCESS;
    if (geteuid() == 0 && (flags & PAM_ESTABLISH_CRED) && argc == 1 &&
        !strcmp(argv[0], "record")) {
        const void *service, *authenticated;
        const char *user;
        struct fp_account account;
        if (pam_get_data(pam, PASSWORD_TRANSACTION, &authenticated) == PAM_SUCCESS &&
            authenticated == &password_transaction &&
            pam_get_item(pam, PAM_SERVICE, &service) == PAM_SUCCESS && service &&
            (!strcmp(service, "enzimos-greeter") || !strcmp(service, "enzimos-greeter-fingerprint")) &&
            pam_get_user(pam, &user, NULL) == PAM_SUCCESS && user &&
            fp_account(user, 0, &account))
            fp_receipt(&account, FP_PASSWORD);
    }
    return PAM_IGNORE;
}
