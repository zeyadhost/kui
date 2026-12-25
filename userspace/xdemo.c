#include <xcb/xcb.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>


static uint32_t atom(xcb_connection_t *c, const char *name) {
    xcb_intern_atom_cookie_t cookie = xcb_intern_atom(c, 0, strlen(name), name);
    xcb_intern_atom_reply_t *reply = xcb_intern_atom_reply(c, cookie, NULL);
    uint32_t value = reply ? reply->atom : 0;
    free(reply);
    return value;
}

static int copy_mode(xcb_connection_t *c, const char *text) {
    xcb_screen_t *s = xcb_setup_roots_iterator(xcb_get_setup(c)).data;
    uint32_t clipboard = atom(c, "CLIPBOARD");
    uint32_t targets = atom(c, "TARGETS");
    uint32_t utf8 = atom(c, "UTF8_STRING");
    uint32_t timestamp = atom(c, "TIMESTAMP");
    uint32_t w = xcb_generate_id(c);
    xcb_create_window(c, 24, w, s->root, 0, 0, 8, 8, 0, 1, s->root_visual, 0, NULL);
    xcb_set_selection_owner(c, w, clipboard, XCB_CURRENT_TIME);
    xcb_set_selection_owner(c, w, XCB_ATOM_PRIMARY, XCB_CURRENT_TIME);
    xcb_flush(c);
    for (;;) {
        xcb_generic_event_t *e = xcb_wait_for_event(c);
        if (!e) return 1;
        if ((e->response_type & 0x7f) == XCB_SELECTION_REQUEST) {
            xcb_selection_request_event_t *req = (xcb_selection_request_event_t *)e;
            uint32_t property = req->property;
            if (!property) property = req->target;
            if (req->target == targets) {
                uint32_t list[] = {targets, utf8, XCB_ATOM_STRING, timestamp};
                xcb_change_property(c, XCB_PROP_MODE_REPLACE, req->requestor, property,
                                    XCB_ATOM_ATOM, 32, 4, list);
            } else if (req->target == utf8 || req->target == XCB_ATOM_STRING) {
                xcb_change_property(c, XCB_PROP_MODE_REPLACE, req->requestor, property,
                                    req->target, 8, strlen(text), text);
            } else if (req->target == timestamp) {
                uint32_t value = req->time;
                xcb_change_property(c, XCB_PROP_MODE_REPLACE, req->requestor, property,
                                    XCB_ATOM_INTEGER, 32, 1, &value);
            } else {
                property = XCB_ATOM_NONE;
            }
            xcb_selection_notify_event_t notify = {
                .response_type = XCB_SELECTION_NOTIFY,
                .time = req->time,
                .requestor = req->requestor,
                .selection = req->selection,
                .target = req->target,
                .property = property,
            };
            xcb_send_event(c, 0, req->requestor, XCB_EVENT_MASK_NO_EVENT, (const char *)&notify);
            xcb_flush(c);
        }
        free(e);
    }
}

static size_t paste_text(xcb_connection_t *c, char *out, size_t capacity, int primary) {
    xcb_screen_t *s = xcb_setup_roots_iterator(xcb_get_setup(c)).data;
    uint32_t clipboard = atom(c, primary ? "PRIMARY" : "CLIPBOARD");
    uint32_t utf8 = atom(c, "UTF8_STRING");
    uint32_t property = atom(c, "XDEMO_CLIPBOARD");
    uint32_t w = xcb_generate_id(c);
    xcb_create_window(c, 24, w, s->root, 0, 0, 8, 8, 0, 1, s->root_visual, 0, NULL);
    xcb_convert_selection(c, w, clipboard, utf8, property, XCB_CURRENT_TIME);
    xcb_flush(c);
    for (;;) {
        xcb_generic_event_t *e = xcb_wait_for_event(c);
        if (!e) break;
        int type = e->response_type & 0x7f;
        if (type == XCB_SELECTION_NOTIFY) {
            xcb_selection_notify_event_t *notify = (xcb_selection_notify_event_t *)e;
            uint32_t prop = notify->property;
            free(e);
            if (!prop) break;
            xcb_get_property_cookie_t cookie = xcb_get_property(c, 1, w, prop, XCB_GET_PROPERTY_TYPE_ANY, 0, 4096);
            xcb_get_property_reply_t *reply = xcb_get_property_reply(c, cookie, NULL);
            if (!reply) break;
            int len = xcb_get_property_value_length(reply);
            if (len >= (int)capacity) len = capacity - 1;
            memcpy(out, xcb_get_property_value(reply), len);
            out[len] = 0;
            free(reply);
            return len;
        }
        free(e);
    }
    return 0;
}

static uint32_t window_width = 200;
static uint32_t window_height = 120;

