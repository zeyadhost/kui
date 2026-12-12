"""Boot the production image as read-only USB storage through BIOS and UEFI."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

out = Path("build/boot-tests")
out.mkdir(exist_ok=True)
iso = Path("build/kui.iso").resolve()


def firmware():
    for parent in ("/usr/share/OVMF/x64", "/usr/share/edk2/x64", "/usr/share/OVMF",
                   "/usr/share/edk2/ovmf"):
        for suffix in (".4m.fd", "_4M.fd", ".fd"):
            code = Path(parent, "OVMF_CODE" + suffix)
            variables = Path(parent, "OVMF_VARS" + suffix)
            if code.is_file() and variables.is_file():
                return code, variables
    raise SystemExit("Install a matching OVMF code and variables pair for the UEFI boot test")


def boot(mode, temp):
    log = out / (mode + ".log")
    log.unlink(missing_ok=True)
    args = ["qemu-system-x86_64", "-machine", "q35", "-display", "none",
            "-monitor", "none", "-smp", "4", "-m", "1024M", "-nic", "none", "-no-reboot",
            "-serial", "file:" + str(log), "-device", "qemu-xhci,id=usb",
            "-drive", f"if=none,id=img,format=raw,readonly=on,file={iso}",
            "-device", "usb-storage,drive=img,bus=usb.0,bootindex=1",
            "-device", "usb-kbd,bus=usb.0", "-device", "usb-tablet,bus=usb.0"]
    if not os.getenv("KUI_TCG") and os.access("/dev/kvm", os.R_OK | os.W_OK):
        args += ["-enable-kvm", "-cpu", "host"]
    else:
        args += ["-accel", "tcg", "-cpu", "max"]
    if mode == "uefi":
        code, variables = firmware()
        copy = shutil.copy(variables, temp)
        args += ["-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={code}",
                 "-drive", f"if=pflash,unit=1,format=raw,file={copy}"]
    with subprocess.Popen(args) as vm:
        try:
            end = time.monotonic() + 90
            text = ""
            while time.monotonic() < end and vm.poll() is None:
                if log.exists():
                    text = log.read_text(errors="replace")
                    if "KUI_PING" in text or "panic:" in text:
                        break
                time.sleep(.2)
            for marker in ("KUI_HELLO", "4/4 CPU cores online", "userspace compositor",
                           "KUI_PING", "absolute tablet", "Boot keyboard"):
                if marker not in text:
                    raise SystemExit(f"{mode} USB boot missing {marker}\n{text[-1400:]}")
            print(mode, "USB boot, four cores, keyboard, tablet and desktop passed", flush=True)
        finally:
            vm.terminate()


with tempfile.TemporaryDirectory() as folder:
    for mode in ("bios", "uefi"):
        boot(mode, folder)
