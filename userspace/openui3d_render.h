/* Fixed-memory software 3D renderer for kui userspace. */
#ifndef OPENUI3D_RENDER_H
#define OPENUI3D_RENDER_H

#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define O3W 480
#define O3H 270
#define O3SCENE_X (O3W*.5f-38.f)
#define O3MAX_TRIS 24576
#define O3MAX_OBJECTS 640

typedef struct { float x, y, z; } O3Vec;
typedef struct { float m[16]; } O3Mat; /* row-major, affine */

typedef struct {
    uint32_t color;
    float metal, rough, emissive, opacity;
    int wire, ghost, double_sided;
} O3Material;

typedef struct {
    float p[3][3];
    float n[3][3];
    float shade[3], spec[3];
    uint32_t color;
    float alpha;
    int object;
    int wire, ghost, double_sided;
    float metal, emissive;
} O3Tri;

typedef struct {
    char name[56];
    const void *source;
    const void *action;
    float center[3];
    int triangles;
    int clickable;
    int outline;
} O3Object;

typedef struct {
    float right[3], up[3], forward[3], eye[3], target[3];
    float focal, near;
} O3Camera;

typedef struct {
    O3Tri *tris;
    int tri_count, tri_cap, tri_overflow;
    O3Object objects[O3MAX_OBJECTS];
    int object_count;
    uint32_t *pixels;
    float *depth;
    uint16_t *pick;
    int width, height;
    float bmin[3], bmax[3];
    int wireframe;
    int hover_object, selected_object;
    int frame;
} O3Render;

static O3Mat o3mat_identity(void) {
    O3Mat r = {{1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1}};
    return r;
}
static O3Mat o3mat_mul(O3Mat a, O3Mat b) {
    O3Mat r = {0};
    for (int y = 0; y < 4; y++)
        for (int x = 0; x < 4; x++)
            for (int k = 0; k < 4; k++)
                r.m[y*4+x] += a.m[y*4+k] * b.m[k*4+x];
    return r;
}
static O3Mat o3mat_translate(float x, float y, float z) {
    O3Mat r = o3mat_identity();
    r.m[3] = x; r.m[7] = y; r.m[11] = z;
    return r;
}
static O3Mat o3mat_scale(float x, float y, float z) {
    O3Mat r = o3mat_identity();
    r.m[0] = x; r.m[5] = y; r.m[10] = z;
    return r;
}
static O3Mat o3mat_rotate_x(float deg) {
    float a = deg * (float)M_PI / 180.f, c = cosf(a), s = sinf(a);
    O3Mat r = o3mat_identity();
    r.m[5] = c; r.m[6] = -s; r.m[9] = s; r.m[10] = c;
    return r;
}
static O3Mat o3mat_rotate_y(float deg) {
    float a = deg * (float)M_PI / 180.f, c = cosf(a), s = sinf(a);
    O3Mat r = o3mat_identity();
    r.m[0] = c; r.m[2] = s; r.m[8] = -s; r.m[10] = c;
    return r;
}
static O3Mat o3mat_rotate_z(float deg) {
    float a = deg * (float)M_PI / 180.f, c = cosf(a), s = sinf(a);
    O3Mat r = o3mat_identity();
    r.m[0] = c; r.m[1] = -s; r.m[4] = s; r.m[5] = c;
    return r;
}
static O3Vec o3mat_point(O3Mat m, O3Vec v) {
    return (O3Vec){
        m.m[0]*v.x + m.m[1]*v.y + m.m[2]*v.z + m.m[3],
        m.m[4]*v.x + m.m[5]*v.y + m.m[6]*v.z + m.m[7],
        m.m[8]*v.x + m.m[9]*v.y + m.m[10]*v.z + m.m[11]
    };
}
static O3Vec o3mat_vector(O3Mat m, O3Vec v) {
    return (O3Vec){
        m.m[0]*v.x + m.m[1]*v.y + m.m[2]*v.z,
        m.m[4]*v.x + m.m[5]*v.y + m.m[6]*v.z,
        m.m[8]*v.x + m.m[9]*v.y + m.m[10]*v.z
    };
}
static O3Vec o3v(float x, float y, float z) { return (O3Vec){x,y,z}; }
static O3Vec o3add(O3Vec a, O3Vec b) { return o3v(a.x+b.x,a.y+b.y,a.z+b.z); }
static O3Vec o3sub(O3Vec a, O3Vec b) { return o3v(a.x-b.x,a.y-b.y,a.z-b.z); }
static O3Vec o3scalev(O3Vec a, float s) { return o3v(a.x*s,a.y*s,a.z*s); }
static float o3dot(O3Vec a, O3Vec b) { return a.x*b.x+a.y*b.y+a.z*b.z; }
static O3Vec o3cross(O3Vec a, O3Vec b) {
    return o3v(a.y*b.z-a.z*b.y, a.z*b.x-a.x*b.z, a.x*b.y-a.y*b.x);
}
static float o3len(O3Vec a) { return sqrtf(o3dot(a,a)); }
static O3Vec o3norm(O3Vec a) {
    float l = o3len(a);
    return l > 1e-7f ? o3scalev(a, 1/l) : o3v(0,1,0);
}
static O3Vec o3lerp(O3Vec a, O3Vec b, float t) { return o3add(a,o3scalev(o3sub(b,a),t)); }

