DOOM shareware for kui

The doomgeneric engine derives from id Software's GPL DOOM source and
Chocolate Doom. See doomgeneric-COPYING for the GNU General Public License.
The kui port (December 2026) adds desktop video, keyboard, mouse, timing and
stereo sound effects. It adapts configuration paths, input, sound, 64-bit
pointer handling and shutdown in the pinned upstream sources.

Upstream is https://github.com/ozkl/doomgeneric at commit
e257a09527062bfb986b6e5e0780839b6cbd5b71. The complete patched engine
source, kui.patch, Makefile.kui and build-doom.sh are in doom-src.tar.gz.
To rebuild the executable on a Linux host with the kui musl SDK, extract
the archive in an empty directory and run the following there, replacing
/path/to/kui with the checkout where you built the ISO.

    make -j2 -C doomgeneric -f Makefile.kui CC=/path/to/kui/build/tools/sdk/bin/musl-gcc

DOOM1.WAD is the original Episode 1 shareware game data, copyrighted by
id Software and separate from the GPL engine. See doom1.copyright for
Debian's notice, the distribution clarification and license terms.
The build checks both the Debian doom-wad-shareware 1.9.fixed source
archive and the extracted WAD against pinned SHA-256 digests. Only the
unmodified shareware WAD is included. Its SHA-256 is
1d7d43be501e67d927e415e0b8f3e29c3bf33075e859721816f652a526cac771.

Use the arrows to move and turn, Ctrl to fire, Space to use or restart,
Shift to run, Alt with arrows or comma/period to strafe and Esc for the
menu. F10 then Y quits. Mouse input works over the focused game window.
Sound effects require Intel HD Audio. This build has no music synthesizer.
