/* SPDX-License-Identifier: MIT */
#pragma once

#include <fcntl.h>
#include <openssl/sha.h>
#include <pwd.h>
#include <shadow.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define STATE_DIRECTORY "/run/enzimos-fingerprint"
#define PREF_DIRECTORY "/var/lib/enzimos-fingerprint-sign-in"
#define MAX_MISMATCHES 3

struct fp_account {
    uid_t uid;
    char name[256];
    char verifier[SHA256_DIGEST_LENGTH * 2 + 1];
};

static inline int fp_account(const char *name, uid_t uid, struct fp_account *account)
{
    struct passwd entry, *found;
    char buffer[16384];
    int error = name ? getpwnam_r(name, &entry, buffer, sizeof(buffer), &found)
                     : getpwuid_r(uid, &entry, buffer, sizeof(buffer), &found);
    if (error || !found || !entry.pw_uid || strlen(entry.pw_name) >= sizeof(account->name))
        return 0;
    account->uid = entry.pw_uid;
    strcpy(account->name, entry.pw_name);

    struct spwd shadow, *record;
    if (getspnam_r(account->name, &shadow, buffer, sizeof(buffer), &record) ||
        !record || !shadow.sp_pwdp || !*shadow.sp_pwdp ||
        shadow.sp_pwdp[0] == '!' || shadow.sp_pwdp[0] == '*')
        return 0;
    unsigned char digest[SHA256_DIGEST_LENGTH];
    if (!SHA256((const unsigned char *)shadow.sp_pwdp, strlen(shadow.sp_pwdp), digest))
        return 0;
    const char hex[] = "0123456789abcdef";
    for (size_t i = 0; i < sizeof(digest); i++) {
        account->verifier[i * 2] = hex[digest[i] >> 4];
        account->verifier[i * 2 + 1] = hex[digest[i] & 15];
    }
    account->verifier[sizeof(digest) * 2] = '\0';
    return 1;
}

static inline int fp_owned(int fd)
{
    struct stat status;
    return !fstat(fd, &status) && S_ISREG(status.st_mode) && status.st_uid == 0 &&
           !(status.st_mode & (S_IRWXG | S_IRWXO));
}

static inline int fp_opted_in(const struct fp_account *account)
{
    char path[128], record[384], expected[384];
    snprintf(path, sizeof(path), PREF_DIRECTORY "/%lu", (unsigned long)account->uid);
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0)
        return 0;
    ssize_t size = fp_owned(fd) ? read(fd, record, sizeof(record)) : -1;
    close(fd);
    int length = snprintf(expected, sizeof(expected), "%s\n%s\n",
                          account->name, account->verifier);
    return size == length && !memcmp(record, expected, (size_t)length);
}

// Face unlock opt-in: "NAME\nVERIFIER\nUSES\n", where USES lists "lock" and "greeter".
// A password change invalidates it as it does the fingerprint sign-in opt-in.
#define FACE_DIRECTORY "/var/lib/enzimos-face-unlock"
enum face_use { FACE_ENABLED = 1, FACE_LOCK = 2, FACE_GREETER = 4 };

static inline int face_uses(const struct fp_account *account)
{
    char path[128], record[512], expected[384];
    snprintf(path, sizeof(path), FACE_DIRECTORY "/%lu", (unsigned long)account->uid);
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0)
        return 0;
    ssize_t size = fp_owned(fd) ? read(fd, record, sizeof(record) - 1) : -1;
    close(fd);
    int length = snprintf(expected, sizeof(expected), "%s\n%s\n",
                          account->name, account->verifier);
    if (size <= length || memcmp(record, expected, (size_t)length) || record[size - 1] != '\n')
        return 0;
    record[size - 1] = '\0';
    int uses = FACE_ENABLED;
    for (char *save = NULL, *word = strtok_r(record + length, " ", &save); word;
         word = strtok_r(NULL, " ", &save)) {
        if (!strcmp(word, "lock"))
            uses |= FACE_LOCK;
        else if (!strcmp(word, "greeter"))
            uses |= FACE_GREETER;
        else if (strcmp(word, "on"))
            return 0;
    }
    return uses;
}

enum fp_operation { FP_STATUS, FP_PASSWORD, FP_MISMATCH };
enum fp_status { FP_NEEDS_PASSWORD, FP_READY, FP_LOCKED_OUT };

static inline enum fp_status fp_receipt(const struct fp_account *account,
                                       enum fp_operation operation)
{
    struct timespec now;
    if (clock_gettime(CLOCK_BOOTTIME, &now))
        return FP_NEEDS_PASSWORD;
    char path[128], bytes[384];
    snprintf(path, sizeof(path), STATE_DIRECTORY "/%lu", (unsigned long)account->uid);
    int flags = O_RDWR | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK;
    if (operation == FP_PASSWORD)
        flags |= O_CREAT;
    int fd = open(path, flags, 0600);
    if (fd < 0)
        return FP_NEEDS_PASSWORD;
    enum fp_status status = FP_NEEDS_PASSWORD;
    if (!fp_owned(fd) || flock(fd, LOCK_EX))
        goto done;

    unsigned long long recorded;
    unsigned count;
    char name[256], verifier[sizeof(account->verifier)];
    ssize_t size = read(fd, bytes, sizeof(bytes) - 1);
    int fresh = 0;
    if (size > 0) {
        bytes[size] = '\0';
        fresh = sscanf(bytes, "%llu %u %255s %64s", &recorded, &count, name, verifier) == 4 &&
                recorded <= (unsigned long long)now.tv_sec &&
                (unsigned long long)now.tv_sec - recorded < 48 * 60 * 60 &&
                !strcmp(name, account->name) && !strcmp(verifier, account->verifier);
    }
    if (operation == FP_PASSWORD) {
        recorded = (unsigned long long)now.tv_sec;
        count = 0;
    } else if (!fresh) {
        goto done;
    } else if (operation == FP_MISMATCH && count < MAX_MISMATCHES) {
        count++;
    }

    if (operation != FP_STATUS) {
        int length = snprintf(bytes, sizeof(bytes), "%llu %u %s %s\n", recorded, count,
                              account->name, account->verifier);
        if (ftruncate(fd, 0) || pwrite(fd, bytes, (size_t)length, 0) != length)
            goto done;
    }
    status = count >= MAX_MISMATCHES ? FP_LOCKED_OUT : FP_READY;
done:
    close(fd);
    return status;
}
