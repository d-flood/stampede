import numpy as np
from numpy import cos, exp, pi, sin

from paths import DEVELOPER, SECONDS

S = 48000
n = SECONDS * S


def effects():
    fx = np.zeros((n, 2))
    rand = np.random.default_rng(5390)

    # Isolate the noise sequences so retiming one cue group preserves the others.
    def sequence(position):
        state = rand.bit_generator.state
        state["state"]["state"] = position
        rand.bit_generator.state = state

    sequence(325374457644892253346305363370253682466)

    def t(d):
        return np.arange(int(S * d)) / S

    def put(buf, b, x, pan=0, late=0):
        i = max(0, int(S * (b * 0.5 + late)))
        end = min(n, i + len(x))
        if i >= end:
            return
        x = x[: end - i]
        buf[i:end] += x[:, None] * np.sqrt([1 - pan, 1 + pan])

    def noise(v, hz=0, width=18000):
        f = np.fft.rfftfreq(len(v), 1 / S)
        c = rand.standard_normal(len(v))
        a = np.fft.irfft(np.fft.rfft(c) * np.exp(-0.5 * ((f - hz) / width) ** 2), n=len(v))
        return a / np.std(a)

    def tone(m):
        return 440 * 2 ** ((m - 69) / 12)

    def envelope(v, d):
        return np.minimum(v / 0.002, 1) * np.clip((d - v) / 0.025, 0, 1)

    def click(b, vol=1, pan=0, m=62):
        v = t(0.155)
        y = noise(v, 2205, 1180) * exp(-v * 222)
        for k, u in [(1, 1), (2.45, 0.58), (4.7, 0.36), (7.71, 0.19)]:
            y += sin(2 * pi * tone(m) * k * v) * exp(-v * (58 + 12 * k)) * u
        put(fx, b, y * 0.125 * vol * envelope(v, 0.154), pan)
        put(fx, b, 0.04 * vol * noise(v, 1300, 550) * exp(-v * 130), pan, 0.023)

    def air(b, d, pan=1, amp=0.076):
        v = t(d)
        u = v / d
        y = noise(v, 370, 242) + 0.36 * noise(v, 1100, 355) + 0.14 * noise(v, 4300, 2400)
        y *= amp * sin(pi * u) ** 2
        put(fx, b, y * (1 - u) * 1.31, -0.84 * pan)
        put(fx, b, y * u * 1.31, 0.84 * pan)

    def paper(b, d, vol=1, pan=0, flip=False):
        v = t(d)
        u = v / d
        grains = np.interp(
            u, np.linspace(0, 1, max(14, int(239 * d))), rand.beta(0.8, 2.7, max(14, int(239 * d)))
        )
        rustle = 0.052 * noise(v, 5800, 1760) + 0.034 * noise(v, 2210, 1040) + 0.012 * noise(v, 11300, 2200)
        rustle *= (0.19 + 2.14 * grains) * sin(pi * u) ** 0.7
        for i in range(1 + int(92 * d)):
            k = int(rand.uniform(0.06, 0.94) * len(u))
            q = v[: min(899, len(u) - k)]
            rustle[k : k + len(q)] += (
                sin(2 * pi * rand.uniform(1380, 7220) * q)
                * exp(-q * rand.uniform(430, 1000))
                * rand.uniform(0.052, 0.165)
            )
        if flip:
            rustle = rustle[::-1]
        put(fx, b, vol * rustle, pan)

    def crease(b, vol, pan=0):
        v = t(0.12)
        a = noise(v, 1180, 392) + 0.72 * noise(v, 4170, 2787)
        snap = sin(2 * pi * (218 * v + 2.6 * (1 - exp(-v / 0.0077))))
        put(fx, b, vol * (0.205 * a * exp(-v * 109) + 0.185 * snap * exp(-v * 51)) * envelope(v, 0.119), pan)
        paper(b + 0.041, 0.074, vol * 0.73, pan, True)

    def step(b, vol, pan):
        v = t(0.132)
        y = sin(2 * pi * (134 * v + 1.25 * (1 - exp(-v / 0.011)))) * exp(-v * 49)
        put(fx, b, 0.211 * vol * y * envelope(v, 0.12), pan)
        put(fx, b, 0.092 * vol * noise(v, 1270, 833) * exp(-v * 93), pan)
        paper(b + 0.018, 0.07, 0.77 * vol, pan)

    click(2.17, 1.32, -0.04, 51)
    click(2.52, 0.72, 0.08, 64)
    for j, (b, l, g) in enumerate(
        [
            (2.44, 0.29, 0.79),
            (2.69, 0.31, 1.1),
            (3.33, 0.35, 1.03),
            (4.14, 0.25, 0.78),
            (5.45, 0.27, 0.54),
            (6.54, 0.31, 0.53),
        ]
    ):
        paper(b, l, g, 0.21 * (-1) ** j, j % 2)
    for b, g in [(3.11, 0.67), (3.58, 0.43), (3.95, 0.76), (4.26, 0.42), (4.82, 0.67), (5.96, 0.26)]:
        crease(b, g, 0.088)
    air(3.16, 0.48, 1, 0.048)
    step(4.87, 1.24, 0.04)
    for b in [
        6.58,
        11.26,
        19.46,
        23.4,
        31.47,
        39.36,
        47.47,
        52.53,
        62.93,
        68.37,
        74,
        83.4,
        87.86,
        91.51,
        95.4,
        99.38,
        103.4,
        104.6,
        111.38,
        115.53,
        123,
        127.35,
        133.41,
        141.19,
        144.32,
    ]:
        air(b, 0.40, 1 if b % 2 > 1 else -1, 0.064)
    for i in [6.25, 8.167, 9.167, 10.167, 11.167, 142, 143, 144]:
        step(i, 0.96, 0.34 * (-1) ** round(i))
    for i in range(96, 100):
        for j in range(7):
            step(i + j * 0.128, 0.43 + 0.18 * cos(j * 3), sin(i * 50 + j) * 0.73)
    for b, d in [(13.12, 1.3), (64.86, 1.92), (74.61, 1.35), (92.47, 1.02)]:
        for i in range(round(d * 7.1)):
            click(
                b + i * 0.14 + rand.uniform(-0.026, 0.026),
                rand.uniform(0.39, 0.79),
                rand.uniform(-0.3, 0.3),
                rand.uniform(54, 69),
            )
    sequence(335457030750632589638333462908314935895)
    for b in [
        15,
        17.36,
        19.88,
        27,
        30,
        33,
        41,
        43,
        44.5,
        52.94,
        56.92,
        59.52,
        62,
        67.48,
        68.82,
        76.60,
        79.38,
        88,
        92,
        94,
    ]:
        click(b, 0.71, 0)
    sequence(75021978618894108992637451125602298177)
    for i, b in enumerate([100.41, 105.23, 106.29]):
        step(b, 0.92, [0, -0.41, 0.42][i])
    if DEVELOPER:
        v = t(0.22)
        for beat, note in [(107, 76), (107.5, 83)]:
            phase = 2 * pi * tone(note) * v
            chime = sin(phase) + 0.19 * sin(2 * phase) + 0.07 * sin(3 * phase)
            put(fx, beat, 0.089 * chime * exp(-13 * v) * envelope(v, 0.22), 0.12)
    for j in range(5):
        b = 134.54 + j * 0.52
        paper(b - 0.26, 0.193, 0.68, -0.37)
        step(b, 0.82, -0.42)
    for j in range(5):
        paper(141.06 + 0.11 * j, 0.25, 0.6, -0.68 + 0.35 * j, True)
    air(145.32, 0.76)
    paper(144.07, 0.42, 0.69, 0.36)
    paper(145.93, 0.46, 0.95, 0.22, True)
    crease(146.8, 0.71)
    click(147.52, 0.89, 0.08, 55)
    sequence(200465074870323112346161823524242759)

    def touch(start, side, amp, action=False):
        v = t(0.088)
        p = rand.uniform(0.963, 1.034)
        tone = (553 if side < 0 else 624) * p
        if action:
            tone *= 0.875
        skin = noise(v, 1080, 615) * 0.050 * exp(-v * 271)
        glass = sin(2 * pi * (tone * v + 0.49 * (1 - exp(-v / 0.0021)))) * 0.149 * exp(-v * 132)
        glass += sin(2 * pi * (1410 * p * v + 0.061)) * 0.056 * exp(-v * 180)
        glass += sin(2 * pi * (2290 * p * v + 0.09)) * 0.013 * exp(-v * 244)
        body = 0.112 * sin(2 * pi * (247 * v + 0.32 * (1 - exp(-v / 0.003)))) * exp(-v * 101)
        u = np.maximum(0, v - 0.004)
        haptic = 0.061 * sin(2 * pi * 178 * u) * (1 - exp(-u * 442)) * exp(-u * 76)
        if action:
            haptic *= 1.7
        sound = (skin + glass + body) * (1 - exp(-v * 3600)) + haptic
        put(fx, 2 * start, 0.74 * amp * sound * np.minimum(1, (0.088 - v) * 240), 0.122 * side)

    for k, b in enumerate([114, 116.22, 119.89, 121.26, 123.95, 128.13, 131.2]):
        touch(b / 2, (-1) ** k, 1.03, True)
    for start, seq in [
        (58.992, [0, 0.057, 0.128, 0.192, 0.278, 0.334, 0.405, 0.496, 0.553, 0.631, 0.696]),
        (
            64.301,
            [0, 0.073, 0.13, 0.211, 0.275, 0.36, 0.439, 0.5, 0.577, 0.653, 0.737, 0.793, 0.865, 0.927, 1.002],
        ),
    ]:
        for k, dt in enumerate(seq):
            touch(start + dt, (-1) ** k, rand.uniform(0.69, 0.91) * (1.15 if k == 0 else 1))
    step(146.045, 0.58, 0.03)
    for lag, g in [
        (0.029, 0.056),
        (0.071, 0.058),
        (0.121, 0.061),
        (0.191, 0.049),
        (0.285, 0.036),
        (0.375, 0.078),
        (0.612, 0.041),
    ]:
        i = int(lag * S)
        fx[i:] += fx[:-i, ::-1] * g
    return fx.astype("<f4")
