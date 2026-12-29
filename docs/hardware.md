# PC graphics, sound and networking

## Display and input

The desktop can draw to the firmware framebuffer, flip Bochs display pages or use the VMware SVGA II FIFO for solid spans. The SVGA driver checks the changed pixel in video memory before using accelerated drawing. Use `standby` in the native shell to sync home and blank the screen. A key or pointer motion restores the display. Tasks continue running. This command does not suspend the machine.

## QEMU graphics

Run `openui3d` for the native OpenUI 3D scene renderer. The default desk-fan scene combines repeated procedural blades, a clickable cage and motor, animated airflow particles, orbit controls, wireframe and exploded-view sliders. Press **N** for the heat-pump cutaway and primitive stress scene. The renderer is a fixed-memory CPU rasterizer written against `kui_window`. See the [scene language and renderer](openui-3d.md). Component concepts are adapted with attribution from the MIT-licensed `@openuidev/threejs-lang`, without a browser, Node, three.js or WebGL runtime.

Run `glmark2` to draw the horse with client arrays and then a vertex buffer, or `horse` for an interactive rotating view. Try `glmark2 cat`, `glmark2 cube` or `glmark2 asteroid-low` for other models. This kui demo uses models from glmark2 2023.01 and its own rendering loop inspired by the build scene. The guest includes the model converter, sources and GPLv3 license.

The optional host renderer uses Vulkan compute for desktop layers and OpenGL ES 2 for triangle scenes. `make run` enables it automatically when a render node and `glslangValidator` are available. Building the helper also needs a C++17 compiler and the EGL, GLES2 and Vulkan development libraries. Set `KUI_GPU=on` to require it or `KUI_GPU=off` to disable it.

Each accelerated VM gets a private 32 MiB shared-memory device. The host accepts only bounded pixel, matrix and mesh data and runs fixed local shaders, never guest-supplied code or host handles.

If the helper is unavailable or stops responding, the desktop and 3D application continue with their CPU rasterizers. `make check-gpu` requires hardware acceleration and ImageMagick. It rejects software Vulkan/GLES and tests occluded composition, both horse paths, renderer loss and offline rendering.

## Intel graphics

On physical PCs, kui renders on the CPU. The [Meteor Lake driver](../kernel/src/drivers/intel_gpu/mod.rs) reports device information. It does not submit graphics work. See [a hardware capture](../assets/probe/meteor-lake-7d45-hardware.png) for examples.

## Audio

Use `audio test` to play a stereo test signal on Intel HD Audio. `audio FILE` accepts up to one second of 48 kHz interleaved signed 16-bit little-endian stereo samples. Playback replaces the previous clip. The C source is at `/usr/src/audio.c`.

## Wired networking

The experimental [I219-LM driver](../kernel/src/drivers/i219/mod.rs) targets only Intel `8086:550a`. Physical link negotiation, DHCP and HTTPS on the Latitude 5450 still need a hardware test. Connect wired Ethernet before boot. Watch for `i219:` and `[net]` on the boot screen, then open System → Network and try **Ping Gateway**. Press F3 and run `resolve example.org` and `fetch https://example.org/`. If DHCP times out, the adapter stays unconfigured. Reboot with the cable connected to retry.

## DNS and HTTPS

Use `resolve example.org` to look up an IPv4 address or `fetch https://example.org/` to write a verified HTTP 200 response body to stdout. The client uses musl IPv4 lookup with the DHCP nameserver in `/etc/resolv.conf`. Supply `-r IPv4:port` for a direct DNS A query to a private resolver.

The BearSSL TLS 1.2 client checks the server name, certificate chain and RTC time. It requires RDRAND. The bundled trust store comes from [curl’s Mozilla CA snapshot](https://curl.se/ca/cacert-2026-12-03.pem). To use a private CA instead, run `fetch -c /home/ca.der https://service.example/`.

Jobs with a data grant cannot use the network. Responses need a content length or chunked framing without trailers. Redirects and TLS 1.3 are unsupported. Check the exit status before using a downloaded file.

## Wi-Fi

The SDK includes `esp_at.h` with station status, DNS and TCP functions. Use `resolve -w example.org` to query the station resolver. Local applications take turns owning the serial interface.

An optional ESP32 with [ESP-AT](https://docs.espressif.com/projects/esp-at/en/latest/esp32/AT_Command_Set/Wi-Fi_AT_Commands.html) on COM2 at 115200 8N1 can use a previously configured station profile. Use `fetch -w` for status, `fetch -w reconnect` to rejoin and `fetch -w https://example.org/` for HTTPS with module DNS and TCP. The radio must support [passive receive](https://docs.espressif.com/projects/esp-at/en/latest/esp32/AT_Command_Set/TCP-IP_AT_Commands.html). Gateway tries the station when the guest has no readable resolver file, except when the Intel 8260 is selected. The standard ISO omits the native Intel 8260 driver. See the separate builds below for desktop Wi-Fi.

For the Intel 8260, use the [experimental Wi-Fi build](wifi.md). The standard ISO omits that firmware.
