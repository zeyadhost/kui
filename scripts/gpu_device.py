"""A private QEMU ivshmem region and one renderer per running VM."""
from pathlib import Path
from contextlib import contextmanager
import mmap
import os
import signal
import struct
import subprocess
import sys
import tempfile
import time


@contextmanager
def device(log=None):
    subprocess.run(["bash","scripts/build-gpu.sh"],check=True)
    with tempfile.TemporaryDirectory(prefix="kui-gpu-",dir="/dev/shm") as folder:
        shared=Path(folder)/"device"
        renderer = "renderer-profile" if os.getenv("KUI_GPU_PROFILE") == "1" else "renderer"
        with shared.open("w+b") as fd:
            fd.truncate(32<<20)
            with mmap.mmap(fd.fileno(),0) as memory, subprocess.Popen(
                [Path("build/gpu") / renderer,shared],stderr=log) as gpu:
                try:
                    deadline=time.monotonic()+10
                    while struct.unpack_from("<I",memory)[0]!=0x4b475031:
                        if gpu.poll() is not None or time.monotonic()>deadline:
                            raise RuntimeError("hardware renderer unavailable")
                        time.sleep(.01)
                    yield ("-object",f"memory-backend-file,id=kui-gpu,size=32M,mem-path={shared},share=on",
                           "-device","ivshmem-plain,memdev=kui-gpu"),memory,gpu
                finally:
                    struct.pack_into("<I",memory,4,0xffffffff)
                    try:
                        gpu.wait(2)
                    except subprocess.TimeoutExpired:
                        gpu.kill()


def launch(args):
    with subprocess.Popen(["qemu-system-x86_64",*args]) as vm:
        def stop(*_):
            vm.terminate()
        signal.signal(signal.SIGTERM,stop)
        signal.signal(signal.SIGINT,stop)
        return vm.wait()


if __name__=="__main__":
    if os.environ.get("KUI_GPU")=="off":
        sys.exit(launch(sys.argv[1:]))
    try:
        with device() as (extra,_,_):
            sys.exit(launch(sys.argv[1:]+list(extra)))
    except (OSError,RuntimeError,subprocess.CalledProcessError) as e:
        if os.environ.get("KUI_GPU")=="on":
            raise
        print(f"GPU helper unavailable ({e}), using the framebuffer",file=sys.stderr)
        sys.exit(launch(sys.argv[1:]))
