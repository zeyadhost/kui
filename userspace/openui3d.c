// SPDX-License-Identifier: GPL-3.0-or-later
/* Native OpenUI 3D scene renderer for kui. Component names and scene concepts
   are adapted from the MIT-licensed @openuidev/threejs-lang package; no
   TypeScript, three.js, WebGL or browser runtime is used here. */
#include "kui.h"
#include "openui3d_lang.h"
#include "openui3d_render.h"
#include <ctype.h>
#include <errno.h>
#include <time.h>

enum { W=O3W, H=O3H, SLIDER_X=110 };
static uint32_t (*canvas)[W];
#include "compact-ui.h"

#define MAX_SCENES 8
#define MAX_UI 96
#define MAX_LABELS 80

typedef struct {
    int kind; /* 1 text, 2 tag, 3 metric, 4 slider, 5 toggle, 6 button, 7 select/tabs */
    int x,y,w,h;
    const char *label, *value, *var;
    const O3Expr *action, *items;
    double min,max,step,num;
    uint32_t color;
} O3Ui;

typedef struct {
    const O3Expr *target;
    char target_name[48];
    const char *text;
    float at[3];
    int has_at, badge;
    uint32_t color;
    const char *side;
} O3Label;

typedef struct {
    O3Program program;
    O3Eval eval;
    char name[64];
    char path[160];
} O3Scene;

typedef struct {
    O3Render rr;
    O3Camera camera;
    O3Scene scenes[MAX_SCENES];
    int scene_count, scene;
    O3Eval *ev;
    O3Ui ui[MAX_UI];
    int ui_count;
    O3Label labels[MAX_LABELS];
    int label_count;
    double time, fps, headroom;
    int paused, frame;
    float yaw,pitch,distance,target[3];
    int user_orbit,user_zoom;
    int mouse_down, drag, down_x,down_y,last_x,last_y;
    int active_slider,ui_focus,ui_hover,ui_press;
    char title[96];
    char window_title[96];
    char status[96];
    int teal;
} O3App;

static double o3now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC,&t);
    return t.tv_sec+t.tv_nsec*1e-9;
}
static uint64_t o3cycles(void) {
    unsigned lo,hi;
    __asm__ volatile("rdtsc":"=a"(lo),"=d"(hi));
    return ((uint64_t)hi<<32)|lo;
}
static void pace_frame(double start,int frame) {
    double target=start+frame/60.0;
    for(;;) {
        double remain=target-o3now();
        if(remain<=0)break;
        if(remain>.006) {
            double sleepfor=remain-.004;
            struct timespec ts={(time_t)(sleepfor),(long)((sleepfor-(time_t)sleepfor)*1e9)};
            nanosleep(&ts,0);
        } else __asm__ volatile("pause");
    }
}
static uint32_t o3hex(const char *s, uint32_t fallback) {
    const char *p=strchr(s,'#');
    if (!p) return fallback;
    unsigned v=0;
    if (sscanf(p+1,"%x",&v)!=1) return fallback;
    return v&0xffffff;
}
static O3Material o3material(const char *s) {
    O3Material m={0xb8c0c8,.45f,.34f,0,1,0,0,0};
    if (!s) s="alu";
    if (!strncmp(s,"paint:",6)) { m.color=o3hex(s,0x7f8ea0); m.metal=.18f; }
    else if (!strncmp(s,"glow:",5)) { m.color=o3hex(s,0x86c5ff); m.emissive=1; }
    else if (!strncmp(s,"wire:",5)) { m.color=o3hex(s,0x9ed7ff); m.wire=1; }
    else if (!strncmp(s,"ghost",5)) { m.color=o3hex(s,0x8ab7d9); m.opacity=.31f; m.ghost=1; }
    else if (!strcmp(s,"chrome")) { m.color=0xd8e2e9; m.metal=1; m.rough=.12f; }
    else if (!strcmp(s,"steel")) { m.color=0x9cabb7; m.metal=.85f; }
    else if (!strcmp(s,"alu") || !strcmp(s,"aluminum")) { m.color=0xc7d0d5; m.metal=.65f; }
    else if (!strcmp(s,"black")) { m.color=0x171b20; m.metal=.25f; }
    else if (!strcmp(s,"plastic")) { m.color=0x2d75bc; m.metal=.05f; }
    else if (!strcmp(s,"rubber")) { m.color=0x111417; m.metal=0; m.rough=.8f; }
    else if (!strcmp(s,"glass")) { m.color=0x9fd5e8; m.opacity=.36f; m.metal=.15f; m.ghost=1; }
    else if (!strcmp(s,"gold")) { m.color=0xd3a637; m.metal=.9f; }
    else if (!strcmp(s,"copper")) { m.color=0xb46a42; m.metal=.85f; }
    else if (!strcmp(s,"ceramic")) { m.color=0xe7e0d2; m.metal=.02f; }
    else if (s[0]=='#') { m.color=o3hex(s,0x8899aa); }
    return m;
}
static O3Material o3mat_arg(O3Eval *ev,const O3Expr *call,int index) {
    const char *s=o3str_arg(ev,call,index,"alu");
    return o3material(s);
}
static const O3Expr *o3object_arg(O3Eval *ev,const O3Expr *call,int index) {
    const O3Expr *e=o3resolve_expr(ev,o3expr_arg(call,index));
    return e && e->type==O3E_OBJECT ? e : 0;
}
static const char *o3stmt_name(O3Program *p,const O3Expr *expr) {
    for (int i=0;i<p->count;i++) if (!p->items[i].is_var && p->items[i].expr==expr) return p->items[i].name;
    return 0;
}
static O3Mat o3axis_spin(const char *axis,double deg) {
    if (!axis) axis="y";
    if (!strcmp(axis,"x")) return o3mat_rotate_x((float)deg);
    if (!strcmp(axis,"z")) return o3mat_rotate_z((float)deg);
    return o3mat_rotate_y((float)deg);
}

