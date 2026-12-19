import bisect
import json
from functools import lru_cache
from math import pi

import cairo
import numpy as np
from PIL import Image

from paths import CAPTURES


@lru_cache(None)
def take(name):
    rows = [json.loads(s) for s in (CAPTURES / name / "events").read_text().splitlines()]
    markers = {row["name"]: row for row in rows if "x" in row}
    frames = sorted((row["t"], row["name"]) for row in rows if row["name"].endswith(".jpg"))
    if not frames:
        raise ValueError(f"No frames for {name}")
    return markers, frames


@lru_cache(8)
def tex(f, box=None):
    with Image.open(f) as im:
        if box:
            im = im.crop(box)
        return np.array(im.convert("RGBA"))[:, :, [2, 1, 0, 3]].copy()


def sample(t, name, box, seq):
    m, frames = take(name)
    z = {
        "question": 2,
        "controls": 1,
        "pair": 1.5,
        "design": 1.875,
        "split": 1.875,
        "terminal": 1.875,
        "phone": 2.5,
    }[name]
    stamp = np.interp(t, [v[0] for v in seq], [m[v[1]]["t"] + (v[2] if len(v) > 2 else 0) for v in seq])
    path = frames[max(0, bisect.bisect_right(frames, (stamp, "z")) - 1)][1]
    im = tex(CAPTURES / name / path, tuple(round(u * z) for u in box))
    for start, n, *extra in seq:
        p = (t - start) / 0.38
        if extra or not 0 <= p < 1:
            continue
        x, y = m[n]["x"], m[n]["y"]
        if n == "rock":
            x = 341
        if n == "fx":
            x = 1018
        if not x:
            continue
        im = im.copy()
        surf = cairo.ImageSurface.create_for_data(im, cairo.FORMAT_RGB24, im.shape[1], im.shape[0])
        ctx = cairo.Context(surf)
        ctx.arc((x - box[0]) * z, (y - box[1]) * z, (9 + 26 * p) * z, 0, 2 * pi)
        ctx.set_source_rgba(1, 0.29, 0.015, 0.24 * (1 - p))
        ctx.fill_preserve()
        ctx.set_line_width(2.5 * z)
        ctx.set_source_rgba(1, 0.32, 0.035, 1 - p)
        ctx.stroke()
    return im


def device_screen(b):
    if 12 <= b < 20:
        return sample(
            b,
            "split",
            (292, 0, 1024, 576),
            [
                (12, "split"),
                (13.08, "typetimer"),
                (14.63, "finishtimer"),
                (15, "sendTimer"),
                (19.27, "previewStart"),
            ],
        )
    if 28 <= b < 32:
        return sample(
            b,
            "terminal",
            (308, 0, 1080, 648),
            [(28, "terminal"), (28.46, "typetests"), (29.51, "finishtests"), (30, "run"), (32, "desktopEnd")],
        )
    if 36 <= b < 58:
        return sample(
            b,
            "phone",
            (0, 0, 390, 780),
            [
                (36, "phoneStart"),
                (39.6, "projects"),
                (40.28, "chat"),
                (41.9, "typeslow"),
                (43.3, "finishslow"),
                (43.9, "sendSlow"),
                (46.84, "sidebar"),
                (47.32, "git"),
                (47.94, "diff"),
                (51.4, "sidebar2"),
                (52.1, "stage"),
                (52.56, "typecommit"),
                (54.6, "finishcommit"),
                (55.2, "commitNow"),
                (58.65, "end"),
            ],
        )
    return None
