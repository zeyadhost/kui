"""Convert pinned glmark2 3DS meshes to indexed XYZ + smooth normals for kui."""
import math
import struct
from pathlib import Path


def unit(v):
    length = math.hypot(*v) or 1
    return [x / length for x in v]


def chunks(data, start, end):
    while start < end:
        kind, length = struct.unpack_from("<HI", data, start)
        if length < 6 or start + length > end:
            raise ValueError("Invalid 3DS chunk")
        payload, stop = start + 6, start + length
        if kind in (0x4d4d, 0x3d3d, 0x4000, 0x4100):
            if kind == 0x4000:
                payload = data.index(0, payload, stop) + 1
            yield from chunks(data, payload, stop)
        elif kind in (0x4110, 0x4120):
            count, = struct.unpack_from("<H", data, payload)
            fmt = "<3f" if kind == 0x4110 else "<3H2x"
            last = payload + 2 + count * struct.calcsize(fmt)
            if last > stop:
                raise ValueError("Truncated 3DS geometry")
            yield kind, list(struct.iter_unpack(fmt, data[payload + 2:last]))
        start = stop


def mesh(name):
    data = Path("build/gpu/glmark2-2023.01/data/models", name + ".3ds").read_bytes()
    positions, normals, indices = [], [], []
    for kind, records in chunks(data, 0, len(data)):
        if kind == 0x4110:
            base = len(positions)
            positions.extend(records)
            normals.extend([[0., 0., 0.] for _ in records])
        else:
            for face in records:
                ids = [base + i for i in face]
                a, b, c = (positions[i] for i in ids)
                u = [x - y for x, y in zip(b, a)]
                v = [x - y for x, y in zip(c, a)]
                normal = unit([u[i-2]*v[i-1] - u[i-1]*v[i-2] for i in range(3)])
                for i in ids:
                    normals[i] = [x + y for x, y in zip(normals[i], normal)]
                indices.extend(ids)
    if not 0 < len(positions) <= 65536 or not 0 < len(indices) <= 196608:
        raise ValueError("Mesh exceeds guest limits")
    header = struct.pack("<II", len(positions), len(indices))
    vertices = b"".join(struct.pack("<6f", *v, *unit(n)) for v, n in zip(positions, normals))
    return header + vertices + struct.pack(f"<{len(indices)}H", *indices)