static void emit_box(O3Render *r,O3Mat m,O3Vec size,O3Material mat,int obj) {
    float x=size.x/2,y=size.y/2,z=size.z/2;
    O3Vec v[8]={o3v(-x,-y,-z),o3v(x,-y,-z),o3v(x,y,-z),o3v(-x,y,-z),o3v(-x,-y,z),o3v(x,-y,z),o3v(x,y,z),o3v(-x,y,z)};
    static const int q[6][4]={{0,3,2,1},{4,5,6,7},{0,1,5,4},{3,7,6,2},{0,4,7,3},{1,2,6,5}};
    static const float n[6][3]={{0,0,-1},{0,0,1},{0,-1,0},{0,1,0},{-1,0,0},{1,0,0}};
    for(int i=0;i<6;i++) {
        O3Vec no=o3v(n[i][0],n[i][1],n[i][2]);
        o3emit_quad(r,m,v[q[i][0]],v[q[i][1]],v[q[i][2]],v[q[i][3]],no,mat,obj);
    }
}
static void emit_plane(O3Render *r,O3Mat m,O3Vec size,O3Material mat,int obj) {
    float x=size.x/2,z=size.z/2;
    mat.double_sided=1;
    o3emit_quad(r,m,o3v(-x,0,-z),o3v(x,0,-z),o3v(x,0,z),o3v(-x,0,z),o3v(0,1,0),mat,obj);
}
static void emit_sphere(O3Render *r,O3Mat m,float radius,int seg,O3Material mat,int obj) {
    int rings=seg/2;if(rings<4)rings=4;if(seg<8)seg=8;
    for(int j=0;j<rings;j++) {
        float p0=-(float)M_PI/2+(float)M_PI*j/rings,p1=-(float)M_PI/2+(float)M_PI*(j+1)/rings;
        for(int i=0;i<seg;i++) {
            float a0=2*(float)M_PI*i/seg,a1=2*(float)M_PI*(i+1)/seg;
            O3Vec v00=o3v(radius*cosf(p0)*sinf(a0),radius*sinf(p0),radius*cosf(p0)*cosf(a0));
            O3Vec v01=o3v(radius*cosf(p0)*sinf(a1),radius*sinf(p0),radius*cosf(p0)*cosf(a1));
            O3Vec v10=o3v(radius*cosf(p1)*sinf(a0),radius*sinf(p1),radius*cosf(p1)*cosf(a0));
            O3Vec v11=o3v(radius*cosf(p1)*sinf(a1),radius*sinf(p1),radius*cosf(p1)*cosf(a1));
            O3Vec n00=o3norm(v00),n01=o3norm(v01),n10=o3norm(v10),n11=o3norm(v11);
            o3emit_tri(r,m,v00,v10,v11,n00,n10,n11,mat,obj);
            o3emit_tri(r,m,v00,v11,v01,n00,n11,n01,mat,obj);
        }
    }
}
static O3Mat basis_matrix(O3Vec x,O3Vec y,O3Vec z,O3Vec at) {
    O3Mat m=o3mat_identity();
    m.m[0]=x.x;m.m[1]=y.x;m.m[2]=z.x;m.m[3]=at.x;
    m.m[4]=x.y;m.m[5]=y.y;m.m[6]=z.y;m.m[7]=at.y;
    m.m[8]=x.z;m.m[9]=y.z;m.m[10]=z.z;m.m[11]=at.z;
    return m;
}
static O3Mat align_y(O3Vec a,O3Vec b) {
    O3Vec y=o3norm(o3sub(b,a));
    O3Vec guide=fabsf(y.y)>.92f?o3v(1,0,0):o3v(0,1,0);
    O3Vec x=o3norm(o3cross(guide,y));
    O3Vec z=o3norm(o3cross(x,y));
    return basis_matrix(x,y,z,a);
}
static void emit_cylinder_between(O3Render *r,O3Mat parent,O3Vec a,O3Vec b,float radius,int seg,O3Material mat,int obj) {
    O3Mat m=o3mat_mul(parent,align_y(a,b));
    float h=o3len(o3sub(b,a));
    if(h<1e-5f)return;
    for(int i=0;i<seg;i++) {
        float a0=2*(float)M_PI*i/seg,a1=2*(float)M_PI*(i+1)/seg;
        O3Vec p00=o3v(radius*cosf(a0),0,radius*sinf(a0)),p01=o3v(radius*cosf(a1),0,radius*sinf(a1));
        O3Vec p10=o3v(radius*cosf(a0),h,radius*sinf(a0)),p11=o3v(radius*cosf(a1),h,radius*sinf(a1));
        O3Vec n0=o3v(cosf(a0),0,sinf(a0)),n1=o3v(cosf(a1),0,sinf(a1));
        o3emit_quad(r,m,p00,p01,p11,p10,o3norm(o3add(n0,n1)),mat,obj);
    }
}
static void emit_cyl(O3Render *r,O3Mat m,float radius,float h,float rtop,int seg,int cone,O3Material mat,int obj) {
    if(seg<5)seg=5;
    for(int i=0;i<seg;i++) {
        float a0=2*(float)M_PI*i/seg,a1=2*(float)M_PI*(i+1)/seg;
        float c0=cosf(a0),s0=sinf(a0),c1=cosf(a1),s1=sinf(a1);
        O3Vec p00=o3v(radius*c0,0,radius*s0),p01=o3v(radius*c1,0,radius*s1);
        O3Vec p10=o3v(rtop*c0,h,rtop*s0),p11=o3v(rtop*c1,h,rtop*s1);
        O3Vec n0=o3norm(o3v(c0,(radius-rtop)/fmaxf(h,.001f),s0));
        O3Vec n1=o3norm(o3v(c1,(radius-rtop)/fmaxf(h,.001f),s1));
        o3emit_tri(r,m,p00,p01,p11,n0,n1,n1,mat,obj);
        o3emit_tri(r,m,p00,p11,p10,n0,n1,n0,mat,obj);
        o3emit_tri(r,m,o3v(0,0,0),p01,p00,o3v(0,-1,0),o3v(0,-1,0),o3v(0,-1,0),mat,obj);
        if(!cone&&rtop>1e-5f)o3emit_tri(r,m,o3v(0,h,0),p10,p11,o3v(0,1,0),o3v(0,1,0),o3v(0,1,0),mat,obj);
    }
}
static void emit_torus(O3Render *r,O3Mat m,float radius,float tube,int seg,O3Material mat,int obj) {
    int sides=seg/2;if(sides<6)sides=6;
    for(int i=0;i<seg;i++) {
        float a0=2*(float)M_PI*i/seg,a1=2*(float)M_PI*(i+1)/seg;
        for(int j=0;j<sides;j++) {
            float b0=2*(float)M_PI*j/sides,b1=2*(float)M_PI*(j+1)/sides;
#define TV(a,b) o3v((radius+tube*cosf(b))*cosf(a),tube*sinf(b),(radius+tube*cosf(b))*sinf(a))
#define TN(a,b) o3v(cosf(b)*cosf(a),sinf(b),cosf(b)*sinf(a))
            O3Vec v00=TV(a0,b0),v01=TV(a1,b0),v10=TV(a0,b1),v11=TV(a1,b1);
            o3emit_tri(r,m,v00,v10,v11,TN(a0,b0),TN(a0,b1),TN(a1,b1),mat,obj);
            o3emit_tri(r,m,v00,v11,v01,TN(a0,b0),TN(a1,b1),TN(a1,b0),mat,obj);
#undef TV
#undef TN
        }
    }
}
static int eval_points(O3Eval *ev,const O3Expr *e,O3Vec *out,int max) {
    e=o3resolve_expr(ev,e);
    if(!e||e->type!=O3E_ARRAY)return 0;
    int n=0;
    for(int i=0;i<e->argc&&n<max;i++) {
        double v[3];
        if(o3vec(ev,e->args[i],v,0,0,0)) out[n++]=o3v((float)v[0],(float)v[1],(float)v[2]);
    }
    return n;
}
static void emit_tube(O3Render *r,O3Mat m,const O3Expr *points,O3Eval *ev,float radius,O3Material mat,int obj) {
    O3Vec p[32];
    int n=eval_points(ev,points,p,32);
    for(int i=0;i+1<n;i++) emit_cylinder_between(r,m,p[i],p[i+1],radius,8,mat,obj);
    for(int i=1;i+1<n;i++) emit_sphere(r,o3mat_mul(m,o3mat_translate(p[i].x,p[i].y,p[i].z)),radius,8,mat,obj);
}
static void emit_lathe(O3Render *r,O3Mat m,const O3Expr *profile,O3Eval *ev,int seg,O3Material mat,int obj) {
    O3Vec p[32];
    int n=eval_points(ev,profile,p,32);
    if(n<2)return;
    for(int i=0;i<seg;i++) {
        float a0=2*(float)M_PI*i/seg,a1=2*(float)M_PI*(i+1)/seg;
        float c0=cosf(a0),s0=sinf(a0),c1=cosf(a1),s1=sinf(a1);
        for(int j=0;j+1<n;j++) {
            O3Vec v00=o3v(p[j].x*c0,p[j].y,p[j].x*s0),v01=o3v(p[j].x*c1,p[j].y,p[j].x*s1);
            O3Vec v10=o3v(p[j+1].x*c0,p[j+1].y,p[j+1].x*s0),v11=o3v(p[j+1].x*c1,p[j+1].y,p[j+1].x*s1);
            O3Vec n0=o3v(c0,0,s0),n1=o3v(c1,0,s1);
            o3emit_quad(r,m,v00,v01,v11,v10,o3norm(o3add(n0,n1)),mat,obj);
        }
    }
}
static void emit_extrude(O3Render *r,O3Mat m,const O3Expr *outline,O3Eval *ev,float depth,O3Material mat,int obj) {
    O3Vec p[40];
    int n=eval_points(ev,outline,p,40);
    if(n<3)return;
    for(int i=1;i+1<n;i++) {
        O3Vec z=o3v(0,0,-1);
        o3emit_tri(r,m,o3v(p[0].x,p[0].y,-depth/2),o3v(p[i+1].x,p[i+1].y,-depth/2),o3v(p[i].x,p[i].y,-depth/2),z,z,z,mat,obj);
    }
    for(int i=1;i+1<n;i++) {
        O3Vec z=o3v(0,0,1);
        o3emit_tri(r,m,o3v(p[0].x,p[0].y,depth/2),o3v(p[i].x,p[i].y,depth/2),o3v(p[i+1].x,p[i+1].y,depth/2),z,z,z,mat,obj);
    }
    for(int i=0;i<n;i++) {
        int j=(i+1)%n;
        O3Vec a=o3v(p[i].x,p[i].y,-depth/2),b=o3v(p[j].x,p[j].y,-depth/2),c=o3v(p[j].x,p[j].y,depth/2),d=o3v(p[i].x,p[i].y,depth/2);
        O3Vec edge=o3sub(p[j],p[i]);O3Vec no=o3norm(o3v(edge.y,-edge.x,0));
        o3emit_quad(r,m,a,b,c,d,no,mat,obj);
    }
}

typedef struct {
    const O3Expr *action;
    double explode;
    int outline;
} O3Ctx;

static void build_node(O3App *app,const O3Expr *e,O3Mat parent,O3Ctx ctx,const char *hint);

