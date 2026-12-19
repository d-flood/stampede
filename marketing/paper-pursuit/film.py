import ctypes as C
import functools
from math import pi

import cairo
import gi
import numpy as np
from PIL import Image, ImageDraw, ImageFont

from paths import BUILD, CAPTURES, DEVELOPER, HERE
from recordings import device_screen, sample, tex

gi.require_version("Rsvg", "2.0")
from gi.repository import Rsvg

lib = C.CDLL(str(BUILD / "studio.so"))


def mark():
    s = (HERE / "studio/icon.svg").read_text()
    h = Rsvg.Handle.new_from_data(s.encode())
    p = h.get_pixbuf()
    return np.frombuffer(p.get_pixels(), np.uint8).reshape(512, 512, 4)[:, :, [2, 1, 0, 3]]


atlas = np.zeros((35, 512, 512, 4), np.uint8)
atlas[0] = mark()
for i, l in enumerate("QWERTYUIOPASDFGHJKLZXCVBNM12345678", 1):
    im = Image.new("RGBA", (512, 512))
    d = ImageDraw.Draw(im)
    d.text(
        (256, 245),
        l,
        font=ImageFont.truetype("/usr/share/fonts/opentype/inter/Inter-Medium.otf", 127),
        anchor="mm",
        fill="#c1c3be",
    )
    atlas[i] = np.array(im)[:, :, [2, 1, 0, 3]]


def model(b, w, pic=None):
    h = w * 5 // 4
    out = np.empty((h, w, 4), np.uint8)
    dsp = [None, 0, 0] if pic is None else [C.c_void_p(pic.ctypes.data), pic.shape[1], pic.shape[0]]
    lib.frame(C.c_void_p(out.ctypes.data), w, h, C.c_float(b), C.c_void_p(atlas.ctypes.data), *dsp)
    return Image.frombuffer("RGB", (w, h), out, "raw", "BGRX", 0, 1)


def E(x, a, b):
    v = max(0, min(1, (x - a) / (b - a)))
    return v * v * (3 - 2 * v)


cream = "#fffaf1"
orange = "#ff7028"


@functools.lru_cache(200)
def line(label, size, weight, color, tracking):
    f = ImageFont.truetype("/usr/share/fonts/opentype/inter/InterDisplay-" + weight + ".otf", size)
    gap = tracking * size
    widths = [f.getlength(l) for l in label]
    layer = Image.new("RGBA", (int(sum(widths) + gap * (len(label) - 1) + size * 0.6), int(size * 1.42)))
    d = ImageDraw.Draw(layer)
    p = size * 0.3
    for l, w in zip(label, widths):
        d.text((p, size * 1.02), l, font=f, anchor="ls", fill=color)
        p += w + gap
    return layer.crop(layer.getbbox())


def laptop(t, w, img, viewport, *keys):
    for start, end in zip(keys, keys[1:]):
        if t < end[0]:
            break
    u = E(t, start[0], end[0])
    span, x, y, yaw, pitch = [a + (b - a) * u for a, b in zip(start[1:], end[1:])]
    height = viewport * img.shape[0] / img.shape[1]
    lib.pose(*map(C.c_float, [span / viewport, x / viewport, y / height, yaw, pitch]))
    return model(90, w, img)


