/* SPDX-License-Identifier: MIT */
// Finds the infrared camera for face unlock and streams a small preview of it.
//
//   enzimos-face-camera find            print the first USB camera node offering GREY frames
//   enzimos-face-camera preview DEVICE  write "W H\n", then 8-bit frames of W x H pixels
//
// The emitter of most infrared cameras lights every other pair of frames, so the preview
// writes the brightest frame of every four. It stops after two minutes or when the reader
// goes away.
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <linux/videodev2.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define BUFFERS 4
#define SCALE 4
#define GROUP 4
#define LIMIT_SECONDS 120

static int retry_ioctl(int fd, unsigned long request, void *arg)
{
    int result;
    do {
        result = ioctl(fd, request, arg);
    } while (result < 0 && errno == EINTR);
    return result;
}

static int uvc_node(const char *name)
{
    char path[PATH_MAX], target[PATH_MAX];
    snprintf(path, sizeof(path), "/sys/class/video4linux/%s/device/driver", name);
    ssize_t length = readlink(path, target, sizeof(target) - 1);
    if (length <= 0)
        return 0;
    target[length] = '\0';
    const char *base = strrchr(target, '/');
    return !strcmp(base ? base + 1 : target, "uvcvideo");
}

static int offers_grey(int fd)
{
    struct v4l2_capability capability = {0};
    if (retry_ioctl(fd, VIDIOC_QUERYCAP, &capability) ||
        !((capability.capabilities & V4L2_CAP_DEVICE_CAPS ? capability.device_caps
                                                          : capability.capabilities) &
          V4L2_CAP_VIDEO_CAPTURE))
        return 0;
    for (unsigned index = 0; index < 64; index++) {
        struct v4l2_fmtdesc format = {.index = index, .type = V4L2_BUF_TYPE_VIDEO_CAPTURE};
        if (retry_ioctl(fd, VIDIOC_ENUM_FMT, &format))
            return 0;
        if (format.pixelformat == V4L2_PIX_FMT_GREY)
            return 1;
    }
    return 0;
}