static const char *var_name(const O3Expr *e) { return e&&e->type==O3E_VAR?e->name:0; }
static void add_ui(O3App *app,int kind,const char *label,const char *value,const char *var,
                   double min,double max,double step,double num,const O3Expr *action,const O3Expr *items,uint32_t color) {
    if(app->ui_count>=MAX_UI)return;
    O3Ui *u=&app->ui[app->ui_count++];
    memset(u,0,sizeof *u);
    u->kind=kind;u->label=label;u->value=value;u->var=var;u->min=min;u->max=max;u->step=step;u->num=num;u->action=action;u->items=items;u->color=color;
}
static void collect_ui(O3App *app,const O3Expr *e) {
    if(!e)return;
    e=o3resolve_expr(app->ev,e);
    if(!e)return;
    if(e->type==O3E_ARRAY) {
        for(int i=0;i<e->argc;i++)collect_ui(app,e->args[i]);
        return;
    }
    if(e->type!=O3E_CALL)return;
    O3Eval *ev=app->ev;
    const char *name=e->name;
    if(!strcmp(name,"Stack")||!strcmp(name,"Row")||!strcmp(name,"Column")||!strcmp(name,"Buttons")||!strcmp(name,"Card")||!strcmp(name,"Form")) {
        int child_index=!strcmp(name,"Card")?1:0;
        collect_ui(app,o3expr_arg(e,child_index));
    } else if(!strcmp(name,"Text")||!strcmp(name,"Title")) {
        add_ui(app,1,o3str_arg(ev,e,0,""),0,0,0,0,0,0,0,0,0xe5edf2);
    } else if(!strcmp(name,"Tag")) {
        add_ui(app,2,o3str_arg(ev,e,0,""),0,0,0,0,0,0,0,0,0x68b7d9);
    } else if(!strcmp(name,"Metric")) {
        static char metricbuf[8][40];static int slot;
        char *buf=metricbuf[slot=(slot+1)&7];
        const O3Expr *ve=o3expr_arg(e,1);
        O3Value v=o3eval(ev,ve);
        if(v.type==O3V_STR)snprintf(buf,40,"%s",v.str);else snprintf(buf,40,"%.3g",o3tonum(v));
        add_ui(app,3,o3str_arg(ev,e,0,""),buf,0,0,0,0,o3tonum(v),0,0,0xbfd0da);
    } else if(!strcmp(name,"Slider")) {
        const O3Expr *ve=0;
        for(int i=e->argc-1;i>=0;i--)if(e->args[i]->type==O3E_VAR){ve=e->args[i];break;}
        double min=o3num_arg(ev,e,1,0),max=o3num_arg(ev,e,2,1),step=o3num_arg(ev,e,3,.01);
        const char *label=o3str_arg(ev,e,e->argc>=6?5:0,"Slider");
        add_ui(app,4,label,0,var_name(ve),min,max,step,o3tonum(o3eval(ev,ve)),0,0,0x7fc7e8);
    } else if(!strcmp(name,"Toggle")||!strcmp(name,"Switch")) {
        const O3Expr *ve=e->argc>=3?e->args[2]:e->args[1];
        add_ui(app,5,o3str_arg(ev,e,1,o3str_arg(ev,e,0,"Toggle")),0,var_name(ve),0,1,1,o3tonum(o3eval(ev,ve)),0,0,0x8bd3a9);
    } else if(!strcmp(name,"Button")) {
        add_ui(app,6,o3str_arg(ev,e,0,"Button"),0,0,0,0,0,0,o3expr_arg(e,1),0,0x6ea8d7);
    } else if(!strcmp(name,"Select")||!strcmp(name,"Tabs")) {
        const O3Expr *ve=e->argc>=3?e->args[2]:0;
        O3Value cur=o3eval(ev,ve);
        add_ui(app,7,o3str_arg(ev,e,0,"Select"),cur.type==O3V_STR?cur.str:0,var_name(ve),0,0,1,o3tonum(cur),0,o3expr_arg(e,1),0xc7a7e8);
    }
}

static O3Mat transform_for(O3Eval *ev,const O3Expr *options,const double at[3],O3App *app) {
    O3Mat m=o3mat_mul(o3mat_identity(),o3mat_translate((float)at[0],(float)at[1],(float)at[2]));
    double rot[3]={0,0,0},scale[3]={1,1,1};
    const O3Expr *rotexpr=o3object_field_expr(options,"rotate");
    if(rotexpr)o3vec(ev,rotexpr,rot,0,0,0);
    const O3Expr *sexpr=o3object_field_expr(options,"scale");
    if(sexpr)o3vec(ev,sexpr,scale,1,1,1);
    double pulse=o3prop_num(ev,options,"pulse",0);
    if(pulse) {
        double factor=1+.055*sin(app->time*5.2)*pulse;
        scale[0]*=factor;scale[1]*=factor;scale[2]*=factor;
    }
    m=o3mat_mul(m,o3mat_rotate_z((float)rot[2]));
    m=o3mat_mul(m,o3mat_rotate_y((float)rot[1]));
    m=o3mat_mul(m,o3mat_rotate_x((float)rot[0]));
    m=o3mat_mul(m,o3mat_scale((float)scale[0],(float)scale[1],(float)scale[2]));
    return m;
}

static void primitive(O3App *app,const O3Expr *call,O3Mat parent,O3Ctx ctx,const char *hint,int kind) {
    O3Eval *ev=app->ev;
    const O3Expr *options=0,*onclick=0,*extra=0;
    double at[3]={0,0,0};
    O3Material mat;
    int object_index=0;
    if(kind==1) { /* Box */
        o3vec(ev,o3expr_arg(call,1),at,0,0,0);options=o3object_arg(ev,call,3);onclick=o3expr_arg(call,4);mat=o3mat_arg(ev,call,2);object_index=3;
    } else if(kind==2) { /* Sphere */
        o3vec(ev,o3expr_arg(call,1),at,0,0,0);options=o3object_arg(ev,call,3);onclick=o3expr_arg(call,4);mat=o3mat_arg(ev,call,2);object_index=3;
    } else { /* radial and path primitives */
        int atindex=(kind==8)?1:(kind==6?1:2);
        o3vec(ev,o3expr_arg(call,atindex),at,0,0,0);
        options=o3object_arg(ev,call,atindex+2);onclick=o3expr_arg(call,atindex+3);mat=o3mat_arg(ev,call,atindex+1);object_index=atindex+2;
        extra=o3expr_arg(call,0);
    }
    if(options&&o3prop_bool(ev,options,"hidden",0))return;
    if(ctx.explode) {
        double l=sqrt(at[0]*at[0]+at[1]*at[1]+at[2]*at[2]);
        if(l>.01)for(int i=0;i<3;i++)at[i]+=at[i]/l*ctx.explode;
    }
    O3Mat local=transform_for(ev,options,at,app);
    O3Mat model=o3mat_mul(parent,local);
    const char *name=o3prop_str(ev,options,"name",0);
    if(!name||!*name)name=hint;
    if(!name||!*name)name=o3stmt_name(&app->scenes[app->scene].program,call);
    if(!name||!*name)name=call->name;
    float centerf[3]={0,0,0};
    O3Vec center=o3mat_point(model,o3v(0,0,0));
    centerf[0]=center.x;centerf[1]=center.y;centerf[2]=center.z;
    const O3Expr *action=onclick&&onclick->type!=O3E_NULL?onclick:ctx.action;
    int obj=o3object_new(&app->rr,name,o3resolve_expr(ev,call),action,centerf);
    if(obj>0&&(ctx.outline||o3prop_bool(ev,options,"outline",0)))app->rr.objects[obj-1].outline=1;
    int seg=(int)o3prop_num(ev,options,"segments",kind==3?18:14);
    if(seg>32)seg=32;
    if(options)mat.opacity=(float)o3prop_num(ev,options,"opacity",mat.opacity);
    if(app->rr.wireframe)mat.wire=1;
    if(kind==1) {
        double v[3];o3vec(ev,o3expr_arg(call,0),v,1,1,1);
        emit_box(&app->rr,model,o3v((float)v[0],(float)v[1],(float)v[2]),mat,obj);
    } else if(kind==2) {
        emit_sphere(&app->rr,model,(float)o3num_arg(ev,call,0,.5),seg,mat,obj);
    } else if(kind==3||kind==4) { /* Cyl / Cone */
        float radius=(float)o3num_arg(ev,call,0,.5),h=(float)o3num_arg(ev,call,1,1);
        float top=kind==4?0:(float)o3prop_num(ev,options,"rTop",radius);
        const char *axis=o3prop_str(ev,options,"axis","y");
        O3Mat oriented=model;
        if(!strcmp(axis,"x"))oriented=o3mat_mul(model,o3mat_rotate_z(-90));
        else if(!strcmp(axis,"z"))oriented=o3mat_mul(model,o3mat_rotate_x(90));
        emit_cyl(&app->rr,oriented,radius,h,top,seg,kind==4,mat,obj);
    } else if(kind==5) { /* Torus */
        emit_torus(&app->rr,model,(float)o3num_arg(ev,call,0,.5),(float)o3num_arg(ev,call,1,.1),seg<12?12:seg,mat,obj);
    } else if(kind==6) { /* Plane */
        double v[3];o3vec(ev,o3expr_arg(call,0),v,1,1,0);
        emit_plane(&app->rr,model,o3v((float)v[0],0,(float)v[1]),mat,obj);
    } else if(kind==7) { /* Tube */
        emit_tube(&app->rr,model,extra,ev,(float)o3num_arg(ev,call,1,.03),mat,obj);
    } else if(kind==8) { /* Lathe */
        emit_lathe(&app->rr,model,extra,ev,seg,mat,obj);
    } else if(kind==9) { /* Extrude */
        emit_extrude(&app->rr,model,extra,ev,(float)o3num_arg(ev,call,1,.05),mat,obj);
    }
    (void)object_index;
}


