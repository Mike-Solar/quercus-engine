"""Exercise the composition ABI against local, read-only AEP fixtures.

Pass the shared library and one or more AEP paths. Never resolves imported
asset paths. Optional --reference checks known py-aep sample pixels.
"""

import argparse
import ctypes as c
import json
from pathlib import Path


def check_reference(filename, name, render):
    colors = {
        "solid_color_red": bytes([255, 0, 0, 255]),
        "solid_color_green": bytes([0, 255, 0, 255]),
        "solid_color_blue": bytes([0, 0, 255, 255]),
    }
    if filename == "solid_colors.aep" and name in colors:
        if render(0) != colors[name] * 10000:
            raise ValueError(f"{name} color mismatch")
        return 1
    if filename == "keyframe_HOLD.aep":
        if render(3) != bytes(40000):
            raise ValueError("hold mismatch")
        return 1
    if filename == "keyframe_linear_2D_position.aep":
        for second, x, y in [(0, 0, 0), (3, 150, 0), (6, 150, 150), (9, 0, 150)]:
            alpha = bytearray(200 * 200)
            for row in range(y, y + 50):
                start = row * 200 + x
                alpha[start:start + 50] = b"\xff" * 50
            if render(second)[3::4] != alpha:
                raise ValueError(f"position mismatch at {second}s")
        return 4
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("library", type=Path)
    parser.add_argument("projects", type=Path, nargs="+")
    parser.add_argument("--reference", action="store_true")
    args = parser.parse_args()
    lib = c.CDLL(str(args.library.resolve()))
    ptr, size, buf = c.c_void_p, c.c_size_t, c.c_char_p

    def bind(name, result, *parameters):
        fn = getattr(lib, "quercus_composition_" + name)
        fn.restype = result
        fn.argtypes = parameters
        return fn

    read = bind("import_aep", size, buf, size, ptr, size)
    load = bind("load", ptr, buf, size)
    drop = bind("release", None, ptr)
    copy = bind("copy", size, ptr, c.c_uint32, c.c_int32, c.c_int32, buf, size, ptr, size)

    def get_bytes(call):
        n = call(None, 0)
        if not n:
            raise ValueError("engine rejected input")
        data = c.create_string_buffer(n)
        if call(data, n) != n:
            raise ValueError("engine copy failed")
        return data.raw

    count = pixels = 0
    for project in args.projects:
        print(project.name, flush=True)
        if project.stat().st_size > 128 * 1024 * 1024:
            raise ValueError("AEP size limit exceeded")
        raw = project.read_bytes()
        report = json.loads(get_bytes(lambda dst, n: read(raw, len(raw), dst, n)))
        if not report["compositions"] or any("scene rejected" in w for w in report["warnings"]):
            raise ValueError("incomplete conversion")
        for comp in report["compositions"]:
            doc = json.dumps(comp["document"]).encode()
            scene = load(doc, len(doc))
            if not scene:
                raise ValueError("converted document was not loadable")
            try:
                def render(second):
                    return get_bytes(lambda dst, n: copy(scene, 2, second, 1, None, 0, dst, n))

                if args.reference:
                    pixels += check_reference(project.name, comp["name"], render)
                count += 1
            finally:
                drop(scene)
        if project.read_bytes() != raw:
            raise ValueError("input changed during import")
    if args.reference and pixels != 8:
        raise ValueError("expected the three named reference projects")
    print(f"{len(args.projects)} projects, {count} compositions, {pixels} pixel checks")


if __name__ == "__main__":
    main()
