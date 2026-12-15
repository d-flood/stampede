import json
import sys
from pathlib import Path

r = Path(sys.argv[2])
example = Path(__file__).resolve().parents[1] / "example"
d = json.loads(next(Path(".stampede/artifacts/mockups.state").glob("*.json")).read_text())["1"]["selection"]
(r / "state.json").write_text(json.dumps(d))
app = (
    (example / "ready.html")
    .read_text()
    .replace("SCENE", d["design"])
    .replace("CHILD", "Leo")
    .replace("FIREFLIES", "35" if d["fireflies"] else "0")
    .replace("PERIOD", sys.argv[1])
)
if sys.argv[1] == "1.2":
    Path("index.html").write_text(
        app
        + """<script type="module">import {moon} from "./moon.js"; document.querySelector("svg").style.animationDuration=moon.period+"s"</script>"""
    )
p = Path("moon.js")
p.write_text((example / "moon.js").read_text().replace("period: 0,", f"period: {sys.argv[1]},"))
msg = f"I built the **{d['design']}** design" + (" with **fireflies**." if d["fireflies"] else ".")
(r / "result.json").write_text(
    json.dumps(
        {
            "type": "stream_event",
            "event": {
                "type": "content_block_delta",
                "index": 0,
                "delta": {"type": "text_delta", "text": msg},
            },
            "session_id": "artifact-session",
            "parent_tool_use_id": None,
        }
    )
)
(r / "answer.json").write_text(
    json.dumps(
        {
            "type": "assistant",
            "message": {"id": "m8", "role": "assistant", "content": [{"type": "text", "text": msg}]},
        }
    )
)