static O3Vec path_sample(O3Vec *p,int n,double t) {
    if(n<=0)return o3v(0,0,0);
    if(n==1)return p[0];
    t-=floor(t);
    double total=0,len[32];
    for(int i=0;i+1<n&&i<31;i++){len[i]=o3len(o3sub(p[i+1],p[i]));total+=len[i];}
    if(total<=0)return p[0];
    double want=t*total;
    for(int i=0;i+1<n&&i<31;i++) {
        if(want<=len[i])return o3lerp(p[i],p[i+1],(float)(want/fmaxf(len[i],.0001f)));
        want-=len[i];
    }
    return p[n-1];
}

static void build_arrow_or_flow(O3App *app,const O3Expr *call,O3Mat parent,O3Ctx ctx,int flow) {
    O3Eval *ev=app->ev;
    O3Vec points[32];
    int n=eval_points(ev,o3expr_arg(call,0),points,32);
    if(n<2)return;
    O3Material mat=o3mat_arg(ev,call,1);
    const O3Expr *options=o3object_arg(ev,call,2);
    float radius=(float)o3prop_num(ev,options,"r",flow?.018:.025);
    if(options)mat.opacity=(float)o3prop_num(ev,options,"opacity",mat.opacity);
    if(app->rr.wireframe)mat.wire=1;
    float cf[3]={0,0,0};
    int obj=o3object_new(&app->rr,flow?"flow":"arrow",call,ctx.action,cf);
    /* Tube evaluation keeps points in local space while this parent supplies
       the scene-graph transform. */
    if(!flow)emit_tube(&app->rr,parent,o3expr_arg(call,0),ev,radius,mat,obj);
    if(!flow) {
        O3Vec a=points[n-2],b=points[n-1];
        O3Mat tip=o3mat_mul(parent,align_y(a,b));
        float h=radius*5.2f;
        emit_cyl(&app->rr,tip,radius*2.7f,h,0,10,1,mat,obj);
    } else {
        double speed=o3prop_num(ev,options,"speed",.35);
        int count=(int)o3prop_num(ev,options,"count",7);
        double size=o3prop_num(ev,options,"size",radius*2.4);
        if(count<1)count=1;
        if(count>18)count=18;
        for(int i=0;i<count;i++) {
            O3Vec p=path_sample(points,n,app->time*speed+(double)i/count);
            O3Mat local=o3mat_mul(parent,o3mat_translate(p.x,p.y,p.z));
            emit_sphere(&app->rr,local,(float)size,8,mat,obj);
        }
    }
}

static void add_label(O3App *app,const O3Expr *target,const char *target_name,const char *text,
                      const double at[3],int has_at,int badge,uint32_t color,const char *side) {
    if(app->label_count>=MAX_LABELS)return;
    O3Label *l=&app->labels[app->label_count++];
    memset(l,0,sizeof *l);
    l->target=target;
    if(target_name)snprintf(l->target_name,sizeof l->target_name,"%s",target_name);
    l->text=text;
    if(at)for(int i=0;i<3;i++)l->at[i]=(float)at[i];
    l->has_at=has_at;l->badge=badge;l->color=color;l->side=side;
}
static uint32_t tone_color(const char *tone) {
    if(!tone)return 0x9fcbe5;
    if(!strcmp(tone,"peach"))return 0xf2a56f;
    if(!strcmp(tone,"mint"))return 0x80d7ae;
    if(!strcmp(tone,"lemon"))return 0xf0d96b;
    if(!strcmp(tone,"lilac"))return 0xb7a2e8;
    if(!strcmp(tone,"sky"))return 0x86c7ec;
    return 0x9fcbe5;
}

static void build_children(O3App *app,const O3Expr *children,O3Mat parent,O3Ctx ctx) {
    children=o3resolve_expr(app->ev,children);
    if(!children)return;
    if(children->type==O3E_ARRAY) {
        for(int i=0;i<children->argc;i++)build_node(app,children->args[i],parent,ctx,0);
    } else build_node(app,children,parent,ctx,0);
}

static void build_node(O3App *app,const O3Expr *input,O3Mat parent,O3Ctx ctx,const char *hint) {
    if(!input)return;
    const char *local_hint=hint;
    const O3Expr *e=input;
    if(input->type==O3E_IDENT&&!local_hint)local_hint=input->name;
    e=o3resolve_expr(app->ev,e);
    if(!e)return;
    if(e->type==O3E_ARRAY){build_children(app,e,parent,ctx);return;}
    if(e->type!=O3E_CALL)return;
    O3Eval *ev=app->ev;
    const char *name=e->name;
    if(!strcmp(name,"Figure")||!strcmp(name,"Scene")) {
        const char *title=o3str_arg(ev,e,0,"OpenUI 3D");
        snprintf(app->title,sizeof app->title,"%s",title);
        const O3Expr *options=o3object_arg(ev,e,2);
        double tilt=o3prop_num(ev,options,"tilt",0);
        double spin=o3prop_num(ev,options,"spin",0);
        if(o3prop_bool(ev,options,"outline",0))ctx.outline=1;
        O3Mat scene=parent;
        if(tilt)scene=o3mat_mul(scene,o3mat_rotate_x((float)tilt));
        if(spin)scene=o3mat_mul(scene,o3mat_rotate_y((float)(spin*app->time*35)));
        build_children(app,o3expr_arg(e,1),scene,ctx);
    } else if(!strcmp(name,"Group")) {
        double at[3];o3vec(ev,o3expr_arg(e,1),at,0,0,0);
        const O3Expr *options=o3object_arg(ev,e,2);
        O3Mat local=transform_for(ev,options,at,app);
        double spin=o3prop_num(ev,options,"spin",0);
        if(spin)local=o3mat_mul(local,o3axis_spin(o3prop_str(ev,options,"spinAxis","y"),spin*app->time*55));
        O3Ctx sub=ctx;
        sub.explode+=o3prop_num(ev,options,"explode",0);
        const O3Expr *onclick=o3expr_arg(e,3);
        if(onclick&&onclick->type!=O3E_NULL)sub.action=onclick;
        build_children(app,o3expr_arg(e,0),o3mat_mul(parent,local),sub);
    } else if(!strcmp(name,"Repeat")) {
        const O3Expr *part=o3expr_arg(e,0);
        int count=(int)o3num_arg(ev,e,1,1);
        if(count<1)count=1;
        if(count>96)count=96;
        const O3Expr *layout=o3object_arg(ev,e,2);
        double at[3];o3vec(ev,o3expr_arg(e,3),at,0,0,0);
        const O3Expr *options=o3object_arg(ev,e,4);
        O3Mat base=transform_for(ev,options,at,app);
        double spin=o3prop_num(ev,options,"spin",0);
        if(spin)base=o3mat_mul(base,o3axis_spin(o3prop_str(ev,options,"spinAxis","z"),spin*app->time*55));
        base=o3mat_mul(parent,base);
        double radius=.25,spacing=.18;
        const O3Expr *ring=o3object_field_expr(layout,"ring");
        const O3Expr *line=o3object_field_expr(layout,"line");
        const char *axis=o3prop_str(ev,ring,"axis","z");
        if(ring)radius=o3prop_num(ev,ring,"radius",radius);
        if(line)spacing=o3prop_num(ev,line,"spacing",spacing);
        double spread=ctx.explode+o3prop_num(ev,options,"explode",0);
        radius+=spread*.36;
        for(int i=0;i<count;i++) {
            double angle=360.0*i/count;
            O3Mat inst=base;
            if(ring||!line) {
                double a=angle*M_PI/180,ca=cos(a)*radius,sa=sin(a)*radius;
                if(!strcmp(axis,"x")) {
                    inst=o3mat_mul(inst,o3mat_translate(0,(float)ca,(float)sa));
                    inst=o3mat_mul(inst,o3mat_rotate_x((float)angle));
                } else if(!strcmp(axis,"y")) {
                    inst=o3mat_mul(inst,o3mat_translate((float)ca,0,(float)sa));
                    inst=o3mat_mul(inst,o3mat_rotate_y((float)-angle));
                } else {
                    inst=o3mat_mul(inst,o3mat_translate((float)ca,(float)sa,0));
                    inst=o3mat_mul(inst,o3mat_rotate_z((float)angle));
                }
            } else {
                inst=o3mat_mul(inst,o3mat_translate((float)((i-(count-1)/2.0)*spacing),0,0));
            }
            build_node(app,part,inst,ctx,local_hint);
        }
    } else if(!strcmp(name,"Box")) primitive(app,e,parent,ctx,local_hint,1);
    else if(!strcmp(name,"Sphere")) primitive(app,e,parent,ctx,local_hint,2);
    else if(!strcmp(name,"Cyl")) primitive(app,e,parent,ctx,local_hint,3);
    else if(!strcmp(name,"Cone")) primitive(app,e,parent,ctx,local_hint,4);
    else if(!strcmp(name,"Torus")) primitive(app,e,parent,ctx,local_hint,5);
    else if(!strcmp(name,"Plane")) primitive(app,e,parent,ctx,local_hint,6);
    else if(!strcmp(name,"Tube")) primitive(app,e,parent,ctx,local_hint,7);
    else if(!strcmp(name,"Lathe")) primitive(app,e,parent,ctx,local_hint,8);
    else if(!strcmp(name,"Extrude")) primitive(app,e,parent,ctx,local_hint,9);
    else if(!strcmp(name,"Arrow3D")) build_arrow_or_flow(app,e,parent,ctx,0);
    else if(!strcmp(name,"Flow")) build_arrow_or_flow(app,e,parent,ctx,1);
    else if(!strcmp(name,"Label")||!strcmp(name,"Note")||!strcmp(name,"Badge")) {
        int isbadge=!strcmp(name,"Badge");
        const O3Expr *target=0;
        const char *target_name=0,*text;
        double at[3]={0,0,0};int has_at=0;
        uint32_t color=0x9fcbe5;
        const char *side="right";
        if(!strcmp(name,"Label")) {
            target=o3expr_arg(e,0);
            if(target&&target->type==O3E_IDENT)target_name=target->name;
            target=o3resolve_expr(ev,target);
            text=o3str_arg(ev,e,1,"part");
            const O3Expr *options=o3object_arg(ev,e,2);
            color=tone_color(o3prop_str(ev,options,"tone","sky"));
            side=o3prop_str(ev,options,"side","right");
        } else {
            text=isbadge?0:o3str_arg(ev,e,0,"note");
            static char badgebuf[8][12];static int badgeslot;
            if(isbadge){char *buf=badgebuf[badgeslot=(badgeslot+1)&7];snprintf(buf,12,"%.0f",o3num_arg(ev,e,0,1));text=buf;}
            has_at=o3vec(ev,o3expr_arg(e,1),at,0,0,0);
            color=tone_color(o3str_arg(ev,e,2,"sky"));
        }
        add_label(app,target,target_name,text,at,has_at,isbadge,color,side);
    } else {
        /* Overlay components are interpreted after the scene pass. */
    }
}

