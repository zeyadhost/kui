// SPDX-License-Identifier: GPL-3.0-or-later
/* Deterministic unit regressions for the native OpenUI 3D renderer. The
   implementation is C11-single-translation-unit style, so include it here and
   exercise its static internals directly. */
#define main openui3d_program_main
#include "../userspace/openui3d.c"
#undef main

static void require(int condition,const char *message) {
    if(!condition) {
        fprintf(stderr,"openui3d unit: %s\n",message);
        exit(1);
    }
}

static void test_text_clipping(void) {
    O3App app;
    memset(&app,0,sizeof app);
    o3render_init(&app.rr);
    memset(glyphs,0xff,sizeof glyphs);
    glyphs_loaded=1;
    text(&app,-40,-12,"negative origin",0xffffff);
    text(&app,O3W-3,O3H-8,"positive edge",0xffffff);
    text_tight(&app,-17,4,"tight negative",0xffffff);
    text_step(&app,4,-15,"clipped rows",0xffffff,8);
}

static void test_box_frontface_visibility(void) {
    O3Render r;
    memset(&r,0,sizeof r);
    o3render_init(&r);
    o3render_reset(&r);
    emit_box(&r,o3mat_identity(),o3v(1,1,1),o3material("chrome"),0);
    O3Camera camera;
    o3camera_update(&camera,0,0,2,0,0,0);
    o3render_draw(&r,&camera);
    float closest=0;
    for(int i=0;i<O3W*O3H;i++)if(r.depth[i]>closest)closest=r.depth[i];
    require(closest>.55f,"front-facing box surface was culled or reversed");
    require(closest<.8f,"box depth is implausibly close for the fixed camera");
}

static void test_backface_culling(void) {
    O3Render r;
    memset(&r,0,sizeof r);
    o3render_init(&r);
    o3render_reset(&r);
    o3emit_tri(&r,o3mat_identity(),
               o3v(-.5f,-.5f,0),o3v(.5f,-.5f,0),o3v(0,.5f,0),
               o3v(0,0,-1),o3v(0,0,-1),o3v(0,0,-1),
               o3material("chrome"),0);
    O3Camera camera;
    o3camera_update(&camera,0,0,2,0,0,0);
    o3render_draw(&r,&camera);
    int covered=0;
    for(int i=0;i<O3W*O3H;i++)if(r.depth[i]>0)covered++;
    require(covered==0,"away-facing triangle was rasterized");
}

static void test_annotation_coordinate_conversion(void) {
    static const char source[] =
        "root = Figure(\"annotations\", [note])\n"
        "note = Note(\"fixed point\", [-1.25, 2.5, 3.75], \"mint\")\n";
    O3App app;
    memset(&app,0,sizeof app);
    o3render_init(&app.rr);
    require(!o3parse_program(source,&app.scenes[0].program),"annotation test program did not parse");
    o3eval_prepare(&app.scenes[0].eval,&app.scenes[0].program);
    app.scene_count=1;
    select_scene(&app,0);
    build_frame(&app);
    require(app.label_count==1,"Note did not produce exactly one annotation");
    require(fabsf(app.labels[0].at[0]+1.25f)<1e-5f,"annotation x coordinate conversion is wrong");
    require(fabsf(app.labels[0].at[1]-2.5f)<1e-5f,"annotation y coordinate conversion is wrong");
    require(fabsf(app.labels[0].at[2]-3.75f)<1e-5f,"annotation z coordinate conversion is wrong");
}

static void test_wheel_zoom(void) {
    require(sizeof(kui_window_input)==8*sizeof(int32_t),"kui_window_input must carry 8 int32 words including wheel");
    O3App app;
    memset(&app,0,sizeof app);
    app.distance=2.0f;
    kui_window_input in={-1,-1,0,0,KUI_FOCUSED,-1,-1,2};
    handle_input(&app,&in);
    require(app.user_zoom==1,"positive wheel did not mark user_zoom");
    require(fabsf(app.distance-1.62f)<1e-4f,"wheel-up did not zoom in by two 0.9x steps");
    in.wheel=-4;
    handle_input(&app,&in);
    require(app.distance>2.3f&&app.distance<2.4f,"wheel-down did not zoom out by four 1.1x steps");
    in.wheel=100;
    handle_input(&app,&in);
    require(app.distance>=.65f,"wheel-up exceeded minimum zoom clamp");
    in.wheel=-100;
    handle_input(&app,&in);
    require(app.distance<=5.2f,"wheel-down exceeded maximum zoom clamp");
}

int main(void) {
    test_text_clipping();
    test_box_frontface_visibility();
    test_backface_culling();
    test_annotation_coordinate_conversion();
    test_wheel_zoom();
    puts("openui3d unit regressions passed");
    return 0;
}
