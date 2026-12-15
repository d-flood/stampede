import numpy as np
from PIL import Image, ImageDraw, ImageFilter

r = np.random.default_rng(14839)
n = 1024


def field(k, h):
    a = r.normal(128, 27, (k, h))
    return (
        np.array(
            Image.fromarray(np.clip(a, 0, 255).astype("uint8")).resize((n, n), Image.Resampling.BICUBIC),
            float,
        )
        - 128
    ) / 27


height = (
    field(n, n) * 0.48
    + field(552, 468) * 0.76
    + field(157, 227) * 0.37
    + field(35, 38) * 0.17
    + field(75, 823) * 0.14
)
f = Image.new("L", (n, n), 128)
d = ImageDraw.Draw(f)
for i in range(69000):
    x, y = r.uniform(0, n, 2)
    a = r.uniform(0, 6.28)
    l = 2 + r.exponential(5.5)
    dx, dy = np.cos(a) * l, np.sin(a) * l
    d.line(
        (x, y, x + 0.5 * dx + r.normal(0, 0.6), y + 0.5 * dy + r.normal(0, 0.6), x + dx, y + dy),
        int(np.clip(r.normal(128, 59), 3, 251)),
        width=1 if i % 8 else 2,
    )
fiber = (np.array(f.filter(ImageFilter.GaussianBlur(0.42)), float) - 128) / 40
height += fiber
dy, dx = np.gradient(height)
tone = height * 0.52 + field(44, 44) * 0.18 + field(12, 12) * 0.21 + fiber * 0.47
np.stack([tone, dx, dy, np.clip((fiber - 1) * 0.6, 0, 1)], 2).astype("<f4").tofile("sheet.raw")