static void walk_scene_and_ui(O3App *app,const O3Expr *root,O3Mat identity) {
    const O3Expr *e=o3resolve_expr(app->ev,root);
    if(e&&e->type==O3E_CALL&&(!strcmp(e->name,"Stack")||!strcmp(e->name,"Row")||!strcmp(e->name,"Column")||!strcmp(e->name,"Card"))) {
        int ci=!strcmp(e->name,"Card")?1:0;
        const O3Expr *children=o3resolve_expr(app->ev,o3expr_arg(e,ci));
        if(children&&children->type==O3E_ARRAY) {
            for(int i=0;i<children->argc;i++) {
                const O3Expr *child=o3resolve_expr(app->ev,children->args[i]);
                if(child&&child->type==O3E_CALL&&(!strcmp(child->name,"Figure")||!strcmp(child->name,"Scene")))
                    build_node(app,child,identity,(O3Ctx){0,0,0},0);
                else collect_ui(app,child);
            }
            return;
        }
    }
    if(e&&e->type==O3E_CALL&&(!strcmp(e->name,"Figure")||!strcmp(e->name,"Scene")))build_node(app,e,identity,(O3Ctx){0,0,0},0);
    else collect_ui(app,e);
}

static void layout_ui(O3App *app) {
    int x=322,y=28,w=150;
    for(int i=0;i<app->ui_count;i++) {
        O3Ui *u=&app->ui[i];
        int h=u->kind==1?17:u->kind==3?30:u->kind==4?27:u->kind==6?22:20;
        if(app->teal) h=(u->kind==4||u->kind>=6) ? 24 : 20;
        if(y+h>O3H-(app->teal?24:10))break;
        u->x=x;u->y=y;u->w=w;u->h=h;
        y+=h+4;
    }
}

static unsigned char glyphs[95][16];
static int glyphs_loaded;
static void load_glyphs(void) {
    FILE *f=fopen("/usr/share/font.bin","rb");
    if(f) {
        glyphs_loaded=fread(glyphs,1,sizeof glyphs,f)==sizeof glyphs;
        fclose(f);
    }
}
static void rect(O3App *app,int x,int y,int w,int h,uint32_t c,float alpha) {
    if(x<0){w+=x;x=0;}if(y<0){h+=y;y=0;}
    if(x+w>O3W)w=O3W-x;
    if(y+h>O3H)h=O3H-y;
    for(int j=y;j<y+h;j++)for(int i=x;i<x+w;i++)o3blend_pixel(&app->rr,i,j,c,(float)alpha);
}
static void text_step(O3App *app,int x,int y,const char *s,uint32_t color,int step) {
    if(!glyphs_loaded)return;
    for(;*s&&x<O3W;s++,x+=step) {
        unsigned char ch=(unsigned char)*s;
        const unsigned char *g=glyphs[(ch>=32&&ch<=126?ch:'?')-32];
        for(int j=0;j<16;j++) {
            int yy=y+j;
            if(yy<0||yy>=O3H)continue;
            for(int i=0;i<8;i++) {
                int xx=x+i;
                if(xx>=0&&xx<O3W&&(g[j]&(128>>i)))app->rr.pixels[yy*O3W+xx]=color;
            }
        }
    }
}
static void text(O3App *app,int x,int y,const char *s,uint32_t color) {
    text_step(app,x,y,s,color,8);
}
static void text_tight(O3App *app,int x,int y,const char *s,uint32_t color) {
    text_step(app,x,y,s,color,7);
}
static void text_clip(O3App *app,int x,int y,const char *s,uint32_t color,int maxchars) {
    char buf[96];
    if ((int)strlen(s) >= maxchars) {
        snprintf(buf, maxchars < 4 ? 4 : (size_t)maxchars + 1, "%.*s", maxchars, s);
        text(app,x,y,buf,color);
    } else text(app,x,y,s,color);
}
static void text_shadow(O3App *app,int x,int y,const char *s,uint32_t color) {
    text(app,x+1,y+1,s,0x020508);
    text(app,x,y,s,color);
}
static void compact_slider(O3Ui *u,int hover,int held) {
    int x=u->x+SLIDER_X, y=u->y, w=u->w-SLIDER_X;
    double t=u->max>u->min ? (u->num-u->min)/(u->max-u->min) : 0;
    int thumb=x+(int)(fmax(0,fmin(1,t))*(w-12)+.5);
    text_label(u->x+4,y+4,SLIDER_X-8,u->label,TEXT);
    recess((struct bounds){x,y+9,w,6},0);
    box(x+2,y+11,thumb-x+4,2,BRIGHT);
    raised((struct bounds){thumb,y+2,12,20},hover,held);
    box(thumb+5,y+8,1,8,SHADOW);
    box(thumb+6,y+8,1,8,HIGHLIGHT);
}

static void compact_ui(O3App *app,int bottom) {
    canvas=(uint32_t (*)[W])app->rr.pixels;
    raised((struct bounds){316,24,162,bottom+6-24},0,0);
    for(int i=0;i<app->ui_count;i++) {
        O3Ui *u=&app->ui[i];
        if(!u->w)continue;
        struct bounds r={u->x,u->y,u->w,u->h};
        int x=r.x,y=r.y,w=r.w,over=app->ui_hover==i+1;
        int hover=over&&!app->mouse_down;
        int held=over&&app->ui_press==i+1;
        if(u->kind==1) {
            text_label(x+4,y+2,w-8,u->label,TEXT);
        } else if(u->kind==2) {
            box(x,y,w,r.h,INACTIVE);
            ring(r,SHADOW,HIGHLIGHT);
            text_label(x+6,y+2,w-12,u->label,SECONDARY);
        } else if(u->kind==3) {
            text_label(x+4,y+2,68,u->label,SECONDARY);
            text_label(x+76,y+2,w-80,u->value?u->value:"",TEXT);
        } else if(u->kind==4) {
            compact_slider(u,hover,app->active_slider==i+1);
        } else if(u->kind==5) {
            recess((struct bounds){x,y+3,14,14},0);
            if(held||hover)box(x+2,y+5,10,10,held?PRESS:INACTIVE);
            if(u->num)for(int k=0;k<=8;k++)
                box(x+3+k,y+12-abs(k-3),1,2,BRIGHT);
            text_label(x+20,y+2,w-24,u->label,TEXT);
            r.x+=16;r.w-=16;
        } else {
            const char *label=u->label;
            if(u->kind==7) {
                text_label(x+4,y+4,64,u->label,SECONDARY);
                r.x+=72;r.w-=72;
                label=u->value?u->value:"cycle";
            }
            raised(r,hover,held);
            int width=measure(label);
            if(width>r.w-12)width=r.w-12;
            text_label(r.x+(r.w-width)/2+held,y+4+held,width,label,TEXT);
        }
        if(i==app->ui_focus)focus_ring(r,BRIGHT);
    }
}