static void o3render_init(O3Render *r) {
    memset(r, 0, sizeof *r);
    r->width = O3W;
    r->height = O3H;
    r->tri_cap = O3MAX_TRIS;
    r->tris = calloc(r->tri_cap, sizeof *r->tris);
    r->pixels = calloc((size_t)r->width*r->height, sizeof *r->pixels);
    r->depth = malloc((size_t)r->width*r->height*sizeof *r->depth);
    r->pick = calloc((size_t)r->width*r->height, sizeof *r->pick);
    if (!r->tris || !r->pixels || !r->depth || !r->pick) {
        fputs("openui3d: allocation failed\n", stderr);
        exit(1);
    }
}
static void o3render_reset(O3Render *r) {
    r->tri_count = 0;
    r->tri_overflow = 0;
    r->object_count = 0;
    for (int i=0;i<3;i++) { r->bmin[i]=1e30f; r->bmax[i]=-1e30f; }
}

static int o3object_new(O3Render *r, const char *name, const void *source, const void *action, float center[3]) {
    if (r->object_count >= O3MAX_OBJECTS) return 0;
    int id = ++r->object_count;
    O3Object *o = &r->objects[id-1];
    memset(o, 0, sizeof *o);
    if (name && *name) {
        strncpy(o->name, name, sizeof o->name - 1);
    } else snprintf(o->name, sizeof o->name, "part %d", id);
    o->source = source;
    o->action = action;
    memcpy(o->center, center, sizeof o->center);
    o->clickable = 1;
    return id;
}

static void o3emit_tri(O3Render *r, O3Mat model, O3Vec a, O3Vec b, O3Vec c,
                       O3Vec na, O3Vec nb, O3Vec nc, O3Material mat, int object) {
    if (r->tri_count >= r->tri_cap) {
        r->tri_overflow++;
        return;
    }
    /* Normalize winding against the supplied normals. This makes the backface
       test reliable even for compact procedural generators. */
    O3Vec geometric = o3cross(o3sub(b,a), o3sub(c,a));
    O3Vec average = o3add(o3add(na,nb),nc);
    if (o3dot(geometric, average) < 0) {
        O3Vec tv = b; b = c; c = tv;
        tv = nb; nb = nc; nc = tv;
    }
    O3Tri *t = &r->tris[r->tri_count++];
    O3Vec w[3] = {o3mat_point(model,a), o3mat_point(model,b), o3mat_point(model,c)};
    O3Vec wn[3] = {o3norm(o3mat_vector(model,na)), o3norm(o3mat_vector(model,nb)), o3norm(o3mat_vector(model,nc))};
    for (int i = 0; i < 3; i++) {
        memcpy(t->p[i], &w[i], sizeof(float)*3);
        memcpy(t->n[i], &wn[i], sizeof(float)*3);
        float *q = t->p[i];
        for (int k = 0; k < 3; k++) {
            if (q[k] < r->bmin[k]) r->bmin[k] = q[k];
            if (q[k] > r->bmax[k]) r->bmax[k] = q[k];
        }
    }
    t->color = mat.color;
    t->alpha = mat.opacity;
    t->object = object;
    t->wire = mat.wire;
    t->ghost = mat.ghost;
    t->double_sided = mat.double_sided;
    t->metal = mat.metal;
    t->emissive = mat.emissive;
    if (object > 0 && object <= r->object_count) r->objects[object-1].triangles++;
}