static int open_node(const char *path)
{
    return open(path, O_RDWR | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
}

static int find(void)
{
    DIR *directory = opendir("/sys/class/video4linux");
    if (!directory)
        return 1;
    unsigned best = UINT_MAX;
    struct dirent *entry;
    while ((entry = readdir(directory))) {
        char *end;
        if (strncmp(entry->d_name, "video", 5) || !entry->d_name[5])
            continue;
        unsigned long number = strtoul(entry->d_name + 5, &end, 10);
        if (*end || number >= best || !uvc_node(entry->d_name))
            continue;
        char path[64];
        snprintf(path, sizeof(path), "/dev/video%lu", number);
        int fd = open_node(path);
        if (fd < 0)
            continue;
        if (offers_grey(fd))
            best = (unsigned)number;
        close(fd);
    }
    closedir(directory);
    if (best == UINT_MAX)
        return 1;
    printf("/dev/video%u\n", best);
    return 0;
}

static int write_all(const void *data, size_t size)
{
    const uint8_t *bytes = data;
    while (size) {
        ssize_t written = write(STDOUT_FILENO, bytes, size);
        if (written < 0 && errno == EINTR)
            continue;
        if (written <= 0)
            return 0;
        bytes += written;
        size -= (size_t)written;
    }
    return 1;
}

static int preview(const char *device)
{
    if (strncmp(device, "/dev/video", 10) && strncmp(device, "/dev/v4l/", 9))
        return 2;
    int fd = open(device, O_RDWR | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0)
        return 1;
    struct v4l2_format format = {.type = V4L2_BUF_TYPE_VIDEO_CAPTURE};
    if (!offers_grey(fd) || retry_ioctl(fd, VIDIOC_G_FMT, &format))
        return 1;
    format.fmt.pix.pixelformat = V4L2_PIX_FMT_GREY;
    if (retry_ioctl(fd, VIDIOC_S_FMT, &format) ||
        format.fmt.pix.pixelformat != V4L2_PIX_FMT_GREY)
        return 1;
    const unsigned width = format.fmt.pix.width, height = format.fmt.pix.height;
    const unsigned stride = format.fmt.pix.bytesperline ? format.fmt.pix.bytesperline : width;
    if (width < SCALE || height < SCALE || width > 4096 || height > 4096 || stride < width)
        return 1;

    struct v4l2_requestbuffers request = {
        .count = BUFFERS, .type = V4L2_BUF_TYPE_VIDEO_CAPTURE, .memory = V4L2_MEMORY_MMAP};
    if (retry_ioctl(fd, VIDIOC_REQBUFS, &request) || request.count < 2)
        return 1;
    void *maps[BUFFERS] = {0};
    size_t lengths[BUFFERS] = {0};
    for (unsigned i = 0; i < request.count && i < BUFFERS; i++) {
        struct v4l2_buffer buffer = {
            .index = i, .type = V4L2_BUF_TYPE_VIDEO_CAPTURE, .memory = V4L2_MEMORY_MMAP};
        if (retry_ioctl(fd, VIDIOC_QUERYBUF, &buffer))
            return 1;
        maps[i] = mmap(NULL, buffer.length, PROT_READ, MAP_SHARED, fd, buffer.m.offset);
        if (maps[i] == MAP_FAILED)
            return 1;
        lengths[i] = buffer.length;
        if (retry_ioctl(fd, VIDIOC_QBUF, &buffer))
            return 1;
    }
    enum v4l2_buf_type type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
    if (retry_ioctl(fd, VIDIOC_STREAMON, &type))
        return 1;

    const unsigned out_width = width / SCALE, out_height = height / SCALE;
    const size_t out_size = (size_t)out_width * out_height;
    uint8_t *frame = malloc(out_size), *brightest = malloc(out_size);
    if (!frame || !brightest)
        return 1;
    printf("%u %u\n", out_width, out_height);
    fflush(stdout);

    struct timespec start, now;
    clock_gettime(CLOCK_MONOTONIC, &start);
    unsigned long best_sum = 0;
    unsigned in_group = 0;
    for (;;) {
        clock_gettime(CLOCK_MONOTONIC, &now);
        if (now.tv_sec - start.tv_sec >= LIMIT_SECONDS)
            break;
        struct pollfd waiting = {.fd = fd, .events = POLLIN};
        if (poll(&waiting, 1, 2000) <= 0) {
            if (errno == EINTR)
                continue;
            break;
        }
        struct v4l2_buffer buffer = {.type = V4L2_BUF_TYPE_VIDEO_CAPTURE,
                                     .memory = V4L2_MEMORY_MMAP};
        if (retry_ioctl(fd, VIDIOC_DQBUF, &buffer)) {
            if (errno == EAGAIN)
                continue;
            break;
        }
        const uint8_t *pixels = maps[buffer.index];
        unsigned long sum = 0;
        if (buffer.index < BUFFERS && buffer.bytesused >= (size_t)stride * (height - 1) + width &&
            buffer.bytesused <= lengths[buffer.index]) {
            for (unsigned y = 0; y < out_height; y++) {
                for (unsigned x = 0; x < out_width; x++) {
                    unsigned total = 0;
                    for (unsigned dy = 0; dy < SCALE; dy++)
                        for (unsigned dx = 0; dx < SCALE; dx++)
                            total += pixels[(size_t)(y * SCALE + dy) * stride + x * SCALE + dx];
                    frame[(size_t)y * out_width + x] = (uint8_t)(total / (SCALE * SCALE));
                    sum += frame[(size_t)y * out_width + x];
                }
            }
            if (in_group == 0 || sum >= best_sum) {
                memcpy(brightest, frame, out_size);
                best_sum = sum;
            }
            if (++in_group == GROUP) {
                in_group = 0;
                if (!write_all(brightest, out_size))
                    break;
            }
        }
        if (retry_ioctl(fd, VIDIOC_QBUF, &buffer))
            break;
    }
    retry_ioctl(fd, VIDIOC_STREAMOFF, &type);
    return 0;
}

int main(int argc, char **argv)
{
    signal(SIGPIPE, SIG_DFL);
    if (argc == 2 && !strcmp(argv[1], "find"))
        return find();
    if (argc == 3 && !strcmp(argv[1], "preview"))
        return preview(argv[2]);
    fprintf(stderr, "usage: %s find | preview DEVICE\n", argv[0]);
    return 2;
}