static void draw_ui(O3App *app) {
    if(!app->ui_count)return;
    int bottom=28;
    for(int i=0;i<app->ui_count;i++)if(app->ui[i].y+app->ui[i].h>bottom)bottom=app->ui[i].y+app->ui[i].h;
    if(app->teal) {
        compact_ui(app,bottom);
        return;
    }
    rect(app,316,22,162,bottom-14,0x101a24,.84f);
    rect(app,316,22,162,1,0x5b879f,.8f);
    for(int i=0;i<app->ui_count;i++) {
        O3Ui *u=&app->ui[i];
        if(!u->w)continue;
        if(u->kind==1)text_shadow(app,u->x+4,u->y+1,u->label,0xe5edf2);
        else if(u->kind==2) {
            rect(app,u->x+3,u->y+2,8*(int)strlen(u->label)+10,16,u->color,.45f);
            text(app,u->x+8,u->y+2,u->label,0xeef8ff);
        } else if(u->kind==3) {
            char metric_value[21];
            snprintf(metric_value,sizeof metric_value,"%s",u->value?u->value:"");
            text_clip(app,u->x+4,u->y+1,u->label,0x9eb5c2,18);
            text_tight(app,u->x+4,u->y+15,metric_value,0xffffff);
        } else if(u->kind==4) {
            text_clip(app,u->x+4,u->y,u->label,0xc8d8e1,18);
            rect(app,u->x+5,u->y+15,u->w-12,5,0x263946,1);
            double t=(u->num-u->min)/(u->max-u->min);if(t<0)t=0;if(t>1)t=1;
            rect(app,u->x+5,u->y+15,(int)((u->w-12)*t),5,0x78c7ec,1);
            rect(app,u->x+4+(int)((u->w-12)*t),u->y+12,4,11,0xe5f6ff,1);
        } else if(u->kind==5) {
            rect(app,u->x+5,u->y+4,28,12,u->num?0x4da878:0x33434e,1);
            rect(app,u->x+(u->num?20:7),u->y+5,10,10,0xdcebf2,1);
            text(app,u->x+42,u->y,u->label,0xd4e2e9);
        } else if(u->kind==6) {
            rect(app,u->x+5,u->y+2,u->w-12,18,0x24597e,1);
            rect(app,u->x+5,u->y+2,u->w-12,1,0x9bcbe5,.8f);
            int len=(int)strlen(u->label)*8;
            text(app,u->x+5+(u->w-12-len)/2,u->y+3,u->label,0xf1f8fc);
        } else if(u->kind==7) {
            text_shadow(app,u->x+4,u->y+1,u->label,0xaebfcb);
            const char *v=u->value?u->value:"cycle";
            int len=(int)strlen(v)*8;
            rect(app,u->x+82,u->y+2,62,16,0x2b3d4b,1);
            text(app,u->x+86+(58-len>0?(58-len)/2:0),u->y+2,v,0xf1e8ff);
        }
        if (i==app->ui_focus) {
            rect(app,u->x,u->y,u->w,1,0x89d7f2,.9f);
            rect(app,u->x,u->y+u->h-1,u->w,1,0x89d7f2,.9f);
            rect(app,u->x,u->y,1,u->h,0x89d7f2,.9f);
            rect(app,u->x+u->w-1,u->y,1,u->h,0x89d7f2,.9f);
        }
    }
}

static int project_world(O3App *app,float x,float y,float z,int *sx,int *sy,float *depth) {
    O3Camera *c=&app->camera;
    O3Vec rel=o3sub(o3v(x,y,z),o3v(c->eye[0],c->eye[1],c->eye[2]));
    O3Vec right,up,forward;memcpy(&right,c->right,sizeof right);memcpy(&up,c->up,sizeof up);memcpy(&forward,c->forward,sizeof forward);
    float cx=o3dot(rel,right),cy=o3dot(rel,up),cz=o3dot(rel,forward);
    if(cz<.06)return 0;
    *sx=(int)(O3SCENE_X+cx/cz*c->focal);
    *sy=(int)(O3H*.5f-cy/cz*c->focal);
    if(depth)*depth=cz;
    return 1;
}
static int find_object(O3App *app,const O3Expr *target,const char *target_name) {
    for(int i=0;i<app->rr.object_count;i++) {
        O3Object *o=&app->rr.objects[i];
        if(target&&o->source==target)return i+1;
        if(target_name&&strstr(o->name,target_name))return i+1;
    }
    return 0;
}
static void draw_labels(O3App *app) {
    int right=app->ui_count?310:O3W-2;
    int boxes[MAX_LABELS][4],box_count=0;
    for(int i=0;i<app->label_count;i++) {
        O3Label *l=&app->labels[i];
        float p[3]={l->at[0],l->at[1],l->at[2]};
        if(!l->has_at) {
            int id=find_object(app,l->target,l->target_name[0]?l->target_name:0);
            if(!id)continue;
            memcpy(p,app->rr.objects[id-1].center,sizeof p);
        }
        int x,y;float depth;
        if(!project_world(app,p[0],p[1],p[2],&x,&y,&depth))continue;
        if(l->badge) {
            int bx=x-8,by=y-8;
            if(bx<2)bx=2;
            if(bx+17>right)bx=right-17;
            if(by<26)by=26;
            if(by+17>O3H-38)by=O3H-55;
            rect(app,bx,by,17,17,l->color,.95f);
            text(app,bx+4,by+1,l->text,0x10202b);
        } else {
            int chars=(int)strlen(l->text);
            int maxchars=(right-13)/8;
            if(chars>maxchars)chars=maxchars;
            if(chars<1)continue;
            int width=chars*8+9;
            int tx,ty;
            if(l->side&&!strcmp(l->side,"above")) {
                tx=x-width/2;
                ty=y-30;
            } else if(l->side&&!strcmp(l->side,"left")) {
                tx=x-width-12;
                ty=y+10;
            } else {
                tx=x+12;
                ty=y+12;
            }
            if(tx+width>right)tx=x-width-12;
            if(tx<2)tx=x+12;
            if(tx<2)tx=2;
            if(tx+width>right)tx=right-width;
            if(ty<26)ty=26;
            if(ty+18>O3H-38)ty=O3H-56;
            int base_ty=ty;
            for(int pass=0;pass<10&&box_count;pass++) {
                int step=(pass+1)/2*18;
                int candidate=base_ty+(pass%2?step:-step);
                if(candidate<26||candidate+18>O3H-38)continue;
                int hit=0;
                for(int b=0;b<box_count;b++) {
                    if(tx<boxes[b][0]+boxes[b][2]&&tx+width>boxes[b][0]&&
                       candidate<boxes[b][1]+boxes[b][3]&&candidate+18>boxes[b][1]){hit=1;break;}
                }
                if(!hit){ty=candidate;break;}
            }
            if(box_count<MAX_LABELS) {
                boxes[box_count][0]=tx;boxes[box_count][1]=ty;boxes[box_count][2]=width;boxes[box_count][3]=18;
                box_count++;
            }
            rect(app,tx-4,ty-2,width,18,0x111b23,.82f);
            rect(app,x,y,1,1,l->color,1);
            for(int k=0;k<10;k++) {
                int xx=x+(tx-x)*k/10,yy=y+(ty+7-y)*k/10;
                if(xx>=0&&xx<right&&yy>=24&&yy<O3H-18)app->rr.pixels[yy*O3W+xx]=l->color;
            }
            text_clip(app,tx,ty,l->text,l->color,chars);
        }
    }
}