static void draw(xcb_connection_t *c, uint32_t w, uint32_t g, const char *label) {
    xcb_rectangle_t r = {10, 10, (uint16_t)(window_width * 2 / 5), 30};
    xcb_poly_fill_rectangle(c, w, g, 1, &r);
    xcb_image_text_8(c, strlen(label), w, g, 20, 70, label);
    xcb_flush(c);
}


static void dump_tree(xcb_connection_t *c, xcb_window_t win, int depth) {
    xcb_query_tree_reply_t *t = xcb_query_tree_reply(c, xcb_query_tree(c, win), NULL);
    xcb_get_geometry_reply_t *g = xcb_get_geometry_reply(c, xcb_get_geometry(c, win), NULL);
    xcb_get_window_attributes_reply_t *a =
        xcb_get_window_attributes_reply(c, xcb_get_window_attributes(c, win), NULL);
    if (g) {
        printf("%x p=%x %d,%d %dx%d map=%d\n", (unsigned)win,
               (unsigned)(t ? t->parent : 0), g->x, g->y, g->width, g->height,
               a ? a->map_state : -1);
    }
    if (t) {
        xcb_window_t *kids = xcb_query_tree_children(t);
        int n = xcb_query_tree_children_length(t);
        for (int i = 0; i < n && depth < 6; i++) dump_tree(c, kids[i], depth + 1);
        free(t);
    }
    free(g);
    free(a);
}

int main(int argc, char **argv) {
    int screen = 0;
    const char *label = argc > 1 ? argv[1] : "xdemo";
    int x = argc > 2 ? atoi(argv[2]) : 30;
    int y = argc > 3 ? atoi(argv[3]) : 30;
    uint32_t color = argc > 4 ? (uint32_t)strtoul(argv[4], NULL, 0) : 0x203060;
    xcb_connection_t *c = xcb_connect(NULL, &screen);
    if (xcb_connection_has_error(c)) return 2;
    char pasted[160];
    if (argc > 1 && !strcmp(argv[1], "copy")) return copy_mode(c, argc > 2 ? argv[2] : "copy");
    if (argc > 1 && !strcmp(argv[1], "tree")) {
        xcb_screen_t *scr = xcb_setup_roots_iterator(xcb_get_setup(c)).data;
        dump_tree(c, scr->root, 0);
        fflush(stdout);
        return 0;
    }
    int paste_mode = argc > 1 && !strcmp(argv[1], "paste") ? 1 :
        (argc > 1 && !strcmp(argv[1], "ppaste") ? 2 :
        (argc > 1 && !strcmp(argv[1], "qpaste") ? 3 :
        (argc > 1 && !strcmp(argv[1], "qppaste") ? 4 : 0)));
    if (paste_mode && paste_text(c, pasted, sizeof pasted, paste_mode == 2 || paste_mode == 4)) {
        label = pasted;
        x = argc > 2 ? atoi(argv[2]) : 260;
        y = argc > 3 ? atoi(argv[3]) : 170;
        FILE *result = fopen(paste_mode == 2 || paste_mode == 4 ? "/home/xdemo-ppaste.txt" : "/home/xdemo-paste.txt", "w");
        if (result) {
            fputs(pasted, result);
            fclose(result);
        }
        if (paste_mode >= 3) return 0;
    }
    xcb_screen_t *s = xcb_setup_roots_iterator(xcb_get_setup(c)).data;
    uint32_t w = xcb_generate_id(c), g = xcb_generate_id(c), f = xcb_generate_id(c);
    uint32_t values[2] = {0xffffff, XCB_EVENT_MASK_EXPOSURE | XCB_EVENT_MASK_STRUCTURE_NOTIFY};
    xcb_create_window(c, 24, w, s->root, x, y, 200, 120, 0, 1, s->root_visual,
                      XCB_CW_BACK_PIXEL | XCB_CW_EVENT_MASK, values);
    xcb_change_property(c, XCB_PROP_MODE_REPLACE, w, XCB_ATOM_WM_NAME, XCB_ATOM_STRING, 8,
                        strlen(label), label);
    xcb_open_font(c, f, 5, "fixed");
    uint32_t gv[2] = {color, f};
    xcb_create_gc(c, g, w, XCB_GC_FOREGROUND | XCB_GC_FONT, gv);
    xcb_map_window(c, w);
    xcb_flush(c);
    for (;;) {
        xcb_generic_event_t *e = xcb_wait_for_event(c);
        if (!e) break;
        int type = e->response_type & 0x7f;
        if (type == XCB_CONFIGURE_NOTIFY) {
            xcb_configure_notify_event_t *configure = (xcb_configure_notify_event_t *)e;
            window_width = configure->width;
            window_height = configure->height;
            draw(c, w, g, label);
        }
        if (type == XCB_EXPOSE) draw(c, w, g, label);
        free(e);
    }
    xcb_disconnect(c);
    return 0;
}
