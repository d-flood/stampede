import os
import shutil
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
OUT = REPO / ".stampede/videos/paper-pursuit"
INPUTS = OUT / "inputs"
DEVELOPER = os.environ.get("PAPER_PURSUIT_DEVELOPER") == "1"
BUILD = OUT / ("build-developer" if DEVELOPER else "build")
CAPTURES = OUT / "build/captures"
SONG = INPUTS / "Paper-Pursuit-75.mp3"
MOVIE = OUT / ("Stampede-Paper-Pursuit-Developer.mp4" if DEVELOPER else "Stampede-Paper-Pursuit.mp4")
FPS = 24
SECONDS = 78


def ffmpeg():
    binary = os.environ.get("FFMPEG") or shutil.which("ffmpeg")
    if binary:
        return str(Path(binary).resolve())
    try:
        import imageio_ffmpeg

        return imageio_ffmpeg.get_ffmpeg_exe()
    except ImportError:
        raise SystemExit("Install FFmpeg with libx264 or set FFMPEG to its executable.") from None