static char *read_file(const char *path) {
    FILE *f=fopen(path,"rb");
    if(!f)return 0;
    fseek(f,0,SEEK_END);
    long n=ftell(f);
    fseek(f,0,SEEK_SET);
    if(n<0||n>65536){fclose(f);return 0;}
    char *s=malloc((size_t)n+1);
    if(!s)exit(1);
    if(fread(s,1,(size_t)n,f)!=(size_t)n){fclose(f);free(s);return 0;}
    s[n]=0;fclose(f);
    return s;
}
static int add_scene(O3App *app,const char *path,const char *name) {
    if(app->scene_count>=MAX_SCENES)return -1;
    char *source=read_file(path);
    if(!source)return -1;
    O3Scene *s=&app->scenes[app->scene_count];
    memset(s,0,sizeof *s);
    snprintf(s->path,sizeof s->path,"%s",path);
    snprintf(s->name,sizeof s->name,"%s",name);
    if(o3parse_program(source,&s->program)) {
        fprintf(stderr,"openui3d: %s: %s\n",path,s->program.error[0]?s->program.error:"parse error");
        free(source);
        return -1;
    }
    o3eval_prepare(&s->eval,&s->program);
    app->scene_count++;
    return 0;
}
static void select_scene(O3App *app,int index) {
    if(index<0)index=app->scene_count-1;
    if(index>=app->scene_count)index=0;
    app->scene=index;
    app->ev=&app->scenes[index].eval;
    app->yaw=38;app->pitch=22;app->distance=2.55f;
    app->target[0]=0;app->target[1]=.42f;app->target[2]=0;
    app->user_orbit=0;app->user_zoom=0;app->ui_focus=-1;
    app->ui_press=app->ui_hover=0;
    if(app->teal)app->active_slider=0;
    snprintf(app->status,sizeof app->status,"%.63s  (%d/%d)",app->scenes[index].name,index+1,app->scene_count);
}

static void sync_window_title(O3App *app) {
    char wanted[96];
    snprintf(wanted,sizeof wanted,"OpenUI 3D (%.60s)",app->scenes[app->scene].name);
    if(!strcmp(wanted,app->window_title))return;
    if(!kui_window_title(0,wanted))snprintf(app->window_title,sizeof app->window_title,"%s",wanted);
}

static void build_frame(O3App *app) {
    app->ui_count=0;
    app->label_count=0;
    app->title[0]=0;
    o3render_reset(&app->rr);
    const O3Stmt *root=o3find_stmt(&app->scenes[app->scene].program,"root");
    if(root)walk_scene_and_ui(app,root->expr,o3mat_identity());
    layout_ui(app);
}

static void rebuild_camera(O3App *app) {
    o3camera_update(&app->camera,app->yaw,app->pitch,app->distance,app->target[0],app->target[1],app->target[2]);
}

static O3Ui *ui_at(O3App *app,int x,int y) {
    for(int i=app->ui_count-1;i>=0;i--) {
        O3Ui *u=&app->ui[i];
        if(u->w&&x>=u->x&&x<u->x+u->w&&y>=u->y&&y<u->y+u->h)return u;
    }
    return 0;
}
static void activate_ui(O3App *app,O3Ui *u,int x) {
    if(!u)return;
    if(u->kind==4&&u->var) {
        int offset=app->teal?SLIDER_X:0;
        double t=(double)(x-u->x-offset-(app->teal?6:5))/(u->w-offset-12);
        if(t<0)t=0;
        if(t>1)t=1;
        double v=u->min+(u->max-u->min)*t;
        if(u->step>0)v=floor(v/u->step+.5)*u->step;
        o3set_var(app->ev,u->var,o3num(v));
        if(!app->teal)app->active_slider=(int)(u-app->ui)+1;
    } else if(u->kind==5&&u->var) {
        o3set_var(app->ev,u->var,o3boolv(!u->num));
    } else if(u->kind==6) {
        o3exec_action(app->ev,u->action);
    } else if(u->kind==7&&u->var) {
        const O3Expr *items=o3resolve_expr(app->ev,u->items);
        if(items&&items->type==O3E_ARRAY&&items->argc) {
            O3Value cur=o3eval(app->ev,&(O3Expr){.type=O3E_VAR,.name=(char*)u->var});
            int at=-1;
            for(int i=0;i<items->argc;i++) {
                O3Value v=o3eval(app->ev,items->args[i]);
                if(cur.type==O3V_STR&&v.type==O3V_STR&&!strcmp(cur.str,v.str))at=i;
            }
            O3Value next=o3eval(app->ev,items->args[(at+1)%items->argc]);
            o3set_var(app->ev,u->var,next);
        }
    }
}
static void continue_slider(O3App *app,int x) {
    if(!app->active_slider)return;
    O3Ui *u=&app->ui[app->active_slider-1];
    activate_ui(app,u,x);
}

static int ui_interactive(O3Ui *u) { return u && u->kind >= 4 && u->w != 0; }
static void focus_next_ui(O3App *app) {
    if (!app->ui_count) { app->ui_focus=-1; return; }
    for (int step=1; step<=app->ui_count; step++) {
        int index=(app->ui_focus+step+app->ui_count)%app->ui_count;
        if (ui_interactive(&app->ui[index])) { app->ui_focus=index; return; }
    }
    app->ui_focus=-1;
}
static void adjust_focused_ui(O3App *app,int direction) {
    if (app->ui_focus<0 || app->ui_focus>=app->ui_count)return;
    O3Ui *u=&app->ui[app->ui_focus];
    if (u->kind==4&&u->var) {
        double step=u->step>0?u->step:(u->max-u->min)/20.0;
        double v=u->num+direction*step;
        if(v<u->min)v=u->min;
        if(v>u->max)v=u->max;
        o3set_var(app->ev,u->var,o3num(v));
    } else if ((u->kind==5||u->kind==7)&&direction) {
        activate_ui(app,u,u->x+u->w/2);
    }
}

static void handle_input(O3App *app,kui_window_input *in) {
    int x=in->x,y=in->y,down=(in->buttons&1)!=0;
    if(in->key) {
        int key=in->key;
        if(key==' ')app->paused=!app->paused;
        else if(key==0x101){if(app->ui_focus>=0)adjust_focused_ui(app,1);else{app->pitch-=4;app->user_orbit=1;}}
        else if(key==0x102){if(app->ui_focus>=0)adjust_focused_ui(app,-1);else{app->pitch+=4;app->user_orbit=1;}}
        else if(key==0x103){if(app->ui_focus>=0)adjust_focused_ui(app,-1);else{app->yaw-=6;app->user_orbit=1;}}
        else if(key==0x104){if(app->ui_focus>=0)adjust_focused_ui(app,1);else{app->yaw+=6;app->user_orbit=1;}}
        else if(key=='r'||key=='R')select_scene(app,app->scene);
        else if(key=='+'||key=='='){app->distance=fmaxf(.65f,app->distance*.9f);app->user_zoom=1;}
        else if(key=='-'||key=='_'){app->distance=fminf(5.2f,app->distance*1.1f);app->user_zoom=1;}
        else if(key=='\t')focus_next_ui(app);
        else if(key=='n'||key=='N')select_scene(app,app->scene+1);
        else if(key==13&&app->ui_focus>=0)activate_ui(app,&app->ui[app->ui_focus],app->ui[app->ui_focus].x+app->ui[app->ui_focus].w/2);
        else if(key=='w'||key=='W') {
            O3Var *v=o3find_var(app->ev,"wire");
            if(v)v->value=o3boolv(!o3truthy(v->value));else app->rr.wireframe=!app->rr.wireframe;
        }
        if(app->pitch>84)app->pitch=84;
        if(app->pitch<-84)app->pitch=-84;
    }
    if(in->wheel) {
        int steps=in->wheel;
        if(steps>12)steps=12;
        if(steps<-12)steps=-12;
        while(steps>0){app->distance=fmaxf(.65f,app->distance*.9f);steps--;}
        while(steps<0){app->distance=fminf(5.2f,app->distance*1.1f);steps++;}
        app->user_zoom=1;
    }
    if(app->teal) {
        O3Ui *u=ui_at(app,x,y);
        app->ui_hover=ui_interactive(u)?(int)(u-app->ui)+1:0;
        if(!down) {
            if(u&&app->ui_press&&app->ui_press==app->ui_hover&&u->kind!=4)
                activate_ui(app,u,x);
            app->ui_press=app->active_slider=0;
        }
    }
    if(x>=0&&y>=0) {
        int pressed=down&&!app->mouse_down;
        int released=!down&&app->mouse_down;
        if(pressed) {
            app->down_x=x;app->down_y=y;app->drag=0;
            O3Ui *u=ui_at(app,x,y);
            if(u&&(!app->teal||ui_interactive(u))) {
                app->ui_focus=(int)(u-app->ui);
                if(app->teal) {
                    app->ui_press=app->ui_focus+1;
                    if(u->kind==4)app->active_slider=app->ui_press;
                }
                if(!app->teal||u->kind==4)activate_ui(app,u,x);
            }
        }
        if(down) {
            if(app->active_slider)continue_slider(app,x);
            else if(app->mouse_down&&(abs(x-app->last_x)+abs(y-app->last_y))) {
                if(abs(x-app->down_x)+abs(y-app->down_y)>4)app->drag=1;
                if(app->drag&&!ui_at(app,app->down_x,app->down_y)) {
                    app->yaw+=(x-app->last_x)*.55f;
                    app->pitch+=(y-app->last_y)*.45f;
                    if(app->pitch>84)app->pitch=84;
                    if(app->pitch<-84)app->pitch=-84;
                    app->user_orbit=1;
                }
            }
        }
        if(released) {
            if(!app->drag&&(!app->teal||!ui_at(app,app->down_x,app->down_y))&&abs(x-app->down_x)<5&&abs(y-app->down_y)<5&&!ui_at(app,x,y)) {
                int id=0;
                if(x>=0&&x<O3W&&y>=0&&y<O3H)id=app->rr.pick[y*O3W+x];
                if(id) {
                    app->rr.selected_object=id;
                    O3Object *o=&app->rr.objects[id-1];
                    if(o->action)o3exec_action(app->ev,o->action);
                    O3Var *sel=o3find_var(app->ev,"selected");
                    if(sel)sel->value=o3strv(o->name);
                    snprintf(app->status,sizeof app->status,"clicked %s",o->name);
                } else app->rr.selected_object=0;
            }
            app->active_slider=0;
        }
        if(x>=0&&x<O3W&&y>=0&&y<O3H)app->rr.hover_object=app->rr.pick[y*O3W+x];
        app->last_x=x;app->last_y=y;
    }
    app->mouse_down=down;
}

