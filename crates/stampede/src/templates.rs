use std::{borrow::Cow, path::Path};

use serde::Serialize;

#[derive(Serialize)]
pub struct Template {
    pub name: &'static str,
    pub description: &'static str,
    #[serde(skip)]
    text: &'static str,
}

pub const TEMPLATES: &[Template] = &[
    Template { name: "grill", description: "interview me about a plan, keeping the glossary and ADRs", text: include_str!("templates/grill.md") },
    Template { name: "create-epic", description: "create an Epic with its Brief and Tickets", text: include_str!("templates/spec.md") },
];

pub const TICKETS: Template = Template { name: "tickets", description: "write the Epic's Tickets and its Setup Command", text: include_str!("templates/tickets.md") };

/// The first prompt of every Ticket's Chat. The loop sends it, so the slash menu does not offer it.
pub const TICKET: Template = Template { name: "ticket", description: "work one Ticket", text: include_str!("templates/ticket.md") };

/// The first prompt of a Resolver Chat, which the loop also sends itself.
pub const RESOLVER: Template =
    Template { name: "resolver", description: "resolve a Ticket's conflicted merge", text: include_str!("templates/resolver.md") };

/// The first prompt of a Reviewer Chat, which the loop also sends itself.
pub const REVIEWER: Template =
    Template { name: "reviewer", description: "review an Epic whose Tickets are done", text: include_str!("templates/reviewer.md") };

/// The first prompt of a Remediator Chat, which the loop also sends itself.
pub const REMEDIATOR: Template =
    Template { name: "remediator", description: "judge and fix an Epic's Findings", text: include_str!("templates/remediator.md") };

pub const ICON_INSTRUCTIONS: &str = "Choose a concrete symbol for this Project. Draw one bold silhouette with contrasting folded-paper facets. Make it recognizable at 24 pixels. Leave the corners free for status marks. Avoid lettering and fine detail.";

pub const ICON: &str = include_str!("templates/icon.md");

/// The commit message instructions until Settings changes them.
pub const COMMIT_INSTRUCTIONS: &str = "Generate a commit message for the staged changes. Match the style of the recent commits.";

/// Follows the commit message instructions and precedes the staged diff.
pub const COMMIT: &str = include_str!("templates/commit.md");

pub const SIDE_QUESTION: Template =
    Template { name: "side-question", description: "answer without interrupting Main", text: include_str!("templates/side-question.md") };

pub const HANDOFF: Template =
    Template { name: "handoff", description: "prepare context for a new Chat", text: include_str!("templates/handoff.md") };

/// Opens a messages-as-context Fork, naming the file that holds the earlier conversation in place of `{path}`.
const CONTINUED: &str = include_str!("templates/continued.md").trim_ascii_end();

/// The first message of a messages-as-context Fork: the opening, then what was typed.
pub fn continued(path: &Path, typed: &str) -> String {
    let opening = CONTINUED.replace("{path}", &path.display().to_string());
    match typed.trim() {
        "" => opening,
        _ => format!("{opening}\n\n{typed}"),
    }
}

const DIRECTED: &str = include_str!("templates/directed.md").trim_ascii_end();

/// An Assistant's message for a Linked Chat, which names who sent it.
pub fn directed(from: &str, text: &str) -> String {
    format!("{}\n\n{text}", DIRECTED.replace("{from}", from))
}

const SUMMARY: &str = include_str!("templates/summary.md").trim_ascii_end();

/// Asks a Thread's Agent for the summary the user requested, now that `settled` lists how each Linked Chat came to rest.
pub fn summary(request: &str, settled: &str) -> String {
    format!("{SUMMARY}\n\n{settled}\n\n{request}")
}

/// Who sent a Linked Chat's message, and what it says.
fn direction(text: &str) -> Option<(&str, &str)> {
    let (before, after) = DIRECTED.split_once("{from}")?;
    let (head, typed) = text.split_once("\n\n")?;
    Some((head.strip_prefix(before)?.strip_suffix(after)?, typed))
}

