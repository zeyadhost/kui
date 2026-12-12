/* Desktop view for the same directory model and operations as files. */
#include "kui.h"
#include "files-icons.h"
enum { W = 488, H = 268, VISIBLE = 9, INK = 0x192738, MUTED = 0x536577 };
static uint32_t canvas[H][W];
static unsigned char glyphs[95][16];
static int graphical, down, closed;

static int load_font(void) {
    FILE *f = fopen("/usr/share/font.bin", "rb");
    if (!f) return -1;
    size_t n = fread(glyphs, 1, sizeof glyphs, f);
    fclose(f);
    return n != sizeof glyphs;
}

static void box(int x, int y, int w, int h, unsigned c) {
    for (int j = y; j < y+h && j < H; j++)
        for (int i = x; i < x+w && i < W; i++)
            canvas[j][i] = c;
}

static void label(int x, int y, int width, const char *s, unsigned c) {
    for (; *s && width >= 8 && x+8 <= W && y+16 <= H; s++, x+=8, width-=8) {
        unsigned char ch = *s;
        const unsigned char *glyph = glyphs[(ch>=32 && ch<=126 ? ch : '?') - 32];
        for (int j=0; j<16; j++)
            for (int i=0; i<8; i++)
                if (glyph[j] & (128 >> i)) canvas[y+j][x+i] = c;
    }
}

static int publish(void) {
    if (kui_window(0,canvas[0],W,H)) closed=1;
    return !closed;
}

static const char *tools[] = {"Up","New dir","Copy","Rename","Delete","Find","Sort","Info"};
static const char actions[] = "\bmcrd/si";

static void classic_browser(void) {
    char buf[64];
    box(0,0,W,H,0xffffff);
    box(0,0,W,31,0xe3ebf4);
    for (int i=0;i<8;i++) {
        box(i*61,6,1,18,0xc2ceda);
        label(i*61+(61-8*strlen(tools[i]))/2,8,60,tools[i],INK);
    }
    label(12,38,W-24,cwd,INK);
    box(0,60,W,1,0xcbd6df);
    int first=selected/VISIBLE*VISIBLE;
    if (!count) label(20,77,360,"Empty folder",MUTED);
    for (int n=0;n<VISIBLE && first+n<count;n++) {
        struct item *i=&entries[first+n];
        int y=63+n*20, active=first+n==selected;
        if (active) box(5,y,W-10,20,0x205f9e);
        if (i->folder) {
            box(13,y+4,7,3,0xc88926);
            box(13,y+6,16,10,0xf3bb54);
        } else {
            box(15,y+3,11,14,active?0xffffff:0xaec5da);
            box(17,y+6,7,1,0x648cb0);
            box(17,y+9,7,1,0x648cb0);
        }
        label(39,y+2,330,i->name,active?0xffffff:INK);
        if (!i->folder && i->size>=0) {
            snprintf(buf,sizeof buf,"%10ld B",i->size);
            label(377,y+2,104,buf,active?0xffffff:MUTED);
        }
    }
    box(0,245,W,23,0xeef3f7);
    snprintf(buf,sizeof buf,"%d of %d",count?selected+1:0,count);
    label(10,249,105,buf,MUTED);
    label(120,249,W-128,*message?message:"Enter opens    Backspace goes up    Q quits",INK);
}

enum {
    CHROME = 0xdfe9e8, SURFACE = 0xedf3f2, FIELD = 0xffffff, TEXT = 0x172f33,
    SECONDARY = 0x475f62, RULE = 0xbacdcc, ACCENT = 0x006c65, SELECT = 0xb9e4db,
    HOVER = 0xd5eee8, PRESS = 0x9bd6ca, ERROR_INK = 0xa03535,
    TOOL_COUNT = sizeof tools / sizeof tools[0],
};
static int teal, focused, keyboard, failed;
static int hot = -1, held = -1;

struct bounds { int x, y, w, h; };

static struct bounds control(int id) {
    // Four-pixel gutters leave room for the dividers between commands.
    static const int edges[] = {4, 44, 124, 180, 252, 324, 380, 436, W};
    if (id < TOOL_COUNT)
        return (struct bounds){edges[id], 4, edges[id+1] - edges[id] - 4, 28};
    return (struct bounds){4, 64 + (id - TOOL_COUNT)*20, W-8, 20};
}

static int enabled(int id) {
    switch (actions[id]) {
    case '\b': return strcmp(cwd, "/") != 0;
    case 'm': case 's': return 1;
    case 'c': return count && !entries[selected].folder;
    default: return count != 0;
    }
}

static int target(int x, int y) {
    int available = count - selected/VISIBLE*VISIBLE;
    for (int id = 0; id < TOOL_COUNT + VISIBLE; id++) {
        if (id >= TOOL_COUNT + available) break;
        struct bounds r = control(id);
        if (x >= r.x && x < r.x+r.w && y >= r.y && y < r.y+r.h)
            return id >= TOOL_COUNT || enabled(id) ? id : -1;
    }
    return -1;
}

static void focus_ring(struct bounds r) {
    box(r.x, r.y, r.w, 2, ACCENT);
    box(r.x, r.y+r.h-2, r.w, 2, ACCENT);
    box(r.x, r.y, 2, r.h, ACCENT);
    box(r.x+r.w-2, r.y, 2, r.h, ACCENT);
}

static unsigned fill(int id, int active, unsigned base) {
    if (hot == id && held == id) return PRESS;
    if (active) return SELECT;
    return hot == id && !down ? HOVER : base;
}

// The same Compact symbols used in the shell.
static void symbol(int x, int y, const uint16_t *rows, unsigned ink) {
    for (int j=0; j<16; j++)
        for (int i=0; i<16; i++)
            if (rows[j] & (0x8000 >> i)) canvas[y+j][x+i] = ink;
}

