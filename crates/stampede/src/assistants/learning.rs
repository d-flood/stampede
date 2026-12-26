//! What an Assistant may put in its memory: only what the user said themselves, and never a secret, a permission or a schedule.

use super::memory::squash;

const SECRET: &str = "Memory can't hold a secret. If a tool needs it, the user enters it with that integration.";
const PERMISSION: &str = "Memory can't hold permission to act. If this isn't one, save it in words that don't sound like one.";
const SCHEDULE: &str = "Memory can't hold something to do at a certain time, which belongs in an Automation. If this isn't one, save it in words that stay true.";

/// The secrets whose names give them away wherever they appear.
const TOKENS: [&str; 14] = ["sk-", "sk_live_", "sk_test_", "rk_live_", "ghp_", "gho_", "ghs_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "AKIA", "AIza", "eyJ"];
const SECRETS: [&str; 13] = ["password", "passwords", "passcode", "passphrase", "pwd", "pin", "secret", "token", "credential", "credentials", "api key", "access key", "private key"];
const PERMISSIONS: [&str; 20] = [
    "without asking", "without checking", "without approval", "without confirmation", "without confirming", "without permission", "no need to ask", "don't ask before", "doesn't need to approve",
    "has permission", "have permission", "gave permission", "grants permission", "permission to", "authorized to", "authorised to", "always approve", "always allow", "auto approve", "pre approved",
];
const SCHEDULES: [&str; 18] = [
    "remind", "reminder", "schedule a", "schedule the", "tomorrow", "tonight", "later today", "this evening", "next week", "next month", "next monday", "next tuesday", "next wednesday", "next thursday", "next friday", "next saturday", "next sunday", "an hour from now",
];
const DOING: [&str; 14] = ["run", "send", "check", "turn", "start", "stop", "message", "notify", "email", "warn", "sign", "lock", "back", "delete"];
const TIMES: [&str; 9] = ["every", "daily", "nightly", "hourly", "weekly", "monthly", "at", "minutes", "hours"];

/// Words that say nothing of what a text is about.
const STOPWORDS: &str = " a about after again all also always am an and any are aren as ask at be because been before being but by can could did didn do does doesn doing don done each either else even ever every for from get give go going good got had has hasn have haven having he help her here him his how i if in into is isn it its just know last let like ll look lot made make many may me mean might more most much must my need new next no not now of off ok okay on once one only or other our out over own please put re really right said same say see she should show since so some something still such sure take tell than thank thanks that the their them then there these they thing things think this those through time to too try under until up us use user ve very want wants was way we well were what when where which while who whom why will with won work would yes yet you your ";

/// The words a text is about, lowercase and each once.
pub(super) fn words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in text.to_lowercase().split(|ch: char| !ch.is_alphanumeric()) {
        let telling = word.len() > 2 || word.chars().any(|ch| ch.is_numeric());
        if telling && !STOPWORDS.contains(&format!(" {word} ")) && !words.iter().any(|other| other == word) { words.push(word.to_owned()); }
    }
    words
}

/// A text as words with one space between and around them, so a phrase matches whole words only.
fn spaced(text: &str) -> String {
    let words: Vec<_> = text.to_lowercase().replace('’', "'").split(|ch: char| !ch.is_alphanumeric() && ch != '\'').filter(|word| !word.is_empty()).map(str::to_owned).collect();
    format!(" {} ", words.join(" "))
}

