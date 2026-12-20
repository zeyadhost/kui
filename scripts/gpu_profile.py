"""KUI_GPU_PROFILE=1 make check-gpu. Profile the two timed GLES scenes under KVM."""
import os
import re
import struct
import threading
import time
from collections import Counter
from contextlib import contextmanager
from pathlib import Path


def cpu_ticks(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().split()
    return int(fields[13]) + int(fields[14])


def capture(renderer, out):
    @contextmanager
    def observe(vm, rpc, log):
        marker = re.search(rb"^TRACE_PHYS (\d+) (\d+)$", log.read_bytes(), re.MULTILINE)
        if not marker:
            raise RuntimeError("Build the test ISO with KUI_GPU_PROFILE=1")
        address, size = map(int, marker.groups())
        assert size == 65536 * 24
        stop = threading.Event()

        def sample():
            with (out / "cpu.txt").open("w") as stats:
                while not stop.is_set():
                    try:
                        print(time.monotonic_ns(), cpu_ticks(vm.pid), cpu_ticks(renderer.pid), file=stats)
                    except FileNotFoundError:
                        break  # Helper termination is part of check-gpu.
                    stop.wait(.05)

        sampler = threading.Thread(target=sample)
        sampler.start()
        try:
            yield
            rpc("pmemsave", val=address, size=size, filename=str(out / "guest.bin"))
        finally:
            stop.set()
            sampler.join()

    return observe


def rows(path):
    return [tuple(map(int, line.split())) for line in path.read_text().splitlines()]


def report(out):
    from statistics import linear_regression

    # Correlate the invariant guest TSC with host CLOCK_MONOTONIC. Use all
    # publication/receipt pairs to avoid estimating frequency from one frame.
    raw = (out / "guest.bin").read_bytes()
    events = sorted((ts, tag.rstrip(b"\0").decode(), data)
                    for ts, tag, data in struct.iter_unpack("<Q8sQ", raw) if ts)
    assert len(events) * 24 < len(raw), "guest trace full"
    host = {seq: values for seq, *values in rows(out / "host.csv")}
    published = {}
    for tick, tag, data in events:
        if tag == "send":
            seq = data >> 8
        if tag == "publish" and seq in host:
            published[seq] = tick
    scale, offset = linear_regression(list(published.values()), [host[i][1] for i in published])
    print(f"Guest TSC {1000/scale:.2f} MHz, {len(published)} matched operations")
    events = [(tick * scale + offset, name, value) for tick, name, value in events]

    # First GPU client is glmark2. Ignore the later interactive loss test,
    # the boot frames and the synthetic composition/validation cases.
    client = next(v for _, k, v in events if k == "request")
    requests = [t for t, k, v in events if k == "request" and v == client]
    completed = [t for t, k, v in events if k == "input" and v == client]
    ops = [v & 255 for t, k, v in events if k == "send" and v & 255 != 1
           and requests[0] <= t <= completed[-1]]
    pivot = ops.index(3)
    assert len(ops) == len(completed) == len(requests)
    assert ops == [2] * pivot + [3] + [4] * (len(ops) - pivot - 1)
    assert pivot > 0
    timed = [v >> 8 for t, k, v in events if k == "send" and requests[0] <= t <= completed[-1]]
    assert set(timed) <= host.keys(), "missing renderer samples"

    # Partition wall time, never adding scheduler time that overlapped a
    # host operation. GPU device timestamps are a subset of submit + wait.
    intervals = []
    gpu = []
    for seq in published:
        op, start, ready, finish, end, device, done = host[seq]
        api = "VK" if op == 1 else "GL"
        gpu.append((start, device, api))
        intervals.extend([(start, ready, "host staging"), (ready, finish, "submit + wait"),
                          (finish, end, api + " readback"), (end, done, "trace")])
    pid = 0
    stage = "other"
    mesh = surface = False
    previous = events[0][0]
    stages = {"raster": "guest raster", "pack": "layer pack", "batch": "guest batch",
              "send": "shm write", "publish": "transport wait", "ack": "shm read",
              "received": "copy to app", "present": "present", "halt": "halt"}
    for tick, tag, value in events:
        name = stage
        if pid != 0:
            name = "window" if surface and pid == client else "other tasks"
        intervals.append((previous, tick, name))
        previous = tick
        if tag == "switch":
            pid = value
        elif tag in ("surface", "updated"):
            surface = tag == "surface"
        elif tag == "send":
            mesh = (value & 255) != 1
            stage = stages[tag]
        elif tag == "received" and not mesh:
            stage = "other"
        elif tag in stages:
            stage = stages[tag]
        elif tag in ("done", "wake", "ready", "visible"):
            stage = "other"

    samples = rows(out / "cpu.txt")
    for label, first, last in (("array", 0, pivot), ("VBO", pivot, len(ops)), ("both", 0, len(ops))):
        lo, hi = requests[first], completed[last - 1]
        count, elapsed = last - first, hi - lo
        print(f"{label}: {count} frames, {elapsed/count/1e6:.3f} ms/frame")
        # Sweep endpoints. Host intervals have smaller indices and win ties.
        points = []
        for i, (a, b, _) in enumerate(intervals):
            a, b = max(a, lo), min(b, hi)
            if a < b:
                points.extend([(a, True, i), (b, False, i)])
        active, costs, previous = set(), Counter(), lo
        for tick, entering, i in sorted(points):
            if previous < tick:
                costs[intervals[min(active)][2]] += tick - previous
            if entering:
                active.add(i)
            else:
                active.remove(i)
            previous = tick
        assert abs(sum(costs.values()) - elapsed) < 1
        for name, ns in costs.most_common():
            print(f"  {name:18s} {ns/count/1e6:7.3f} ms {100*ns/elapsed:5.1f}%")
        for api in ("VK", "GL"):
            ns = sum(n for t, n, kind in gpu if kind == api and lo <= t < hi)
            print(f"  {api} device (nested) {ns/count/1e6:7.3f} ms {100*ns/elapsed:5.1f}%")
        transfer = sum(costs[k] for k in ("guest batch", "layer pack", "shm write", "host staging",
                                         "VK readback", "GL readback", "shm read", "copy to app"))
        print(f"  Transfer total     {transfer/count/1e6:7.3f} ms {100*transfer/elapsed:5.1f}%")
        assert samples[0][0] <= lo < hi <= samples[-1][0]
        a, b = [min(samples, key=lambda sample: abs(sample[0] - t)) for t in (lo, hi)]
        factor = 100e9 / os.sysconf("SC_CLK_TCK") / (b[0] - a[0])
        vm, helper = [(b[i] - a[i]) * factor for i in (1, 2)]
        print(f"  CPU (100% = 1 core) QEMU {vm:.1f}% + helper {helper:.1f}% = {vm+helper:.1f}%")
