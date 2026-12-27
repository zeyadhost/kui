/* Desktop view for the same directory model and operations as files. */
#include "kui.h"
enum { W = 488, H = 268, VISIBLE = 9, INK = 0x192738, MUTED = 0x536577 };
static uint32_t canvas[H][W];
#include "compact-ui.h"
static unsigned char glyphs[95][16];
static int graphical, down, closed;

static int load_font(void) {
    FILE *f = fopen("/usr/share/font.bin", "rb");
    if (!f) return -1;
    size_t n = fread(glyphs, 1, sizeof glyphs, f);
    fclose(f);
    return n != sizeof glyphs;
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
    TOOL_COUNT = sizeof tools / sizeof tools[0],
    NAME_HEADER = TOOL_COUNT + VISIBLE, SIZE_HEADER,
    ADDRESS_Y = 28, LIST_Y = ADDRESS_Y+22, ROW_Y = LIST_Y+20,
    STATUS_Y = ROW_Y + VISIBLE*20, COLUMN = 348
};
static int teal, focused, keyboard, failed;
static int hot = -1, held = -1;

static struct bounds control(int id) {
    if (id < TOOL_COUNT) return (struct bounds){4+60*id,0,60,ADDRESS_Y};
    if (id == NAME_HEADER) return (struct bounds){2,LIST_Y+2,COLUMN-2,18};
    if (id == SIZE_HEADER) return (struct bounds){COLUMN,LIST_Y+2,W-2-COLUMN,18};
    // Keep the list bevel inside the fixed allocation.
    int y = ROW_Y + (id-TOOL_COUNT)*20;
    return (struct bounds){2,y,W-4,y+20 == STATUS_Y ? 18 : 20};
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
    for (int id = 0; id <= SIZE_HEADER; id++) {
        if (id >= TOOL_COUNT + available && id < NAME_HEADER) continue;
        struct bounds r = control(id);
        if (x >= r.x && x < r.x+r.w && y >= r.y && y < r.y+r.h)
            return id >= TOOL_COUNT || enabled(id) ? id : -1;
    }
    return -1;
}

static int pressed(int id) { return hot == id && held == id; }
static int hovered(int id) { return hot == id && !down; }

static void header(int id, const char *name) {
    struct bounds r=control(id);
    int shift=pressed(id);
    raised(r,hovered(id),shift);
    text_label(r.x+6+shift,r.y+1+shift,r.w-18,name,TEXT);
    if (by_size == (id==SIZE_HEADER)) {
        int mid=r.x+r.w-8+shift;
        for (int j=0; j<4; j++)
            box(mid-j,r.y+7+(by_size ? 3-j : j)+shift,2*j+1,1,TEXT);
    }
}

/* Pairs in assets/icons/se98/origins.tsv order. Keep only the native 16px
   bank from the external boot module, never the Classic catalogue. */
enum {
    ICON_FIND=16, ICON_ERROR=38, ICON_FOLDER=45, ICON_FILE, ICON_UP, ICON_NEW,
    ICON_COPY, ICON_RENAME, ICON_DELETE, ICON_SORT, ICON_INFO, ICON_ADDRESS=59,
    ICONS=65
};
static const int tool_icons[TOOL_COUNT] = {
    ICON_UP, ICON_NEW, ICON_COPY, ICON_RENAME, ICON_DELETE, ICON_FIND, ICON_SORT, ICON_INFO
};
static unsigned char icons[ICONS][16*16][4];
static int have_icons;

static int load_icons(const char *path) {
    struct stat st;
    unsigned char magic[8];
    FILE *f=fopen(path,"rb");
    if (!f) return 0;
    int valid=!fstat(fileno(f),&st) && st.st_size==8+5120*ICONS &&
              fread(magic,1,sizeof magic,f)==sizeof magic && !memcmp(magic,"KUIICON1",8) &&
              fread(icons,1,sizeof icons,f)==sizeof icons;
    fclose(f);
    return valid;
}

