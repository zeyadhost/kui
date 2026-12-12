/* One second of 48 kHz stereo, signed 16-bit little-endian PCM per call. */
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <unistd.h>

static int16_t pcm[48000 * 2];
int main(int argc, char **argv) {
    size_t frames;
    if (argc==2 && !strcmp(argv[1],"test")) {
        frames=12000;
        for (size_t i=0;i<frames;i++) {
            // Inverted channels make this clip identifiable in a recording.
            pcm[2*i]=(i%80<40)?6000:-6000;
            pcm[2*i+1]=-pcm[2*i];
        }
    } else if (argc==2) {
        FILE *input=fopen(argv[1],"rb");
        if (!input) {perror("audio"); return 1;}
        size_t n=fread(pcm,1,sizeof pcm,input);
        int bad=fgetc(input)!=EOF || ferror(input) || n==0 || n%4;
        fclose(input);
        if (bad) { fputs("Expected 1 to 48000 stereo frames\n",stderr); return 1; }
        frames=n/4;
    } else {
        fputs("audio test | audio FILE.s16le\n",stderr);
        return 2;
    }
    if (syscall(0x4b05,pcm,frames)<0) {perror("audio");return 1;}
    usleep(frames*1000000ULL/48000);
    puts("PCM played");
    return 0;
}
