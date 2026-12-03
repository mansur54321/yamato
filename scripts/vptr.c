// Synthetic pointer for the nested test session (wlr-virtual-pointer): moves,
// clicks and scrolls so a scenario can drive yamato's widgets like a user would.
//   vptr <width> <height> [move X Y | click [left|right|middle] | scroll N | sleep MS]...
// X/Y are logical pixels of the output, whose logical size is width x height.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <wayland-client.h>
#include "protocol.h"

static struct zwlr_virtual_pointer_manager_v1 *manager;
static struct wl_seat *seat;

static void global(void *data, struct wl_registry *registry, uint32_t name,
                   const char *interface, uint32_t version) {
    if (strcmp(interface, zwlr_virtual_pointer_manager_v1_interface.name) == 0)
        manager = wl_registry_bind(registry, name, &zwlr_virtual_pointer_manager_v1_interface, 1);
    else if (strcmp(interface, wl_seat_interface.name) == 0 && !seat)
        seat = wl_registry_bind(registry, name, &wl_seat_interface, 1);
}

static void global_remove(void *data, struct wl_registry *registry, uint32_t name) {}

static const struct wl_registry_listener registry_listener = {global, global_remove};

static uint32_t now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint32_t)(ts.tv_sec * 1000 + ts.tv_nsec / 1000000);
}

int main(int argc, char **argv) {
    if (argc < 3) {
        fprintf(stderr, "usage: vptr W H [move X Y | click [left|right|middle] | scroll N | sleep MS]...\n");
        return 2;
    }
    uint32_t width = strtoul(argv[1], NULL, 10), height = strtoul(argv[2], NULL, 10);
    struct wl_display *display = wl_display_connect(NULL);
    if (!display) {
        fprintf(stderr, "vptr: cannot connect to the Wayland display\n");
        return 1;
    }
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &registry_listener, NULL);
    wl_display_roundtrip(display);
    if (!manager) {
        fprintf(stderr, "vptr: the compositor has no zwlr_virtual_pointer_manager_v1\n");
        return 1;
    }
    struct zwlr_virtual_pointer_v1 *pointer =
        zwlr_virtual_pointer_manager_v1_create_virtual_pointer(manager, seat);
    for (int i = 3; i < argc; i++) {
        const char *cmd = argv[i];
        if (strcmp(cmd, "move") == 0 && i + 2 < argc) {
            uint32_t x = strtoul(argv[i + 1], NULL, 10), y = strtoul(argv[i + 2], NULL, 10);
            zwlr_virtual_pointer_v1_motion_absolute(pointer, now_ms(), x, y, width, height);
            zwlr_virtual_pointer_v1_frame(pointer);
            i += 2;
        } else if (strcmp(cmd, "click") == 0) {
            uint32_t button = 0x110; // BTN_LEFT
            if (i + 1 < argc && strcmp(argv[i + 1], "left") == 0) {
                i++;
            } else if (i + 1 < argc && strcmp(argv[i + 1], "right") == 0) {
                button = 0x111;
                i++;
            } else if (i + 1 < argc && strcmp(argv[i + 1], "middle") == 0) {
                button = 0x112;
                i++;
            } else if (i + 1 < argc && strcmp(argv[i + 1], "back") == 0) {
                button = 0x113; // BTN_SIDE, GDK button 8
                i++;
            } else if (i + 1 < argc && strcmp(argv[i + 1], "forward") == 0) {
                button = 0x114; // BTN_EXTRA, GDK button 9
                i++;
            }
            zwlr_virtual_pointer_v1_button(pointer, now_ms(), button, WL_POINTER_BUTTON_STATE_PRESSED);
            zwlr_virtual_pointer_v1_frame(pointer);
            wl_display_roundtrip(display);
            usleep(40 * 1000);
            zwlr_virtual_pointer_v1_button(pointer, now_ms(), button, WL_POINTER_BUTTON_STATE_RELEASED);
            zwlr_virtual_pointer_v1_frame(pointer);
        } else if (strcmp(cmd, "down") == 0 || strcmp(cmd, "up") == 0) {
            // Left button held/released on its own, for drags: down, move…, up.
            zwlr_virtual_pointer_v1_button(pointer, now_ms(), 0x110,
                                           cmd[0] == 'd' ? WL_POINTER_BUTTON_STATE_PRESSED
                                                         : WL_POINTER_BUTTON_STATE_RELEASED);
            zwlr_virtual_pointer_v1_frame(pointer);
        } else if (strcmp(cmd, "scroll") == 0 && i + 1 < argc) {
            int steps = atoi(argv[++i]);
            zwlr_virtual_pointer_v1_axis_source(pointer, WL_POINTER_AXIS_SOURCE_WHEEL);
            zwlr_virtual_pointer_v1_axis_discrete(pointer, now_ms(), WL_POINTER_AXIS_VERTICAL_SCROLL,
                                                  wl_fixed_from_int(15 * steps), steps);
            zwlr_virtual_pointer_v1_frame(pointer);
        } else if (strcmp(cmd, "sleep") == 0 && i + 1 < argc) {
            wl_display_roundtrip(display);
            usleep((useconds_t)atoi(argv[++i]) * 1000);
        } else {
            fprintf(stderr, "vptr: bad command at `%s`\n", cmd);
            return 2;
        }
        wl_display_roundtrip(display);
        usleep(20 * 1000);
    }
    zwlr_virtual_pointer_v1_destroy(pointer);
    wl_display_roundtrip(display);
    wl_display_disconnect(display);
    return 0;
}
