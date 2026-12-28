import ctypes as C
import os
import subprocess
import sys
import tempfile

import numpy as np
from PIL import Image

from paths import HERE, REPO

FRAMES = 16
COLUMNS = 4
SAMPLES = 3
PAPERS = {"orange": -1, "teal": 1, "blue": 2, "gold": 3, "violet": 4}


def sprite(lib, w, h, phase, paper):
    out = np.empty((h * SAMPLES, w * SAMPLES, 4), np.uint8)
    lib.sprite(C.c_void_p(out.ctypes.data), w * SAMPLES, h * SAMPLES, C.c_float(phase), paper)
    pixels = out[:, :, [2, 1, 0, 3]].astype(float)
    pixels[..., :3] *= pixels[..., 3:] / 255
    small = pixels.reshape(h, SAMPLES, w, SAMPLES, 4).mean((1, 3))
    small[..., :3] /= np.maximum(small[..., 3:], 1) / 255
    return Image.fromarray(np.clip(small + 0.5, 0, 255).astype("uint8"), "RGBA")


def main():
    with tempfile.TemporaryDirectory() as build:
        os.chdir(build)
        flags = ["-std=c++17", "-O3", "-ffast-math", "-march=native", "-fPIC", "-shared"]
        subprocess.run(["g++", *flags, HERE / "sprites.cpp", "-o", "sprites.so"], check=True)
        subprocess.run([sys.executable, HERE / "texture.py"], check=True)
        lib = C.CDLL("./sprites.so")
        sheets = [("lead", -1, 880, 605), *((name, paper, 480, 330) for name, paper in PAPERS.items())]
        for name, paper, w, h in sheets:
            sheet = Image.new("RGBA", (w * COLUMNS, h * (FRAMES // COLUMNS)))
            for i in range(FRAMES):
                sheet.paste(sprite(lib, w, h, i / FRAMES, paper), (i % COLUMNS * w, i // COLUMNS * h))
            sheet.save(REPO / f"site/img/dino-{name}.webp", quality=80, method=6)
            if name != "lead":
                sheet.crop((0, 0, w, h)).save(REPO / f"site/img/still-{name}.webp", quality=85, method=6)


if __name__ == "__main__":
    main()
