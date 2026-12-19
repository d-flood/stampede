import os
import subprocess
import sys
from contextlib import ExitStack

from capture import fixtures
from paths import CAPTURES, HERE, INPUTS, REPO

SCENES = ["design", "devices", "split", "pair", "question", "controls"]


def record(scenes):
    CAPTURES.mkdir(parents=True, exist_ok=True)
    clip = INPUTS / "moon.webm"
    fixtures.write(CAPTURES, clip)
    source = (HERE / "capture/scenes.ts").read_text()
    env = dict(
        os.environ,
        PAPER_PURSUIT=str(CAPTURES) + "/",
        PAPER_EXAMPLE=str(HERE / "example") + "/",
        PAPER_CLIP=str(clip),
    )
    with ExitStack() as cleanup:
        for scene in scenes:
            if scene not in SCENES:
                raise ValueError(scene)
            path = REPO / "web/e2e" / f"zz-paper-pursuit-{scene}.spec.ts"
            with path.open("x") as spec:
                cleanup.callback(path.unlink, missing_ok=True)
                spec.write(source.replace("'SCENE'", repr(scene), 1))
        subprocess.run(
            ["./check", "e2e", "zz-paper-pursuit-", "--project=desktop", "--workers=2"],
            cwd=REPO,
            env=env,
            check=True,
        )


if __name__ == "__main__":
    record(sys.argv[1:] or SCENES)
