/* kui native X11 server: core X11 protocol over AF_UNIX, composited through
   the kernel surface ABI. It is deliberately self-contained and uses the
   embedded VGA font for core text. */
#define _GNU_SOURCE
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/un.h>
#include <fcntl.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <time.h>
#include <errno.h>
#include "kui.h"
#include "x11font.h"
#include "x11colors.h"


#ifndef INITIAL_SW
#define INITIAL_SW 1024
#endif
#ifndef INITIAL_SH
#define INITIAL_SH 640
#endif
#define MAX_SCREEN_W 1920
#define MAX_SCREEN_H 1080
static int SW=INITIAL_SW, SH=INITIAL_SH;
#define MAX_CLIENTS 10
#define MAX_WINDOWS 256
#define MAX_PIXMAPS 128
#define MAX_GCS 160
#define MAX_FONTS 32
#define MAX_ATOMS 384
#define MAX_SELECTIONS 48
#define INCAP 70000
#ifdef HOST_TEST
static uint32_t host_fb[INITIAL_SW*INITIAL_SH];
static int host_kui_window(unsigned id,const uint32_t *fb,int w,int h) {
    (void)id;
    if (w==SW&&h==SH) {
        memcpy(host_fb,fb,sizeof host_fb);
        FILE *out=fopen("/tmp/x11host.ppm","w");
        if (out) {
            fprintf(out,"P6\n%d %d\n255\n",SW,SH);
            for (int i=0;i<SW*SH;i++) { unsigned x=host_fb[i]; fputc(x>>16,out); fputc(x>>8,out); fputc(x,out); }
            fclose(out);
        }
    }
    return 0;
}
static unsigned long host_start_ms;
static unsigned long present_clock_ms(void);
/* HOST_TEST input scripting: lines in /tmp/host-input.txt of the form
   <ms> move <x> <y> | <ms> button <n> <0|1> | <ms> key <k> <mods> |
   <ms> wheel <delta>. Events are replayed by elapsed wall time. */
static int host_poll_raw(unsigned id,kui_raw_input *input) {
    (void)id;
    static FILE *script;
    static int tried;
    static int done;
    static struct { int x,y,buttons; } st;
    if (!tried) { tried=1; script=fopen("/tmp/host-input.txt","r"); if(!host_start_ms) host_start_ms=present_clock_ms(); }
    if (!script || done) return -1;
    unsigned long now=present_clock_ms()-host_start_ms;
    int got=0;
    for (;;) {
        long pos=ftell(script);
        char line[128];
        if (!fgets(line,sizeof line,script)) { done=1; break; }
        unsigned ms; char kind[32]; int a=0,b=0,c=0;
        if (sscanf(line,"%u %31s %d %d %d",&ms,kind,&a,&b,&c)<3) continue;
        if (ms>now) { fseek(script,pos,SEEK_SET); break; }
        if (!strcmp(kind,"move")) { st.x=a; st.y=b; got=1; }
        else if (!strcmp(kind,"button")) { if (b) st.buttons|=a; else st.buttons&=~a; got=1; }
        else if (!strcmp(kind,"key")) {
            input->key=(unsigned)a|(1u<<28)|(b?0u:(1u<<30));
            input->modifiers=0; input->flags=1; got=2;
        }
        else if (!strcmp(kind,"wheel")) { input->wheel=a; st.x=st.x; got=1; }
    }
    if (!got) return -1;
    input->x=st.x; input->y=st.y; input->buttons=st.buttons;
    if (got!=2) { input->key=0; input->flags=0; input->modifiers=0; }
    input->press_x=0; input->press_y=0;
    return 0;
}
static int host_kui_title(unsigned id,const char *title) { (void)id;(void)title; return 0; }
static int host_kui_viewport(unsigned id,int32_t size[2]) { (void)id;(void)size; return -1; }
static int host_kui_surface_flags(unsigned id,unsigned flags) { (void)id;(void)flags; return 0; }
#define kui_window host_kui_window
#define kui_poll_raw host_poll_raw
#define kui_title host_kui_title
#define kui_viewport host_kui_viewport
#define kui_surface_flags host_kui_surface_flags
#endif

#define ROOT_ID 0x1000
#define COLORMAP_ID 0x1001
#define VISUAL_ID 0x1002
#define SERVER_ID 0xf0000000u

#define ERR_REQUEST 1
#define ERR_VALUE 2
#define ERR_WINDOW 3
#define ERR_PIXMAP 4
#define ERR_ATOM 5
#define ERR_CURSOR 6
#define ERR_FONT 7
#define ERR_MATCH 8
#define ERR_DRAWABLE 9
#define ERR_ACCESS 10
#define ERR_ALLOC 11
#define ERR_COLORMAP 12
#define ERR_GCONTEXT 13
#define ERR_IDCHOICE 14
#define ERR_NAME 15
#define ERR_LENGTH 16
#define ERR_IMPLEMENTATION 17

#define EV_KEY_PRESS (1u<<0)
#define EV_KEY_RELEASE (1u<<1)
#define EV_BUTTON_PRESS (1u<<2)
#define EV_BUTTON_RELEASE (1u<<3)
#define EV_ENTER_WINDOW (1u<<4)
#define EV_LEAVE_WINDOW (1u<<5)
#define EV_POINTER_MOTION (1u<<6)
#define EV_BUTTON_MOTION 0x00003f80u
#define EV_EXPOSURE (1u<<15)
#define EV_VISIBILITY_CHANGE (1u<<16)
#define EV_STRUCTURE_NOTIFY (1u<<17)
#define EV_RESIZE_REDIRECT (1u<<18)
#define EV_SUBSTRUCTURE_NOTIFY (1u<<19)
#define EV_SUBSTRUCTURE_REDIRECT (1u<<20)
#define EV_FOCUS_CHANGE (1u<<21)
#define EV_PROPERTY_CHANGE (1u<<22)

#define BTN1 0x100
#define BTN2 0x200
#define BTN3 0x400
#define BTN4 0x800
#define BTN5 0x1000
#define SHIFT_MASK 1
#define LOCK_MASK 2
#define CONTROL_MASK 4
#define MOD1_MASK 8
#define MOD4_MASK 64
#ifndef KUI_RAW_PRESSED
#define KUI_RAW_PRESSED 0x200
#endif
#ifndef KUI_RAW_EXTENDED
#define KUI_RAW_EXTENDED 0x100
#endif
#define MOD4_MASK 64

static uint16_t ru16(const uint8_t *p) { return (uint16_t)(p[0] | p[1]<<8); }
static int16_t rs16(const uint8_t *p) { return (int16_t)ru16(p); }
static uint32_t ru32(const uint8_t *p) { return (uint32_t)p[0] | (uint32_t)p[1]<<8 | (uint32_t)p[2]<<16 | (uint32_t)p[3]<<24; }
static void wu16(uint8_t *p, uint16_t v) { p[0]=v; p[1]=v>>8; }
static void wi16(uint8_t *p, int16_t v) { wu16(p,(uint16_t)v); }
static void wu32(uint8_t *p, uint32_t v) { p[0]=v; p[1]=v>>8; p[2]=v>>16; p[3]=v>>24; }
static void wi32(uint8_t *p, int32_t v) { wu32(p,(uint32_t)v); }
static unsigned pad4(unsigned n) { return (n+3)&~3u; }

typedef struct Prop {
    uint32_t atom;
    uint32_t type;
    uint8_t format;
    uint32_t bytes;
    uint8_t *data;
    struct Prop *next;
} Prop;

typedef struct Window {
    int used;
    int owner;
    uint32_t id;
    uint32_t parent;
    int16_t x, y;
    uint16_t w, h, border, clazz;
    uint8_t mapped;
    uint8_t override_redirect;
    uint8_t frame_pending;
    uint64_t frame_pending_since;
    uint32_t event_mask;
    uint32_t bg;
    uint32_t border_pixel;
    uint32_t cursor;
    uint32_t frame;
    uint32_t clientwin;
    uint64_t z;
    uint32_t *pixels;
    Prop *props;
} Window;

typedef struct Pixmap {
    int used;
    int owner;
    uint32_t id;
    uint16_t w,h;
    uint8_t depth;
    uint32_t *pixels;
} Pixmap;

typedef struct GC {
    int used;
    int owner;
    uint32_t id;
    uint32_t drawable;
    uint8_t function;
    uint32_t plane_mask;
    uint32_t fg,bg;
    uint16_t line_width;
    uint8_t line_style,cap_style,join_style,fill_style,fill_rule;
    uint32_t tile,stipple;
    int16_t ts_x,ts_y;
    uint32_t font;
    uint8_t subwindow,graphics_exposures;
    int16_t clip_x,clip_y;
    uint16_t clip_w,clip_h;
    uint32_t clip_mask;
    uint8_t clip_count;
    int16_t clip_rx[16],clip_ry[16];
    uint16_t clip_rw[16],clip_rh[16];
    uint16_t dash_offset;
    uint8_t dashes,arc_mode;
} GC;


static const char fixed_font_names[] =
    "-misc-fixed-medium-r-normal--16-160-75-75-c-80-iso8859-1\0"
    "-misc-fixed-medium-r-normal--16-160-75-75-c-80-iso10646-1\0"
    "-misc-fixed-medium-r-normal--16-160-75-75-c-80-ascii-0\0"
    "fixed\0"
    "8x16\0";
static const char *font_name_at(int i) {
    const char *p=fixed_font_names;
    while (i-- && *p) p+=strlen(p)+1;
    return *p?p:NULL;
}
static const char *canonical_font_name(const char *name) {
    if (!name || !*name || !strcmp(name,"fixed") || !strcmp(name,"8x16")) return font_name_at(1);
    for (int i=0;font_name_at(i);i++) if (!strcmp(name,font_name_at(i))) return i<3?font_name_at(i):font_name_at(1);
    return name;
}
static int glob_match(const char *pat, size_t plen, const char *text) {
    size_t pl=strlen(pat), tl=strlen(text);
    (void)pl;
    /* Case-insensitive shell glob with '*' and '?', bounded by the wire length. */
    size_t pi=0,ti=0,star=(size_t)-1,retry=0;
    while (ti<tl) {
        char pc=pi<plen?pat[pi]:0, tc=text[ti];
        if (pc>='A'&&pc<='Z') pc+=32;
        char lc=tc; if (lc>='A'&&lc<='Z') lc+=32;
        if (pi<plen && (pc=='?'||pc==lc)) { pi++; ti++; }
        else if (pi<plen && pc=='*') { star=pi++; retry=ti; }
        else if (star!=(size_t)-1) { pi=star+1; ti=++retry; }
        else return 0;
    }
    while (pi<plen&&pat[pi]=='*') pi++;
    return pi==plen;
}

typedef struct Font {
    int used;
    int owner;
    uint32_t id;
    char name[160];
} Font;

typedef struct Cursor {
    int used;
    int owner;
    uint32_t id;
    uint32_t fg,bg;
    uint16_t shape;
} Cursor;

typedef struct Client {
    int active;
    int setup;
    int fd;
    uint32_t base;
    uint32_t seq;
    uint8_t in[INCAP];
    size_t inlen;
    uint8_t *out;
    size_t outlen,outpos,outcap;
} Client;

typedef struct AtomName {
    uint32_t atom;
    char *name;
} AtomName;

typedef struct Selection {
    uint32_t selection;
    uint32_t owner;
    uint32_t time;
} Selection;

static Client clients[MAX_CLIENTS];
static Window windows[MAX_WINDOWS];
static Pixmap pixmaps[MAX_PIXMAPS];
static GC gcs[MAX_GCS];
static Font fonts[MAX_FONTS];
enum { MAX_CURSORS = 512 };
static Cursor cursors[MAX_CURSORS];
static AtomName atoms[MAX_ATOMS];
static int atom_count;
static Selection selections[MAX_SELECTIONS];
static uint32_t focus_window = ROOT_ID;
static uint32_t pointer_grab, keyboard_grab, implicit_pointer_grab;
static unsigned raw_modifier_state;
static unsigned pointer_grab_mask;
static int pointer_grab_owner_events, pointer_grab_passive;

typedef struct PassiveGrab {
    int used, owner_events, owner;
    uint32_t win;
    unsigned mask;
    uint8_t button;
    uint16_t modifiers;
} PassiveGrab;
static PassiveGrab passive_grabs[32];
#define ANY_MODIFIER 0x8000
#define ANY_BUTTON 0
static uint64_t zcounter = 1;
static uint32_t *framebuf;
static int surface_open;
static int dirty = 1;
static int root_menu_open, root_menu_x, root_menu_y;
#define ROOT_MENU_W 232
#define ROOT_MENU_H 54
#define ROOT_MENU_ITEM_H 26
static int pointer_x = INITIAL_SW/2, pointer_y = INITIAL_SH/2;
static unsigned pointer_buttons;
static unsigned modifier_state;
static uint32_t server_time;

static const char atom_names_pre[][24] = {
    "", "PRIMARY", "SECONDARY", "ARC", "ATOM", "BITMAP", "CARDINAL", "COLORMAP",
    "CURSOR", "CUT_BUFFER0", "CUT_BUFFER1", "CUT_BUFFER2", "CUT_BUFFER3", "CUT_BUFFER4",
    "CUT_BUFFER5", "CUT_BUFFER6", "CUT_BUFFER7", "DRAWABLE", "FONT", "INTEGER",
    "PIXMAP", "POINT", "RECTANGLE", "RESOURCE_MANAGER", "RGB_COLOR_MAP", "RGB_BEST_MAP",
    "RGB_BLUE_MAP", "RGB_DEFAULT_MAP", "RGB_GRAY_MAP", "RGB_GREEN_MAP", "RGB_RED_MAP",
    "STRING", "VISUALID", "WINDOW", "WM_COMMAND", "WM_HINTS", "WM_CLIENT_MACHINE",
    "WM_ICON_NAME", "WM_ICON_SIZE", "WM_NAME", "WM_NORMAL_HINTS", "WM_SIZE_HINTS",
    "WM_ZOOM_HINTS", "MIN_SPACE", "NORM_SPACE", "MAX_SPACE", "END_SPACE", "SUPERSCRIPT_X",
    "SUPERSCRIPT_Y", "SUBSCRIPT_X", "SUBSCRIPT_Y", "UNDERLINE_POSITION", "UNDERLINE_THICKNESS",
    "STRIKEOUT_ASCENT", "STRIKEOUT_DESCENT", "ITALIC_ANGLE", "X_HEIGHT", "QUAD_WIDTH",
    "WEIGHT", "POINT_SIZE", "RESOLUTION", "COPYRIGHT", "NOTICE", "FONT_NAME",
    "FAMILY_NAME", "FULL_NAME", "CAP_HEIGHT", "WM_CLASS", "WM_TRANSIENT_FOR"
};

static uint32_t intern_atom_n(const char *name, size_t len, int only) {
    char tmp[160];
    if (len >= sizeof tmp) return 0;
    memcpy(tmp,name,len); tmp[len]=0;
    for (uint32_t i=1; i<=68 && i<sizeof(atom_names_pre)/sizeof(atom_names_pre[0]); i++)
        if (!strcmp(tmp,atom_names_pre[i])) return i;
    for (int i=0; i<atom_count; i++)
        if (!strcmp(tmp,atoms[i].name)) return atoms[i].atom;
    if (only || atom_count >= MAX_ATOMS) return 0;
    char *copy = strdup(tmp);
    if (!copy) return 0;
    uint32_t atom = 100 + atom_count;
    atoms[atom_count].atom = atom;
    atoms[atom_count].name = copy;
    atom_count++;
    return atom;
}
static uint32_t intern_atom(const char *name, int only) { return intern_atom_n(name, strlen(name), only); }
static const char *atom_name(uint32_t atom) {
    if (atom >=1 && atom <=68 && atom < sizeof(atom_names_pre)/sizeof(atom_names_pre[0])) return atom_names_pre[atom];
    for (int i=0; i<atom_count; i++) if (atoms[i].atom == atom) return atoms[i].name;
    return "";
}
#define ATOM(s) intern_atom(s,0)
static uint32_t atom_clipboard, atom_targets, atom_multiple, atom_timestamp;
static uint32_t atom_wm_protocols, atom_wm_delete, atom_wm_name, atom_net_wm_name, atom_utf8;

static Window *window_at(uint32_t id) {
    for (int i=0; i<MAX_WINDOWS; i++) if (windows[i].used && windows[i].id == id) return &windows[i];
    return NULL;
}
static Pixmap *pixmap_at(uint32_t id) {
    for (int i=0; i<MAX_PIXMAPS; i++) if (pixmaps[i].used && pixmaps[i].id == id) return &pixmaps[i];
    return NULL;
}
static GC *gc_at(uint32_t id) {
    for (int i=0; i<MAX_GCS; i++) if (gcs[i].used && gcs[i].id == id) return &gcs[i];
    return NULL;
}
static Font *font_at(uint32_t id) {
    for (int i=0; i<MAX_FONTS; i++) if (fonts[i].used && fonts[i].id == id) return &fonts[i];
    return NULL;
}
static Cursor *cursor_at(uint32_t id) {
    for (int i=0; i<MAX_CURSORS; i++) if (cursors[i].used && cursors[i].id == id) return &cursors[i];
    return NULL;
}
static int client_at(uint32_t id) {
    for (int i=0; i<MAX_CLIENTS; i++) if (clients[i].active && id >= clients[i].base && id < clients[i].base + 0x200000) return i;
    return -1;
}