def stage(b, w):
    pic = device_screen(b)
    if 12 <= b < 20:
        frame = laptop(
            b, w, pic, 1024,
            (12, 1400, 528, 247, -0.32, 0.17),
            (13.23, 1230, 545, 223, -0.198, 0.123),
            (16.85, 775, 649, 179, -0.046, 0.015),
            (20, 737, 656, 173, 0.012, 0),
        )
    elif 28 <= b < 32:
        frame = laptop(
            b, w, pic, 1080,
            (28, 742, 737, 120, -0.167, 0.035),
            (29.73, 477, 869, 128, -0.025, 0),
            (32, 439, 878, 139, 0.025, 0),
        )
    else:
        frame = model(b, w, pic)
    s = w / 1080

    def phrase(label, at, stop, y, size, color=cream, style="Bold", track=-0.038, x=540, travel=63):
        if not at <= b < stop:
            return
        q = E(b, at, at + 0.545)
        f = E(b, stop - 0.325, stop)
        if at == 0:
            q = 1
        if stop > 71:
            f = 0
        img = line(label, round(s * size), style, color, track)
        k = 1 - 0.081 * (1 - q) + 0.032 * f
        if k != 1:
            img = img.resize((round(img.width * k), round(img.height * k)), Image.Resampling.LANCZOS)
        if q - f < 1:
            img = img.copy()
            img.putalpha(img.getchannel("A").point(lambda a: a * (q - f)))
        frame.paste(
            img, (round(s * x - img.width / 2), round(s * (y + travel * (1 - q - f)) - img.height / 2)), img
        )

    def shade(y, strength):
        shade_h = round(y * s)
        overlay = Image.new("RGB", (w, shade_h), "#090b11")
        mask = Image.fromarray(
            np.interp(np.linspace(0, 1, shade_h), [0, 0.55, 0.8, 1], [255, 251, 88, 0])
            .__mul__(strength)
            .astype("uint8")
            .reshape(-1, 1)
        ).resize((w, shade_h))
        frame.paste(overlay, (0, 0), mask)

    if 19.55 < b < 25.14:
        shade(563, 0.999 * E(b, 19.55, 20.19) * (1 - E(b, 24.42, 25.14)))
    if 39.36 < b < 48.45:
        shade(580, 0.995 * E(b, 39.36, 40.05) * (1 - E(b, 47.97, 48.45)))
    if DEVELOPER and b < 8:
        shade(521, 0.86 - 0.61 * E(b, 3.6, 5))
        phrase("Under 10 MB idle.", 0, 4.02, 116, 119)
        phrase("Ready 24/7.", 0, 4.02, 248, 132, orange)
        phrase("Run your agents.", 3.89, 8, 125, 118)
        phrase("Keep your subscriptions.", 4.24, 8, 259, 87, orange)
    elif b < 8:
        shade(516, 0.71 - 0.66 * E(b, 3, 5))
        phrase("What if your IDE", 0, 4.02, 178, 116)
        phrase("had legs?", 3.87, 8, 177, 154, cream, "BoldItalic")
    elif b < 12:
        phrase("One interface." if DEVELOPER else "Meet", 7.97, 12, 125, 84)
        phrase("Stampede.", 8.35, 12, 271, 167, orange)
    elif b < 19.94:
        phrase("Claude Code + Codex", 12, 19.91, 123 if DEVELOPER else 178, 96)
        phrase("Side by side.", 12.61, 19.91, 252 if DEVELOPER else 323, 126, orange)
        if DEVELOPER:
            phrase("Two of five supported agents.", 14.5, 19.91, 359, 61, cream, "SemiBold", -0.02)
    elif b < 32:
        phrase("Run your tests.", 27.88, 32, 228, 121)
    elif b < 36:
        phrase("Gotta run?", 32, 36, 149, 134, "#191718", "BoldItalic")
    elif b < 40.27:
        phrase("Same terminal.", 36, 39.76, 134, 104)
        phrase("On your phone.", 36.42, 39.76, 257, 101, orange)
    elif b < 47.45:
        phrase("Same chat.", 40.26, 47.3, 192, 135)
    elif b < 51.74:
        phrase("Review the diff.", 48.24, 51.74, 155, 106)
    elif b < 58:
        phrase("Commit.", 51.84, 58, 147, 130)
    elif b < 66:
        phrase("Use your existing", 58, 65.58, 84, 95)
        phrase("subscriptions.", 58.23, 65.58, 190, 110, orange)
        for j, (name, sz) in enumerate(
            [
                ("Claude Code", 95),
                ("Codex", 95),
                ("Google Antigravity", 80),
                ("GitHub Copilot", 92),
                ("OpenCode", 95),
            ]
        ):
            x = 363 + line(name, round(s * sz), "SemiBold", cream, -0.024).width * 0.5 / s
            phrase(
                name, 58.47 + j * 0.52, 65.41 + 0.042 * j, 367 + 201 * j, sz, cream, "SemiBold", -0.024, x, 37
            )
    elif b >= 70:
        b -= 8
        phrase("Stampede", 63.18, 73, 748, 174)
        phrase("A self-hosted IDE for AI agents.", 64, 73, 918, 61, cream, "Medium", -0.016)
        phrase("github.com/d-flood/stampede", 64.76, 73, 1154, 54, orange, "SemiBold", -0.01)
    return frame