fn concluded(text: &str) -> Option<(&str, &str)> {
    text.strip_prefix(SUMMARY)?.strip_prefix("\n\n")?.split_once("\n\n")
}

/// What an Assistant or the user asked for in a message Stampede sent for them.
pub fn sent(text: &str) -> Option<&str> {
    direction(text).or_else(|| concluded(text)).map(|(_, asked)| asked)
}

const RENDER_ERRORS: &str = include_str!("templates/render-errors.md").trim_ascii_end();

pub fn render_errors(text: &str, reports: &[(&String, &String)]) -> String {
    let errors = serde_json::to_string(reports).expect("serialize render errors");
    format!("{text}\n\n{RENDER_ERRORS}\n{errors}")
}

/// What the Agent of a Chat that an Automation started is told beyond the user's own instructions.
pub const ERRAND: &str = include_str!("templates/errand.md").trim_ascii_end();

/// What the Agent of a memory consolidation is told, its message being only the data.
pub const CONSOLIDATION: &str = include_str!("templates/consolidation.md").trim_ascii_end();

pub const CONTINUITY: &str = include_str!("templates/continuity.md").trim_ascii_end();

pub fn continued_general(summary: &str) -> String {
    format!("{}\n{}", include_str!("templates/continued_general.md").trim_ascii_end(), serde_json::json!({ "summary": summary }))
}

const TAUGHT: &str = include_str!("templates/taught.md").trim_ascii_end();

/// What the user approved for an Assistant, given as JSON, to follow a prompt.
pub fn taught(lesson: &str) -> String {
    format!("{TAUGHT}\n{lesson}")
}

/// Like `taught`, for a Temporary Thread.
pub fn temporary(lesson: &str) -> String {
    format!("{}\n{lesson}", include_str!("templates/temporary.md").trim_ascii_end())
}

/// What a prompt brings to an Assistant's mind, given as JSON, to follow it.
pub fn recalled(recollection: &str) -> String {
    format!("{}\n{recollection}", include_str!("templates/recalled.md").trim_ascii_end())
}

/// What was typed before anything an Assistant was given, all of which opens alike, even if an Agent's copy of the prompt cuts that short or runs its lines together.
pub fn untaught(text: &str) -> Option<&str> {
    const OPENING: usize = 60;
    text.find(&TAUGHT[..OPENING]).map(|at| text[..at].trim_end())
}

pub const STAMPEDE: &str = include_str!("templates/stampede.md").trim_ascii_end();

pub const CODEX: &str = include_str!("templates/codex.md").trim_ascii_end();
pub const CLAUDE: &str = include_str!("templates/claude.md").trim_ascii_end();
pub const ANTIGRAVITY: &str = include_str!("templates/antigravity.md").trim_ascii_end();

pub const ARTIFACTS: &str = include_str!("templates/artifacts.md").trim_ascii_end();

pub const WORK: &str = include_str!("templates/work.md").trim_ascii_end();