static Window *window_new(uint32_t id, int owner) {
    for (int i=0; i<MAX_WINDOWS; i++) if (!windows[i].used) {
        memset(&windows[i],0,sizeof windows[i]);
        windows[i].used=1; windows[i].id=id; windows[i].owner=owner;
        windows[i].clazz=1; windows[i].bg=0xffffff; windows[i].border_pixel=0;
        windows[i].event_mask=0; windows[i].z=zcounter++;
        return &windows[i];
    }
    return NULL;
}
static int is_server_frame(Window *w) { return w && w->owner < 0 && w->clientwin; }

static void free_props(Window *w) {
    Prop *p=w->props;
    while (p) { Prop *n=p->next; free(p->data); free(p); p=n; }
    w->props=NULL;
}
static void destroy_window_recursive(Window *w);
static void send_destroy(Window *w);

static void destroy_children(uint32_t parent) {
    for (;;) {
        Window *child=NULL;
        for (int i=0; i<MAX_WINDOWS; i++)
            if (windows[i].used && windows[i].parent == parent) { child=&windows[i]; break; }
        if (!child) return;
        destroy_window_recursive(child);
    }
}
static void destroy_window_recursive(Window *w) {
    if (!w || !w->used) return;
    send_destroy(w);
    destroy_children(w->id);
    free_props(w);
    free(w->pixels); w->pixels=NULL;
    w->used=0;
    dirty=1;
}

static int alloc_pixels(Window *w) {
    free(w->pixels); w->pixels=NULL;
    size_t n=(size_t)w->w*w->h;
    w->pixels=calloc(n?n:1,4);
    if (!w->pixels) return -1;
    for (size_t i=0;i<n;i++) w->pixels[i]=w->bg;
    return 0;
}
/* Real X servers keep backing-store contents across a resize; only the
   newly exposed strip is undefined. Preserving the overlap matters for
   clients like Emacs whose redisplay skips rows it believes unchanged:
   wiping the buffer would leave those rows blank permanently. */
static int resize_pixels(Window *w, int ow, int oh) {
    size_t n=(size_t)w->w*w->h;
    uint32_t *np=malloc((n?n:1)*4);
    if (!np) return -1;
    for (size_t i=0;i<n;i++) np[i]=w->bg;
    if (w->pixels) {
        int cw=w->w<ow?w->w:ow, ch=w->h<oh?w->h:oh;
        for (int y=0;y<ch;y++) memcpy(np+(size_t)y*w->w,w->pixels+(size_t)y*ow,(size_t)cw*4);
    }
    free(w->pixels);
    w->pixels=np;
    return 0;
}

static void abs_pos(Window *w, int *x, int *y) {
    int ax=0, ay=0;
    while (w && w->id != ROOT_ID) {
        ax += w->x;
        ay += w->y;
        w = window_at(w->parent);
    }
    *x=ax; *y=ay;
}
static int mapped_chain(Window *w) {
    while (w && w->id != ROOT_ID) {
        if (!w->mapped) return 0;
        w=window_at(w->parent);
    }
    return 1;
}

static int queue(Client *c, const void *data, size_t len) {
    if (c->outpos) {
        memmove(c->out,c->out+c->outpos,c->outlen-c->outpos);
        c->outlen-=c->outpos; c->outpos=0;
    }
    if (c->outlen+len > 1024*1024) return -1;
    if (c->outlen+len > c->outcap) {
        size_t cap=(c->outcap?c->outcap*2:8192);
        while (cap<c->outlen+len) cap*=2;
        uint8_t *n=realloc(c->out,cap);
        if (!n) return -1;
        c->out=n; c->outcap=cap;
    }
    memcpy(c->out+c->outlen,data,len);
    c->outlen+=len;
    return 0;
}
static void close_client(int i);
static int queue_or_close(int i,const void *data,size_t len) {
    if (queue(&clients[i],data,len)) { close_client(i); return -1; }
    return 0;
}
static void flush_client(int i) {
    Client *c=&clients[i];
    while (c->outpos<c->outlen) {
        ssize_t n=write(c->fd,c->out+c->outpos,c->outlen-c->outpos);
        if (n>0) c->outpos+=n;
        else if (n<0 && (errno==EAGAIN||errno==EWOULDBLOCK)) return;
        else if (n<0 && errno==EINTR) continue;
        else { close_client(i); return; }
    }
    c->outlen=c->outpos=0;
}

static void send_error(Client *c, uint8_t code, uint8_t major, uint16_t minor, uint32_t bad) {
    uint8_t e[32]={0};
    e[0]=0; e[1]=code; wi16(e+2,(uint16_t)c->seq); wu32(e+4,bad); wi16(e+8,minor); e[10]=major;
    queue(c,e,sizeof e);
}
static void send_reply(Client *c, uint8_t data, const uint8_t body[24], const void *payload, uint32_t payload_bytes) {
    uint32_t units=(payload_bytes+3)/4;
    uint8_t h[32]={0};
    h[0]=1; h[1]=data; wi16(h+2,(uint16_t)c->seq); wu32(h+4,units);
    if (body) memcpy(h+8,body,24);
    if (queue(c,h,32)) { close_client(c-clients); return; }
    if (payload_bytes) {
        uint8_t zeros[3]={0};
        queue(c,payload,payload_bytes);
        if (payload_bytes&3) queue(c,zeros,4-(payload_bytes&3));
    }
}
static void send_event(int ci, const uint8_t e[32]) {
    if (ci>=0 && ci<MAX_CLIENTS && clients[ci].active) queue_or_close(ci,e,32);
}
static uint16_t event_seq(const Window *w) {
    if (!w || w->owner<0) return 0;
    return (uint16_t)clients[w->owner].seq;
}
static void fill_input_event(uint8_t e[32], Window *w, uint8_t type, uint8_t detail, uint32_t time, int x, int y, unsigned state) {
    memset(e,0,32); e[0]=type; e[1]=detail;
    if (w) wi16(e+2,event_seq(w));
    wu32(e+4,time); wu32(e+8,ROOT_ID); wu32(e+12,w?w->id:0); wu32(e+16,0);
    wi16(e+20,(int16_t)pointer_x); wi16(e+22,(int16_t)pointer_y);
    wi16(e+24,(int16_t)x); wi16(e+26,(int16_t)y); wi16(e+28,(uint16_t)state); e[30]=1;
}
static void send_expose(Window *w, int x, int y, int width, int height, int count) {
    if (!w || w->owner<0 || !(w->event_mask & EV_EXPOSURE)) return;
    uint8_t e[32]={0}; e[0]=12; wi16(e+2,event_seq(w)); wu32(e+4,w->id);
    wi16(e+8,x); wi16(e+10,y); wi16(e+12,width); wi16(e+14,height); wi16(e+16,count);
    send_event(w->owner,e);
}
static void send_configure(Window *w) {
    if (!w || w->owner<0 || !(w->event_mask & EV_STRUCTURE_NOTIFY)) return;
    uint8_t e[32]={0}; e[0]=22; wi16(e+2,event_seq(w));
    wu32(e+4,w->id); wu32(e+8,w->id); wu32(e+12,0);
    wi16(e+16,w->x); wi16(e+18,w->y); wi16(e+20,w->w); wi16(e+22,w->h); wi16(e+24,w->border); e[28]=w->override_redirect;
    send_event(w->owner,e);
}
static void send_property(Window *w, uint32_t atom, int deleted) {
    if (!w || w->owner<0 || !(w->event_mask & EV_PROPERTY_CHANGE)) return;
    uint8_t e[32]={0}; e[0]=28; wi16(e+2,event_seq(w)); wu32(e+4,w->id); wu32(e+8,atom); wu32(e+12,server_time); e[16]=deleted?1:0;
    send_event(w->owner,e);
}
static void send_focus(Window *w, int inside) {
    if (!w || w->owner<0 || !(w->event_mask & EV_FOCUS_CHANGE)) return;
    uint8_t e[32]={0}; e[0]=inside?9:10; e[1]=1; wi16(e+2,event_seq(w)); wu32(e+4,w->id); e[8]=0;
    send_event(w->owner,e);
}


static void send_map(Window *w, int type) {
    if (!w || w->owner<0 || !(w->event_mask & EV_STRUCTURE_NOTIFY)) return;
    uint8_t e[32]={0}; e[0]=type; wi16(e+2,event_seq(w));
    wu32(e+4,w->id); wu32(e+8,w->id); e[12]=w->override_redirect;
    send_event(w->owner,e);
}
static void send_destroy(Window *w) {
    if (!w || w->owner<0 || !(w->event_mask & EV_STRUCTURE_NOTIFY)) return;
    uint8_t e[32]={0}; e[0]=17; wi16(e+2,event_seq(w));
    wu32(e+4,w->id); wu32(e+8,w->id);
    send_event(w->owner,e);
}
static void send_reparent(Window *w) {
    if (!w || w->owner<0 || !(w->event_mask & EV_STRUCTURE_NOTIFY)) return;
    uint8_t e[32]={0}; e[0]=21; wi16(e+2,event_seq(w));
    wu32(e+4,w->id); wu32(e+8,w->id); wu32(e+12,w->parent);
    wi16(e+16,w->x); wi16(e+18,w->y); e[20]=w->override_redirect;
    send_event(w->owner,e);
}
static void send_visibility(Window *w) {
    if (!w || w->owner<0 || !(w->event_mask & EV_VISIBILITY_CHANGE)) return;
    uint8_t e[32]={0}; e[0]=15; wi16(e+2,event_seq(w));
    wu32(e+4,w->id); e[8]=0;
    send_event(w->owner,e);
}
static void expose_tree(Window *w) {
    if (!w || !w->used) return;
    if (w->mapped && w->owner>=0) {
        send_visibility(w);
        send_expose(w,0,0,w->w,w->h,0);
    }
    for (int i=0;i<MAX_WINDOWS;i++) if (windows[i].used&&windows[i].parent==w->id) expose_tree(&windows[i]);
}

static Prop *find_prop(Window *w, uint32_t atom) {
    for (Prop *p=w?w->props:NULL;p;p=p->next) if (p->atom==atom) return p;
    return NULL;
}
static void delete_prop(Window *w,uint32_t atom) {
    Prop **pp=&w->props;
    while (*pp) {
        if ((*pp)->atom==atom) {
            Prop *p=*pp; *pp=p->next; free(p->data); free(p);
            send_property(w,atom,1); return;
        }
        pp=&(*pp)->next;
    }
}
static int change_prop(Window *w,uint32_t atom,uint32_t type,uint8_t format,uint8_t mode,const uint8_t *data,uint32_t bytes) {
    Prop *p=find_prop(w,atom);
    if (!p) {
        p=calloc(1,sizeof *p);
        if (!p) return -1;
        p->atom=atom; p->next=w->props; w->props=p;
    }
    if (mode==0 || !p->data || p->format!=format || p->type!=type) {
        free(p->data); p->data=NULL; p->bytes=0; p->type=type; p->format=format;
    }
    size_t at = mode==1 ? p->bytes : (mode==2 ? 0 : SIZE_MAX);
    if (mode==0 || at==SIZE_MAX) {
        uint8_t *n=malloc(bytes?bytes:1);
        if (!n) return -1;
        if (bytes) memcpy(n,data,bytes);
        free(p->data); p->data=n; p->bytes=bytes;
    } else {
        if (mode==2) {
            uint8_t *n=malloc(bytes+p->bytes+1);
            if (!n) return -1;
            memcpy(n,data,bytes); memcpy(n+bytes,p->data,p->bytes);
            free(p->data); p->data=n; p->bytes+=bytes;
        } else {
            uint8_t *n=realloc(p->data,p->bytes+bytes+1);
            if (!n) return -1;
            p->data=n; memcpy(p->data+p->bytes,data,bytes); p->bytes+=bytes;
        }
    }
    p->type=type; p->format=format;
    send_property(w,atom,0);
    if (atom==atom_wm_name || atom==atom_net_wm_name) dirty=1;
    return 0;
}

static uint32_t next_server_id;
static Window *ensure_frame(Window *w) {
    if (!w || w->override_redirect || w->owner < 0) return NULL;
    if (w->frame) return window_at(w->frame);
    if (w->parent != ROOT_ID) return NULL;
    uint32_t id = SERVER_ID + next_server_id++;
    Window *f = window_new(id,-1);
    if (!f) return NULL;
    f->parent=ROOT_ID;
    int fx=w->x-4, fy=w->y-24;
    if (fx<=0 && fy<=0) {
        int framed=0;
        for (int i=0;i<MAX_WINDOWS;i++) if (windows[i].used && (is_server_frame(&windows[i]) || windows[i].frame_pending)) framed++;
        fx=(framed%8)*28;
        fy=(framed%8)*28;
    }
    if (fx<0) fx=0;
    if (fy<0) fy=0;
    f->w=(uint16_t)(w->w+8); f->h=(uint16_t)(w->h+28);
    if (fx+f->w>SW) fx=SW-f->w>0?SW-f->w:0;
    if (fy+f->h>SH) fy=SH-f->h>0?SH-f->h:0;
    f->x=(int16_t)fx; f->y=(int16_t)fy;
    f->bg=0x30343c; f->mapped=0; f->z=zcounter++;
    f->clientwin=w->id;
    w->frame=f->id;
    w->parent=f->id;
    w->x=4; w->y=24;
    if (!alloc_pixels(f)) memset(f->pixels,0,(size_t)f->w*f->h*4);
    return f;
}
static void update_frame_size(Window *w) {
    Window *f=window_at(w?w->frame:0);
    if (!f) return;
    f->w=(uint16_t)(w->w+8); f->h=(uint16_t)(w->h+28);
    alloc_pixels(f);
}