static void draw_hud(O3App *app) {
    char buf[160];
    rect(app,0,0,O3W,24,0x081018,.76f);
    const char *scene_title=app->title[0]?app->title:"OpenUI 3D";
    if(strlen(scene_title)<=20)text_clip(app,8,4,scene_title,0xf0f7fb,20);
    else {
        char hud_title[24];
        snprintf(hud_title,sizeof hud_title,"%.23s",scene_title);
        text_tight(app,8,4,hud_title,0xf0f7fb);
    }
    snprintf(buf,sizeof buf,"%.0f/%.0f FPS %dT",app->fps,app->headroom,app->rr.tri_count);
    text_clip(app,176,4,buf,0x9fc3d5,17);
    rect(app,0,O3H-18,O3W,18,0x081018,.7f);
    text_clip(app,7,O3H-16,"drag orbit  wheel/+/- zoom  tab/enter  space  W wire  N/Esc",0x89a8b8,59);
}

static void render_once(O3App *app) {
    build_frame(app);
    if (app->rr.bmin[0] < 1e29f) {
        float cx=(app->rr.bmin[0]+app->rr.bmax[0])*.5f;
        float cy=(app->rr.bmin[1]+app->rr.bmax[1])*.5f;
        float cz=(app->rr.bmin[2]+app->rr.bmax[2])*.5f;
        if (!app->user_orbit) {
            app->target[0]=cx;app->target[1]=cy;app->target[2]=cz;
        }
        if (!app->user_zoom) {
            float dx=app->rr.bmax[0]-app->rr.bmin[0];
            float dy=app->rr.bmax[1]-app->rr.bmin[1];
            float dz=app->rr.bmax[2]-app->rr.bmin[2];
            float radius=fmaxf(dx,dy)*.5f+dz*.12f;
            app->distance=fmaxf(.82f,radius*1.18f+.22f);
        }
    }
    rebuild_camera(app);
    o3render_draw(&app->rr,&app->camera);
    draw_labels(app);
    draw_ui(app);
    draw_hud(app);
}

static int write_ppm(const char *path,O3App *app) {
    FILE *f=fopen(path,"wb");
    if(!f)return -1;
    fprintf(f,"P6\n%d %d\n255\n",O3W,O3H);
    for(int y=0;y<O3H;y++)for(int x=0;x<O3W;x++) {
        uint32_t c=app->rr.pixels[y*O3W+x];
        fputc((c>>16)&255,f);fputc((c>>8)&255,f);fputc(c&255,f);
    }
    return fclose(f);
}

static int check_file(const char *path,const char *out,int frames) {
    O3App app;
    memset(&app,0,sizeof app);
    o3render_init(&app.rr);
    load_glyphs();
    if(add_scene(&app,path,path))return 2;
    select_scene(&app,0);
    int sequence=out&&strchr(out,'%');
    for(int i=0;i<frames;i++) {
        app.time=i/30.0;
        app.frame=i;
        render_once(&app);
        if(sequence) {
            char framedst[240];
            snprintf(framedst,sizeof framedst,out,i);
            if(write_ppm(framedst,&app)){perror(framedst);return 2;}
        }
    }
    printf("openui3d check: %s: %d statements, %d triangles, %d objects, %d ui, %d labels\n",
           path,app.scenes[0].program.count,app.rr.tri_count,app.rr.object_count,app.ui_count,app.label_count);
    if(app.rr.tri_overflow)printf("warning: triangle budget overflow %d\n",app.rr.tri_overflow);
    if(out&&!sequence&&write_ppm(out,&app)) {perror(out);return 2;}
    if(!app.rr.tri_count||app.rr.object_count<2)return 3;
    printf("rendered %dx%d frame%s\n",O3W,O3H,out?" and wrote reference image":"");
    return 0;
}

static void usage(void) {
    puts("openui3d [FILE.oui]\nopenui3d --check FILE.oui [OUT.ppm] [--frames N]\nopenui3d --backend cpu|auto|intel-mtl [FILE.oui]\n\nCPU is the default. intel-mtl is an explicit unstable backend hook and currently reports unavailable unless platform support is present.");
}

int main(int argc,char **argv) {
    const char *file=0,*check=0,*out=0,*backend="cpu";
    int frames=3;
    for(int i=1;i<argc;i++) {
        if(!strcmp(argv[i],"--check")&&i+1<argc)check=argv[++i];
        else if(!strcmp(argv[i],"--frames")&&i+1<argc)frames=atoi(argv[++i]);
        else if(!strcmp(argv[i],"--backend")&&i+1<argc)backend=argv[++i];
        else if(!strncmp(argv[i],"--backend=",10))backend=argv[i]+10;
        else if(!strcmp(argv[i],"--help")){usage();return 0;}
        else if(argv[i][0]!='-'&&check&&!out)out=argv[i];
        else if(argv[i][0]!='-'&&!file)file=argv[i];
        else {usage();return 2;}
    }
    if(check)return check_file(check,out,frames);
    if(!strcmp(backend,"intel-mtl")) {
        puts("openui3d: intel-mtl backend hook requested, but no in-guest backend is registered; using CPU rasterizer");
    } else if(strcmp(backend,"cpu")&&strcmp(backend,"auto")) {
        fprintf(stderr,"openui3d: unknown backend '%s'\n",backend);
        return 2;
    }

    O3App app;
    memset(&app,0,sizeof app);
    o3render_init(&app.rr);
    load_glyphs();
    if(file) {
        const char *base=strrchr(file,'/');
        if(add_scene(&app,file,base?base+1:file))return 1;
    }
    add_scene(&app,"/usr/share/openui3d/desk-fan.oui","Desk fan");
    add_scene(&app,"/usr/share/openui3d/heat-pump.oui","Heat pump");
    add_scene(&app,"/usr/share/openui3d/primitives.oui","Primitives");
    if(!app.scene_count) {
        puts("openui3d: no scene programs found (expected /usr/share/openui3d/*.oui)");
        return 1;
    }
    select_scene(&app,0);
    double start=o3now(),last=start,window_start=start;
    uint64_t window_cycles=o3cycles(),render_cycles=0;
    int frames_total=0,window_frames=0;
    int quit=0;
    while(!quit) {
        double now=o3now();
        double dt=now-last;
        if(!app.paused)app.time+=dt;
        last=now;
        app.frame=frames_total;
        uint64_t render_start=o3cycles();
        render_once(&app);
        render_cycles+=o3cycles()-render_start;
        if(kui_window(0,app.rr.pixels,O3W,O3H))break;
        sync_window_title(&app);
        kui_window_input input={0};
        if(kui_poll_window(0,&input))break;
        app.teal=input.flags&KUI_TEAL;
        if(app.teal&&!atlas[0]&&load_atlas("/usr/share/compact.atlas"))break;
        if(input.key==27||input.key=='q'||input.key=='Q')quit=1;
        else handle_input(&app,&input);
        frames_total++;
        window_frames++;
        double window_now=o3now();
        double window_elapsed=window_now-window_start;
        if(window_elapsed>=.5) {
            uint64_t cycle_now=o3cycles();
            double cycles_per_second=(double)(cycle_now-window_cycles)/window_elapsed;
            double average_render=window_frames?(double)render_cycles/window_frames:0;
            app.fps=window_frames/window_elapsed;
            app.headroom=average_render>0?cycles_per_second/average_render:app.fps;
            window_frames=0;
            render_cycles=0;
            window_cycles=cycle_now;
            window_start=window_now;
        }
        pace_frame(start,frames_total);
    }
    double total=o3now()-start;
    printf("openui3d CPU / %d frames %.1f/60 FPS %.1f render headroom / %d triangles\n",
           frames_total,frames_total/fmaxf(total,.001f),app.headroom,app.rr.tri_count);
    kui_close(0);
    return 0;
}
