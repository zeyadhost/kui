// SPDX-License-Identifier: GPL-3.0-or-later
// GPU worker for one kui guest. Only fixed, local shaders execute. Never
// interpret shared memory as pointers, shader code or host API handles.
// The generated light.h contains glmark2 2023.01's light-basic shaders.
#include "compose.hpp"
#include "light.h"
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
#ifdef KUI_GPU_PROFILE
#include <GLES2/gl2ext.h>
#endif
#include <atomic>
#include <cmath>
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

namespace {
constexpr size_t size = 32 << 20, resultOffset = 24 << 20;
constexpr uint32_t magic = 0x4b475031, maxVertices = 196608;

class Mesh {
#ifdef KUI_GPU_PROFILE
    GLuint qid{};
    PFNGLBEGINQUERYEXTPROC beginQ{};
    PFNGLENDQUERYEXTPROC endQ{};
    PFNGLGETQUERYOBJECTUI64VEXTPROC resultQ{};
#endif
    EGLDisplay display{};
    EGLContext context{};
    EGLSurface surface{};
    GLuint program{}, buffer{};
    uint32_t cached = 0;
    std::vector<float> vertices;
    std::vector<uint32_t> pixels;

    void shader(GLenum type, const char *prefix, const char *source) {
        GLuint id = glCreateShader(type);
        const char *parts[] = {prefix, source};
        glShaderSource(id, 2, parts, nullptr);
        glCompileShader(id);
        GLint ok = 0;
        glGetShaderiv(id, GL_COMPILE_STATUS, &ok);
        if (!ok) {
            char log[1024] = {};
            glGetShaderInfoLog(id, sizeof log, nullptr, log);
            throw std::runtime_error(log);
        }
        glAttachShader(program, id);
        glDeleteShader(id);
    }

  public:
    Mesh() {
        display =
            eglGetPlatformDisplay(EGL_PLATFORM_SURFACELESS_MESA, EGL_DEFAULT_DISPLAY, nullptr);
        if (!eglInitialize(display, nullptr, nullptr))
            throw std::runtime_error("EGL initialization failed");
        const EGLint config[] = {EGL_SURFACE_TYPE,
                                 EGL_PBUFFER_BIT,
                                 EGL_RENDERABLE_TYPE,
                                 EGL_OPENGL_ES2_BIT,
                                 EGL_RED_SIZE,
                                 8,
                                 EGL_GREEN_SIZE,
                                 8,
                                 EGL_BLUE_SIZE,
                                 8,
                                 EGL_DEPTH_SIZE,
                                 24,
                                 EGL_NONE};
        EGLConfig cfg{};
        EGLint count = 0;
        if (!eglChooseConfig(display, config, &cfg, 1, &count) || !count)
            throw std::runtime_error("No EGL config");
        const EGLint dims[] = {EGL_WIDTH, 640, EGL_HEIGHT, 480, EGL_NONE};
        const EGLint attrs[] = {EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE};
        surface = eglCreatePbufferSurface(display, cfg, dims);
        context = eglCreateContext(display, cfg, EGL_NO_CONTEXT, attrs);
        if (!eglMakeCurrent(display, surface, surface, context))
            throw std::runtime_error("No OpenGL ES context");
        auto renderer = reinterpret_cast<const char *>(glGetString(GL_RENDERER));
        if (!renderer || strstr(renderer, "llvmpipe") || strstr(renderer, "softpipe") ||
            strstr(renderer, "SwiftShader"))
            throw std::runtime_error("Hardware OpenGL ES required");
        fprintf(stderr, "OpenGL ES renderer %s\n", renderer);
#ifdef KUI_GPU_PROFILE
        if (!strstr((const char *)glGetString(GL_EXTENSIONS), "GL_EXT_disjoint_timer_query"))
            throw std::runtime_error("No GL timer");
        auto gen = (PFNGLGENQUERIESEXTPROC)eglGetProcAddress("glGenQueriesEXT");
        beginQ = (PFNGLBEGINQUERYEXTPROC)eglGetProcAddress("glBeginQueryEXT");
        endQ = (PFNGLENDQUERYEXTPROC)eglGetProcAddress("glEndQueryEXT");
        resultQ = (PFNGLGETQUERYOBJECTUI64VEXTPROC)eglGetProcAddress("glGetQueryObjectui64vEXT");
        if (!gen || !beginQ || !endQ || !resultQ)
            throw std::runtime_error("Missing GLES query functions");
        gen(1, &qid);
#endif
        program = glCreateProgram();
        shader(GL_VERTEX_SHADER,
               "const vec4 LightSourcePosition=vec4(20.,20.,10.,1.);\n"
               "const vec4 MaterialDiffuse=vec4(1.);\n",
               vert);
        shader(GL_FRAGMENT_SHADER, "precision mediump float;\n", frag);
        glBindAttribLocation(program, 0, "position");
        glBindAttribLocation(program, 1, "normal");
        glLinkProgram(program);
        GLint ok = 0;
        glGetProgramiv(program, GL_LINK_STATUS, &ok);
        if (!ok)
            throw std::runtime_error("Could not link glmark2 lighting program");
        glUseProgram(program);
        glEnable(GL_DEPTH_TEST);
        glDepthFunc(GL_LEQUAL);
        glEnableVertexAttribArray(0);
        glEnableVertexAttribArray(1);
        glGenBuffers(1, &buffer);
    }