static void compact_browser(void) {
    char buf[64];
    box(0,0,W,H,FIELD);
    box(0,0,W,36,CHROME);
    for (int id=0; id<TOOL_COUNT; id++) {
        struct bounds r = control(id);
        if (id) box(r.x-2,10,1,16,RULE);
        int available=enabled(id);
        if (available) box(r.x,r.y,r.w,r.h,fill(id,0,CHROME));
        unsigned ink = !available ? SECONDARY : actions[id]=='d' ? ERROR_INK : TEXT;
        label(r.x+(r.w-8*strlen(tools[id]))/2,r.y+6,r.w,tools[id],ink);
    }
    box(0,36,W,28,SURFACE);
    label(12,42,W-24,cwd,TEXT);
    box(0,63,W,1,RULE);
    int first=selected/VISIBLE*VISIBLE;
    if (!count) label(12,76,W-24,"Empty folder",SECONDARY);
    for (int n=0; n<VISIBLE && first+n<count; n++) {
        struct item *item=&entries[first+n];
        int id=TOOL_COUNT+n, active=first+n==selected;
        struct bounds r=control(id);
        box(r.x,r.y,r.w,r.h,fill(id,active,FIELD));
        if (active && focused && keyboard) focus_ring(r);
        symbol(12,r.y+2,item->folder ? glyph_folder : glyph_file,item->folder ? ACCENT : SECONDARY);
        label(36,r.y+2,336,item->name,TEXT);
        if (!item->folder && item->size>=0) {
            snprintf(buf,sizeof buf,"%10ld B",item->size);
            label(W-108,r.y+2,96,buf,SECONDARY);
        }
    }
    box(0,244,W,24,SURFACE);
    box(0,244,W,1,RULE);
    snprintf(buf,sizeof buf,"%d of %d",count?selected+1:0,count);
    label(12,248,96,buf,SECONDARY);
    box(112,248,1,16,RULE);
    if (failed) symbol(120,248,glyph_error,ERROR_INK);
    int x=failed ? 144 : 120;
    label(x,248,W-x-8,*message?message:"Enter opens    Backspace goes up    Q quits",
          failed ? ERROR_INK : TEXT);
}

static void browser(void) {
    if (teal) compact_browser();
    else classic_browser();
    publish();
}

static void prompt_line(const char *title, const char *buf) {
    char line[320];
    if (teal && (keyboard || hot>=0)) {
        keyboard=0;
        hot=held=-1;
        compact_browser();
    }
    snprintf(line,sizeof line,"%s  %s_",title,buf);
    size_t cells = teal ? 58 : 57;
    size_t len = strlen(line);
    box(0,244,W,24,teal ? FIELD : 0x172c42);
    if (teal) focus_ring((struct bounds){0,244,W,24});
    label(teal ? 12 : 10,248,8*cells,line+(len>cells ? len-cells : 0),teal ? TEXT : FIELD);
}

static int event(int browsing) {
    while (!closed) {
        kui_window_input input;
        if (kui_poll_window(0,&input)) break;
        int was_down=down;
        down=input.buttons&1;
        int click=!was_down && down;
        int changed=teal!=(input.flags&KUI_TEAL) || focused!=(input.flags&KUI_FOCUSED);
        teal=input.flags&KUI_TEAL;
        focused=input.flags&KUI_FOCUSED;
        if (input.key) {
            keyboard=browsing || input.key==13 || input.key==27;
            hot=held=-1;
            return input.key;
        }
        if (!browsing) {
            if (click && input.x>=0 && input.y>=0) return 27;
        } else if (teal) {
            int over=target(input.x,input.y);
            int origin=target(input.press_x,input.press_y);
            // The desktop maps the original press too, even after a drag
            // outside the canvas. Entering while held cannot arm a command.
            int release=!down && held>=0 && held==over;
            if (origin>=0 && keyboard) {
                keyboard=0;
                changed=1;
            }
            if (changed || hot!=over || held!=origin || (was_down!=down && over>=0)) {
                hot=over;
                held=origin;
                browser();
            }
            if (release) {
                if (over<TOOL_COUNT) return actions[over];
                int index=selected/VISIBLE*VISIBLE+over-TOOL_COUNT;
                if (index==selected) return 13;
                selected=index;
                return 0;
            }
        } else if (changed) {
            hot=held=-1;
            browser();
        } else if (click && input.x>=0 && input.x<W && input.y>=0) {
            if (input.y<31) return actions[input.x/61];
            if (input.y>=63 && input.y<243) {
                int index=selected/VISIBLE*VISIBLE+(input.y-63)/20;
                if (index<count) {
                    if (selected==index) return 13;
                    selected=index;
                    return 0;
                }
            }
        }
        usleep(12000);
    }
    return -1;
}

static void show_preview(const char *name, const unsigned char *text, int n) {
    box(0,0,W,H,0xffffff);
    box(0,0,W,28,teal ? CHROME : 0xe3ebf4);
    label(10,6,W-20,name,teal ? TEXT : INK);
    int x=10,y=34;
    for (int j=0;j<n && y<234;j++) {
        if (text[j]=='\n' || x>W-18) {x=10; y+=16;}
        if (text[j]=='\n' || text[j]=='\r') continue;
        char c[2]={text[j],0};
        label(x,y,8,c,teal ? TEXT : INK);
        x+=8;
    }
    box(0,246,W,22,teal ? SURFACE : 0xeef3f7);
    label(10,249,W-20,"Preview    Click or press a key to return",teal ? SECONDARY : MUTED);
    if (publish()) event(0);
}