static void o3emit_quad(O3Render *r, O3Mat m, O3Vec a, O3Vec b, O3Vec c, O3Vec d,
                        O3Vec n, O3Material mat, int object) {
    o3emit_tri(r,m,a,b,c,n,n,n,mat,object);
    o3emit_tri(r,m,a,c,d,n,n,n,mat,object);
}

static void o3camera_update(O3Camera *c, float yaw, float pitch, float distance, float tx, float ty, float tz) {
    if (pitch > 84) pitch = 84;
    if (pitch < -84) pitch = -84;
    float yr = yaw*(float)M_PI/180.f, pr = pitch*(float)M_PI/180.f;
    c->target[0]=tx; c->target[1]=ty; c->target[2]=tz;
    c->eye[0] = tx + distance*cosf(pr)*sinf(yr);
    c->eye[1] = ty + distance*sinf(pr);
    c->eye[2] = tz + distance*cosf(pr)*cosf(yr);
    O3Vec eye = o3v(c->eye[0],c->eye[1],c->eye[2]);
    O3Vec target = o3v(tx,ty,tz);
    O3Vec forward = o3norm(o3sub(target,eye));
    O3Vec right = o3norm(o3cross(forward,o3v(0,1,0)));
    O3Vec up = o3norm(o3cross(right,forward));
    memcpy(c->forward,&forward,sizeof forward);
    memcpy(c->right,&right,sizeof right);
    memcpy(c->up,&up,sizeof up);
    c->focal = (O3H/2.0f)/tanf(36.0f*(float)M_PI/180.0f);
    c->near = .055f;
}

typedef struct {
    float x,y,z, shade, spec;
} O3CVert;

static O3CVert o3camera_point(const O3Camera *c, const float p[3], const float n[3]) {
    O3Vec rel = o3sub(o3v(p[0],p[1],p[2]), o3v(c->eye[0],c->eye[1],c->eye[2]));
    O3Vec right,up,forward;
    memcpy(&right,c->right,sizeof right); memcpy(&up,c->up,sizeof up); memcpy(&forward,c->forward,sizeof forward);
    O3CVert v;
    v.x = o3dot(rel,right);
    v.y = o3dot(rel,up);
    v.z = o3dot(rel,forward);
    O3Vec normal = o3norm(o3v(n[0],n[1],n[2]));
    O3Vec light = o3norm(o3v(-.42f,.78f,.34f));
    float diffuse = fmaxf(0.f,o3dot(normal,light));
    O3Vec filldir = o3norm(o3v(.58f,.22f,-.72f));
    float fill = fmaxf(0.f,o3dot(normal,filldir));
    O3Vec point = o3v(p[0],p[1],p[2]);
    O3Vec view = o3norm(o3sub(o3v(c->eye[0],c->eye[1],c->eye[2]),point));
    O3Vec halfv = o3norm(o3add(light,view));
    float spec = powf(fmaxf(0.f,o3dot(normal,halfv)), 34.f);
    v.shade = .43f + .57f*diffuse + .24f*fill;
    v.spec = spec;
    return v;
}

typedef struct {
    float x,y,iz,shade,spec;
} O3PVert;

static O3PVert o3project(O3CVert v, const O3Camera *c) {
    float iz = 1.f/fmaxf(v.z,.0001f);
    return (O3PVert){
        O3SCENE_X + v.x*iz*c->focal,
        O3H*.5f - v.y*iz*c->focal,
        iz,
        v.shade*iz,
        v.spec*iz
    };
}

static float o3edge(O3PVert a, O3PVert b, float x, float y) {
    return (b.x-a.x)*(y-a.y) - (b.y-a.y)*(x-a.x);
}