    bool draw(uint32_t op, const uint32_t *src, size_t length, uint32_t *dst) {
        if (length < 36)
            return false;
        uint32_t header[4];
        float matrix[32];
        memcpy(header, src, 16);
        memcpy(matrix, src + 4, sizeof matrix);
        for (float f : matrix)
            if (!std::isfinite(f))
                return false;
        auto w = header[0], h = header[1], n = header[2];
        if (!w || !h || w > 640 || h > 480 || !n || n % 3 || n > maxVertices)
            return false;
        if (op == 4) {
            if (length != 36 || cached != n)
                return false;
        } else {
            if (length != 36 + 6 * n)
                return false;
            vertices.resize(n * 6);
            memcpy(vertices.data(), src + 36, n * 24);
            for (float f : vertices)
                if (!std::isfinite(f))
                    return false;
        }
#ifdef KUI_GPU_PROFILE
        trace.ready = stamp();
#endif
        glBindBuffer(GL_ARRAY_BUFFER, op == 2 ? 0 : buffer);
        if (op == 3) {
            cached = 0;
            glBufferData(GL_ARRAY_BUFFER, n * 24, vertices.data(), GL_STATIC_DRAW);
            if (glGetError())
                return false;
            cached = n;
        }
        for (unsigned i = 0; i < 2; i++) {
            const void *offset = op == 2 ? static_cast<const void *>(vertices.data() + i * 3)
                                         : reinterpret_cast<void *>(uintptr_t(i * 12));
            glVertexAttribPointer(i, 3, GL_FLOAT, GL_FALSE, 24, offset);
        }
        glUniformMatrix4fv(glGetUniformLocation(program, "ModelViewProjectionMatrix"), 1, GL_FALSE,
                           matrix);
        glUniformMatrix4fv(glGetUniformLocation(program, "NormalMatrix"), 1, GL_FALSE, matrix + 16);
        glViewport(0, 0, w, h);
#ifdef KUI_GPU_PROFILE
        beginQ(GL_TIME_ELAPSED_EXT, qid);
#endif
        glClearColor(0, 0, 0, 1);
        glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
        glDrawArrays(GL_TRIANGLES, 0, n);
#ifdef KUI_GPU_PROFILE
        endQ(GL_TIME_ELAPSED_EXT);
        // Profiling only: isolate readback from previously queued GPU work.
        glFinish();
        trace.finish = stamp();
#endif
        pixels.resize(w * h);
        glReadPixels(0, 0, w, h, GL_RGBA, GL_UNSIGNED_BYTE, pixels.data());
        if (glGetError())
            return false;
        for (unsigned y = 0; y < h; y++)
            for (unsigned x = 0; x < w; x++) {
                uint32_t c = pixels[(h - 1 - y) * w + x];
                dst[y * w + x] = ((c & 255) << 16) | (c & 0xff00) | ((c >> 16) & 255);
            }
#ifdef KUI_GPU_PROFILE
        trace.end = stamp();
        GLuint64 value;
        resultQ(qid, GL_QUERY_RESULT_EXT, &value);
        GLint disjoint = 0;
        glGetIntegerv(GL_GPU_DISJOINT_EXT, &disjoint);
        if (disjoint || glGetError())
            throw std::runtime_error("invalid GL query");
        trace.gpu = value;
#endif
        return true;
    }

    ~Mesh() {
        glDeleteProgram(program);
        glDeleteBuffers(1, &buffer);
        eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
        eglDestroyContext(display, context);
        eglDestroySurface(display, surface);
        eglTerminate(display);
    }
};
} // namespace

int main(int argc, char **argv) try {
    if (argc != 2)
        return 2;
    int fd = open(argv[1], O_RDWR | O_NOFOLLOW);
    struct stat st{};
    if (fd < 0 || fstat(fd, &st) || !S_ISREG(st.st_mode) || st.st_size != size)
        return 2;
    auto mem =
        static_cast<uint32_t *>(mmap(nullptr, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0));
    close(fd);
    if (mem == MAP_FAILED)
        return 2;
    Compositor compositor;
    Mesh mesh;
    uint32_t seen = 0;
    bool logged[5]{};
#ifdef KUI_GPU_PROFILE
    FILE *stats = fopen("build/gpu/host.csv", "w");
    if (!stats)
        throw std::runtime_error("Cannot write host trace");
    setvbuf(stats, nullptr, _IOLBF, 0);
#endif
    __atomic_store_n(mem, magic, __ATOMIC_RELEASE);
    for (;;) {
        uint32_t seq = __atomic_load_n(mem + 1, __ATOMIC_ACQUIRE);
        if (seq == UINT32_MAX)
            break;
        if (seq == seen) {
            usleep(200);
            continue;
        }
        uint32_t op = mem[3], length = mem[4];
        auto src = mem + 1024, dst = mem + resultOffset / 4;
#ifdef KUI_GPU_PROFILE
        trace.start = stamp();
#endif
        bool ok = false;
        if (op == 1)
            ok = compositor.draw(src, length, dst);
        if (op >= 2 && op <= 4)
            ok = mesh.draw(op, src, length, dst);
        if (ok && !logged[op]) {
            fprintf(stderr, "Completed GPU operation %u (%ux%u, count %u)\n", op, src[0], src[1],
                    src[2]);
            logged[op] = true;
        }
        mem[5] = ok;
        seen = seq;
        __atomic_store_n(mem + 2, seq, __ATOMIC_RELEASE);
#ifdef KUI_GPU_PROFILE
        if (ok)
            fprintf(stats, "%u %u %lu %lu %lu %lu %lu %lu\n", seq, op, trace.start, trace.ready,
                    trace.finish, trace.end, trace.gpu, stamp());
#endif
    }
    return 0;
} catch (const std::exception &e) {
    fprintf(stderr, "kui renderer: %s\n", e.what());
    return 1;
}
