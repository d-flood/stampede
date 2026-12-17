import re
import subprocess as sp

import numpy as np

from foley import S, effects
from paths import BUILD, DEVELOPER, FPS, MOVIE, SECONDS, SONG, ffmpeg

ff = ffmpeg()
N = S * SECONDS


def meter(buf):
    p = sp.run(
        [
            ff,
            "-nostats",
            "-hide_banner",
            "-f",
            "f32le",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-i",
            "-",
            "-af",
            "ebur128=peak=true",
            "-f",
            "null",
            "-",
        ],
        input=buf.astype("<f4").tobytes(),
        stderr=sp.PIPE,
        check=True,
    )
    r = p.stderr.decode()
    v = float(re.findall(r"I:\s*(-?[0-9.]+) LUFS", r)[-1])
    print("Integrated", v, "True peak", r.split("Peak:")[-1].split()[0])
    return v


def soundtrack():
    mix = np.zeros((N, 2))
    time = np.arange(N) / S

    def env(*values):
        return np.interp(time, *zip(*values))[:, None]

    raw = sp.check_output([ff, "-v", "error", "-i", SONG, "-ar", "48000", "-ac", "2", "-f", "f32le", "-"])
    track = np.frombuffer(raw, "<f4").reshape(-1, 2)[round(S * 0.104) :].astype(float)
    track = np.pad(track, ((0, N - len(track)), (0, 0)))
    track *= 10 ** ((-14.65 - meter(track)) / 20)
    foley = effects()
    tail = track[73 * S :] * env((73.68, 0), (73.73, 1), (74.68, 1), (74.84, 0))[73 * S :]
    rng = np.random.default_rng(6151)
    v = np.arange(len(tail)) / S
    freq = np.fft.rfftfreq(S * 10, 1 / S)
    for j in range(2):
        ir = rng.normal(size=len(v)) * np.exp(-1.51 * v) * (1 - np.exp(-21 * v))
        h = np.fft.rfft(ir, n=S * 10) * (1 / (1 + (freq / 3400) ** 2)) * np.minimum(1, (freq / 138) ** 2)
        wet = np.fft.irfft(np.fft.rfft(tail[:, j], n=S * 10) * h)[: len(v)]
        wet *= 0.019 / np.std(wet[S : 2 * S])
        mix[S * 73 :, j] = wet
    for lag, vol in [(0.25, 0.113), (0.502, 0.073), (0.751, 0.051)]:
        k = round(lag * S)
        mix[73 * S + k :] += tail[:-k, ::-1] * vol
    mix += foley * env(
        (0, 1.49), (6, 1.58), (9, 1.13), (46, 1.13), (47.9, 1.51), (50, 1.23), (67, 1.32), (73, 1.77), (78, 1)
    )
    window = 480
    peaks = np.max(np.abs(foley.reshape(-1, window * 2)), axis=1)
    ducks = np.convolve(np.minimum(1, peaks * 5), np.hanning(15) / 7, mode="same")
    duck = np.interp(time, np.arange(len(peaks)) * 0.01 - 0.016, ducks)[:, None]
    track *= env(
        (0, 0),
        (0.005, 0.90),
        (0.85, 0.92),
        (1.25, 0.68),
        (2.1, 0.98),
        (4, 1.05),
        (6, 1),
        (10, 0.96),
        (24, 0.99),
        (31, 0.97),
        (37, 1.02),
        (46, 0.99),
        (47.55, 0.86),
        (48, 1.11),
        (50, 1.05),
        (56, 0.99),
        (66, 0.98),
        (67, 1.04),
        (70.4, 1.01),
        (71.2, 0.95),
        (73, 0.97),
        (73.71, 1),
        (74.1, 1),
        (74.65, 0.95),
        (74.84, 0),
    )
    mix += track * (1 - 0.27 * duck)
    mix[-S:] *= np.linspace(1, 0, S)[:, None]
    mix *= 10 ** ((-14.3 - meter(mix)) / 20)
    mix = sp.run(
        [
            ff,
            "-v",
            "error",
            "-f",
            "f32le",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-i",
            "-",
            "-af",
            "alimiter=limit=0.798:level=0:attack=6:release=100:latency=1",
            "-f",
            "f32le",
            "-",
        ],
        input=mix.astype("<f4").tobytes(),
        stdout=sp.PIPE,
        check=True,
    ).stdout
    meter(np.frombuffer(mix, "<f4"))
    return mix


if __name__ == "__main__":
    mix = soundtrack()
    tmp = BUILD / "master.mp4"
    sp.run(
        [
            ff,
            "-y",
            "-v",
            "error",
            "-i",
            BUILD / "picture.mp4",
            "-f",
            "f32le",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-i",
            "-",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-c:v",
            "copy",
            "-c:a",
            "aac",
            "-b:a",
            "256k",
            "-movflags",
            "+faststart",
            "-metadata",
            "title=Stampede | Paper Pursuit" + (" | Developer Cut" if DEVELOPER else ""),
            tmp,
        ],
        input=mix,
        check=True,
    )

    frames = sp.check_output(
        [ff, "-v", "error", "-i", tmp, "-map", "0:v", "-c", "copy", "-f", "framehash", "-"]
    )
    if sum(not row.startswith(b"#") for row in frames.splitlines()) != FPS * SECONDS:
        raise ValueError("Wrong frame count")
    tmp.replace(MOVIE)
    print(MOVIE)