static int rect_intersect(int x,int y,int w,int h,int rx,int ry,int rw,int rh,int out[4]) {
    int x0=x>rx?x:rx, y0=y>ry?y:ry;
    int x1=(x+w)<(rx+rw)?x+w:rx+rw, y1=(y+h)<(ry+rh)?y+h:ry+rh;
    if (x1<=x0 || y1<=y0) return 0;
    out[0]=x0; out[1]=y0; out[2]=x1-x0; out[3]=y1-y0;
    return 1;
}
static void clip_window(Window *w,int *cx,int *cy,int *cw,int *ch) {
    int ax,ay; abs_pos(w,&ax,&ay);
    int x=ax,y=ay,width=w->w,height=w->h;
    Window *p=window_at(w->parent);
    while (p && p->id != ROOT_ID) {
        int px,py; abs_pos(p,&px,&py);
        int r[4];
        if (!rect_intersect(x,y,width,height,px,py,p->w,p->h,r)) { width=height=0; break; }
        x=r[0]; y=r[1]; width=r[2]; height=r[3];
        p=window_at(p->parent);
    }
    int r[4];
    if (rect_intersect(x,y,width,height,0,0,SW,SH,r)) {
        *cx=r[0]; *cy=r[1]; *cw=r[2]; *ch=r[3];
    } else {
        *cx=*cy=0; *cw=*ch=0;
    }
}
static void copy_window(Window *w) {
    if (!w || !mapped_chain(w) || !w->pixels || is_server_frame(w)) return;
    int ax,ay,cx,cy,cw,ch;
    abs_pos(w,&ax,&ay); clip_window(w,&cx,&cy,&cw,&ch);
    for (int yy=cy; yy<cy+ch; yy++) {
        uint32_t *dst=&framebuf[yy*SW+cx];
        uint32_t *src=&w->pixels[(yy-ay)*w->w+(cx-ax)];
        memcpy(dst,src,(size_t)cw*4);
    }
}
static int cmp_child_z(const void *a,const void *b) {
    const Window *aa=*(Window *const*)a, *bb=*(Window *const*)b;
    return aa->z < bb->z ? -1 : aa->z > bb->z;
}
static int collect_siblings(uint32_t parent,Window **list) {
    int n=0;
    for (int i=0;i<MAX_WINDOWS;i++) if (windows[i].used&&windows[i].parent==parent) list[n++]=&windows[i];
    qsort(list,n,sizeof list[0],cmp_child_z);
    return n;
}
static void assign_stacking(Window **list,int n) {
    for (int i=0;i<n;i++) list[i]->z=zcounter++;
}
static Window *stacking_target(Window *w) {
    if (!w) return NULL;
    if (w->frame) {
        Window *f=window_at(w->frame);
        if (f) return f;
    }
    return w;
}
static void restack_ordered(Window *w,int bottom) {
    if (!w) return;
    Window *list[MAX_WINDOWS],*out[MAX_WINDOWS];
    int n=collect_siblings(w->parent,list),at=-1,no=0;
    for (int i=0;i<n;i++) if (list[i]==w) at=i;
    if (at<0) return;
    for (int i=0;i<n;i++) if (i!=at) out[no++]=list[i];
    if (bottom) {
        for (int i=no;i>0;i--) out[i]=out[i-1];
        out[0]=w;
    } else out[no++]=w;
    assign_stacking(out,no);
}
static void restack_relative(Window *w,Window *sib,int below) {
    if (!w||!sib||w==sib||w->parent!=sib->parent) return;
    Window *list[MAX_WINDOWS],*out[MAX_WINDOWS];
    int n=collect_siblings(w->parent,list),wa=-1,sa=-1,no=0;
    for (int i=0;i<n;i++) {
        if (list[i]==w) wa=i;
        if (list[i]==sib) sa=i;
    }
    if (wa<0||sa<0) return;
    for (int i=0;i<n;i++) if (i!=wa) out[no++]=list[i];
    int pos=0;
    for (int i=0;i<no;i++) if (out[i]==sib) pos=i+(below?0:1);
    for (int i=no;i>pos;i--) out[i]=out[i-1];
    out[pos]=w;
    assign_stacking(out,no+1);
}
static void prop_text(Window *w,uint32_t atom,char *out,size_t cap) {
    if (!cap) return;
    out[0]=0;
    Prop *p=find_prop(w,atom);
    if (!p || !p->data) return;
    size_t n=p->bytes<cap-1?p->bytes:cap-1;
    memcpy(out,p->data,n); out[n]=0;
}
static Window *top_level_client(Window *w);
static void draw_frame_decor(Window *f) {
    if (!f || !mapped_chain(f)) return;
    int ax,ay; abs_pos(f,&ax,&ay);
    if (ax>=SW || ay>=SH || ax+f->w<=0 || ay+f->h<=0) return;
    Window *cw=window_at(f->clientwin);
    Window *focus_top=top_level_client(window_at(focus_window));
    int focused=cw && focus_top==cw;
    uint32_t border=focused?0x40536a:0x2d3036;
    uint32_t titlebg=focused?0x355d84:0x4a4d52;
    for (int y=ay;y<ay+(int)f->h;y++) {
        if (y<0||y>=SH) continue;
        for (int x=ax;x<ax+(int)f->w;x++) {
            if (x<0||x>=SW||y<0||y>=SH) continue;
            int dx=x-ax,dy=y-ay;
            uint32_t c;
            if (dx<4||dx>=(int)f->w-4||dy>=(int)f->h-4) c=border;
            else if (dy<24) c=titlebg;
            else continue;
            framebuf[y*SW+x]=c;
        }
    }
    /* close box */
    int bx=ax+(int)f->w-19, by=ay+5;
    for (int y=0;y<14;y++) for (int x=0;x<14;x++) {
        int px=bx+x,py=by+y;
        if (px>=0&&px<SW&&py>=0&&py<SH) {
            int edge=x==0||y==0||x==13||y==13;
            int cross=(x-y>=-1&&x-y<=1)||(x+y>=12&&x+y<=14);
            framebuf[py*SW+px]=edge?0x181a1d:cross?0xf0f0f0:0x7d2525;
        }
    }
    char title[96];
    if (cw) {
        prop_text(cw,atom_net_wm_name,title,sizeof title);
        if (!title[0]) prop_text(cw,atom_wm_name,title,sizeof title);
    } else title[0]=0;
    if (!title[0]) strcpy(title,"X11");
    int tx=ax+8,ty=ay+4;
    for (int i=0;title[i]&&i<32;i++) {
        unsigned char ch=(unsigned char)title[i];
        if (ch<32||ch>126) ch='?';
        for (int row=0;row<15;row++) {
            unsigned bits=x11_font[ch-32][row];
            for (int col=0;col<7;col++) if (bits&(0x80>>col)) {
                int px=tx+i*8+col,py=ty+row;
                if (px>=0&&px<SW&&py>=0&&py<SH) framebuf[py*SW+px]=0xf2f2f2;
            }
        }
    }
}
static void render_children(uint32_t parent) {
    Window *list[MAX_WINDOWS]; int n=0;
    for (int i=0;i<MAX_WINDOWS;i++) if (windows[i].used && windows[i].parent==parent && windows[i].mapped) list[n++]=&windows[i];
    qsort(list,n,sizeof list[0],cmp_child_z);
    for (int i=0;i<n;i++) {
        if (is_server_frame(list[i])) draw_frame_decor(list[i]);
        copy_window(list[i]);
        render_children(list[i]->id);
    }
}
static Window *hit_window(int x,int y);
static uint16_t cursor_shape_at_pointer(void) {
    Window *w=hit_window(pointer_x,pointer_y);
    while (w) {
        Cursor *c=cursor_at(w->cursor);
        if (c) return c->shape;
        if (!w->parent) break;
        w=window_at(w->parent);
    }
    return 68;
}

static void cursor_pixel(int x,int y,uint32_t color) {
    if (x>=0&&x<SW&&y>=0&&y<SH) framebuf[y*SW+x]=color;
}

static void draw_cursor(void) {
    static const uint16_t arrow[16]={
        0x8000,0xc000,0xe000,0xf000,0xf800,0xfc00,0xfe00,0xff00,
        0xff80,0xfc00,0xf600,0xe300,0x6300,0x0300,0x0180,0x0000
    };
    uint16_t shape=cursor_shape_at_pointer();
    if (shape==152) { /* XC_xterm */
        int cx=pointer_x, top=pointer_y-7;
        for (int y=0;y<16;y++) {
            cursor_pixel(cx,top+y,0xffffff);
            cursor_pixel(cx+1,top+y,0);
        }
        for (int dx=-3;dx<=4;dx++) {
            cursor_pixel(cx+dx,top,0);
            cursor_pixel(cx+dx,top+1,0);
            cursor_pixel(cx+dx,top+14,0);
            cursor_pixel(cx+dx,top+15,0);
        }
        return;
    }
    for (int y=0;y<16;y++) for (int x=0;x<16;x++) {
        int px=pointer_x+x-2,py=pointer_y+y-2;
        if (px<0||px>=SW||py<0||py>=SH) continue;
        if (arrow[y]&(0x8000>>x)) {
            uint32_t *p=&framebuf[py*SW+px];
            if (x==0||y==0||x==15||y==15) *p=0;
            else *p=0xffffff-*p;
        }
    }
}
static uint64_t present_clock_ms(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC,&ts)) return server_time;
    return (uint64_t)ts.tv_sec*1000+(uint64_t)ts.tv_nsec/1000000;
}

static void focus_content(Window *w);
static void expose_tree(Window *w);
static void realize_pending_frames(void) {
    uint64_t now=present_clock_ms();
    for (int i=0;i<MAX_WINDOWS;i++) {
        Window *w=&windows[i];
        if (!w->used || !w->frame_pending) continue;
        if (now-w->frame_pending_since<100) continue;
        w->frame_pending=0;
        if (w->mapped || w->owner<0) continue;
        Window *f=ensure_frame(w);
        if (!f) continue;
        f->mapped=1;
        f->z=zcounter++;
        w->mapped=1;
        w->z=zcounter++;
        focus_content(w);
#ifndef HOST_TEST
        kui_raise(0);
#endif
        send_map(w,19);
        expose_tree(w);
        dirty=1;
    }
}


static int resize_screen(int w, int h) {
    if (w<320) w=320;
    if (h<240) h=240;
    if (w>MAX_SCREEN_W) w=MAX_SCREEN_W;
    if (h>MAX_SCREEN_H) h=MAX_SCREEN_H;
    if (framebuf && w==SW && h==SH) return 0;
    uint32_t *next=calloc((size_t)w*h,4);
    if (!next) return -1;
    free(framebuf);
    framebuf=next;
    SW=w; SH=h;
    Window *root=window_at(ROOT_ID);
    if (root) {
        root->w=(uint16_t)w; root->h=(uint16_t)h;
        alloc_pixels(root);
    }
    if (pointer_x>=SW) pointer_x=SW-1;
    if (pointer_y>=SH) pointer_y=SH-1;
    dirty=1;
    return 0;
}

static void poll_surface_viewport(void) {
    int32_t size[2]={0,0};
    if (!kui_viewport(0,size) && size[0]>0 && size[1]>0) {
        if ((size[0]!=SW || size[1]!=SH) && resize_screen(size[0],size[1])<0) return;
    }
}

static void draw_root_menu(void);

static void present_screen(void) {
    static uint64_t last_present;
    uint64_t now=present_clock_ms();
    if (last_present && now-last_present<33) return;
    last_present=now;
    if (!surface_open) {
        int any=0;
        for (int i=0;i<MAX_WINDOWS;i++)
            if (windows[i].used && windows[i].owner>=0 && windows[i].mapped) any=1;
        if (!any) return;
        if (kui_window(0,framebuf,SW,SH)) return;
        kui_title(0,"X11");
        surface_open=1;
    }
    memset(framebuf,0x24,(size_t)SW*SH*4);
    for (int y=0;y<SH;y++) for (int x=0;x<SW;x++) {
        framebuf[y*SW+x]=((x/32+y/32)&1)?0x273240:0x222c38;
    }
    render_children(ROOT_ID);
    draw_root_menu();
    draw_cursor();
    kui_window(0,framebuf,SW,SH);
#ifdef HOST_TEST
    static int dumps;
    if (dumps<60) {
        dumps++;
        fprintf(stderr,"present %d\n",dumps);
        for (int i=0;i<MAX_WINDOWS;i++) if (windows[i].used) {
            unsigned long nonwhite=0;
            if (windows[i].pixels) for (int q=0;q<windows[i].w*windows[i].h;q++) if ((windows[i].pixels[q]&0xffffff)!=0xffffff) nonwhite++;
            fprintf(stderr," win %x p=%x x=%d y=%d w=%d h=%d m=%d z=%lu owner=%d mask=%lx frame=%x client=%x pix=%d nw=%lu\n",
                windows[i].id,windows[i].parent,windows[i].x,windows[i].y,windows[i].w,windows[i].h,windows[i].mapped,
                (unsigned long)windows[i].z,windows[i].owner,(unsigned long)windows[i].event_mask,windows[i].frame,windows[i].clientwin,windows[i].pixels!=0,nonwhite);
        }
        for (int i=0;i<MAX_PIXMAPS;i++) if (pixmaps[i].used) {
            unsigned long nonwhite=0;
            if (pixmaps[i].pixels) for (int q=0;q<pixmaps[i].w*pixmaps[i].h;q++) if ((pixmaps[i].pixels[q]&0xffffff)!=0xffffff) nonwhite++;
            fprintf(stderr," pix %x w=%d h=%d nw=%lu\n",pixmaps[i].id,pixmaps[i].w,pixmaps[i].h,nonwhite);
        }
    }
#endif
    dirty=0;
}

static Window *hit_recursive(uint32_t parent,int x,int y) {
    Window *best=NULL;
    for (;;) {
        Window *top=NULL;
        for (int i=0;i<MAX_WINDOWS;i++) {
            Window *w=&windows[i];
            if (!w->used || w->parent!=parent || !w->mapped) continue;
            int ax,ay; abs_pos(w,&ax,&ay);
            if (x<ax||y<ay||x>=ax+w->w||y>=ay+w->h) continue;
            if (!top || w->z>top->z) top=w;
        }
        if (!top) return best;
        best=top;
        parent=top->id;
    }
}
static Window *hit_window(int x,int y) { Window *w=hit_recursive(ROOT_ID,x,y); return w?w:window_at(ROOT_ID); }
static Window *client_for_input(Window *w) {
    for (int depth=0; w && depth<MAX_WINDOWS; depth++) {
        if (w->owner>=0) return w;
        w=window_at(w->clientwin);
    }
    return NULL;
}

static Window *top_level_client(Window *w) {
    if (!w) return NULL;
    if (is_server_frame(w)) return window_at(w->clientwin);
    Window *top=NULL;
    for (int depth=0; w && depth<MAX_WINDOWS; depth++, w=window_at(w->parent)) {
        if (w->owner>=0) top=w;
        if (w->id==ROOT_ID || is_server_frame(w)) break;
    }
    return top;
}

static int keycode_for_char(int key, unsigned *state) {
    char c=(char)key;
    if (c>=1&&c<=26) {
        *state|=CONTROL_MASK;
        c=(char)(c-1+'a');
    }
    if (c>='a'&&c<='z') {
        static const char letters[]="qwertyuiopasdfghjklzxcvbnm";
        static const int qrow[10]={24,25,26,27,28,29,30,31,32,33};
        static const int arow[9]={38,39,40,41,42,43,44,45,46};
        static const int zrow[7]={52,53,54,55,56,57,58};
        const char *p=strchr(letters,c);
        int idx=p?p-letters:0;
        if (idx<10) return qrow[idx];
        if (idx<19) return arow[idx-10];
        return zrow[idx-19];
    }
    if (c>='A'&&c<='Z') { *state|=SHIFT_MASK; return keycode_for_char(c-'A'+'a',state); }
    if (c>='0'&&c<='9') return c=='0'?19:10+c-'1';
    switch (key) {
        case 13: return 36;
        case 27: return 9;
        case 8: return 22;
        case 9: return 23;
        case ' ': return 65;
        case 0x101: return 111;
        case 0x102: return 116;
        case 0x103: return 113;
        case 0x104: return 114;
        case 0x105: return 110;
        case 0x106: return 115;
        case 0x107: return 119;
        case 0x108: return 112;
        case 0x109: return 117;
        case '-': return 20; case '=': return 21;
        case '[': return 34; case ']': return 35;
        case ';': return 47; case '\'': return 48; case '`': return 49;
        case '\\': return 51; case ',': return 59; case '.': return 60; case '/': return 61;
        case '!': *state|=SHIFT_MASK; return 10; case '@': *state|=SHIFT_MASK; return 11;
        case '#': *state|=SHIFT_MASK; return 12; case '$': *state|=SHIFT_MASK; return 13;
        case '%': *state|=SHIFT_MASK; return 14; case '^': *state|=SHIFT_MASK; return 15;
        case '&': *state|=SHIFT_MASK; return 16; case '*': *state|=SHIFT_MASK; return 17;
        case '(': *state|=SHIFT_MASK; return 18; case ')': *state|=SHIFT_MASK; return 19;
        case '_': *state|=SHIFT_MASK; return 20; case '+': *state|=SHIFT_MASK; return 21;
        case '{': *state|=SHIFT_MASK; return 34; case '}': *state|=SHIFT_MASK; return 35;
        case ':': *state|=SHIFT_MASK; return 47; case '"': *state|=SHIFT_MASK; return 48;
        case '~': *state|=SHIFT_MASK; return 49; case '|': *state|=SHIFT_MASK; return 51;
        case '<': *state|=SHIFT_MASK; return 59; case '>': *state|=SHIFT_MASK; return 60;
        case '?': *state|=SHIFT_MASK; return 61;
    }
    return 0;
}
static unsigned x_modifiers(unsigned kui) {
    unsigned state=0;
    if (kui&1) state|=SHIFT_MASK;
    if (kui&2) state|=CONTROL_MASK;
    if (kui&4) state|=MOD1_MASK;
    return state;
}

typedef struct Drag {
    int mode;
    uint32_t frame;
    int startx,starty,origx,origy,origw,origh;
} Drag;
static Drag drag;

static void focus_exact(Window *w) {
    if (!w) return;
    Window *old=window_at(focus_window);
    if (old!=w) {
        send_focus(old,0);
        focus_window=w->id;
        send_focus(w,1);
        dirty=1;
    }
}

static void focus_content(Window *w) {
    focus_exact(top_level_client(w));
}
static int frame_part(Window *f,int x,int y,int *mode) {
    if (!is_server_frame(f)) return 0;
    int ax,ay; abs_pos(f,&ax,&ay);
    int dx=x-ax,dy=y-ay;
    if (dy>=0&&dy<24) {
        if (dx>=(int)f->w-20&&dx<(int)f->w-5&&dy>=4&&dy<19) *mode=3;
        else *mode=1;
        return 1;
    }
    if (dx>=(int)f->w-16&&dy>=(int)f->h-16) { *mode=2; return 1; }
    return 0;
}
static void resize_client_events(Window *w,int nw,int nh,int notify) {
    if (!w || nw<1||nh<1||nw>SW*2||nh>SH*2) return;
    int ow=w->w, oh=w->h;
    w->w=(uint16_t)nw; w->h=(uint16_t)nh;
    if (resize_pixels(w,ow,oh)) { w->w=(uint16_t)ow; w->h=(uint16_t)oh; return; }
    update_frame_size(w);
    if (notify) {
        send_configure(w);
        send_expose(w,0,0,w->w,w->h,0);
    }
    dirty=1;
}
static void resize_client(Window *w,int nw,int nh) {
    resize_client_events(w,nw,nh,1);
}

static Window *pointer_event_target(Window *target, unsigned event_bit, unsigned *effective_mask) {
    Window *grab=window_at(pointer_grab);
    if (grab) {
        Window *normal=client_for_input(target);
        if (pointer_grab_owner_events && normal && normal->owner==grab->owner
            && (normal->event_mask & event_bit)) {
            *effective_mask=normal->event_mask;
            return normal;
        }
        *effective_mask=pointer_grab_mask;
        return client_for_input(grab);
    }
    grab=window_at(implicit_pointer_grab);
    if (grab) {
        Window *w=client_for_input(grab);
        if (w) *effective_mask=w->event_mask;
        return w;
    }
    Window *w=client_for_input(target);
    if (w) *effective_mask=w->event_mask;
    return w;
}

static void close_x_session(void);

/* Ask a client to close gracefully; returns 0 when the client does not
   support WM_DELETE_WINDOW and can only be dropped. */
static int send_wm_delete(Window *cw) {
    uint32_t del=atom_wm_delete;
    Prop *p=find_prop(cw,atom_wm_protocols);
    int proto=0;
    if (p) for (uint32_t i=0;i+4<=p->bytes;i+=4) if (ru32(p->data+i)==del) proto=1;
    if (!proto) return 0;
    uint8_t e[32]={0}; e[0]=33; e[1]=32; wi16(e+2,event_seq(cw)); wu32(e+4,cw->id); wu32(e+8,atom_wm_protocols);
    wu32(e+12,del); wu32(e+16,server_time);
    send_event(cw->owner,e);
    return 1;
}