static void o3blend_pixel(O3Render *r, int x, int y, uint32_t c, float alpha) {
    if (alpha >= .995f) {
        r->pixels[y*r->width+x] = c;
        return;
    }
    uint32_t old = r->pixels[y*r->width+x];
    float a = alpha, ia = 1-alpha;
    unsigned rr = (unsigned)(((c>>16)&255)*a + ((old>>16)&255)*ia);
    unsigned gg = (unsigned)(((c>>8)&255)*a + ((old>>8)&255)*ia);
    unsigned bb = (unsigned)((c&255)*a + (old&255)*ia);
    r->pixels[y*r->width+x] = (rr<<16)|(gg<<8)|bb;
}

static uint32_t o3shade_color(uint32_t base, float shade, float spec, float metal, int highlight) {
    float rs = (base>>16)&255, gs = (base>>8)&255, bs = base&255;
    float add = spec*(80.f+130.f*metal);
    if (highlight) {
        rs = rs*.72f + 34.f;
        gs = gs*.72f + 92.f;
        bs = bs*.72f + 112.f;
    }
    int rr = (int)fminf(255.f, rs*shade + add);
    int gg = (int)fminf(255.f, gs*shade + add);
    int bb = (int)fminf(255.f, bs*shade + add);
    return (uint32_t)((rr<<16)|(gg<<8)|bb);
}

static void o3raster_line(O3Render *r, O3PVert a, O3PVert b, uint32_t color, int object, float alpha) {
    int x0=(int)floorf(a.x), y0=(int)floorf(a.y), x1=(int)floorf(b.x), y1=(int)floorf(b.y);
    int dx=abs(x1-x0), sx=x0<x1?1:-1, dy=-abs(y1-y0), sy=y0<y1?1:-1, err=dx+dy;
    int steps = dx > -dy ? dx : -dy;
    if (!steps) steps = 1;
    int step=0;
    for (;;) {
        if (x0>=0 && x0<r->width && y0>=0 && y0<r->height) {
            float t=(float)step/steps;
            float iz=a.iz+(b.iz-a.iz)*t;
            int j=y0*r->width+x0;
            if (iz >= r->depth[j]-.00001f) {
                r->depth[j]=iz;
                r->pick[j]=(uint16_t)object;
                o3blend_pixel(r,x0,y0,color,alpha);
            }
        }
        if (x0==x1 && y0==y1) break;
        int e2=2*err;
        if (e2>=dy) { err+=dy; x0+=sx; }
        if (e2<=dx) { err+=dx; y0+=sy; }
        step++;
    }
}

static void o3raster_tri(O3Render *r, O3PVert a, O3PVert b, O3PVert c,
                         uint32_t base, int object, float alpha, int wire, float metal, float emissive) {
    float area = o3edge(a,b,c.x,c.y);
    if (fabsf(area) < .04f) return;
    if (wire) {
        o3raster_line(r,a,b,base,object,alpha);
        o3raster_line(r,b,c,base,object,alpha);
        o3raster_line(r,c,a,base,object,alpha);
        return;
    }
    int left=(int)fmaxf(0,floorf(fminf(a.x,fminf(b.x,c.x))));
    int right=(int)fminf(r->width-1.f,ceilf(fmaxf(a.x,fmaxf(b.x,c.x))));
    int top=(int)fmaxf(0,floorf(fminf(a.y,fminf(b.y,c.y))));
    int bottom=(int)fminf(r->height-1.f,ceilf(fmaxf(a.y,fmaxf(b.y,c.y))));
    int highlight = object && (object==r->hover_object || object==r->selected_object);
    for (int y=top; y<=bottom; y++) {
        float py=y+.5f;
        float e0=o3edge(b,c,left+.5f,py), e1=o3edge(c,a,left+.5f,py), e2=o3edge(a,b,left+.5f,py);
        float d0=-(c.y-b.y), d1=-(a.y-c.y), d2=-(b.y-a.y);
        for (int x=left; x<=right; x++) {
            float u=e0/area, v=e1/area, t=1-u-v;
            if (u>=-.0004f && v>=-.0004f && t>=-.0004f) {
                int j=y*r->width+x;
                float iz=u*a.iz+v*b.iz+t*c.iz;
                if (iz > r->depth[j]) {
                    r->depth[j]=iz;
                    r->pick[j]=(uint16_t)object;
                    float shade=(u*a.shade+v*b.shade+t*c.shade)/iz + emissive*.75f;
                    float spec=(u*a.spec+v*b.spec+t*c.spec)/iz*(.25f+.75f*metal);
                    uint32_t color=o3shade_color(base,shade,spec,metal,highlight);
                    o3blend_pixel(r,x,y,color,alpha);
                }
            }
            e0 += d0; e1 += d1; e2 += d2;
        }
    }
}

