import hashlib
import multiprocessing as mp
import os
import subprocess
import sys
from pathlib import Path

from PIL import Image

from paths import BUILD, FPS, HERE, SECONDS, ffmpeg

ANIMATION = {*range(6), 48, 49, *range(67, SECONDS)}
ENCODER = ffmpeg()
SCENES = BUILD / "scenes"


def frame(n):
    from film import compose

    if not (24 <= n < 96 or 1728 <= n < 1800):
        return compose(n / 12, 1248)
    samples = 5 if 34 <= n <= 49 or 1732 <= n <= 1765 or 85 <= n <= 95 else 3
    span = 0.59 if n < 96 else 0.56
    image = None
    for k in range(samples):
        moment = (n + span * ((k + 0.5) / samples - 0.5)) / 12
        shot = compose(moment, 1248)
        image = shot if image is None else Image.blend(image, shot, 1 / (k + 1))
    return image


def render(second):
    out = SCENES / f"{second:02}.mp4"
    tmp = out.with_suffix(".tmp.mp4")
    cmd = [
        ENCODER,
        "-loglevel",
        "error",
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        "1248x1560",
        "-r",
        str(FPS),
        "-i",
        "-",
        "-vf",
        "scale=1080:1350:flags=lanczos:out_color_matrix=bt709,format=yuv420p",
        "-colorspace",
        "bt709",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
        "-c:v",
        "libx264",
        "-preset",
        "veryfast",
        "-threads",
        "1",
        "-crf",
        "15",
        tmp,
    ]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE) as encoder:
        for n in range(second * FPS, (second + 1) * FPS):
            image = frame(n)
            encoder.stdin.write(image.tobytes())
    if encoder.returncode:
        raise subprocess.CalledProcessError(encoder.returncode, cmd)
    tmp.replace(out)
    return second


def shots(seconds):
    with mp.get_context("fork").Pool(min(5, os.cpu_count() or 1)) as pool:
        for k in pool.imap_unordered(render, seconds):
            print(f"{k:02}", end=" ", flush=True)
    print()


def animation():
    studio = HERE / "studio"
    digest = hashlib.sha256()
    for src in [
        *sorted(studio.glob("*")),
        *(HERE / name for name in ("render.py", "film.py", "recordings.py", "texture.py", "paths.py")),
    ]:
        digest.update(src.read_bytes())
    stamp = BUILD / "animation.sha256"
    if (
        stamp.exists()
        and stamp.read_text() == digest.hexdigest()
        and all((SCENES / f"{s:02}.mp4").is_file() for s in ANIMATION)
        and (BUILD / "studio.so").exists()
        and (BUILD / "sheet.raw").exists()
    ):
        print("Reusing animation")
        return
    stamp.unlink(missing_ok=True)
    subprocess.run(
        [
            "g++",
            "-std=c++17",
            "-O3",
            "-ffast-math",
            "-march=native",
            "-fPIC",
            "-shared",
            studio / "studio.cpp",
            "-o",
            "studio.so",
        ],
        check=True,
    )
    subprocess.run([sys.executable, HERE / "texture.py"], check=True)
    shots(sorted(ANIMATION))
    stamp.write_text(digest.hexdigest())


def screens():
    shots(sorted(set(range(SECONDS)) - ANIMATION))
    Path("parts").write_text("".join(f"file 'scenes/{n:02}.mp4'\n" for n in range(SECONDS)))
    subprocess.run(
        [
            ENCODER,
            "-v",
            "error",
            "-y",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
            "parts",
            "-c:v",
            "copy",
            "picture.mp4",
        ],
        check=True,
    )


if __name__ == "__main__":
    SCENES.mkdir(parents=True, exist_ok=True)
    os.chdir(BUILD)
    if sys.argv[1] == "animation":
        animation()
    else:
        screens()