static int exit_requested;
/* Session exit is a graceful-close request first: Emacs and other
   WM_DELETE-aware clients get their save prompt while the session stays
   visible, and the session only ends once every client has finished.
   There is no timeout — forced disconnection is the explicit second
   exit request, which the root menu relabels as a force action. */
static void request_x_exit(void) {
    if (exit_requested) { close_x_session(); return; }
    int active=0;
    for (int i=0;i<MAX_CLIENTS;i++) if (clients[i].active) active=1;
    if (!active) { close_x_session(); return; }
    exit_requested=1;
    for (int i=0;i<MAX_WINDOWS;i++) {
        Window *w=&windows[i];
        if (w->used && w->owner>=0 && w->mapped && w->frame) send_wm_delete(w);
    }
    root_menu_open=0;
    dirty=1;
}

static Window *enclosing_server_frame(Window *w) {
    while (w) {
        if (is_server_frame(w)) return w;
        if (w->parent==ROOT_ID) break;
        w=window_at(w->parent);
    }
    return NULL;
}


static void process_button_press(Window *target,int button) {
    if (root_menu_open) {
        int inside=pointer_x>=root_menu_x && pointer_x<root_menu_x+ROOT_MENU_W
            && pointer_y>=root_menu_y && pointer_y<root_menu_y+ROOT_MENU_H;
        if (button==1 && inside) {
            int item=(pointer_y-root_menu_y)/ROOT_MENU_ITEM_H;
            if (item==0) { request_x_exit(); return; }
            root_menu_open=0;
            dirty=1;
            return;
        }
        if (button==1 || button==3) {
            root_menu_open=0;
            dirty=1;
            if (button==1) return;
        }
    }
    if (button==3 && target && target->id==ROOT_ID) {
        root_menu_open=1;
        root_menu_x=pointer_x;
        root_menu_y=pointer_y;
        if (root_menu_x+ROOT_MENU_W>SW) root_menu_x=SW-ROOT_MENU_W;
        if (root_menu_y+ROOT_MENU_H>SH) root_menu_y=SH-ROOT_MENU_H;
        dirty=1;
        return;
    }
    int mode=0;
    Window *f=is_server_frame(target)?target:NULL;
    if (!f && button==1) {
        Window *of=enclosing_server_frame(target);
        if (of) {
            int ax,ay; abs_pos(of,&ax,&ay);
            if (pointer_x>=ax+(int)of->w-16 && pointer_y>=ay+(int)of->h-16
                && pointer_x<ax+(int)of->w && pointer_y<ay+(int)of->h) {
                f=of; mode=2;
            }
        }
    }
    if (button==1 && f && (mode==2 || frame_part(f,pointer_x,pointer_y,&mode))) {
        if (mode==3) {
            Window *cw=window_at(f->clientwin);
            if (cw) {
                if (!send_wm_delete(cw) && cw->owner>=0) close_client(cw->owner);
            }
            return;
        }
        drag.mode=mode; drag.frame=f->id; drag.startx=pointer_x; drag.starty=pointer_y;
        drag.origx=f->x; drag.origy=f->y;
        Window *cw=window_at(f->clientwin);
        drag.origw=cw?cw->w:f->w-8; drag.origh=cw?cw->h:f->h-28;
        f->z=zcounter++;
        focus_content(f);
        dirty=1;
        return;
    }
    if (!pointer_grab) {
        for (int i=0;i<32;i++) {
            PassiveGrab *g=&passive_grabs[i];
            if (!g->used || (g->button && g->button!=button)) continue;
            unsigned mods=x_modifiers(modifier_state)|raw_modifier_state;
            if (g->modifiers!=ANY_MODIFIER && g->modifiers!=(mods&0xff)) continue;
            Window *gw=window_at(g->win), *hit=client_for_input(target);
            if (!gw || !hit || hit->owner!=g->owner) continue;
            for (Window *q=hit;q;q=window_at(q->parent)) {
                if (q==gw) {
                    pointer_grab=g->win; pointer_grab_mask=g->mask;
                    pointer_grab_owner_events=g->owner_events; pointer_grab_passive=1;
                    break;
                }
                if (q->parent==ROOT_ID) break;
            }
            if (pointer_grab) break;
        }
    }
    unsigned mask=0;
    Window *w=pointer_event_target(target,EV_BUTTON_PRESS,&mask);
    if (!w) return;
    if (button==1) focus_content(w);
    if (!(mask & EV_BUTTON_PRESS)) return;
    if (!pointer_grab) implicit_pointer_grab=w->id;
    int ax,ay; abs_pos(w,&ax,&ay);
    uint8_t e[32];
    unsigned state=x_modifiers(modifier_state)|pointer_buttons;
    fill_input_event(e,w,4,(uint8_t)button,server_time,pointer_x-ax,pointer_y-ay,state);
    send_event(w->owner,e);
}
static void process_button_release(Window *target,int button) {
    if (drag.mode) {
        if (button==1) {
            Window *f=window_at(drag.frame);
            Window *cw=f?window_at(f->clientwin):NULL;
            int mode=drag.mode;
            drag.mode=0;
            if (mode==2 && cw) {
                send_configure(cw);
                send_expose(cw,0,0,cw->w,cw->h,0);
            }
        }
        return;
    }
    unsigned released_mask=button==1?BTN1:button==2?BTN2:button==3?BTN3:button==4?BTN4:BTN5;
    unsigned remaining=pointer_buttons&~released_mask;
    unsigned mask=0;
    Window *w=pointer_event_target(target,EV_BUTTON_RELEASE,&mask);
    if (w && (mask & EV_BUTTON_RELEASE)) {
        int ax,ay; abs_pos(w,&ax,&ay);
        uint8_t e[32];
        unsigned state=x_modifiers(modifier_state)|pointer_buttons;
        fill_input_event(e,w,5,(uint8_t)button,server_time,pointer_x-ax,pointer_y-ay,state);
        send_event(w->owner,e);
    }
    /* The implicit grab ends when the last button goes up even if the
       grabbing window did not select ButtonRelease. Otherwise one plain
       click can retarget every later mouse event for the rest of the
       session. */
    if (!remaining) {
        implicit_pointer_grab=0;
        if (pointer_grab_passive) {
            pointer_grab=0; pointer_grab_mask=0; pointer_grab_owner_events=0; pointer_grab_passive=0;
        }
    }
}
static void send_crossing(Window *w, int enter) {
    if (!w || w->owner<0 || !(w->event_mask & (enter?EV_ENTER_WINDOW:EV_LEAVE_WINDOW))) return;
    int ax,ay; abs_pos(w,&ax,&ay);
    uint8_t e[32];
    fill_input_event(e,w,enter?7:8,0,server_time,pointer_x-ax,pointer_y-ay,
        x_modifiers(modifier_state)|pointer_buttons);
    e[8]=0; e[9]=0;
    send_event(w->owner,e);
}

static void process_motion(Window *target) {
    static uint32_t hover;
    Window *input=client_for_input(target);
    uint32_t now=input?input->id:0;
    if (now!=hover) {
        send_crossing(window_at(hover),0);
        hover=now;
        send_crossing(window_at(hover),1);
    }
    if (drag.mode) {
        Window *f=window_at(drag.frame);
        if (f) {
            int dx=pointer_x-drag.startx,dy=pointer_y-drag.starty;
            if (drag.mode==1) {
                f->x=(int16_t)(drag.origx+dx); f->y=(int16_t)(drag.origy+dy);
            } else {
                Window *cw=window_at(f->clientwin);
                resize_client_events(cw,drag.origw+dx,drag.origh+dy,0);
            }
            dirty=1;
        }
        return;
    }
    unsigned mask=0;
    Window *w=pointer_event_target(target,EV_POINTER_MOTION|EV_BUTTON_MOTION,&mask);
    if (!w) return;
    if (!(mask & (EV_POINTER_MOTION|EV_BUTTON_MOTION))) return;
    int ax,ay; abs_pos(w,&ax,&ay);
    uint8_t e[32];
    unsigned state=x_modifiers(modifier_state)|pointer_buttons;
    fill_input_event(e,w,6,0,server_time,pointer_x-ax,pointer_y-ay,state);
    send_event(w->owner,e);
}
static Window *key_target(void) {
    Window *w=window_at(keyboard_grab);
    if (!w) w=window_at(focus_window);
    if (!w || !mapped_chain(w)) w=client_for_input(hit_window(pointer_x,pointer_y));
    return w;
}
static void send_key_input(Window *w,int press,int code,unsigned state) {
    if (!w || !(w->event_mask & (press?EV_KEY_PRESS:EV_KEY_RELEASE))) return;
    int ax,ay; abs_pos(w,&ax,&ay);
    uint8_t e[32];
    fill_input_event(e,w,press?2:3,(uint8_t)code,server_time,pointer_x-ax,pointer_y-ay,state);
    send_event(w->owner,e);
}
static void process_key(int key) {
    Window *w=key_target();
    if (!w) return;
    unsigned state=x_modifiers(modifier_state);
    int code=keycode_for_char(key,&state);
    if (!code) return;
    send_key_input(w,1,code,state);
    send_key_input(w,0,code,state);
}
static int scan_xkey(int scan,int extended) {
    if (extended) {
        switch (scan) {
            case 0x1c: return 104; case 0x1d: return 105; case 0x38: return 108;
            case 0x47: return 110; case 0x48: return 111; case 0x49: return 112;
            case 0x4b: return 113; case 0x4d: return 114; case 0x4f: return 115;
            case 0x50: return 116; case 0x51: return 117; case 0x52: return 118;
            case 0x53: return 119; case 0x5b: return 133; case 0x5c: return 134;
        }
        return 0;
    }
    if (scan==0x57) return 95;
    if (scan==0x58) return 96;
    if (scan>=1&&scan<=0x60) return scan+8;
    return 0;
}
static unsigned key_modifier_bit(int code) {
    switch (code) {
        case 50: case 62: return SHIFT_MASK;
        case 37: case 105: return CONTROL_MASK;
        case 64: case 108: return MOD1_MASK;
        case 133: case 134: return MOD4_MASK;
    }
    return 0;
}
static uint8_t raw_keys_down[32];
static int repeat_code;
static uint64_t repeat_due;
static void process_raw_key(int key) {
    int scan=key&0x7f;
    int press=(key&KUI_RAW_PRESSED)!=0;
    int code=scan_xkey(scan,(key&KUI_RAW_EXTENDED)!=0);
    if (!code) return;
    if (press && scan==1 && (raw_modifier_state&CONTROL_MASK) && (raw_modifier_state&MOD1_MASK)) { request_x_exit(); return; }
    Window *w=key_target();
    unsigned state=raw_modifier_state;
    send_key_input(w,press,code,state);
    if (press) raw_keys_down[code/8]|=1u<<(code%8);
    else raw_keys_down[code/8]&=~(1u<<(code%8));
    unsigned bit=key_modifier_bit(code);
    if (bit) {
        if (press) {
            raw_modifier_state|=bit;
        } else {
            /* Left and right variants share one bit; only clear it once no
               key feeding it is still held. */
            static const int modcodes[]={50,62,37,105,64,108,133,134};
            int still=0;
            for (int i=0;i<8;i++)
                if (key_modifier_bit(modcodes[i])==bit
                    && (raw_keys_down[modcodes[i]/8]>>(modcodes[i]%8))&1)
                    still=1;
            if (!still) raw_modifier_state&=~bit;
        }
    }
    if (press) {
        if (!bit) {
            repeat_code=code;
            repeat_due=present_clock_ms()+400;
        }
    } else if (code==repeat_code) {
        repeat_code=0;
    }
}
static void poll_kui_input(void) {
    kui_raw_input in;
    static int have, ox, oy, saw_raw;
    static unsigned ob;
    memset(&in,0,sizeof in);
    if (kui_poll_raw(0,&in)) return;
    server_time += 5;
    modifier_state=(unsigned)in.modifiers;
    if (!have) { have=1; ox=in.x; oy=in.y; ob=in.buttons; }
    int moved=(in.x!=ox||in.y!=oy);
    pointer_x=in.x<0?ox:in.x; pointer_y=in.y<0?oy:in.y;
    Window *target=hit_window(pointer_x,pointer_y);
    if (moved) {
        process_motion(target);
        /* The software cursor follows every move even when no client
           selected motion events. */
        dirty=1;
    }
    static const int xbutton[3]={1,3,2};
    static const unsigned xmask[3]={BTN1,BTN3,BTN2};
    for (int bit=0;bit<3;bit++) {
        int down=(in.buttons&(1<<bit))!=0, old=(ob&(1<<bit))!=0;
        if (down&&!old) { process_button_press(target,xbutton[bit]); pointer_buttons|=xmask[bit]; }
        if (!down&&old) { process_button_release(target,xbutton[bit]); pointer_buttons&=~xmask[bit]; }
    }
    if (in.wheel) {
        int button=in.wheel>0?4:5;
        int steps=in.wheel>0?in.wheel:-in.wheel;
        if (steps>8) steps=8;
        while (steps--) {
            process_button_press(target,button);
            process_button_release(target,button);
        }
    }
    if (in.raw_key) {
        saw_raw=1;
        process_raw_key(in.raw_key);
    }
    if (in.key && !saw_raw) {
        process_key(in.key);
    }
    ox=in.x; oy=in.y; ob=in.buttons;
}

typedef struct Target {
    uint32_t *pixels;
    int w,h;
    Window *win;
    Pixmap *pix;
} Target;
static int get_target(uint32_t id, Target *t) {
    memset(t,0,sizeof *t);
    Window *w=window_at(id);
    if (w) {
        t->pixels=w->pixels; t->w=w->w; t->h=w->h; t->win=w;
        return t->pixels?1:0;
    }
    Pixmap *p=pixmap_at(id);
    if (p) {
        t->pixels=p->pixels; t->w=p->w; t->h=p->h; t->pix=p;
        return t->pixels?1:0;
    }
    return 0;
}
static uint32_t raster(uint32_t src,uint32_t dst,uint8_t op) {
    switch (op) {
        case 0: return 0;
        case 1: return src&dst;
        case 2: return src&~dst;
        case 3: return src;
        case 4: return ~src&dst;
        case 5: return dst;
        case 6: return src^dst;
        case 7: return src|dst;
        case 8: return ~(src|dst);
        case 9: return ~(src^dst);
        case 10: return ~dst;
        case 11: return src|~dst;
        case 12: return ~src;
        case 13: return ~src|dst;
        case 14: return ~(src&dst);
        case 15: return 0xffffff;
    }
    return src;
}
static int gc_clip(GC *gc,int x,int y) {
    if (!gc || !gc->clip_mask) return 1;
    if (!gc->clip_count) {
        return x>=gc->clip_x && y>=gc->clip_y && x<gc->clip_x+gc->clip_w && y<gc->clip_y+gc->clip_h;
    }
    for (int i=0;i<gc->clip_count;i++) {
        if (x>=gc->clip_rx[i] && y>=gc->clip_ry[i] &&
            x<gc->clip_rx[i]+gc->clip_rw[i] && y<gc->clip_ry[i]+gc->clip_rh[i]) return 1;
    }
    return 0;
}
static void draw_point(Target *t,GC *gc,int x,int y,uint32_t color) {
    if (!t->pixels || x<0||y<0||x>=t->w||y>=t->h || (gc&&!gc_clip(gc,x,y))) return;
    uint32_t *p=&t->pixels[y*t->w+x];
    uint8_t op=gc?gc->function:3;
    uint32_t mask=gc?gc->plane_mask:0xffffff;
    uint32_t v=raster(color&0xffffff,*p,op);
    *p=(*p&~mask)|(v&mask);
    if (t->win) dirty=1;
}
static void draw_line(Target *t,GC *gc,int x0,int y0,int x1,int y1) {
    int dx=abs(x1-x0),sx=x0<x1?1:-1;
    int dy=-abs(y1-y0),sy=y0<y1?1:-1;
    int err=dx+dy;
    for (;;) {
        draw_point(t,gc,x0,y0,gc?gc->fg:0);
        if (x0==x1&&y0==y1) break;
        int e2=2*err;
        if (e2>=dy) { err+=dy; x0+=sx; }
        if (e2<=dx) { err+=dx; y0+=sy; }
    }
}
static void fill_rect(Target *t,GC *gc,int x,int y,int w,int h,uint32_t color) {
    if (x<0) { w+=x; x=0; } if (y<0) { h+=y; y=0; }
    if (x+w>t->w) w=t->w-x; if (y+h>t->h) h=t->h-y;
    if (w<=0||h<=0) return;
    for (int yy=y;yy<y+h;yy++) for (int xx=x;xx<x+w;xx++) draw_point(t,gc,xx,yy,color);
}
static void draw_rect(Target *t,GC *gc,int x,int y,int w,int h) {
    if (!w||!h) return;
    draw_line(t,gc,x,y,x+w-1,y); draw_line(t,gc,x+w-1,y,x+w-1,y+h-1);
    draw_line(t,gc,x+w-1,y+h-1,x,y+h-1); draw_line(t,gc,x,y+h-1,x,y);
}
static void copy_area(Target *src,Target *dst,GC *gc,int sx,int sy,int dx,int dy,int w,int h) {
    if (!src->pixels||!dst->pixels||w<=0||h<=0) return;
    uint32_t *tmp=malloc((size_t)w*h*4);
    if (!tmp) return;
    for (int y=0;y<h;y++) for (int x=0;x<w;x++) {
        int xx=sx+x,yy=sy+y;
        tmp[y*w+x]=(xx>=0&&yy>=0&&xx<src->w&&yy<src->h)?src->pixels[yy*src->w+xx]:0;
    }
    for (int y=0;y<h;y++) for (int x=0;x<w;x++) draw_point(dst,gc,dx+x,dy+y,tmp[y*w+x]);
    free(tmp);
    if (dst->win) dirty=1;
}
static void draw_glyph(Target *t,GC *gc,int x,int y,unsigned char ch) {
    if (ch<32||ch>126) ch='?';
    const unsigned char *rows=x11_font[ch-32];
    for (int row=0;row<16;row++) for (int col=0;col<7;col++)
        if (rows[row]&(0x80>>col)) draw_point(t,gc,x+col,y+row,gc?gc->fg:0);
}
static void draw_text(Target *t,GC *gc,int x,int baseline,const uint8_t *s,int len,int image) {
    int top=baseline-12;
    if (image) fill_rect(t,gc,x,top,len*8,16,gc?gc->bg:0xffffff);
    for (int i=0;i<len;i++) draw_glyph(t,gc,x+i*8,top,s[i]);
}
static void draw_text16(Target *t,GC *gc,int x,int baseline,const uint8_t *s,int len,int image) {
    int top=baseline-12;
    if (image) fill_rect(t,gc,x,top,len*8,16,gc?gc->bg:0xffffff);
    for (int i=0;i<len;i++) {
        unsigned ch=((unsigned)s[i*2]<<8)|s[i*2+1];
        draw_glyph(t,gc,x+i*8,top,ch<128?(unsigned char)ch:'?');
    }
}
static void draw_root_menu(void) {
    if (!root_menu_open) return;
    Target t={framebuf,SW,SH,NULL,NULL};
    GC gc={0};
    gc.function=3; gc.plane_mask=0xffffff; gc.fg=0x111111; gc.bg=0xe6e6e6;
    int x=root_menu_x,y=root_menu_y;
    fill_rect(&t,&gc,x,y,ROOT_MENU_W,ROOT_MENU_H,0xe6e6e6);
    draw_rect(&t,&gc,x,y,ROOT_MENU_W,ROOT_MENU_H);
    draw_line(&t,&gc,x,y+ROOT_MENU_ITEM_H,x+ROOT_MENU_W-1,y+ROOT_MENU_ITEM_H);
    if (exit_requested) draw_text(&t,&gc,x+10,y+18,(const uint8_t*)"Force X11 exit now",18,0);
    else draw_text(&t,&gc,x+10,y+18,(const uint8_t*)"Exit X11   Ctrl+Alt+Esc",23,0);
    draw_text(&t,&gc,x+10,y+44,(const uint8_t*)"Close menu",10,0);
}