static void o3background(O3Render *r) {
    for (int y=0; y<r->height; y++) {
        float t=(float)y/(r->height-1);
        unsigned rr=(unsigned)(10+22*t), gg=(unsigned)(18+28*t), bb=(unsigned)(31+38*t);
        uint32_t c=(rr<<16)|(gg<<8)|bb;
        for (int x=0;x<r->width;x++) r->pixels[y*r->width+x]=c;
    }
}

static void o3outline_pass(O3Render *r) {
    for (int y=0; y+1<r->height; y++) {
        for (int x=0; x+1<r->width; x++) {
            int j=y*r->width+x;
            int here=r->pick[j];
            int across=r->pick[j+1];
            int below=r->pick[j+r->width];
            int edge=0;
            if (here!=across) {
                edge=(here>0&&here<=r->object_count&&r->objects[here-1].outline)
                    ||(across>0&&across<=r->object_count&&r->objects[across-1].outline);
            }
            if (!edge&&here!=below) {
                edge=(here>0&&here<=r->object_count&&r->objects[here-1].outline)
                    ||(below>0&&below<=r->object_count&&r->objects[below-1].outline);
            }
            if (edge) o3blend_pixel(r,x,y,0x03080e,.42f);
        }
    }
}

static void o3render_draw(O3Render *r, const O3Camera *camera) {
    o3background(r);
    size_t pixels=(size_t)r->width*r->height;
    memset(r->depth,0,pixels*sizeof *r->depth);
    memset(r->pick,0,pixels*sizeof *r->pick);
    for (int ti=0; ti<r->tri_count; ti++) {
        O3Tri *tri=&r->tris[ti];
        O3CVert cv[3];
        for (int i=0;i<3;i++) cv[i]=o3camera_point(camera,tri->p[i],tri->n[i]);
        /* Near-plane clipping in camera space. Fan-triangulate the clipped polygon. */
        O3CVert poly[4];
        int pc=0;
        for (int i=0;i<3;i++) {
            O3CVert a=cv[i], b=cv[(i+1)%3];
            int ain=a.z>=camera->near, bin=b.z>=camera->near;
            if (ain) poly[pc++]=a;
            if (ain!=bin) {
                float t=(camera->near-a.z)/(b.z-a.z);
                O3CVert x;
                x.x=a.x+(b.x-a.x)*t; x.y=a.y+(b.y-a.y)*t; x.z=camera->near;
                x.shade=a.shade+(b.shade-a.shade)*t; x.spec=a.spec+(b.spec-a.spec)*t;
                poly[pc++]=x;
            }
        }
        if (pc<3) continue;
        /* The camera basis is left-handed (forward is +z), so front-facing
           triangles have positive z cross products in this coordinate space. */
        O3Vec ab=o3v(poly[1].x-poly[0].x,poly[1].y-poly[0].y,poly[1].z-poly[0].z);
        O3Vec ac=o3v(poly[2].x-poly[0].x,poly[2].y-poly[0].y,poly[2].z-poly[0].z);
        if (!tri->double_sided && o3cross(ab,ac).z <= 0) continue;
        uint32_t base=tri->color;
        float metal=tri->metal;
        float emissive=tri->emissive;
        if (tri->wire) base=(base&0xfefefe)>>1;
        for (int k=1;k+1<pc;k++) {
            O3PVert a=o3project(poly[0],camera), b=o3project(poly[k],camera), c=o3project(poly[k+1],camera);
            o3raster_tri(r,a,b,c,base,tri->object,tri->alpha,tri->wire,metal,emissive);
        }
    }
    o3outline_pass(r);
}

#endif