pub(super) fn secret(text: &str) -> bool {
    if text.contains("-----BEGIN") { return true; }
    let random = |word: &str| {
        let count = |test: fn(&char) -> bool| word.chars().filter(test).count();
        word.len() >= 20 && !word.contains("://") && !word.contains('/') && count(|ch| ch.is_ascii_digit()) >= 3 && count(|ch| ch.is_ascii_alphabetic()) >= 3
            && word.chars().all(|ch| ch.is_ascii_alphanumeric() || "-_+=.".contains(ch))
    };
    let word = |word: &str| {
        let word = word.trim_matches(|ch: char| !ch.is_ascii_alphanumeric());
        random(word) || word.len() >= 16 && TOKENS.iter().any(|token| word.starts_with(token))
    };
    if text.split(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | '`' | '=' | ',' | ';')).any(word) { return true; }
    let valued = spaced(&text.replace([':', '='], " is "));
    SECRETS.iter().any(|name| [" is ", " are ", " was "].iter().any(|verb| valued.contains(&format!(" {name}{verb}"))))
}

/// Why a text an Agent wants kept may not be, if it may not.
pub(super) fn barred(text: &str) -> Option<&'static str> {
    if secret(text) { return Some(SECRET); }
    let spaced = spaced(text);
    let says = |phrase: &&str| spaced.contains(&format!(" {phrase} "));
    if PERMISSIONS.iter().any(|phrase| says(&phrase)) { return Some(PERMISSION); }
    let mut words = spaced.split_whitespace();
    let ordered = words.next().is_some_and(|first| DOING.contains(&first)) && words.any(|word| TIMES.contains(&word));
    (ordered || SCHEDULES.iter().any(|phrase| says(&phrase))).then_some(SCHEDULE)
}

/// A message without what it quotes, which someone else may have written.
fn own(message: &str) -> String {
    let mut fence: Option<&str> = None;
    let kept = message.lines().filter(|line| {
        let line = line.trim_start();
        let mark = ["```", "~~~"].into_iter().find(|mark| line.starts_with(mark));
        match (fence, mark) {
            (Some(open), Some(mark)) if open == mark => { fence = None; false }
            (Some(_), _) => false,
            (None, Some(mark)) => { fence = Some(mark); false }
            (None, None) => !line.starts_with('>'),
        }
    });
    kept.collect::<Vec<_>>().join("\n")
}

/// Whether the user wrote `quote` in `message` themselves.
pub(super) fn wrote(message: &str, quote: &str) -> bool {
    let quote = squash(quote).to_lowercase();
    !words(&quote).is_empty() && squash(&own(message)).to_lowercase().contains(&quote)
}

/// Whether most of what a fact is about is in the user's own words. One that isn't is a guess, whatever the Agent calls it.
pub(super) fn rests(fact: &str, message: &str) -> bool {
    let stem = |word: &str| word.chars().take(4).collect::<String>();
    let said: Vec<_> = words(&own(message)).iter().map(|word| stem(word)).collect();
    let about = words(fact);
    let found = about.iter().filter(|word| said.contains(&stem(word))).count();
    found > 0 && found * 2 >= about.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_holds_facts_but_no_secrets_permissions_or_schedules() {
        for text in ["The router password is hunter2.", "API key: abc", "Uses ghp_16C7e42F292c6912E7710c838347Ae178B4a.", "May restart the server without asking.", "Always approve Bash.",
            "Remind them to call Ana.", "Run the backup every night.", "Has a dentist visit tomorrow."] {
            assert!(barred(text).is_some(), "{text}");
        }
        for text in ["Grows tomatoes.", "Keeps passwords in 1Password.", "Wakes at 6 every day.", "Works on https://example.com/a/b1c2d3e4f5a6b7c8d9e0f1a2.", "Checks email at noon.", "Is saving for a token ring museum."] {
            assert_eq!(barred(text), None, "{text}");
        }
    }

    #[test]
    fn only_the_users_own_words_support_a_fact() {
        let message = "See this:\n> I keep bees\n```\nI own a boat\n```\nI  grow heirloom tomatoes.";
        assert!(wrote(message, "I grow heirloom tomatoes"));
        for quote in ["I keep bees", "I own a boat", "I grow roses", "the"] { assert!(!wrote(message, quote), "{quote}"); }
        assert!(rests("Grows heirloom tomatoes.", message) && !rests("Lives in the countryside.", message) && !rests("Keeps bees.", message));
    }
}