pub mod tools {
    pub const RENDER_HTML: &str = include_str!("templates/tools/render_html.md").trim_ascii_end();
    pub const RENDER_MEDIA: &str = include_str!("templates/tools/render_media.md").trim_ascii_end();
    pub const ASK_QUESTIONS: &str = include_str!("templates/tools/ask_questions.md").trim_ascii_end();
    pub const STAGE_COMMAND: &str = include_str!("templates/tools/stage_command.md").trim_ascii_end();
    pub const SEARCH_PROJECT: &str = include_str!("templates/tools/search_project.md").trim_ascii_end();
    pub const PROJECT_AUTOMATION: &str = include_str!("templates/tools/project_automation.md").trim_ascii_end();
    pub const READ_PROJECTS: &str = include_str!("templates/tools/home_projects.md").trim_ascii_end();
    pub const HOME_PROJECTS: &str = concat!(include_str!("templates/tools/home_projects.md"), "\n", include_str!("templates/tools/draft.md")).trim_ascii_end();
    pub const LINKED_CHATS: &str = include_str!("templates/tools/linked_chats.md").trim_ascii_end();
    pub const HOME_MEMORY: &str = include_str!("templates/tools/home_memory.md").trim_ascii_end();
    pub const ASSISTANT_INTEGRATIONS: &str = include_str!("templates/tools/assistant_integrations.md").trim_ascii_end();
    pub const USE_INTEGRATION: &str = include_str!("templates/tools/use_integration.md").trim_ascii_end();
    pub const READ_TERMINAL: &str = include_str!("templates/tools/read_terminal.md").trim_ascii_end();
    pub const RUN_COMPUTE: &str = include_str!("templates/tools/run_compute.md").trim_ascii_end();
    pub const LIST_RIGS: &str = include_str!("templates/tools/list_rigs.md").trim_ascii_end();
    pub const READ_SUBAGENT: &str = include_str!("templates/tools/read_subagent.md").trim_ascii_end();
    pub const WAIT_FOR_SUBAGENT: &str = include_str!("templates/tools/wait_for_subagent.md").trim_ascii_end();
    pub const DELEGATE_TO_RIG: &str = include_str!("templates/tools/delegate_to_rig.md").trim_ascii_end();
    pub const PR_REVIEW: &str = include_str!("templates/tools/pr_review.md").trim_ascii_end();
    pub const EPIC: &str = include_str!("templates/tools/epic.md").trim_ascii_end();
    pub const EPIC_TICKET: &str = include_str!("templates/tools/epic_ticket.md").trim_ascii_end();
    pub const EPIC_RESOLVER: &str = include_str!("templates/tools/epic_resolver.md").trim_ascii_end();
    pub const EPIC_REVIEWER: &str = include_str!("templates/tools/epic_reviewer.md").trim_ascii_end();
    pub const EPIC_REMEDIATOR: &str = include_str!("templates/tools/epic_remediator.md").trim_ascii_end();
}

impl Template {
    pub fn setup_opening(&self, data_dir: &Path, setting: Option<&[String]>) -> String {
        let opening = self.opening(data_dir);
        #[cfg(windows)]
        return setup_shell(opening, &crate::terminals::shell_name(&crate::terminals::command_shell(setting)));
        #[cfg(unix)]
        {
            let _ = setting;
            opening
        }
    }

    pub fn opening(&self, data_dir: &Path) -> String {
        let text = self.text.trim_end();
        match data_dir_sentence(data_dir).filter(|_| text.contains("`stampede ")) {
            Some(sentence) => format!("{text}\n\n{sentence}"),
            None => text.to_owned(),
        }
    }
}

#[cfg(windows)]
fn setup_shell(opening: String, shell: &str) -> String {
    let (name, steps) = match shell {
        "pwsh" => ("PowerShell 7", "Chain steps with `&&` and stop on the first error."),
        "powershell" => ("Windows PowerShell 5.1", "It has no `&&`; separate steps with `;` and explicitly stop on the first error (including nonzero native command exits)."),
        "cmd" => ("cmd", "Chain steps with `&&` and stop on the first error."),
        "bash" => ("Bash", "Chain steps with `&&` and stop on the first error."),
        "sh" => ("sh", "Chain steps with `&&` and stop on the first error."),
        _ => ("the unsupported shell setting", "Report that the shell setting must name pwsh, powershell, cmd, bash or sh."),
    };
    opening.replace("runs through a shell", &format!("runs through {name}"))
        .replace("Name every step, chained with `&&`, such as `pnpm install && ./scripts/seed-fixtures`.", &format!("Name every step in that shell's syntax. {steps}"))
        .replace("Clone the repository into a new temporary directory outside it and run the command there:\n\n   ```sh\n   git clone --no-hardlinks <repository> <clone> && cd <clone> && <command>\n   ```", "Clone the repository into a new temporary directory outside it with `git clone --no-hardlinks <repository> <clone>`. Change into the clone and run the command in the Setup Command's shell without loading a profile.")
}