static void draw_arc(Target *t,GC *gc,int x,int y,int w,int h,int a1,int a2,int fill) {
    if (w<=0||h<=0) return;
    if (a2<=0) return;
    if (a2>23040) a2=23040;
    double cx=x+w/2.0,cy=y+h/2.0,rx=w/2.0,ry=h/2.0;
    int steps=(w+h)*2+32;
    for (int i=0;i<=steps;i++) {
        double ang=(a1+(double)a2*i/steps)*3.141592653589793/(64.0*180.0);
        /* X angles are counter-clockwise with y down. */
        int px=(int)(cx+rx*__builtin_cos(ang));
        int py=(int)(cy-ry*__builtin_sin(ang));
        if (fill) draw_line(t,gc,(int)cx,(int)cy,px,py);
        else draw_point(t,gc,px,py,gc?gc->fg:0);
    }
}

static uint32_t lookup_named_color(const char *name,size_t len,int *ok) {
    char n[64]; *ok=1;
    if (len>=sizeof n) { *ok=0; return 0; }
    memcpy(n,name,len); n[len]=0;
    for (char *p=n;*p;p++) if (*p>='A'&&*p<='Z') *p+=32;
    if (n[0]=='#') {
        unsigned v=0; int digits=0;
        for (int i=1;n[i];i++,digits++) {
            char c=n[i]; unsigned x;
            if (c>='0'&&c<='9') x=c-'0'; else if (c>='a'&&c<='f') x=c-'a'+10; else { *ok=0; return 0; }
            v=v*16+x;
        }
        if (digits==3) return ((v>>8)&15)*0x110000 + ((v>>4)&15)*0x1100 + (v&15)*0x11;
        if (digits==6) return v&0xffffff;
        *ok=0; return 0;
    }
    char key[64]; size_t ki=0;
    for (size_t i=0;n[i]&&ki+1<sizeof key;i++) if (n[i]!=' '&&n[i]!='\t') key[ki++]=n[i];
    key[ki]=0;
    if ((!strncmp(key,"gray",4)||!strncmp(key,"grey",4))&&key[4]) {
        char *end=0; long pct=strtol(key+4,&end,10);
        if (!*end&&pct>=0&&pct<=100) {
            unsigned v=(unsigned)((pct*255+50)/100);
            return v*0x010101;
        }
    }
    for (size_t i=0;i<sizeof x11_colors/sizeof x11_colors[0];i++) if (!strcmp(key,x11_colors[i].name)) return x11_colors[i].value;
    *ok=0; return 0;
}

static int resource_exists(uint32_t id) {
    return window_at(id)||pixmap_at(id)||gc_at(id)||font_at(id)||cursor_at(id)||id==ROOT_ID||id==COLORMAP_ID;
}
static int new_resource_ok(Client *c,uint32_t id) {
    (void)c;
    return id && !resource_exists(id);
}
static void apply_window_values(Window *w,uint32_t mask,const uint8_t *v) {
    unsigned at=0;
    for (int bit=0;bit<15;bit++) if (mask&(1u<<bit)) {
        uint32_t x=ru32(v+at); at+=4;
        switch (bit) {
            case 1: w->bg=x&0xffffff; if (w->pixels) for (size_t i=0;i<(size_t)w->w*w->h;i++) w->pixels[i]=w->bg; break;
            case 3: w->border_pixel=x&0xffffff; break;
            case 9: w->override_redirect=x!=0; break;
            case 11: w->event_mask=x; break;
            case 14: w->cursor=x; break;
            default: break;
        }
    }
}
static void apply_gc_values(GC *g,uint32_t mask,const uint8_t *v) {
    unsigned at=0;
    for (int bit=0;bit<23;bit++) if (mask&(1u<<bit)) {
        uint32_t x=ru32(v+at); at+=4;
        switch (bit) {
            case 0: g->function=x&15; break;
            case 1: g->plane_mask=x&0xffffff; break;
            case 2: g->fg=x&0xffffff; break;
            case 3: g->bg=x&0xffffff; break;
            case 4: g->line_width=x; break;
            case 5: g->line_style=x; break;
            case 6: g->cap_style=x; break;
            case 7: g->join_style=x; break;
            case 8: g->fill_style=x; break;
            case 9: g->fill_rule=x; break;
            case 10: g->tile=x; break;
            case 11: g->stipple=x; break;
            case 12: g->ts_x=(int16_t)x; break;
            case 13: g->ts_y=(int16_t)x; break;
            case 14: g->font=x; break;
            case 15: g->subwindow=x; break;
            case 16: g->graphics_exposures=x; break;
            case 17: g->clip_x=(int16_t)x; break;
            case 18: g->clip_y=(int16_t)x; break;
            case 19: g->clip_mask=x; if (!x) { g->clip_w=g->clip_h=0xffff; } break;
            case 20: g->dash_offset=x; break;
            case 21: g->dashes=x; break;
            case 22: g->arc_mode=x; break;
        }
    }
}
static uint32_t mask_bytes(uint32_t mask,int bits) {
    uint32_t n=0;
    for (int i=0;i<bits;i++) if (mask&(1u<<i)) n+=4;
    return n;
}

static void selection_clear(uint32_t selection,uint32_t owner) {
    for (int i=0;i<MAX_SELECTIONS;i++) if (selections[i].selection==selection && selections[i].owner==owner) selections[i].owner=0;
}
static void selection_set(uint32_t selection,uint32_t owner,uint32_t time) {
    if (!owner) { return; }
    int freei=-1;
    for (int i=0;i<MAX_SELECTIONS;i++) {
        if (selections[i].selection==selection) { freei=i; break; }
        if (!selections[i].selection && freei<0) freei=i;
    }
    if (freei>=0) {
        selections[freei].selection=selection;
        selections[freei].owner=owner;
        selections[freei].time=time;
    }
}
static uint32_t selection_owner(uint32_t selection) {
    for (int i=0;i<MAX_SELECTIONS;i++) if (selections[i].selection==selection) return selections[i].owner;
    return 0;
}
static void remove_client_resources(int ci) {
    for (;;) {
        Window *victim=NULL;
        for (int i=0;i<MAX_WINDOWS;i++) if (windows[i].used && windows[i].owner==ci) { victim=&windows[i]; break; }
        if (!victim) break;
        if (focus_window==victim->id) focus_window=ROOT_ID;
        Window *f=window_at(victim->frame);
        destroy_window_recursive(victim);
        if (f) destroy_window_recursive(f);
    }
    for (int i=0;i<MAX_PIXMAPS;i++) if (pixmaps[i].owner==ci) { free(pixmaps[i].pixels); pixmaps[i].pixels=NULL; pixmaps[i].used=0; }
    for (int i=0;i<MAX_GCS;i++) if (gcs[i].owner==ci) gcs[i].used=0;
    for (int i=0;i<MAX_FONTS;i++) if (fonts[i].owner==ci) fonts[i].used=0;
    for (int i=0;i<MAX_CURSORS;i++) if (cursors[i].owner==ci) cursors[i].used=0;
    for (int i=0;i<MAX_SELECTIONS;i++) {
        Window *ow=window_at(selections[i].owner);
        if (!ow || ow->owner==ci) selections[i].owner=0;
    }
    if (pointer_grab && client_at(pointer_grab)==ci) {
        pointer_grab=0; pointer_grab_mask=0; pointer_grab_owner_events=0; pointer_grab_passive=0;
    }
    if (keyboard_grab && client_at(keyboard_grab)==ci) keyboard_grab=0;
    for (int i=0;i<32;i++) if (passive_grabs[i].owner==ci) passive_grabs[i].used=0;
}
static void close_client(int i) {
    if (i<0||i>=MAX_CLIENTS||!clients[i].active) return;
    remove_client_resources(i);
    close(clients[i].fd);
    free(clients[i].out);
    memset(&clients[i],0,sizeof clients[i]);
    dirty=1;
}

static void close_x_session(void) {
    for (int i=0;i<MAX_CLIENTS;i++) close_client(i);
    exit_requested=0;
    root_menu_open=0;
    surface_open=0;
    dirty=0;
#ifndef HOST_TEST
    kui_close(0);
#endif
}

static void setup_screen(uint8_t *s) {
    memset(s,0,72);
    wu32(s+0,ROOT_ID); wu32(s+4,COLORMAP_ID); wu32(s+8,0xffffff); wu32(s+12,0);
    wu32(s+16,0);
    wu16(s+20,SW); wu16(s+22,SH); wu16(s+24,169); wu16(s+26,127);
    wu16(s+28,1); wu16(s+30,1); wu32(s+32,VISUAL_ID);
    s[36]=0; s[37]=0; s[38]=24; s[39]=1;
    s[40]=24; s[41]=0; wu16(s+42,1); wu32(s+44,0);
    wu32(s+48,VISUAL_ID); s[52]=4; s[53]=8; wu16(s+54,256);
    wu32(s+56,0xff0000); wu32(s+60,0x00ff00); wu32(s+64,0x0000ff);
}
static int try_setup(Client *c) {
    if (c->inlen<12) return 0;
    uint8_t *p=c->in;
    if (p[0]!='l') { close_client(c-clients); return -1; }
    unsigned alen=ru16(p+6), dlen=ru16(p+8);
    unsigned total=12+pad4(alen)+pad4(dlen);
    if (c->inlen<total) return 0;
    c->seq=0;
    c->setup=1;
    memmove(c->in,c->in+total,c->inlen-total); c->inlen-=total;
    uint8_t r[124]={0};
    r[0]=1; wu16(r+2,11); wu16(r+4,0); wu16(r+6,29);
    wu32(r+8,12000000); wu32(r+12,c->base); wu32(r+16,0x1fffff); wu32(r+20,256);
    wu16(r+24,3); wu16(r+26,16383); r[28]=1; r[29]=1;
    r[30]=0; r[31]=0; r[32]=32; r[33]=32; r[34]=8; r[35]=255;
    memcpy(r+40,"kui",3);
    r[44]=24; r[45]=32; r[46]=32;
    setup_screen(r+52);
    queue_or_close(c-clients,r,sizeof r);
    return 1;
}