static void symbol(int x, int y, int id, int disabled) {
    if (!have_icons || (unsigned)id>=ICONS) return;
    for (int i=0; i<16*16; i++) {
        const unsigned char *p=icons[id][i];
        unsigned alpha=p[3], rgb=0;
        if (!alpha) continue;
        unsigned bg=canvas[y+i/16][x+i%16];
        for (int c=0; c<3; c++) {
            unsigned back=(bg >> (16-8*c)) & 255;
            unsigned ink=disabled ? (p[c]+back+1)/2 : p[c];
            rgb=(rgb<<8) | ((ink*alpha + back*(255-alpha) + 127)/255);
        }
        canvas[y+i/16][x+i%16]=rgb;
    }
}

static void status(int x, int w, const char *s, int error) {
    struct bounds r={x,STATUS_Y,w,H-STATUS_Y};
    ring(r,SHADOW,HIGHLIGHT);
    if (error) symbol(x+6,r.y+1,ICON_ERROR,0);
    int pad=error ? 26 : 6;
    text_label(x+pad,r.y+1,w-pad-6,s,error ? TEXT : SECONDARY);
}

static void compact_browser(void) {
    char buf[64];
    box(0,0,W,H,FACE);
    for (int id=0; id<TOOL_COUNT; id++) {
        struct bounds r=control(id);
        int available=enabled(id), shift=available && pressed(id);
        if (available && (shift || hovered(id))) {
            box(r.x,r.y,r.w,r.h,shift ? PRESS : HOVER);
            ring(r,shift ? SHADOW : HIGHLIGHT,shift ? HIGHLIGHT : SHADOW);
        }
        if (have_icons) {
            symbol(r.x+(r.w-16)/2+shift,r.y+6+shift,tool_icons[id],!available);
        } else {
            int width=measure(tools[id]);
            text_label(r.x+(r.w-width)/2+shift,r.y+6+shift,width,tools[id],available ? TEXT : DISABLED);
        }
    }
    text_label(8,ADDRESS_Y+3,56,"Address",SECONDARY);
    recess((struct bounds){68,ADDRESS_Y,W-72,22},0);
    symbol(74,ADDRESS_Y+3,ICON_ADDRESS,0);
    text_label(94,ADDRESS_Y+3,W-105,cwd,TEXT);
    recess((struct bounds){0,LIST_Y,W,STATUS_Y-LIST_Y},0);
    header(NAME_HEADER,"Name");
    header(SIZE_HEADER,"Size");
    int first=selected/VISIBLE*VISIBLE;
    if (!count) text_label(8,ROW_Y+2,W-16,"Empty folder",SECONDARY);
    for (int n=0; n<VISIBLE && first+n<count; n++) {
        struct item *item=&entries[first+n];
        int id=TOOL_COUNT+n, active=first+n==selected;
        struct bounds r=control(id);
        unsigned bg=pressed(id) ? CHECKED : active ? (focused ? ACCENT : LIGHT) :
                    hovered(id) ? HOVER : FIELD;
        box(r.x,r.y,r.w,r.h,bg);
        symbol(r.x+6,r.y+2,item->folder ? ICON_FOLDER : ICON_FILE,0);
        text_label(r.x+26,r.y+2,COLUMN-r.x-32,item->name,TEXT);
        if (!item->folder && item->size>=0) {
            snprintf(buf,sizeof buf,"%ld B",item->size);
            int w=measure(buf);
            text_label(r.x+r.w-8-w,r.y+2,w,buf,active || pressed(id) ? TEXT : SECONDARY);
        }
        if (active && focused && keyboard) focus_ring(r,TEXT);
    }
    snprintf(buf,sizeof buf,"%d of %d",count?selected+1:0,count);
    status(0,108,buf,0);
    const char *hint="Enter opens    Backspace goes up    Q quits";
    if (hot>=0 && hot<TOOL_COUNT) hint=tools[hot];
    status(110,W-110,*message ? message : hint,failed);
}

