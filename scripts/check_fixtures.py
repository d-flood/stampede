import json
from pathlib import Path
import subprocess
import sys
import uuid

root = Path(sys.argv[1])
repository = Path(__file__).resolve().parents[1]
chats = repository / "crates/stampede/tests/fixtures/chats"
alpha = root / "projects/alpha"
for folder in (alpha / "ignored", alpha / ".stampede", root / "projects/beta", root / "data"):
    folder.mkdir(parents=True)


def write(path, contents):
    path.write_bytes(contents.encode("utf-8"))


write(alpha / "README.md", "# alpha\n")
write(alpha / "greeting.ts", 'export const greeting = "hello";\n')
write(alpha / ".gitignore", "ignored/\n")
write(alpha / ".stampede/cloud-setup.toml", 'run = "true"\n')
forms = ("desktop", "pixel")
for form in forms:
    write(alpha / f"{form}.txt", "one\ntwo\nthree\n")
    write(alpha / "ignored" / f"{form}.txt", "initial ignored contents\n")
    (alpha / f"empty-{form}.ts").touch()

git = ["git", "-C", str(alpha), "-c", "init.defaultBranch=main", "-c", "user.name=stampede",
       "-c", "user.email=e2e@stampede.invalid", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"]
for args in (["init", "-q"], ["add", "."], ["commit", "-qm", "Initial commit"]):
    subprocess.run(git + args, check=True)

write(root / "sprite.json", '{"organization":"test-org"}\n')
threads = json.loads((chats / "codex/threads.recorded.json").read_text(encoding="utf-8"))
listed = []
for form in forms:
    for thread in threads:
        if thread["cwd"] != "/tmp/stampede-chat":
            continue
        thread = dict(thread, cwd=str(root / "projects" / f"sessions-{form}"))
        if form == "pixel":
            thread["id"] = thread["sessionId"] = str(uuid.uuid5(uuid.NAMESPACE_URL, thread["id"]))
        listed.append(thread)
write(root / "codex-threads.json", json.dumps(listed, ensure_ascii=False))

config = ['fly_organization = "test-org"', f"roots = [{json.dumps(str(root / 'projects'), ensure_ascii=False)}]"]
claude = {"CLAUDE_CONFIG_DIR": root / "claude"}
codex = {"CODEX_HOME": root / "codex"}


def rig(name, agent, fixture, env, shortcut=None):
    variables = {"STAMPEDE_FAKE_FIXTURE": fixture, **env}
    values = ", ".join(f"{key} = {json.dumps(str(value), ensure_ascii=False)}" for key, value in variables.items())
    config.extend(["", "[[rig]]", f'name = "{name}"', f'agent = "{agent}"', f"env = {{ {values} }}"])
    if shortcut:
        config.append(f'shortcut = "{shortcut}"')


rig("Fake Claude", "claude-code", "simple-turn", claude, shortcut="c")
rig("Fake Claude (steer)", "claude-code", "steer-queue-interrupt", {})
rig("Fake Codex", "codex", "simple-turn", {"STAMPEDE_FAKE_THREADS": root / "codex-threads.json", **codex})
for name, fixture in (("Tools", "tools"), ("Workflow", "workflow"), ("Edits", "edits"), ("Artifact", "artifact")):
    rig(f"Fake Claude {name}", "claude-code", fixture, claude)
rig("Fake Codex Edits", "codex", "edits", codex)
rig("Claude Approval", "claude-code", "approval", claude)
approval = "approval"
if sys.platform == "win32":
    approval = root / "codex-approval.jsonl"
    recorded = (chats / "codex/approval.recorded.jsonl").read_text(encoding="utf-8")
    unix = "mkdir -p out && touch out/approved.txt"
    windows = "New-Item -ItemType Directory out; New-Item out/approved.txt"
    write(approval, recorded.replace(f"/usr/bin/zsh -lc '{unix}'", windows).replace(unix, windows))
rig("Codex Approval", "codex", approval, codex)
for form in forms:
    for name, folder, fixture in (
        ("Gated", "gated", chats / "claude-code/verdict.synthetic.jsonl"),
        ("Subagent", "subagent", "subagents"),
        ("Forked", "forked", chats / "claude-code/forked-skill.synthetic.jsonl"),
    ):
        gates = root / f"{folder}-{form}"
        gates.mkdir()
        rig(f"Fake Claude {name} {form}", "claude-code", fixture, {"STAMPEDE_FAKE_GATES": gates, **claude})
    rig(f"Fake Codex Subagent {form}", "codex", "subagents", codex)
    for name, agent in (("claude", "claude-code"), ("codex", "codex")):
        gates = root / f"activity-{name}-{form}"
        gates.mkdir()
        rig(f"Activity {name} {form}", agent, gates / "tools.jsonl", {"STAMPEDE_FAKE_GATES": gates, **claude, **codex})

for name, fixture in (("Claude Questions", "questions"), ("Fake Claude Verdict", "verdict"),
                      ("Fake Reviewer", "reviewer"), ("Fake Remediator", "remediator")):
    rig(name, "claude-code", chats / f"claude-code/{fixture}.synthetic.jsonl", claude)
rig("Codex Questions", "codex", "questions", codex)
rig("Claude Rewind", "claude-code", chats / "claude-code/rewind.synthetic.jsonl", claude)
rig("Codex Rewind", "codex", chats / "codex/rewind.synthetic.jsonl", codex)
for agent in ("claude-code", "codex"):
    rig(f"Rich {agent} Questions", agent, chats / f"{agent}/rich-questions.synthetic.jsonl", {**claude, **codex})

write(root / "config.toml", "\n".join(config) + "\n")