static void handle_window_request(Client *c,uint8_t op,uint8_t data,const uint8_t *r,unsigned n) {
    int ci=c-clients;
    uint8_t body[24]={0};
    switch (op) {
    case 1: { /* CreateWindow */
        if (n<32) { send_error(c,16,op,0,0); return; }
        uint32_t id=ru32(r+4), parent=ru32(r+8), mask=ru32(r+28);
        if (!new_resource_ok(c,id) || !window_at(parent)) { send_error(c,14,op,0,id); return; }
        if (mask_bytes(mask,15)+32>n) { send_error(c,16,op,0,id); return; }
        Window *w=window_new(id,ci);
        if (!w) { send_error(c,11,op,0,id); return; }
        w->parent=parent; w->x=rs16(r+12); w->y=rs16(r+14); w->w=ru16(r+16); w->h=ru16(r+18);
        w->border=ru16(r+20); w->clazz=ru16(r+22); w->bg=0xffffff;
        apply_window_values(w,mask,r+32);
        if (!w->w||!w->h||w->w>4096||w->h>4096||alloc_pixels(w)) {
            w->used=0; send_error(c,2,op,0,id); return;
        }
        break;
    }
    case 2: { /* ChangeWindowAttributes */
        Window *w=window_at(ru32(r+4));
        uint32_t mask=ru32(r+8);
        if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
        if (mask_bytes(mask,15)+12>n) { send_error(c,16,op,0,w->id); return; }
        apply_window_values(w,mask,r+12);
        dirty=1;
        break;
    }
    case 3: { /* GetWindowAttributes */
        Window *w=window_at(ru32(r+4));
        if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
        memset(body,0,24);
        wu32(body+0,VISUAL_ID); wu16(body+4,w->clazz);
        body[6]=0; body[7]=0;
        wu32(body+8,0xffffff); wu32(body+12,w->bg);
        body[16]=0; body[17]=1; body[18]=w->mapped?2:0; body[19]=w->override_redirect;
        wu32(body+20,COLORMAP_ID);
        uint8_t extra[12]={0};
        wu32(extra+0,w->event_mask); wu32(extra+4,w->event_mask); wu16(extra+8,0);
        send_reply(c,0,body,extra,12);
        break;
    }
    case 4: case 5: { /* Destroy(Sub)windows */
        if (op==4) {
            Window *w=window_at(ru32(r+4));
            if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
            Window *f=window_at(w->frame);
            destroy_window_recursive(w);
            if (f) destroy_window_recursive(f);
        } else {
            Window *w=window_at(ru32(r+4));
            if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
            destroy_children(w->id);
        }
        break;
    }
    case 7: { /* ReparentWindow */
        Window *w=window_at(ru32(r+4)), *p=window_at(ru32(r+8));
        if (!w||!p||w->id==ROOT_ID) { send_error(c,w?3:3,op,0,ru32(r+4)); return; }
        int cyclic=(p==w);
        for (Window *a=window_at(p->parent); a && a->id!=ROOT_ID && !cyclic; a=window_at(a->parent))
            if (a==w) cyclic=1;
        if (cyclic) { send_error(c,3,op,0,ru32(r+8)); return; }
        w->parent=p->id; w->x=rs16(r+12); w->y=rs16(r+14); send_reparent(w); dirty=1;
        break;
    }
    case 8: case 9: case 10: case 11: {
        Window *w=window_at(ru32(r+4));
        if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
        int map=(op==8||op==9);
        if (op==9||op==11) { /* subwindows */
            for (int i=0;i<MAX_WINDOWS;i++) if (windows[i].used && windows[i].parent==w->id) {
                Window *child=&windows[i];
                if (map && !child->mapped) {
                    child->mapped=1;
                    child->z=zcounter++;
                    send_map(child,19);
                    expose_tree(child);
                } else if (!map && child->mapped) {
                    child->mapped=0;
                    send_map(child,18);
                }
            }
        } else {
            int top_level=map && !w->override_redirect && w->owner>=0 && (w->parent==ROOT_ID || w->frame);
            if (top_level && !w->frame) {
                /* Defer the whole map like a redirecting window manager:
                   the window becomes viewable only after it has been
                   reparented into its frame, so the first expose arrives
                   once, in final position, instead of mid-startup at a
                   temporary root position. */
                w->frame_pending=1;
                w->frame_pending_since=present_clock_ms();
                dirty=1;
                break;
            }
            if (top_level) {
                Window *f=window_at(w->frame);
                if (f) { f->mapped=1; f->z=zcounter++; }
            }
            w->mapped=map;
            w->frame_pending=0;
            Window *f=window_at(w->frame);
            if (f) f->mapped=map;
            if (map) {
                w->z=zcounter++;
                if (top_level) { focus_content(w); kui_raise(0); }
                send_map(w,19);
                expose_tree(w);
            } else {
                send_map(w,18);
            }
        }
        dirty=1;
        break;
    }
    case 12: { /* ConfigureWindow */
        Window *w=window_at(ru32(r+4));
        uint32_t mask=ru16(r+8);
        if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
        if (mask_bytes(mask,7)+12>n) { send_error(c,16,op,0,w->id); return; }
        int ow=w->w, oh=w->h;
        unsigned at=12; int resized=0,stack=-1; uint32_t sibling=0;
        int16_t reqx=0,reqy=0;
        for (int bit=0;bit<7;bit++) if (mask&(1u<<bit)) {
            uint32_t x=ru32(r+at); at+=4;
            switch(bit) {
                case 0: reqx=(int16_t)x; break;
                case 1: reqy=(int16_t)x; break;
                case 2: if (x&&x<=4096) { w->w=x; resized=1; } break;
                case 3: if (x&&x<=4096) { w->h=x; resized=1; } break;
                case 4: w->border=x; break;
                case 5: sibling=x; break;
                case 6: stack=(int)x; break;
            }
        }
        if (mask&3) {
            Window *f=window_at(w->frame);
            if (f) {
                int curx=f->x+4,cury=f->y+24;
                int nx=(mask&1)?reqx:curx;
                int ny=(mask&2)?reqy:cury;
                /* Toolkit startup often emits a default XMoveWindow(0,0)
                   just after the asynchronous WM would have reparented it.
                   Treat framed moves as root coordinates and let WM cascade
                   placement win over that default origin. */
                if (!(nx==0&&ny==0)) {
                    f->x=(int16_t)(nx-4);
                    f->y=(int16_t)(ny-24);
                }
                w->x=4; w->y=24;
            } else {
                if (mask&1) w->x=reqx;
                if (mask&2) w->y=reqy;
            }
        }
        if (resized) {
            if (resize_pixels(w,ow,oh)) { w->w=(uint16_t)ow; w->h=(uint16_t)oh; resized=0; }
            if (resized && w->frame) update_frame_size(w);
            send_configure(w);
            send_expose(w,0,0,w->w,w->h,0);
        } else send_configure(w);
        if (stack>=0) {
            Window *target=stacking_target(w);
            Window *sib=stacking_target(window_at(sibling));
            if (sib) restack_relative(target,sib,stack==1||stack==3);
            else restack_ordered(target,stack==1||stack==3);
        }
        dirty=1;
        break;
    }
    case 13: { /* CirculateWindow */
        Window *w=window_at(ru32(r+4));
        if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
        Window *list[MAX_WINDOWS]; int nkids=collect_siblings(w->id,list),pick=-1;
        if (data==0) {
            for (int i=0;i<nkids;i++) if (list[i]->mapped) { pick=i; break; }
            if (pick>=0) restack_ordered(list[pick],0);
        } else {
            for (int i=nkids-1;i>=0;i--) if (list[i]->mapped) { pick=i; break; }
            if (pick>=0) restack_ordered(list[pick],1);
        }
        dirty=1; break;
    }
    case 14: { /* GetGeometry */
        uint32_t id=ru32(r+4); Window *w=window_at(id); Pixmap *p=pixmap_at(id);
        if (!w&&!p) { send_error(c,9,op,0,id); return; }
        wu32(body+0,ROOT_ID);
        if (w) {
            wi16(body+4,w->x); wi16(body+6,w->y); wu16(body+8,w->w); wu16(body+10,w->h); wu16(body+12,w->border);
        } else {
            wi16(body+4,0); wi16(body+6,0); wu16(body+8,p->w); wu16(body+10,p->h); wu16(body+12,0);
        }
        send_reply(c,24,body,NULL,0);
        break;
    }
    case 15: { /* QueryTree */
        Window *w=window_at(ru32(r+4));
        if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
        Window *list[MAX_WINDOWS]; int nk=collect_siblings(w->id,list);
        uint32_t kids[MAX_WINDOWS];
        for (int i=0;i<nk;i++) kids[i]=list[i]->id;
        wu32(body+0,ROOT_ID); wu32(body+4,w->parent==w->id?0:w->parent); wu16(body+8,nk);
        send_reply(c,0,body,kids,nk*4);
        break;
    }
    case 16: { /* InternAtom */
        unsigned len=ru16(r+4); if (n<8+pad4(len)) { send_error(c,16,op,0,0); return; }
        uint32_t a=intern_atom_n((const char*)r+8,len,data!=0);
        wu32(body+0,a); send_reply(c,0,body,NULL,0);
        break;
    }
    case 17: { /* GetAtomName */
        uint32_t a=ru32(r+4); const char *name=atom_name(a);
        if (!name[0]) { send_error(c,5,op,0,a); return; }
        wu16(body+0,strlen(name)); send_reply(c,0,body,name,strlen(name));
        break;
    }
    case 18: { /* ChangeProperty */
        Window *w=window_at(ru32(r+4));
        if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
        uint32_t atom=ru32(r+8),type=ru32(r+12),count=ru32(r+20);
        uint8_t format=r[16];
        if (format!=8&&format!=16&&format!=32) { send_error(c,2,op,0,format); return; }
        uint64_t wide=(uint64_t)count*(format/8);
        if (wide>1u<<20) { send_error(c,16,op,0,atom); return; }
        uint32_t bytes=(uint32_t)wide;
        if (n<24+pad4(bytes)) { send_error(c,16,op,0,atom); return; }
        if (change_prop(w,atom,type,format,data,r+24,bytes)) send_error(c,11,op,0,atom);
        break;
    }
    case 19: { /* DeleteProperty */
        Window *w=window_at(ru32(r+4));
        if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
        delete_prop(w,ru32(r+8)); break;
    }
    case 20: { /* GetProperty */
        Window *w=window_at(ru32(r+4));
        if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
        uint32_t atom=ru32(r+8),want=ru32(r+12),off=ru32(r+16)*4,len=ru32(r+20)*4;
        Prop *p=find_prop(w,atom);
        if (!p || (want && p->type!=want)) {
            wu32(body+0,0); wu32(body+4,0); wu32(body+8,0);
            send_reply(c,0,body,NULL,0); break;
        }
        if (off>p->bytes) off=p->bytes;
        uint32_t avail=p->bytes-off, take=len<avail?len:avail;
        uint32_t bytes_after=avail-take;
        wu32(body+0,p->type); wu32(body+4,bytes_after); wu32(body+8,take/(p->format/8));
        send_reply(c,p->format,body,p->data+off,take);
        if (data && !bytes_after) delete_prop(w,atom);
        break;
    }
    case 21: { /* ListProperties */
        Window *w=window_at(ru32(r+4));
        if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
        uint32_t list[128]; int nprop=0;
        for (Prop *p=w->props;p&&nprop<128;p=p->next) list[nprop++]=p->atom;
        wu16(body+0,nprop); send_reply(c,0,body,list,nprop*4);
        break;
    }
    case 22: { /* SetSelectionOwner */
        uint32_t owner=ru32(r+4),sel=ru32(r+8),time=ru32(r+12);
        if (owner&&!window_at(owner)) { send_error(c,3,op,0,owner); return; }
        uint32_t old=selection_owner(sel);
        if (owner) selection_set(sel,owner,time); else selection_clear(sel,old);
        if (old&&old!=owner) {
            Window *ow=window_at(old);
            if (ow&&ow->owner>=0) {
                uint8_t e[32]={0}; e[0]=29; wi16(e+2,event_seq(ow)); wu32(e+4,time); wu32(e+8,ow->id); wu32(e+12,sel);
                send_event(ow->owner,e);
            }
        }
        break;
    }
    case 23: { /* GetSelectionOwner */
        wu32(body+0,selection_owner(ru32(r+4))); send_reply(c,0,body,NULL,0); break;
    }
    case 24: { /* ConvertSelection */
        uint32_t requestor=ru32(r+4),sel=ru32(r+8),target=ru32(r+12),prop=ru32(r+16),time=ru32(r+20);
        Window *req=window_at(requestor);
        if (!req) { send_error(c,3,op,0,requestor); return; }
        uint32_t owid=selection_owner(sel); Window *ow=window_at(owid);
        if (ow&&ow->owner>=0) {
            uint8_t e[32]={0}; e[0]=30; wi16(e+2,event_seq(ow)); wu32(e+4,time); wu32(e+8,owid); wu32(e+12,requestor); wu32(e+16,sel); wu32(e+20,target); wu32(e+24,prop);
            send_event(ow->owner,e);
        } else {
            uint8_t e[32]={0}; e[0]=31; wi16(e+2,event_seq(req)); wu32(e+4,time); wu32(e+8,requestor); wu32(e+12,sel); wu32(e+16,target); wu32(e+20,0);
            send_event(req->owner,e);
        }
        break;
    }
    case 25: { /* SendEvent */
        if (n<44) { send_error(c,16,op,0,0); return; }
        uint32_t dest=ru32(r+4);
        if (dest==1) dest=pointer_grab?pointer_grab:(hit_window(pointer_x,pointer_y)?hit_window(pointer_x,pointer_y)->id:ROOT_ID);
        else if (dest==2) dest=focus_window;
        Window *w=window_at(dest);
        if (!w||w->owner<0) break;
        uint8_t e[32]; memcpy(e,r+12,32);
        e[0]|=0x80;
        wi16(e+2,event_seq(w));
        send_event(w->owner,e);
        break;
    }
    }
}

static void font_charinfo(uint8_t *p) {
    wi16(p+0,0); wi16(p+2,8); wi16(p+4,8); wi16(p+6,12); wi16(p+8,4); wu16(p+10,0);
}
static void handle_font_request(Client *c,uint8_t op,uint8_t data,const uint8_t *r,unsigned n) {
    int ci=c-clients;
    uint8_t body[24]={0};
    switch (op) {
    case 26: case 31: { /* GrabPointer/GrabKeyboard */
        uint32_t win=ru32(r+4);
        Window *w=window_at(win);
        if (!w) { send_error(c,3,op,0,win); return; }
        if (op==26) {
            pointer_grab=win;
            pointer_grab_mask=ru16(r+8);
            pointer_grab_owner_events=data;
            pointer_grab_passive=0;
        } else keyboard_grab=win;
        body[0]=0;
        send_reply(c,0,body,NULL,0);
        break;
    }
    case 27: pointer_grab=0; pointer_grab_mask=0; pointer_grab_owner_events=0; pointer_grab_passive=0; break;
    case 32: keyboard_grab=0; break;
    case 28: { /* GrabButton */
        uint32_t win=ru32(r+4);
        Window *w=window_at(win);
        if (!w) { send_error(c,3,op,0,win); return; }
        int slot=-1, duplicate=0;
        for (int i=0;i<32;i++) {
            if (passive_grabs[i].used && passive_grabs[i].win==win && passive_grabs[i].owner==ci
                && passive_grabs[i].button==r[20] && passive_grabs[i].modifiers==ru16(r+22)) duplicate=1;
            if (slot<0 && !passive_grabs[i].used) slot=i;
        }
        if (duplicate) { send_error(c,10,op,0,win); return; }
        if (slot>=0) {
            PassiveGrab *g=&passive_grabs[slot];
            memset(g,0,sizeof *g);
            g->used=1; g->owner=ci; g->win=win; g->owner_events=data;
            g->mask=ru16(r+8); g->button=r[20]; g->modifiers=ru16(r+22);
        }
        break;
    }
    case 29: /* UngrabButton */
        for (int i=0;i<32;i++) {
            PassiveGrab *g=&passive_grabs[i];
            if (g->used && g->owner==ci && g->win==ru32(r+4)
                && (data==0 || g->button==data) && (ru16(r+8)==ANY_MODIFIER || g->modifiers==ru16(r+8))) g->used=0;
        }
        break;
    case 30: /* ChangeActivePointerGrab */
        if (pointer_grab && client_at(pointer_grab)==ci) pointer_grab_mask=ru16(r+12);
        break;
    case 33: case 34: case 35: case 36: case 37: break;
    case 38: { /* QueryPointer */
        Window *w=window_at(ru32(r+4));
        if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
        int ax,ay; abs_pos(w,&ax,&ay);
        wu32(body+0,ROOT_ID); wu32(body+4,w->parent==ROOT_ID?w->id:0);
        wi16(body+8,pointer_x); wi16(body+10,pointer_y); wi16(body+12,pointer_x-ax); wi16(body+14,pointer_y-ay);
        unsigned mask=x_modifiers(modifier_state)|pointer_buttons;
        wu16(body+16,mask);
        send_reply(c,1,body,NULL,0);
        break;
    }
    case 39: { /* GetMotionEvents */
        wu32(body+0,0); send_reply(c,0,body,NULL,0); break;
    }
    case 40: { /* TranslateCoordinates */
        Window *s=window_at(ru32(r+4)), *d=window_at(ru32(r+8));
        if (!s||!d) { send_error(c,3,op,0,ru32(r+4)); return; }
        int sx,sy,dx,dy; abs_pos(s,&sx,&sy); abs_pos(d,&dx,&dy);
        int x=rs16(r+12)+sx-dx, y=rs16(r+14)+sy-dy;
        wu32(body+0,d->parent==ROOT_ID?d->id:0); wi16(body+4,x); wi16(body+6,y);
        send_reply(c,1,body,NULL,0);
        break;
    }
    case 41: { /* WarpPointer */
        int x=rs16(r+20),y=rs16(r+22);
        pointer_x=x<0?0:x>SW-1?SW-1:x; pointer_y=y<0?0:y>SH-1?SH-1:y; dirty=1; break;
    }
    case 42: { /* SetInputFocus */
        uint32_t id=ru32(r+4);
        Window *w= id==1 ? NULL : window_at(id);
        if (id==0||id==1) focus_window=ROOT_ID;
        else if (w) focus_exact(w);
        else send_error(c,3,op,0,id);
        break;
    }
    case 43: wu32(body+0,focus_window); send_reply(c,0,body,NULL,0); break;
    case 44: send_reply(c,0,body,raw_keys_down,32); break;
    case 45: { /* OpenFont */
        uint32_t id=ru32(r+4); unsigned len=ru16(r+8);
        if (!new_resource_ok(c,id)) { send_error(c,14,op,0,id); return; }
        if (n<12+pad4(len)) { send_error(c,16,op,0,id); return; }
        Font *f=NULL; for (int i=0;i<MAX_FONTS;i++) if (!fonts[i].used) { f=&fonts[i]; break; }
        if (!f) { send_error(c,11,op,0,id); return; }
        memset(f,0,sizeof *f); f->used=1; f->owner=ci; f->id=id;
        unsigned copy=len<sizeof f->name-1?len:sizeof f->name-1;
        memcpy(f->name,r+12,copy);
        break;
    }
    case 46: { Font *f=font_at(ru32(r+4)); if (!f) send_error(c,7,op,0,ru32(r+4)); else f->used=0; break; }
    case 47: { /* QueryFont */
        Font *f=font_at(ru32(r+4));
        if (!f) { send_error(c,7,op,0,ru32(r+4)); return; }
        enum { CHARS=256 };
        font_charinfo(body);
        memset(body+12,0,4);
        { uint8_t ci[12]; font_charinfo(ci); memcpy(body+16,ci,8); }
        const char *canonical=canonical_font_name(f->name);
        const char *registry=strstr(canonical,"iso10646-1")?"iso10646":(strstr(canonical,"ascii-0")?"ascii":"iso8859");
        uint32_t props[][2]={
            {intern_atom("FONTNAME_REGISTRY",0),ATOM("")},
            {intern_atom("FOUNDRY",0),ATOM("misc")},
            {intern_atom("FAMILY_NAME",0),ATOM("fixed")},
            {intern_atom("WEIGHT_NAME",0),ATOM("medium")},
            {intern_atom("SLANT",0),ATOM("r")},
            {intern_atom("SETWIDTH_NAME",0),ATOM("normal")},
            {intern_atom("ADD_STYLE_NAME",0),ATOM("")},
            {intern_atom("PIXEL_SIZE",0),16},
            {intern_atom("POINT_SIZE",0),160},
            {intern_atom("RESOLUTION_X",0),75},
            {intern_atom("RESOLUTION_Y",0),75},
            {intern_atom("SPACING",0),ATOM("c")},
            {intern_atom("AVERAGE_WIDTH",0),80},
            {intern_atom("CHARSET_REGISTRY",0),ATOM(registry)},
            {intern_atom("CHARSET_ENCODING",0),ATOM(strstr(canonical,"ascii-0")?"0":"1")},
            {intern_atom("COPYRIGHT",0),ATOM("Public domain VGA bitmap font")},
            {18,ATOM(canonical)},
            {intern_atom("WEIGHT",0),10},
            {intern_atom("RESOLUTION",0),103},
            {intern_atom("QUAD_WIDTH",0),8},
            {intern_atom("FONT_ASCENT",0),12},
            {intern_atom("FONT_DESCENT",0),4},
        };
        unsigned nprop=sizeof props/sizeof props[0];
        uint32_t rest=28+nprop*8+CHARS*12;
        uint8_t *payload=malloc(rest);
        if (!payload) { send_error(c,11,op,0,f->id); return; }
        memset(payload,0,rest);
        wi16(payload+0,4); wu16(payload+2,0);
        memset(payload+4,0,4);
        wu16(payload+8,0); wu16(payload+10,CHARS-1); wu16(payload+12,32); wu16(payload+14,nprop);
        payload[16]=0; payload[17]=0; payload[18]=0; payload[19]=1;
        wi16(payload+20,12); wi16(payload+22,4); wu32(payload+24,CHARS);
        for (unsigned i=0;i<nprop;i++) {
            wu32(payload+28+i*8,props[i][0]); wu32(payload+32+i*8,props[i][1]);
        }
        for (int i=0;i<CHARS;i++) font_charinfo(payload+28+nprop*8+i*12);
        send_reply(c,0,body,payload,rest);
        free(payload);
        break;
    }
    case 48: { /* QueryTextExtents */
        Font *f=font_at(ru32(r+4));
        if (!f) { send_error(c,7,op,0,ru32(r+4)); return; }
        int chars=(n>8)?(n-8)/2:0;
        wi16(body+0,12); wi16(body+2,4); wi16(body+4,12); wi16(body+6,4);
        wi32(body+8,chars*8); wi32(body+12,0); wi32(body+16,chars*8);
        send_reply(c,0,body,NULL,0);
        break;
    }
    case 49: { /* ListFonts */
        unsigned max=ru16(r+4), plen=ru16(r+6);
        uint8_t out[1024]; size_t at=0; int count=0;
        for (int i=0;font_name_at(i) && count<(int)max;i++) {
            const char *name=font_name_at(i);
            if (!glob_match((const char*)r+8,plen,name)) continue;
            size_t l=strlen(name); if (l>255||at+1+l>sizeof out) break;
            out[at++]=l; memcpy(out+at,name,l); at+=l; count++;
        }
        wu16(body+0,count); send_reply(c,0,body,out,at);
        break;
    }
    case 50: { /* ListFontsWithInfo: no matching scalable fonts beyond fixed */
        /* Xlib can enumerate no fonts safely; ListFonts remains available. */
        uint8_t empty[60]={0};
        empty[0]=1; wi16(empty+2,(uint16_t)c->seq); wu32(empty+4,7);
        font_charinfo(empty+8); font_charinfo(empty+24);
        wu16(empty+40,32); wu16(empty+42,126); wu16(empty+44,32); wu16(empty+46,0);
        empty[48]=0; empty[49]=0; empty[50]=0; empty[51]=1; wi16(empty+52,12); wi16(empty+54,4);
        wu32(empty+56,0); wu16(empty+58,0);
        queue_or_close(ci,empty,sizeof empty);
        break;
    }
    case 51: case 52: {
        if (op==52) {
            const char path[]="/usr/share/fonts";
            wu16(body+0,1); uint8_t s[32]={0}; s[0]=sizeof(path)-1; memcpy(s+1,path,sizeof(path)-1);
            send_reply(c,0,body,s,1+sizeof(path)-1);
        }
        break;
    }
    }
}

