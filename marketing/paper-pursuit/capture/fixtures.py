import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
EXAMPLE = HERE.parent / "example"


def write(directory, clip):
    init = [
        {"stdin": {"type": "control_request", "request_id": "init", "request": {"subtype": "initialize"}}},
        {
            "stdout": {
                "type": "control_response",
                "response": {
                    "subtype": "success",
                    "request_id": "init",
                    "response": {"models": [], "commands": []},
                },
            }
        },
        {
            "stdin": {
                "type": "user",
                "message": {"role": "user", "content": "Build a bedtime app with a moon."},
                "parent_tool_use_id": None,
            }
        },
        {"stdout": {"type": "system", "subtype": "init", "session_id": "artifact-session"}},
    ]
    done = {"stdout": {"type": "result", "subtype": "success"}}

    def save(filename):
        rows.extend([done, init[2]])
        (directory / filename).write_text("".join(json.dumps(row) + "\n" for row in rows))
        rows.clear()
        rows.extend(init)

    rows = init.copy()

    def say(txt, index):
        def stream(typ, **k):
            rows.append(
                {
                    "stdout": {
                        "type": "stream_event",
                        "event": dict(type=typ, **k),
                        "session_id": "artifact-session",
                        "parent_tool_use_id": None,
                    }
                }
            )

        stream("message_start", message={"id": index, "role": "assistant", "content": []})
        stream("content_block_start", index=0, content_block={"type": "text", "text": ""})
        for i, word in enumerate(txt.split(" ")):
            stream(
                "content_block_delta",
                index=0,
                delta={"type": "text_delta", "text": (" " if i else "") + word},
            )
            rows.append({"sleep": 0.058})
        stream("content_block_stop", index=0)
        stream("message_stop")
        rows.append(
            {
                "stdout": {
                    "type": "assistant",
                    "message": {"id": index, "role": "assistant", "content": [{"type": "text", "text": txt}]},
                }
            }
        )

    def tool(id, name, args):
        rows.append(
            {
                "stdout": {
                    "type": "assistant",
                    "message": {
                        "id": "m-" + id,
                        "content": [
                            {
                                "type": "tool_use",
                                "id": id,
                                "name": "mcp__stampede_chat__" + name,
                                "input": args,
                            }
                        ],
                    },
                }
            }
        )

    def result(id, content):
        rows.append(
            {
                "stdout": {
                    "type": "user",
                    "message": {
                        "content": [
                            {"type": "tool_result", "tool_use_id": id, "content": content, "is_error": False}
                        ]
                    },
                }
            }
        )

    ask = {
        "questions": [
            {
                "id": "motion",
                "header": "Motion",
                "question": "How should the **moon** move?",
                "type": "single",
                "options": [
                    {"id": "rock", "label": "Rock gently", "description": "Sway from side to side."},
                    {"id": "rise", "label": "Rise slowly", "description": "Climb above the trees."},
                ],
            }
        ]
    }
    say("I can animate the moon and add a **sleep timer**.", "hello")
    tool("rich-questions", "ask_questions", ask)
    rows.append({"ask": ask})
    rows.append({"sleep": 0.42})
    say("Here’s the **rocking moon** in motion.", "preview")
    tool("clip", "render_media", {"title": "Moon animation", "path": str(clip)})
    result("clip", "ASSET-STRING")
    rows.append({"sleep": 4.9})
    say("Try the **timer** before I add it.", "timer")
    tool("dial", "render_html", {"title": "Sleep timer", "html": (EXAMPLE / "timer.html").read_text()})
    result("dial", "Rendered")

    save("template")
    say("I’ll make a **bedtime preview** with a rocking moon and a sky full of stars.", "m1")
    rows.extend(
        [
            {"sleep": 6},
            {"sleep": 1.3},
            {
                "file": {
                    "path": ".stampede/artifacts/bedtime/index.html",
                    "text": (EXAMPLE / "mockups.html").read_text(),
                }
            },
            {"sleep": 1.6},
        ]
    )
    say("**Bedtime** is ready. Pick a sky and save a name.", "m3")
    save("split.jsonl")
    say("The **15-minute timer** is ready.", "timer")
    rows.append({"sleep": 0.8})
    rows.append(
        {
            "file": {
                "path": ".stampede/artifacts/mockups/index.html",
                "text": (EXAMPLE / "mockups.html").read_text(),
            }
        }
    )
    say("I made two **mockups**. Pick one and save your design.", "ready")
    rows.extend(
        [
            done,
            init[2],
            {"sleep": 0.65},
            {"run": ["python3", str(HERE / "agent.py"), "1.2", str(directory)]},
            {"sleep": 0.15},
        ]
    )
    n = len(rows)
    say("test", "m8")
    rows[n + 2] = {"stdout_file": str(directory / "result.json")}
    rows[-1] = {"stdout_file": str(directory / "answer.json")}
    rows.extend(
        [done, init[2], {"sleep": 0.82}, {"run": ["python3", str(HERE / "agent.py"), "2.4", str(directory)]}]
    )
    say("Slowed the moon to **2.4 seconds** per swing. The sleep timer is unchanged.", "slower")
    save("design.jsonl")