def compose(b, w):
    t = 0.5 * b
    if t < 10:
        return stage(b, w)
    if 46 <= t < 50:
        return stage(b - 64, w)
    if t >= 56:
        return stage(b - 76, w)
    s = w / 1080

    def phrase(label, at, stop, y, size, color=cream, style="Bold", track=-0.034, x=540, travel=48):
        if not at <= t < stop:
            return
        q = E(t, at, at + 0.27)
        f = E(t, stop - 0.155, stop)
        img = line(label, round(s * size), style, color, track)
        k = 1 - 0.066 * (1 - q) + 0.024 * f
        if k != 1:
            img = img.resize((round(img.width * k), round(img.height * k)), Image.Resampling.LANCZOS)
        if q - f < 1:
            img = img.copy()
            img.putalpha(img.getchannel("A").point(lambda a: a * (q - f)))
        frame.paste(
            img, (round(s * x - img.width / 2), round(s * (y + travel * (1 - q - f)) - img.height / 2)), img
        )

    def cover(h):
        h = int(h * s)
        mask = Image.fromarray(
            np.interp(np.linspace(0, 1, h), [0, 0.737, 0.83, 1], [255, 255, 212, 0])
            .astype("uint8")
            .reshape(-1, 1)
        ).resize((w, h))
        frame.paste(Image.new("RGB", (w, h), "#10141b"), (0, 0), mask)

    def title(l1, l2, a, end, size=97, size2=103, y=148):
        phrase(l1, a, end, y, size)
        phrase(l2, a + 0.16, end, y + 123, size2, orange)

    if t < 16:
        pic = sample(
            t,
            "question",
            [
                (10, "send", 610),
                (11.5, "rock", -830),
                (13.5, "rock"),
                (15, "accept"),
                (15.27, "accept", 62),
                (15.31, "play", -760),
                (15.35, "play", -440),
                (16, "play", -371),
            ],
        )
        frame = laptop(
            t, w, pic, 814,
            (10, 781, 494, 197, -0.155, 0.077),
            (11.56, 613, 545, 219, -0.064, 0.029),
            (13.23, 511, 554, 319, -0.01, 0),
            (15.05, 496, 555, 330, 0.023, 0.005),
            (16, 577, 548, 284, 0.055, 0.019),
        )
        cover(460)
        title("Your agent asks.", "You choose.", 10, 16, 98, 111, 115)
    elif t < 20:
        pic = sample(
            t,
            "question",
            [(16, "play", -371), (16.04, "play", -15), (16.5, "play"), (20, "play", 3490)],
        )
        frame = laptop(
            t, w, pic, 814,
            (16, 577, 548, 284, 0.055, 0.019),
            (17.95, 514, 554, 283, -0.024, 0),
            (20, 493, 554, 288, -0.043, 0.005),
        )
        cover(452)
        title("Play video", "right in chat.", 16, 20, 111, 108)
    elif t < 24:
        pic = sample(
            t,
            "controls",
            [
                (20, "stars", -550),
                (20.5, "stars"),
                (21.5, "aurora"),
                (22.25, "dim"),
                (23.2, "bright"),
                (24, "bright", 800),
            ],
        )
        frame = laptop(
            t, w, pic, 951,
            (20, 795, 588, 536, -0.149, 0.1),
            (21.21, 648, 621, 509, -0.023, 0.013),
            (24, 606, 622, 512, 0.018, 0),
        )
        cover(418)
        title("Interactive HTML", "right in chat.", 20, 24, 98, 111)
    elif t < 26.5:
        pic = sample(
            t, "design", [(24, "day", -345), (24.95, "theme"), (26.5, "artifacts", -160)]
        )
        frame = laptop(
            t, w, pic, 1080,
            (24, 1200, 550, 208, -0.206, 0.141),
            (26.5, 804, 675, 206, -0.027, 0.01),
        )
        cover(399)
        title("Your agent makes", "an Artifact.", 24, 27, 93, 117)
    elif t < 37.25:
        pic = sample(
            t,
            "design",
            [
                (26.5, "forest", -1470),
                (28.46, "forest"),
                (29.76, "fx"),
                (31, "save"),
                (32.15, "typedesign", -330),
                (32.43, "typedesign"),
                (33.41, "finishdesign"),
                (33.74, "apply"),
                (34.41, "built", 90),
                (37.25, "create", -144),
            ],
        )
        zoom = E(t, 26.52, 27.43)
        pan = E(t, 31.48, 32.5)
        pic = pic.copy()
        split = round(686 * pic.shape[1] / 1080)
        pic[:, :split] = (pic[:, :split] * (1 - 0.81 * zoom * (1 - pan))).astype("uint8")
        pic[:, split:] = (pic[:, split:] * (1 - 0.87 * pan)).astype("uint8")
        frame = laptop(
            t, w, pic, 1080,
            (26.5, 804, 675, 206, -0.027, 0.01),
            (27.53, 536, 884, 266, 0.058, 0),
            (31.48, 508, 884, 290, -0.013, 0),
            (32, 717, 684, 310, -0.041, 0.06),
            (32.5, 478, 488, 430, -0.048, 0.073),
            (33.73, 465, 488, 436, -0.032, 0.065),
            (34.5, 522, 488, 242, 0.018, 0.006),
            (35.68, 416, 488, 202, 0.026, 0),
            (37.25, 400, 488, 207, 0.041, 0),
        )
        cover(422)
        title("Your agent makes", "an Artifact.", 24, 27, 93, 117)
        title("Pick a mockup.", "Add fireflies.", 27, 31.9, 100, 109)
        if DEVELOPER:
            title("Keep context lean.", "Save just two values.", 31.9, 34.5, 93, 86)
        title("Your agent reads", "both choices.", 34.5 if DEVELOPER else 31.9, 37.25, 95, 110)
    elif t < 42:
        pic = sample(
            t,
            "design",
            [
                (37.25, "typehost", -100),
                (37.98, "finishhost"),
                (38.3, "go"),
                (38.87, "live"),
                (39.69, "play"),
                (42, "played", -156),
            ],
        )
        frame = laptop(
            t, w, pic, 1080,
            (37.25, 659, 817, 91, -0.124, 0.035),
            (38.27, 472, 875, 92, -0.026, 0),
            (38.63, 472, 875, 92, -0.025, 0),
            (39.64, 549, 878, 254, 0.027, 0),
            (42, 506, 878, 281, 0.051, 0.011),
        )
        cover(408)
        title("Test the app", "on localhost.", 37.25, 42, 111, 110)
    elif t < 46:
        pic = sample(
            t, "pair", [(42, "browser", -511), (44, "pickRemote"), (46, "away", 270)]
        )
        r = E(t, 43.07, 43.93)
        if r:
            pic = pic.copy()
            ctx = cairo.Context(
                cairo.ImageSurface.create_for_data(pic, cairo.FORMAT_RGB24, pic.shape[1], pic.shape[0])
            )
            ctx.set_fill_rule(cairo.FILL_RULE_EVEN_ODD)
            ctx.rectangle(0, 0, pic.shape[1], pic.shape[0])
            ctx.new_sub_path()
            for x, y, a in [(1687, 621, 1.5), (1687, 714, 0), (761, 714, 0.5), (761, 621, 1)]:
                ctx.arc(x, y, 16, pi * a, pi * (a + 0.5))
            ctx.close_path()
            ctx.set_source_rgba(0.035, 0.053, 0.085, 0.73 * r)
            ctx.fill()
        frame = laptop(
            t, w, pic, 1440,
            (42, 944, 766, 279, -0.14, 0.063),
            (43.92, 689, 816, 300, 0.022, 0),
            (46, 665, 816, 315, 0.036, 0),
        )
        cover(452)
        title("Agents can browse", "on your host", 42, 44, 86, 111)
        title("or on a", "paired computer.", 44, 46, 110, 96)
    else:
        pics = []
        for j, name in enumerate(["chrome", "fire", "cell"]):
            k = 34 - abs(34 - int((t - 50) * 11.3) % 68)
            pic = tex(CAPTURES / name / (str(k) + ".jpg"))
            pics.append(pic)
            lib.pane(j, C.c_void_p(pic.ctypes.data), pic.shape[1], pic.shape[0])
        if DEVELOPER:
            frame = model(100 + t - 50 if t < 53.5 else 110 + t - 53.5, w)
            title("One PWA.", "Desktop, Chromebook, tablet, phone.", 50, 53.5, 139, 55)
            title("Smart fridge?", "If it has a modern browser.", 53.5, 56, 125, 71)
            return frame
        frame = model(100 + t - 50, w)
        phrase("Any device.", 50, 56, 152, 144)
        phrase("Chromebook, Kindle Fire, phone.", 50.62, 56, 305, 61, orange, "SemiBold", -0.024)
        phrase("Use a modern browser that", 52.65, 56, 1154, 55, cream, "Medium", -0.012)
        phrase("can reach your host.", 52.77, 56, 1234, 56, cream, "Medium", -0.012)
    return frame