static void handle_resource_request(Client *c,uint8_t op,uint8_t data,const uint8_t *r,unsigned n) {
    int ci=c-clients;
    uint8_t body[24]={0};
    switch (op) {
    case 53: { /* CreatePixmap */
        uint32_t id=ru32(r+4),drawable=ru32(r+8);
        Target t;
        if (!new_resource_ok(c,id)||!get_target(drawable,&t)) { send_error(c,14,op,0,id); return; }
        Pixmap *p=NULL; for (int i=0;i<MAX_PIXMAPS;i++) if (!pixmaps[i].used) { p=&pixmaps[i]; break; }
        uint16_t w=ru16(r+12),h=ru16(r+14);
        if (!p||!w||!h||w>4096||h>4096) { send_error(c,11,op,0,id); return; }
        memset(p,0,sizeof *p); p->used=1;p->owner=ci;p->id=id;p->w=w;p->h=h;p->depth=data;
        p->pixels=calloc((size_t)w*h,4);
        if (!p->pixels) { p->used=0; send_error(c,11,op,0,id); }
        break;
    }
    case 54: { Pixmap *p=pixmap_at(ru32(r+4)); if (!p) send_error(c,4,op,0,ru32(r+4)); else { free(p->pixels); p->pixels=NULL; p->used=0; } break; }
    case 55: { /* CreateGC */
        uint32_t id=ru32(r+4),drawable=ru32(r+8),mask=ru32(r+12);
        Target t;
        if (!new_resource_ok(c,id)||!get_target(drawable,&t)) { send_error(c,14,op,0,id); return; }
        if (mask_bytes(mask,23)+16>n) { send_error(c,16,op,0,id); return; }
        GC *g=NULL; for (int i=0;i<MAX_GCS;i++) if (!gcs[i].used) { g=&gcs[i]; break; }
        if (!g) { send_error(c,11,op,0,id); return; }
        memset(g,0,sizeof *g); g->used=1;g->owner=ci;g->id=id;g->drawable=drawable;
        g->function=3; g->plane_mask=0xffffff; g->bg=0xffffff; g->clip_w=g->clip_h=0xffff;
        apply_gc_values(g,mask,r+16);
        break;
    }
    case 56: { /* ChangeGC */
        GC *g=gc_at(ru32(r+4)); uint32_t mask=ru32(r+8);
        if (!g) { send_error(c,13,op,0,ru32(r+4)); return; }
        if (mask_bytes(mask,23)+12>n) { send_error(c,16,op,0,g->id); return; }
        apply_gc_values(g,mask,r+12);
        break;
    }
    case 57: { /* CopyGC */
        GC *src=gc_at(ru32(r+4)),*dst=gc_at(ru32(r+8)); uint32_t mask=ru32(r+12);
        if (!src||!dst) { send_error(c,13,op,0,ru32(r+4)); return; }
        for (int bit=0;bit<23;bit++) if (mask&(1u<<bit)) switch (bit) {
            case 0: dst->function=src->function; break; case 1: dst->plane_mask=src->plane_mask; break;
            case 2: dst->fg=src->fg; break; case 3: dst->bg=src->bg; break; case 4: dst->line_width=src->line_width; break;
            case 5: dst->line_style=src->line_style; break; case 6: dst->cap_style=src->cap_style; break;
            case 7: dst->join_style=src->join_style; break; case 8: dst->fill_style=src->fill_style; break;
            case 9: dst->fill_rule=src->fill_rule; break; case 10: dst->tile=src->tile; break;
            case 11: dst->stipple=src->stipple; break; case 12: dst->ts_x=src->ts_x; break;
            case 13: dst->ts_y=src->ts_y; break; case 14: dst->font=src->font; break;
            case 15: dst->subwindow=src->subwindow; break; case 16: dst->graphics_exposures=src->graphics_exposures; break;
            case 17: dst->clip_x=src->clip_x; break; case 18: dst->clip_y=src->clip_y; break;
            case 19: dst->clip_mask=src->clip_mask; dst->clip_x=src->clip_x; dst->clip_y=src->clip_y; dst->clip_w=src->clip_w; dst->clip_h=src->clip_h; dst->clip_count=src->clip_count; memcpy(dst->clip_rx,src->clip_rx,sizeof dst->clip_rx); memcpy(dst->clip_ry,src->clip_ry,sizeof dst->clip_ry); memcpy(dst->clip_rw,src->clip_rw,sizeof dst->clip_rw); memcpy(dst->clip_rh,src->clip_rh,sizeof dst->clip_rh); break;
            case 20: dst->dash_offset=src->dash_offset; break; case 21: dst->dashes=src->dashes; break;
            case 22: dst->arc_mode=src->arc_mode; break;
        }
        break;
    }
    case 58: break; /* SetDashes accepted */
    case 59: { /* SetClipRectangles */
        GC *g=gc_at(ru32(r+4));
        if (!g) { send_error(c,13,op,0,ru32(r+4)); return; }
        int ox=rs16(r+8), oy=rs16(r+10);
        unsigned count=(n-12)/8;
        g->clip_count=count>16?16:count;
        for (unsigned i=0;i<g->clip_count;i++) {
            g->clip_rx[i]=ox+rs16(r+12+i*8); g->clip_ry[i]=oy+rs16(r+14+i*8);
            g->clip_rw[i]=ru16(r+16+i*8); g->clip_rh[i]=ru16(r+18+i*8);
        }
        if (g->clip_count) {
            g->clip_x=g->clip_rx[0]; g->clip_y=g->clip_ry[0];
            g->clip_w=g->clip_rw[0]; g->clip_h=g->clip_rh[0];
        } else {
            g->clip_x=g->clip_y=0; g->clip_w=g->clip_h=0;
        }
        g->clip_mask=1;
        break;
    }
    case 60: { GC *g=gc_at(ru32(r+4)); if (!g) send_error(c,13,op,0,ru32(r+4)); else g->used=0; break; }
    case 78: case 80: { /* Create/CopyColormap */
        if (!new_resource_ok(c,ru32(r+4))) send_error(c,14,op,0,ru32(r+4));
        break;
    }
    case 79: case 81: case 82: case 86: case 87: case 88: case 89: case 90: break;
    case 83: { uint32_t one=COLORMAP_ID; send_reply(c,0,body,&one,4); break; }
    case 84: { /* AllocColor */
        uint16_t red=ru16(r+8),green=ru16(r+10),blue=ru16(r+12);
        uint32_t pixel=((red>>8)<<16)|((green>>8)<<8)|(blue>>8);
        wu16(body+0,red); wu16(body+2,green); wu16(body+4,blue); wu32(body+8,pixel);
        send_reply(c,0,body,NULL,0); break;
    }
    case 85: { /* AllocNamedColor */
        unsigned len=ru16(r+8); int ok=0; uint32_t pix=lookup_named_color((const char*)r+12,len,&ok);
        if (!ok) { send_error(c,12,op,0,ru32(r+4)); return; }
        uint16_t red=(pix>>16)*257,green=((pix>>8)&255)*257,blue=(pix&255)*257;
        wu32(body+0,pix); wu16(body+4,red); wu16(body+6,green); wu16(body+8,blue);
        wu16(body+10,red); wu16(body+12,green); wu16(body+14,blue);
        send_reply(c,0,body,NULL,0); break;
    }
    case 91: { /* QueryColors */
        unsigned count=(n-8)/4;
        uint8_t *out=calloc(count?count:1,8);
        for (unsigned i=0;i<count;i++) {
            uint32_t pix=ru32(r+8+i*4);
            wu16(out+i*8,(pix>>16)*257); wu16(out+i*8+2,((pix>>8)&255)*257); wu16(out+i*8+4,(pix&255)*257);
        }
        wu16(body+0,count); send_reply(c,0,body,out,count*8); free(out); break;
    }
    case 92: { /* LookupColor */
        unsigned len=ru16(r+8); int ok=0; uint32_t pix=lookup_named_color((const char*)r+12,len,&ok);
        if (!ok) { send_error(c,12,op,0,ru32(r+4)); return; }
        uint16_t red=(pix>>16)*257,green=((pix>>8)&255)*257,blue=(pix&255)*257;
        wu16(body+0,red); wu16(body+2,green); wu16(body+4,blue);
        wu16(body+6,red); wu16(body+8,green); wu16(body+10,blue);
        send_reply(c,0,body,NULL,0); break;
    }
    case 93: case 94: { /* CreateCursor/CreateGlyphCursor */
        uint32_t id=ru32(r+4);
        if (!new_resource_ok(c,id)) { send_error(c,14,op,0,id); return; }
        Cursor *cur=NULL; for (int i=0;i<MAX_CURSORS;i++) if (!cursors[i].used) { cur=&cursors[i]; break; }
        if (!cur) { send_error(c,11,op,0,id); return; }
        memset(cur,0,sizeof *cur); cur->used=1;cur->owner=ci;cur->id=id;cur->fg=0;cur->bg=0xffffff;
        cur->shape=op==94?ru16(r+16):68;
        break;
    }
    case 95: { Cursor *cur=cursor_at(ru32(r+4)); if (!cur) send_error(c,6,op,0,ru32(r+4)); else cur->used=0; break; }
    case 96: break;
    case 97: { wu16(body+0,ru16(r+8)); wu16(body+2,ru16(r+10)); send_reply(c,0,body,NULL,0); break; }
    case 98: { /* QueryExtension: no extensions in the core server */
        memset(body,0,24); body[0]=0; send_reply(c,0,body,NULL,0); break;
    }
    case 99: send_reply(c,0,body,NULL,0); break;
    case 112: case 113: case 114: case 115: break;
    }
}

