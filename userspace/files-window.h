/* Desktop view for the same directory model and operations as files. */
#include "kui.h"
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

static void browser(void) {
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
    publish();
}

static int event(int browsing) {
    while (!closed) {
        kui_input input;
        if (kui_input_for(0,&input)) break;
        int click=!down && (input.buttons&1);
        down=input.buttons&1;
        if (input.key) return input.key;
        if (click && input.x>=0 && input.x<W && input.y>=0) {
            if (!browsing) return 27;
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
    if (publish()) event(0);
}