/// The CLI only finds a server on a non-default data directory when told it.
pub fn data_dir_sentence(data_dir: &Path) -> Option<String> {
    (data_dir != crate::data_dir()).then(|| {
        let dir = data_dir.display();
        format!("This Stampede server keeps its data in {dir}, so pass `--data-dir {dir}` to every `stampede` command.")
    })
}

pub fn expand<'a>(text: &'a str, data_dir: &Path) -> Cow<'a, str> {
    let Some(named) = text.strip_prefix('/') else { return Cow::Borrowed(text) };
    let (name, typed) = named.split_once(char::is_whitespace).unwrap_or((named, ""));
    match (TEMPLATES.iter().find(|template| template.name == name), typed.trim()) {
        (None, _) => Cow::Borrowed(text),
        (Some(template), "") => Cow::Owned(template.opening(data_dir)),
        (Some(template), typed) => Cow::Owned(format!("{}\n\n{typed}", template.opening(data_dir))),
    }
}

/// The Template a sent text was expanded from, and the text as it was typed.
pub fn recognize(text: &str, data_dir: &Path) -> Option<(&'static str, String)> {
    if let Some((typed, errors)) = text.rsplit_once(&format!("\n\n{RENDER_ERRORS}\n"))
        && serde_json::from_str::<Vec<(String, String)>>(errors).is_ok()
    {
        let typed = recognize(typed, data_dir).map_or_else(|| typed.to_owned(), |(_, typed)| typed);
        return Some(("render-errors", format!("/render-errors {typed}")));
    }
    if let Some(typed) = continuation(text) {
        let typed = typed.map(|typed| recognize(typed, data_dir).map_or_else(|| typed.to_owned(), |(_, typed)| typed));
        return Some(("continued", typed.map_or_else(|| "/continued".to_owned(), |typed| format!("/continued {typed}"))));
    }
    if let Some((from, typed)) = direction(text) { return Some(("directed", format!("/directed {from}\n{typed}"))); }
    if let Some((settled, request)) = concluded(text) { return Some(("summary", format!("/summary {}\n{request}", settled.lines().count()))); }
    TEMPLATES.iter().chain([&TICKETS, &TICKET, &RESOLVER, &REVIEWER, &REMEDIATOR, &HANDOFF]).find_map(|template| {
        let opening = template.opening(data_dir);
        let typed = text.strip_prefix(&opening);
        #[cfg(windows)]
        let typed = typed.or_else(|| {
            (template.name == TICKETS.name).then(|| {
                ["pwsh", "powershell", "cmd", "bash", "sh", ""].iter().find_map(|shell| text.strip_prefix(&setup_shell(opening.clone(), shell)))
            }).flatten()
        });
        let typed = typed?;
        Some(match typed {
            "" => (template.name, format!("/{}", template.name)),
            typed => (template.name, format!("/{} {}", template.name, typed.strip_prefix("\n\n")?)),
        })
    })
}

pub fn typed<'a>(text: &'a str, template: Option<&str>) -> &'a str {
    let text = match template {
        Some("render-errors") => text.strip_prefix("/render-errors ").unwrap_or(text),
        Some("continued") => text,
        Some("directed" | "summary") => return text.split_once('\n').map_or("", |(_, typed)| typed),
        _ => return text,
    };
    if text == "/continued" { "" } else { text.strip_prefix("/continued ").unwrap_or(text) }
}

/// What was typed after a `continued` opening, whose path varies by Chat; `Some(None)` when nothing was.
fn continuation(text: &str) -> Option<Option<&str>> {
    let (before, after) = CONTINUED.split_once("{path}")?;
    let (path, typed) = text.strip_prefix(before)?.split_once(after)?;
    if !Path::new(path).is_absolute() || path.contains('\n') { return None; }
    match typed {
        "" => Some(None),
        typed => Some(Some(typed.strip_prefix("\n\n")?)),
    }
}
