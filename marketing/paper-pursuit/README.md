# Paper Pursuit

Stampede’s 78-second launch film. The build records the current UI, renders the paper dinosaur and devices on the CPU, and mixes the 75-second Suno take of *Paper Pursuit* with synthesized effects. The master is a 1080 × 1350 MP4 at 24 fps with stereo audio.

## Approved cuts

Commit `b821049` builds both cuts. The private archive `.stampede/videos/paper-pursuit/Paper-Pursuit-b821049.zip` holds the two masters, posters, inputs and shared UI recordings. To restore them, unpack it into an empty `.stampede/videos/paper-pursuit/` in a checkout of that commit. The MP4s are ready to play.

| Cut | Opening | Rebuild from the archived recordings |
| --- | --- | --- |
| Original | What if your IDE had legs? | `./marketing/paper-pursuit/build --reuse-captures` |
| Developer, with the built-in fridge display | Under 10 MB idle. Ready 24/7. | `./marketing/paper-pursuit/build --developer --reuse-captures` |

## Refresh the film

If you restored the archived recordings from `b821049`, run `python3 marketing/paper-pursuit/record.py controls` before using `--reuse-captures` on the current branch. This records the interactive night sky.

Run from the repository root on Linux with the usual `./check e2e` prerequisites. The renderer also uses G++ with C++17, Python 3, NumPy, Pillow, Pycairo, PyGObject, librsvg, the Inter and Inter Display OTF fonts, and FFmpeg with libx264. On Ubuntu, install the additional packages with the command below.

```sh
sudo apt install g++ python3-numpy python3-pil python3-cairo python3-gi gir1.2-rsvg-2.0 fonts-inter ffmpeg
```

On a fresh checkout, unpack the private `Paper-Pursuit-inputs.zip` archive into `.stampede/videos/paper-pursuit/`. Keep a backup of this archive outside the checkout. The build checks the hashes of both inputs before recording.

```text
.stampede/videos/paper-pursuit/
  inputs/
    Paper-Pursuit-75.mp3
    moon.webm
```

```sh
./marketing/paper-pursuit/build
```

Open `.stampede/videos/paper-pursuit/Stampede-Paper-Pursuit.mp4`. The matching JPEG is the poster. For an edit using the last successful recordings, run `./marketing/paper-pursuit/build --reuse-captures`. Both commands reuse unchanged animation shots. Removing only the `build/` directory under `.stampede/videos/paper-pursuit/` clears generated files and recordings.

## Developer cut

Run `./marketing/paper-pursuit/build --developer --reuse-captures` to make `Stampede-Paper-Pursuit-Developer.mp4` and its poster from the same recordings. Omit `--reuse-captures` to record again. This cut keeps its rendered shots in `build-developer/` and leaves the original film intact.

The opening figure refers to the resident memory of an empty Linux Host with no clients connected. To check it on a release build, run `./check rust --release --test integration memory::an_empty_host_releases_memory_on_startup_and_after_disconnect -- --ignored --nocapture`.

## Editing guide

- `record.py` installs temporary specs under `web/e2e/`, runs them through `./check e2e`, then removes them. `capture/scenes.ts` sets the viewports and records timestamped frames and interaction markers.
- `capture/` scripts the agent replies and simulates a paired browser. The app, the Artifact form, the localhost preview, the terminal and Git run in isolated test projects. The test checks that the saved Forest design and fireflies reach the demo agent, and that the phone commits the change to `moon.js`.
- `example/` contains Nightlight, the interactive sky and the two mockups. The controls recording toggles stars and aurora, then raises the moonlight from 25% to 95%.
- `film.py` maps shot times to interaction markers. `recordings.py` selects frames and draws tap cues. The laptop camera follows the full recording. Each keyframe gives time, visible width and center coordinates in CSS pixels, then yaw and pitch in radians. Check the framing and highlights after layout changes, especially the browser selector at 44 seconds.
- `studio/` holds the model, camera, lighting and rasterizer. `texture.py` makes the paper fibers. `render.py` assembles one-second shots and supersamples fast motion.
- `foley.py` places steps, creases, typing and phone taps. A beat is half a second. `audio.py` mixes and limits the soundtrack, adds the closing reverb tail and checks the frame count before replacing the master.

## Website dinosaurs

`python3 marketing/paper-pursuit/sprites.py` renders the walk cycles in `site/img/` from the same model. Each `dino-*` sheet is a 4 × 4 grid of 16 transparent frames, with `lead` the large one for the home page. The `still-*` images are single frames.

## Publishing

Use a dedicated GitHub release so the installer links to the latest software release keep working. After review, the first publication can use the following command from the repository root. It publishes only the film and poster.

```sh
media=.stampede/videos/paper-pursuit
gh release create media --repo d-flood/stampede --latest=false \
  --title 'Stampede films' --notes 'Paper Pursuit · 1 min 18 s' \
  "$media/Stampede-Paper-Pursuit.mp4" "$media/Stampede-Paper-Pursuit.jpg"
```

After uploading and verifying both assets, place this link below the project description in the main README.

```markdown
[![Watch Paper Pursuit, the Stampede launch film (1:18)](https://github.com/d-flood/stampede/releases/download/media/Stampede-Paper-Pursuit.jpg)](https://github.com/d-flood/stampede/releases/download/media/Stampede-Paper-Pursuit.mp4)
```