static void handle_drawing_request(Client *c,uint8_t op,uint8_t data,const uint8_t *r,unsigned n) {
    uint8_t body[24]={0};
    switch (op) {
    case 61: { /* ClearArea */
        Window *w=window_at(ru32(r+4));
        if (!w) { send_error(c,3,op,0,ru32(r+4)); return; }
        int x=rs16(r+8),y=rs16(r+10); int width=ru16(r+12),height=ru16(r+14);
        if (!width) width=(int)w->w-x; if (!height) height=(int)w->h-y;
        Target t; get_target(w->id,&t);
        fill_rect(&t,NULL,x,y,width,height,w->bg);
        dirty=1;
        if (data) send_expose(w,x,y,width,height,0);
        break;
    }
    case 62: case 63: { /* CopyArea/CopyPlane */
        Target src,dst; GC *g=gc_at(ru32(r+12));
        if (!get_target(ru32(r+4),&src)) { send_error(c,9,op,0,ru32(r+4)); return; }
        if (!get_target(ru32(r+8),&dst)) { send_error(c,9,op,0,ru32(r+8)); return; }
        if (!g) { send_error(c,13,op,0,ru32(r+12)); return; }
        int sx=rs16(r+16),sy=rs16(r+18),dx=rs16(r+20),dy=rs16(r+22),w=ru16(r+24),h=ru16(r+26);
        if (op==62) {
            copy_area(&src,&dst,g,sx,sy,dx,dy,w,h);
            if (dst.win) dirty=1;
        } else {
            uint32_t plane=ru32(r+28);
            for (int yy=0;yy<h;yy++) for (int xx=0;xx<w;xx++) {
                int px=sx+xx,py=sy+yy;
                int set=0;
                if (px>=0&&py>=0&&px<src.w&&py<src.h) set=(src.pixels[py*src.w+px]&plane)!=0;
                draw_point(&dst,g,dx+xx,dy+yy,set?g->fg:g->bg);
            }
            if (dst.win) dirty=1;
        }
        break;
    }
    case 64: case 65: { /* PolyPoint/Line */
        Target t; GC *g=gc_at(ru32(r+8));
        if (!get_target(ru32(r+4),&t)) { send_error(c,9,op,0,ru32(r+4)); return; }
        if (!g) { send_error(c,13,op,0,ru32(r+8)); return; }
        int count=(n-12)/4,x=0,y=0,first=1,px=0,py=0;
        for (int i=0;i<count;i++) {
            int nx=rs16(r+12+i*4),ny=rs16(r+14+i*4);
            if (data==1 && !first) { nx+=x; ny+=y; }
            if (op==64) draw_point(&t,g,nx,ny,g->fg);
            else if (!first) draw_line(&t,g,x,y,nx,ny);
            px=x;py=y;x=nx;y=ny;first=0;
        }
        (void)px;(void)py;
        break;
    }
    case 66: { /* PolySegment */
        Target t; GC *g=gc_at(ru32(r+8));
        if (!get_target(ru32(r+4),&t)) { send_error(c,9,op,0,ru32(r+4)); return; }
        if (!g) { send_error(c,13,op,0,ru32(r+8)); return; }
        for (unsigned at=12;at+8<=n;at+=8) draw_line(&t,g,rs16(r+at),rs16(r+at+2),rs16(r+at+4),rs16(r+at+6));
        break;
    }
    case 67: case 70: { /* rectangles/filled rectangles */
        Target t; GC *g=gc_at(ru32(r+8));
        if (!get_target(ru32(r+4),&t)) { send_error(c,9,op,0,ru32(r+4)); return; }
        if (!g) { send_error(c,13,op,0,ru32(r+8)); return; }
        for (unsigned at=12;at+8<=n;at+=8) {
            int x=rs16(r+at),y=rs16(r+at+2),w=ru16(r+at+4),h=ru16(r+at+6);
            if (op==67) draw_rect(&t,g,x,y,w,h); else fill_rect(&t,g,x,y,w,h,g->fg);
        }
        break;
    }
    case 68: case 71: { /* arcs */
        Target t; GC *g=gc_at(ru32(r+8));
        if (!get_target(ru32(r+4),&t)) { send_error(c,9,op,0,ru32(r+4)); return; }
        if (!g) { send_error(c,13,op,0,ru32(r+8)); return; }
        for (unsigned at=12;at+12<=n;at+=12)
            draw_arc(&t,g,rs16(r+at),rs16(r+at+2),ru16(r+at+4),ru16(r+at+6),rs16(r+at+8),rs16(r+at+10),op==71);
        break;
    }
    case 69: { /* FillPoly */
        Target t; GC *g=gc_at(ru32(r+8));
        if (!get_target(ru32(r+4),&t)) { send_error(c,9,op,0,ru32(r+4)); return; }
        if (!g) { send_error(c,13,op,0,ru32(r+8)); return; }
        int count=(n-16)/4;
        if (count<3) break;
        int *xs=calloc(count,4),*ys=calloc(count,4);
        if (!xs||!ys) { free(xs);free(ys);break; }
        int x=0,y=0,miny=32767,maxy=-32768;
        for (int i=0;i<count;i++) {
            int nx=rs16(r+16+i*4),ny=rs16(r+18+i*4);
            if (r[13]==1&&i) { nx+=x;ny+=y; }
            xs[i]=x=nx; ys[i]=y=ny; if (y<miny)miny=y; if (y>maxy)maxy=y;
        }
        for (int yy=miny;yy<=maxy;yy++) {
            int cross[64],nc=0;
            for (int i=0;i<count&&nc<64;i++) {
                int j=(i+1)%count;
                if ((ys[i]<=yy&&ys[j]>yy)||(ys[j]<=yy&&ys[i]>yy)) {
                    cross[nc++]=xs[i]+(yy-ys[i])*(xs[j]-xs[i])/(ys[j]-ys[i]);
                }
            }
            for (int a=0;a<nc;a++) for (int b=a+1;b<nc;b++) if (cross[b]<cross[a]) {int q=cross[a];cross[a]=cross[b];cross[b]=q;}
            for (int a=0;a+1<nc;a+=2) fill_rect(&t,g,cross[a],yy,cross[a+1]-cross[a]+1,1,g->fg);
        }
        free(xs);free(ys);
        break;
    }
    case 72: { /* PutImage */
        Target t; GC *g=gc_at(ru32(r+8));
        if (!get_target(ru32(r+4),&t)) { send_error(c,9,op,0,ru32(r+4)); return; }
        if (!g) { send_error(c,13,op,0,ru32(r+8)); return; }
        int w=ru16(r+12),h=ru16(r+14),dx=rs16(r+16),dy=rs16(r+18);
        int left=r[20],depth=r[21];
        const uint8_t *img=r+24;
        size_t avail=n>24?n-24:0;
        if (data==2 || data==0) {
            int bpp=(depth<=1?0:(depth<=8?1:(depth<=16?2:4)));
            if (bpp==4) {
                size_t stride=pad4((size_t)w*4 + left/8);
                for (int y=0;y<h && (size_t)(y+1)*stride<=avail;y++) for (int x=0;x<w;x++) {
                    const uint8_t *p=img+y*stride+left/8+x*4;
                    uint32_t pix=(uint32_t)p[2]<<16|(uint32_t)p[1]<<8|p[0];
                    draw_point(&t,g,dx+x,dy+y,pix);
                }
            } else if (bpp==2) {
                size_t stride=pad4((size_t)w*2);
                for (int y=0;y<h && (size_t)(y+1)*stride<=avail;y++) for (int x=0;x<w;x++) {
                    const uint8_t *p=img+y*stride+x*2;
                    uint32_t v=ru16(p);
                    uint32_t pix=((v>>11)&31)<<19|((v>>5)&63)<<10|(v&31)<<3;
                    draw_point(&t,g,dx+x,dy+y,pix);
                }
            } else {
                size_t stride=pad4((w+7)/8);
                for (int y=0;y<h && (size_t)(y+1)*stride<=avail;y++) for (int x=0;x<w;x++) {
                    int set=img[y*stride+x/8]&(1<<(x&7));
                    draw_point(&t,g,dx+x,dy+y,set?g->fg:g->bg);
                }
            }
        } else if (data==1) { /* XYPixmap planes, least significant plane first */
            int planes=depth;
            size_t stride=pad4((w+left+7)/8);
            for (int plane=0;plane<planes;plane++) for (int y=0;y<h;y++) {
                size_t base=(size_t)plane*h*stride+y*stride;
                if (base+stride>avail) continue;
                for (int x=0;x<w;x++) {
                    int set=img[base+(x+left)/8]&(1<<((x+left)&7));
                    if (set) {
                        uint32_t *p=NULL;
                        int xx=dx+x,yy=dy+y;
                        if (xx>=0&&yy>=0&&xx<t.w&&yy<t.h) {
                            p=&t.pixels[yy*t.w+xx]; *p|=(1u<<plane);
                            if (t.win) dirty=1;
                        }
                    }
                }
            }
        }
        if (t.win) dirty=1;
        break;
    }
    case 73: { /* GetImage, ZPixmap only */
        Target t;
        if (!get_target(ru32(r+4),&t)) { send_error(c,9,op,0,ru32(r+4)); return; }
        int x=rs16(r+8),y=rs16(r+10),w=ru16(r+12),h=ru16(r+14);
        if (x<0){w+=x;x=0;} if (y<0){h+=y;y=0;} if (x+w>t.w)w=t.w-x;if(y+h>t.h)h=t.h-y;
        if (w<0)w=0;if(h<0)h=0;
        size_t stride=pad4((size_t)w*4), bytes=stride*h;
        uint8_t *out=calloc(bytes?bytes:1,1);
        for (int yy=0;yy<h;yy++) for (int xx=0;xx<w;xx++) {
            uint32_t pix=t.pixels[(y+yy)*t.w+x+xx];
            uint8_t *p=out+yy*stride+xx*4;
            p[0]=pix&255;p[1]=(pix>>8)&255;p[2]=(pix>>16)&255;p[3]=0;
        }
        wu32(body+0,VISUAL_ID);
        send_reply(c,24,body,out,bytes);
        free(out);
        break;
    }
    case 74: case 75: { /* PolyText8/16 */
        Target t; GC *g=gc_at(ru32(r+8));
        if (!get_target(ru32(r+4),&t)) { send_error(c,9,op,0,ru32(r+4)); return; }
        if (!g) { send_error(c,13,op,0,ru32(r+8)); return; }
        int x=rs16(r+12),y=rs16(r+14);
        unsigned at=16;
        int wide=op==75;
        while (at<n) {
            int len=r[at++];
            if (!len) {
                if (at+4>n) break;
                uint32_t fid=ru32(r+at+1);
                if (font_at(fid)) g->font=fid;
                at+=5;
                continue;
            }
            if (at>=n) break;
            int delta=(int8_t)r[at++];
            x+=delta;
            int bytes=len*(wide?2:1);
            if (at+bytes>n) break;
            if (wide) draw_text16(&t,g,x,y,r+at,len,0); else draw_text(&t,g,x,y,r+at,len,0);
            x+=len*8; at+=bytes;
        }
        if (t.win) dirty=1;
        break;
    }
    case 76: case 77: { /* ImageText8/16 */
        Target t; GC *g=gc_at(ru32(r+8));
        if (!get_target(ru32(r+4),&t)) { send_error(c,9,op,0,ru32(r+4)); return; }
        if (!g) { send_error(c,13,op,0,ru32(r+8)); return; }
        int x=rs16(r+12),y=rs16(r+14),len=data;
        if (n<16+(unsigned)len*(op==77?2:1)) { send_error(c,16,op,0,0); return; }
        if (op==77) draw_text16(&t,g,x,y,r+16,len,1); else draw_text(&t,g,x,y,r+16,len,1);
        if (t.win) dirty=1;
        break;
    }
    }
}

static uint32_t keymap_table[256][4];
static void init_keymap(void) {
    for (int c='a';c<='z';c++) {
        unsigned st=0; int code=keycode_for_char(c,&st);
        if (code) { keymap_table[code][0]=c; keymap_table[code][1]=c-'a'+'A'; }
    }
    const char digits[]="1234567890";
    const char shifts[]="!@#$%^&*()";
    for (int i=0;i<10;i++) { keymap_table[10+i][0]=digits[i]; keymap_table[10+i][1]=shifts[i]; }
    struct { int code; uint32_t a,b; } extra[]={
        {9,0xff1b,0xff1b},{20,'-','_'},{21,'=','+'},{22,0xff08,0xff08},{23,0xff09,0xfe20},
        {34,'[','{'},{35,']','}'},{36,0xff0d,0xff0d},{37,0xffe3,0xffe3},{47,';',':'},
        {48,'\'','"'},{49,'`','~'},{50,0xffe1,0xffe1},{51,'\\','|'},{59,',','<'},{60,'.','>'},
        {61,'/','?'},{62,0xffe2,0xffe2},{64,0xffe9,0xffe9},{65,' ',' '},
        {111,0xff52,0xff52},{116,0xff54,0xff54},{113,0xff51,0xff51},{114,0xff53,0xff53},
        {110,0xff50,0xff50},{115,0xff57,0xff57},{119,0xffff,0xffff},{112,0xff55,0xff55},{117,0xff56,0xff56},
        {104,0xff8d,0xff8d},{105,0xffe4,0xffe4},{108,0xffea,0xffea},{118,0xff63,0xff63},{133,0xffeb,0xffeb},{134,0xffec,0xffec},
        {66,0xffe5,0xffe5},{67,0xffbe,0xffbe},{68,0xffbf,0xffbf},{69,0xffc0,0xffc0},{70,0xffc1,0xffc1},
        {71,0xffc2,0xffc2},{72,0xffc3,0xffc3},{73,0xffc4,0xffc4},{74,0xffc5,0xffc5},{75,0xffc6,0xffc6},
        {76,0xffc7,0xffc7},{87,0xffc8,0xffc8},{95,0xffc9,0xffc9},{96,0xffca,0xffca}
    };
    for (size_t i=0;i<sizeof extra/sizeof extra[0];i++) {
        keymap_table[extra[i].code][0]=extra[i].a; keymap_table[extra[i].code][1]=extra[i].b;
    }
}
static void handle_misc_request(Client *c,uint8_t op,uint8_t data,const uint8_t *r,unsigned n) {
    uint8_t body[24]={0};
    switch (op) {
    case 6: case 100: case 102: case 104: case 105: case 107: case 109: case 111: case 112: case 114: case 115: case 127:
        break;
    case 101: { /* GetKeyboardMapping */
        int first=r[4],count=r[5];
        if (first<8||first+count>256||!count) { send_error(c,2,op,0,first); return; }
        uint8_t *out=malloc((size_t)count*4*4);
        for (int i=0;i<count;i++) for (int j=0;j<4;j++) wu32(out+(i*4+j)*4,keymap_table[first+i][j]);
        send_reply(c,4,body,out,(size_t)count*16);
        free(out);
        break;
    }
    case 103: { /* GetKeyboardControl */
        wu32(body+0,0); body[4]=0; body[5]=50; wu16(body+6,440); wu16(body+8,100);
        uint8_t repeats[32]; memset(repeats,0xff,32);
        send_reply(c,1,body,repeats,32);
        break;
    }
    case 106: { wu16(body+0,1); wu16(body+2,0); wu16(body+4,1); send_reply(c,0,body,NULL,0); break; }
    case 108: { wu32(body+0,0); wu32(body+4,0); body[8]=0; body[9]=0; send_reply(c,0,body,NULL,0); break; }
    case 110: { body[0]=0; send_reply(c,0,body,NULL,0); break; }
    case 113: { /* KillClient */
        uint32_t id=ru32(r+4); int victim=client_at(id);
        if (victim>=0) close_client(victim);
        break;
    }
    case 116: { /* SetPointerMapping */
        send_reply(c,0,body,NULL,0); break;
    }
    case 117: { uint8_t map[5]={1,2,3,4,5}; send_reply(c,5,body,map,5); break; }
    case 118: { /* SetModifierMapping */
        send_reply(c,0,body,NULL,0); break;
    }
    case 119: { /* GetModifierMapping */
        uint8_t mods[16]={50,62,0,0,37,105,64,108,0,0,0,0,133,134,0,0};
        send_reply(c,2,body,mods,16); break;
    }
    }
}

static void handle_request(Client *c,const uint8_t *r,unsigned n) {
    uint8_t op=r[0],data=r[1];
    c->seq++;
    if ((op>=1&&op<=25)) handle_window_request(c,op,data,r,n);
    else if ((op>=26&&op<=52)) handle_font_request(c,op,data,r,n);
    else if ((op>=53&&op<=60)||(op>=78&&op<=99)) handle_resource_request(c,op,data,r,n);
    else if (op>=61&&op<=77) handle_drawing_request(c,op,data,r,n);
    else if ((op>=100&&op<=119)||op==127||op==6) handle_misc_request(c,op,data,r,n);
    else send_error(c,1,op,0,0);
}

static void process_client_bytes(int i) {
    Client *c=&clients[i];
    if (!c->setup) {
        int r=try_setup(c);
        if (r<=0) return;
    }
    for (;;) {
        if (c->inlen<4) return;
        unsigned units=ru16(c->in+2);
        if (!units) { close_client(i); return; }
        unsigned len=units*4;
        if (len>INCAP) { close_client(i); return; }
        if (c->inlen<len) return;
        handle_request(c,c->in,len);
        if (!c->active) return;
        memmove(c->in,c->in+len,c->inlen-len); c->inlen-=len;
    }
}
static void read_client(int i) {
    Client *c=&clients[i];
    for (;;) {
        if (c->inlen>=sizeof c->in) { close_client(i); return; }
        ssize_t n=read(c->fd,c->in+c->inlen,sizeof(c->in)-c->inlen);
        if (n>0) { c->inlen+=n; process_client_bytes(i); if (!c->active) return; continue; }
        if (!n || (n<0&&errno!=EAGAIN&&errno!=EWOULDBLOCK&&errno!=EINTR)) close_client(i);
        return;
    }
}

static int open_listener(int display) {
    char sockpath[64];
    snprintf(sockpath,sizeof sockpath,"/tmp/.X11-unix/X%d",display);
    mkdir("/tmp/.X11-unix",0777);
    unlink(sockpath);
    int fd=socket(AF_UNIX,SOCK_STREAM|SOCK_NONBLOCK|SOCK_CLOEXEC,0);
    if (fd<0) return -1;
    struct sockaddr_un un;
    memset(&un,0,sizeof un);
    un.sun_family=AF_UNIX;
    strcpy(un.sun_path,sockpath);
    if (bind(fd,(struct sockaddr*)&un,sizeof un)<0 || listen(fd,8)<0) { close(fd); return -1; }
    return fd;
}
static void init_atoms(void) {
    atom_clipboard=ATOM("CLIPBOARD");
    atom_targets=ATOM("TARGETS");
    atom_multiple=ATOM("MULTIPLE");
    atom_timestamp=ATOM("TIMESTAMP");
    atom_wm_protocols=ATOM("WM_PROTOCOLS");
    atom_wm_delete=ATOM("WM_DELETE_WINDOW");
    atom_wm_name=intern_atom("WM_NAME",1);
    atom_net_wm_name=ATOM("_NET_WM_NAME");
    atom_utf8=ATOM("UTF8_STRING");
    ATOM("TEXT"); ATOM("COMPOUND_TEXT"); ATOM("INCR"); ATOM("SAVE_TARGETS");
    ATOM("_NET_SUPPORTED"); ATOM("_NET_ACTIVE_WINDOW"); ATOM("WM_STATE");
}
int main(int argc,char **argv) {
    (void)argc;(void)argv;
    if (resize_screen(SW,SH)<0) return 1;
    kui_surface_flags(0,KUI_SURFACE_BORDERLESS);
    init_atoms();
    init_keymap();
    Window *root=window_new(ROOT_ID,-1);
    if (!root) return 1;
    root->parent=0; root->x=0;root->y=0;root->w=SW;root->h=SH;root->mapped=1;root->bg=0;
    alloc_pixels(root);
    int display=0;
    if (argc>1) display=atoi(argv[1]);
    int listener=open_listener(display);
    if (listener<0) {
        fprintf(stderr,"x11-server: cannot listen on /tmp/.X11-unix/X%d: %s\n",display,strerror(errno));
        return 1;
    }
    for (;;) {
        struct pollfd pf[MAX_CLIENTS+1];
        int idx[MAX_CLIENTS+1],np=0;
        pf[np].fd=listener; pf[np].events=POLLIN; idx[np]=-1; np++;
        for (int i=0;i<MAX_CLIENTS;i++) if (clients[i].active) {
            pf[np].fd=clients[i].fd; pf[np].events=POLLIN|(clients[i].outpos<clients[i].outlen?POLLOUT:0); idx[np]=i; np++;
        }
        int pr=poll(pf,np,5);
        if (pr>0) {
            for (int j=0;j<np;j++) {
                if (!(pf[j].revents&(POLLIN|POLLOUT|POLLERR|POLLHUP))) continue;
                if (idx[j]<0) {
                    int fd=accept4(listener,NULL,NULL,SOCK_NONBLOCK|SOCK_CLOEXEC);
                    if (fd>=0) {
                        int slot=-1; for (int i=0;i<MAX_CLIENTS;i++) if (!clients[i].active) {slot=i;break;}
                        if (slot<0) close(fd);
                        else {
                            memset(&clients[slot],0,sizeof clients[slot]);
                            clients[slot].active=1; clients[slot].fd=fd; clients[slot].base=(slot+1)<<21;
                            dirty=1;
                        }
                    }
                } else {
                    int i=idx[j];
                    if (pf[j].revents&(POLLIN|POLLERR|POLLHUP)) read_client(i);
                    if (clients[i].active && pf[j].revents&POLLOUT) flush_client(i);
                }
            }
        }
        for (int i=0;i<MAX_CLIENTS;i++) if (clients[i].active && clients[i].outpos<clients[i].outlen) flush_client(i);
        if (exit_requested) {
            int active=0;
            for (int i=0;i<MAX_CLIENTS;i++) if (clients[i].active) active=1;
            if (!active) close_x_session();
        }
        realize_pending_frames();
        poll_kui_input();
        if (repeat_code && present_clock_ms()>=repeat_due) {
            send_key_input(key_target(),1,repeat_code,raw_modifier_state);
            repeat_due=present_clock_ms()+30;
        }
        poll_surface_viewport();
        if (dirty) present_screen();
    }
}
