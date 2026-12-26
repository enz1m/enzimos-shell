/* SPDX-License-Identifier: MIT */
#pragma once
#include "fingerprint-state.h"
#include <errno.h>
#include <systemd/sd-bus.h>

#define ADMIN_DIRECTORY "/var/lib/enzimos-fingerprint-admin"

static inline int admin_preference(const struct fp_account *account)
{
    char path[128], record[384], expected[384];
    snprintf(path, sizeof(path), ADMIN_DIRECTORY "/%lu", (unsigned long)account->uid);
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0)
        return errno == ENOENT ? '0' : -1;
    ssize_t size = fp_owned(fd) ? read(fd, record, sizeof(record)) : -1;
    close(fd);
    int length = snprintf(expected, sizeof(expected), "%s\n%s\n", account->name, account->verifier);
    return size == length && !memcmp(record, expected, (size_t)length) ? '1' : '2';
}

// Only a positive empty answer from every attached reader resets the choice.
// An absent, busy or unreachable reader says nothing about enrollment.
static inline int enrollment(const struct fp_account *account)
{
    sd_bus *bus = NULL;
    sd_bus_message *devices = NULL;
    const char *path;
    int result = -1;
    if (sd_bus_open_system(&bus) < 0 || sd_bus_set_method_call_timeout(bus, 800000) < 0 ||
        sd_bus_call_method(bus, "net.reactivated.Fprint", "/net/reactivated/Fprint/Manager",
            "net.reactivated.Fprint.Manager", "GetDevices", NULL, &devices, "") < 0 ||
        sd_bus_message_enter_container(devices, 'a', "o") <= 0)
        goto done;
    int next;
    while ((next = sd_bus_message_read(devices, "o", &path)) > 0) {
        sd_bus_error error = SD_BUS_ERROR_NULL;
        sd_bus_message *reply = NULL;
        int status = sd_bus_call_method(bus, "net.reactivated.Fprint", path,
            "net.reactivated.Fprint.Device", "ListEnrolledFingers", &error, &reply,
            "s", account->name);
        if (status >= 0 && sd_bus_message_enter_container(reply, 'a', "s") > 0)
            result = sd_bus_message_at_end(reply, 0) > 0 ? 0 : sd_bus_message_skip(reply, "s");
        else
            result = sd_bus_error_has_name(&error, "net.reactivated.Fprint.Error.NoEnrolledPrints") ? 0 : -1;
        sd_bus_error_free(&error);
        sd_bus_message_unref(reply);
        if (result != 0)
            break;
    }
    if (next < 0)
        result = -1;
    if (result == 0) {
        char file[128];
        snprintf(file, sizeof(file), ADMIN_DIRECTORY "/%lu", (unsigned long)account->uid);
        if (unlink(file) && errno != ENOENT)
            result = -1;
    }
done:
    sd_bus_message_unref(devices);
    sd_bus_unref(bus);
    return result;
}