static void browser(void) {
    if (teal) compact_browser();
    else classic_browser();
    publish();
}

static void prompt_line(const char *title, const char *buf) {
    if (teal) {
        keyboard=0;
        hot=held=-1;
        compact_browser();
        recess((struct bounds){0,ADDRESS_Y,W,22},focused);
        int x=7;
        text_label(x,ADDRESS_Y+3,W-14,title,SECONDARY);
        x += measure(title)+8;
        int width=measure(buf);
        while (*buf && x+width >= W-7) width-=next_glyph(&buf)[8];
        text_label(x,ADDRESS_Y+3,width,buf,TEXT);
        if (focused) box(x+width,ADDRESS_Y+3,1,16,BRIGHT);
        return;
    }
    char line[320];
    snprintf(line,sizeof line,"%s  %s_",title,buf);
    size_t len = strlen(line);
    box(0,244,W,24,0x172c42);
    label(10,248,8*57,line+(len>57 ? len-57 : 0),0xffffff);
}

enum view { BROWSER, PROMPT, PREVIEW };

static int event(enum view view) {
    while (!closed) {
        kui_window_input input;
        if (kui_poll_window(0,&input)) break;
        int was_down=down;
        down=input.buttons&1;
        int click=!was_down && down;
        int changed=teal!=(input.flags&KUI_TEAL) || focused!=(input.flags&KUI_FOCUSED);
        teal=input.flags&KUI_TEAL;
        focused=input.flags&KUI_FOCUSED;
        if (teal && !atlas[0]) {
            if (load_atlas("/usr/share/compact.atlas")) {
                closed=1;
                return -1;
            }
            have_icons=load_icons("/usr/share/se98.rgba");
        }
        if (input.key) {
            keyboard=view==BROWSER || input.key==13 || input.key==27;
            hot=held=-1;
            return input.key;
        }
        if (view!=BROWSER) {
            if (click && input.x>=0 && input.y>=0) return 27;
            if (view==PROMPT && changed) return 0;
        } else if (teal) {
            if (input.wheel && count && !down && !was_down &&
                input.x>=2 && input.x<W-2 && input.y>=ROW_Y && input.y<STATUS_Y-2) {
                long next=(long)selected-input.wheel;
                selected=next<0 ? 0 : next>=count ? count-1 : next;
                keyboard=0;
                changed=1;
            }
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
                if (over>=NAME_HEADER) return by_size == (over==SIZE_HEADER) ? 0 : 's';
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
    if (teal) {
        box(0,0,W,H,FACE);
        text_label(8,6,W-16,name,TEXT);
        recess((struct bounds){0,28,W,STATUS_Y-28},0);
        const char *s=(const char *)text;
        int x=8,y=34;
        while (s<(const char *)text+n) {
            if (*s=='\r') { s++; continue; }
            if (*s=='\n') { s++; x=8; y+=16; continue; }
            const unsigned char *g=next_glyph(&s);
            if (x+g[8]>W-8) { x=8; y+=16; }
            if (y+16>STATUS_Y-2) break;
            paint_glyph(x,y,g,TEXT,8,W-8);
            x+=g[8];
        }
        status(0,W,"Preview    Click or press a key to return",0);
        if (publish()) event(PREVIEW);
        return;
    }
    box(0,0,W,H,0xffffff);
    box(0,0,W,28,0xe3ebf4);
    label(10,6,W-20,name,INK);
    int x=10,y=34;
    for (int j=0;j<n && y<234;j++) {
        if (text[j]=='\n' || x>W-18) {x=10; y+=16;}
        if (text[j]=='\n' || text[j]=='\r') continue;
        char c[2]={text[j],0};
        label(x,y,8,c,INK);
        x+=8;
    }
    box(0,246,W,22,0xeef3f7);
    label(10,249,W-20,"Preview    Click or press a key to return",MUTED);
    if (publish()) event(PREVIEW);
}
