//! Composer assistance: deterministic local spell-fix for the draft and "Next" suggestion
//! heuristics. Pure functions; the composer owns state, debounce and the gateway RPC.
use super::Msg;
use serde_json::Value;

/// Common typos → corrections. Keys are lowercase; values keep lowercase (case is restored from
/// the original token). Multi-word values are allowed ("alot" → "a lot").
const TYPOS: &[(&str, &str)] = &[
    ("adress", "address"),
    ("adn", "and"),
    ("agressive", "aggressive"),
    ("alot", "a lot"),
    ("arguement", "argument"),
    ("arguements", "arguments"),
    ("becuase", "because"),
    ("begining", "beginning"),
    ("beleive", "believe"),
    ("calender", "calendar"),
    ("cant", "can't"),
    ("catagory", "category"),
    ("comit", "commit"),
    ("comming", "coming"),
    ("commited", "committed"),
    ("compnent", "component"),
    ("compnents", "components"),
    ("consistant", "consistent"),
    ("definately", "definitely"),
    ("definate", "definite"),
    ("dependancy", "dependency"),
    ("depedency", "dependency"),
    ("desparate", "desperate"),
    ("diffrent", "different"),
    ("documant", "document"),
    ("documnet", "document"),
    ("dont", "don't"),
    ("enviroment", "environment"),
    ("enviornment", "environment"),
    ("exmaple", "example"),
    ("exmple", "example"),
    ("existance", "existence"),
    ("familar", "familiar"),
    ("finaly", "finally"),
    ("foriegn", "foreign"),
    ("freind", "friend"),
    ("fucntion", "function"),
    ("fucntions", "functions"),
    ("goverment", "government"),
    ("happend", "happened"),
    ("hte", "the"),
    ("imlement", "implement"),
    ("implment", "implement"),
    ("immediatly", "immediately"),
    ("independant", "independent"),
    ("interupt", "interrupt"),
    ("ive", "I've"),
    ("knowlege", "knowledge"),
    ("lenght", "length"),
    ("libary", "library"),
    ("maintainance", "maintenance"),
    ("managment", "management"),
    ("mispell", "misspell"),
    ("neccessary", "necessary"),
    ("necesary", "necessary"),
    ("noticable", "noticeable"),
    ("occassion", "occasion"),
    ("occured", "occurred"),
    ("paramter", "parameter"),
    ("paramters", "parameters"),
    ("posession", "possession"),
    ("prefered", "preferred"),
    ("priviledge", "privilege"),
    ("proffesional", "professional"),
    ("recieve", "receive"),
    ("recieved", "received"),
    ("reccomend", "recommend"),
    ("refrence", "reference"),
    ("remeber", "remember"),
    ("reponse", "response"),
    ("resposne", "response"),
    ("retun", "return"),
    ("seperate", "separate"),
    ("similiar", "similar"),
    ("sucess", "success"),
    ("sucessful", "successful"),
    ("succesful", "successful"),
    ("successfull", "successful"),
    ("taht", "that"),
    ("teh", "the"),
    ("thier", "their"),
    ("tihs", "this"),
    ("tommorow", "tomorrow"),
    ("truely", "truly"),
    ("tset", "test"),
    ("tsets", "tests"),
    ("untill", "until"),
    ("unfortunatly", "unfortunately"),
    ("wich", "which"),
    ("wierd", "weird"),
    ("wont", "won't"),
    ("writting", "writing"),
    ("wrold", "world"),
    ("wrok", "work"),
];

/// Words the local pass treats as already correct. Includes common English plus the technical
/// words this app's drafts use, so short edit-distance fixes don't mangle them.
const WORDS: &[&str] = &[
    "about",
    "above",
    "accept",
    "accepted",
    "access",
    "across",
    "action",
    "actions",
    "active",
    "activity",
    "actually",
    "address",
    "after",
    "again",
    "against",
    "agent",
    "agents",
    "alert",
    "already",
    "also",
    "always",
    "among",
    "android",
    "another",
    "answer",
    "anything",
    "api",
    "app",
    "append",
    "apply",
    "apps",
    "archive",
    "argument",
    "arguments",
    "around",
    "array",
    "ask",
    "asked",
    "async",
    "available",
    "await",
    "back",
    "backend",
    "backup",
    "base",
    "based",
    "basic",
    "because",
    "become",
    "been",
    "before",
    "begin",
    "behind",
    "being",
    "below",
    "best",
    "better",
    "between",
    "binary",
    "block",
    "body",
    "bool",
    "both",
    "branch",
    "break",
    "broadcast",
    "build",
    "building",
    "built",
    "button",
    "bytes",
    "cache",
    "call",
    "called",
    "can",
    "cannot",
    "card",
    "cargo",
    "case",
    "cause",
    "center",
    "certain",
    "change",
    "changed",
    "changes",
    "check",
    "checked",
    "child",
    "choose",
    "claim",
    "clean",
    "clear",
    "click",
    "client",
    "clippy",
    "close",
    "closed",
    "code",
    "coding",
    "color",
    "column",
    "columns",
    "command",
    "commands",
    "comment",
    "commit",
    "commits",
    "common",
    "complete",
    "completed",
    "component",
    "components",
    "composer",
    "config",
    "confirm",
    "connect",
    "connected",
    "connection",
    "console",
    "continue",
    "control",
    "copy",
    "correct",
    "could",
    "count",
    "crate",
    "create",
    "created",
    "current",
    "cursor",
    "data",
    "database",
    "date",
    "debug",
    "decide",
    "default",
    "define",
    "delay",
    "delete",
    "deleted",
    "deliver",
    "demo",
    "depend",
    "dependencies",
    "dependency",
    "describe",
    "description",
    "design",
    "desktop",
    "detail",
    "details",
    "detect",
    "device",
    "devices",
    "dialog",
    "diff",
    "different",
    "directory",
    "disable",
    "disabled",
    "display",
    "done",
    "double",
    "download",
    "draft",
    "draw",
    "driver",
    "drop",
    "each",
    "early",
    "edit",
    "editor",
    "egui",
    "either",
    "element",
    "else",
    "email",
    "empty",
    "enable",
    "enabled",
    "encode",
    "end",
    "enter",
    "entry",
    "enum",
    "environment",
    "equal",
    "error",
    "errors",
    "escape",
    "even",
    "event",
    "events",
    "ever",
    "every",
    "example",
    "examples",
    "except",
    "exit",
    "expect",
    "expected",
    "explain",
    "export",
    "extra",
    "failed",
    "failure",
    "false",
    "fast",
    "feature",
    "fetch",
    "field",
    "fields",
    "file",
    "files",
    "final",
    "find",
    "first",
    "fix",
    "fixed",
    "flag",
    "flags",
    "float",
    "flush",
    "focus",
    "folder",
    "follow",
    "following",
    "font",
    "form",
    "format",
    "found",
    "frame",
    "from",
    "front",
    "full",
    "function",
    "functions",
    "gateway",
    "general",
    "generate",
    "get",
    "give",
    "given",
    "good",
    "graph",
    "great",
    "grid",
    "group",
    "handle",
    "happen",
    "has",
    "have",
    "header",
    "height",
    "hello",
    "help",
    "here",
    "hermes",
    "hidden",
    "high",
    "history",
    "home",
    "hook",
    "host",
    "hour",
    "hover",
    "http",
    "https",
    "icon",
    "icons",
    "idea",
    "image",
    "images",
    "implement",
    "import",
    "include",
    "index",
    "info",
    "input",
    "insert",
    "install",
    "instead",
    "integer",
    "into",
    "invalid",
    "issue",
    "item",
    "items",
    "json",
    "just",
    "keep",
    "key",
    "keys",
    "kind",
    "know",
    "label",
    "labels",
    "language",
    "last",
    "later",
    "latest",
    "layout",
    "lazy",
    "learn",
    "least",
    "left",
    "length",
    "less",
    "let",
    "level",
    "library",
    "like",
    "line",
    "lines",
    "link",
    "linux",
    "list",
    "listen",
    "live",
    "load",
    "local",
    "lock",
    "log",
    "login",
    "long",
    "look",
    "loop",
    "low",
    "lower",
    "mac",
    "macos",
    "main",
    "make",
    "manage",
    "many",
    "map",
    "mark",
    "markdown",
    "match",
    "maybe",
    "mean",
    "media",
    "menu",
    "merge",
    "message",
    "messages",
    "method",
    "methods",
    "middle",
    "min",
    "missing",
    "mobile",
    "mode",
    "model",
    "models",
    "modify",
    "module",
    "modules",
    "more",
    "most",
    "move",
    "much",
    "multiple",
    "mut",
    "must",
    "name",
    "named",
    "names",
    "native",
    "need",
    "needs",
    "network",
    "never",
    "new",
    "next",
    "node",
    "none",
    "normal",
    "note",
    "notes",
    "nothing",
    "notice",
    "now",
    "number",
    "object",
    "off",
    "offer",
    "offset",
    "often",
    "ok",
    "okay",
    "old",
    "once",
    "one",
    "only",
    "open",
    "option",
    "options",
    "order",
    "other",
    "output",
    "over",
    "override",
    "own",
    "page",
    "pages",
    "paint",
    "panel",
    "panic",
    "parameter",
    "parameters",
    "parse",
    "parser",
    "path",
    "paths",
    "pause",
    "people",
    "phone",
    "pick",
    "pixel",
    "place",
    "plan",
    "please",
    "point",
    "poll",
    "popup",
    "position",
    "possible",
    "prefer",
    "press",
    "preview",
    "print",
    "private",
    "problem",
    "process",
    "profile",
    "project",
    "prompt",
    "proper",
    "provide",
    "pub",
    "public",
    "pull",
    "push",
    "query",
    "quick",
    "quit",
    "range",
    "read",
    "ready",
    "real",
    "reason",
    "receive",
    "record",
    "ref",
    "refresh",
    "release",
    "reload",
    "remove",
    "render",
    "repeat",
    "replace",
    "reply",
    "report",
    "request",
    "requests",
    "require",
    "reset",
    "response",
    "rest",
    "result",
    "results",
    "return",
    "right",
    "room",
    "root",
    "round",
    "row",
    "rows",
    "rpc",
    "rule",
    "rules",
    "run",
    "running",
    "rust",
    "safe",
    "same",
    "save",
    "scale",
    "scan",
    "schedule",
    "screen",
    "scroll",
    "scrcpy",
    "search",
    "second",
    "section",
    "see",
    "select",
    "selected",
    "send",
    "sent",
    "server",
    "session",
    "sessions",
    "set",
    "setting",
    "settings",
    "setup",
    "share",
    "shell",
    "short",
    "should",
    "show",
    "side",
    "simple",
    "since",
    "size",
    "skill",
    "skills",
    "skip",
    "small",
    "some",
    "something",
    "soon",
    "sort",
    "source",
    "space",
    "spacing",
    "spell",
    "split",
    "sql",
    "stack",
    "start",
    "started",
    "state",
    "status",
    "step",
    "steps",
    "still",
    "stop",
    "store",
    "string",
    "struct",
    "style",
    "submit",
    "success",
    "such",
    "suggest",
    "summary",
    "support",
    "sure",
    "switch",
    "sync",
    "system",
    "table",
    "tag",
    "tags",
    "take",
    "target",
    "task",
    "tasks",
    "telemetry",
    "tell",
    "term",
    "terminal",
    "test",
    "tests",
    "text",
    "than",
    "that",
    "the",
    "their",
    "them",
    "theme",
    "then",
    "there",
    "these",
    "they",
    "thing",
    "think",
    "this",
    "those",
    "though",
    "three",
    "through",
    "time",
    "title",
    "today",
    "todo",
    "toggle",
    "token",
    "tokens",
    "too",
    "tool",
    "tools",
    "top",
    "total",
    "touch",
    "true",
    "try",
    "turn",
    "two",
    "type",
    "types",
    "ui",
    "unable",
    "under",
    "undo",
    "unit",
    "unknown",
    "until",
    "update",
    "updated",
    "upgrade",
    "upload",
    "url",
    "urls",
    "use",
    "used",
    "user",
    "users",
    "uses",
    "using",
    "value",
    "values",
    "vec",
    "version",
    "view",
    "voice",
    "wait",
    "want",
    "warning",
    "was",
    "watch",
    "way",
    "web",
    "week",
    "well",
    "were",
    "what",
    "when",
    "where",
    "whether",
    "which",
    "while",
    "who",
    "whole",
    "why",
    "width",
    "will",
    "window",
    "windows",
    "with",
    "within",
    "without",
    "word",
    "words",
    "work",
    "working",
    "works",
    "would",
    "write",
    "writing",
    "written",
    "wrong",
    "yes",
    "yet",
    "you",
    "your",
    "zero",
    "www",
    "toml",
    "yaml",
    "png",
    "jpg",
    "jpeg",
    "webp",
    "svg",
];

fn in_words(lower: &str) -> bool {
    WORDS.contains(&lower)
}

fn typo_lookup(lower: &str) -> Option<&'static str> {
    TYPOS.iter().find(|(k, _)| *k == lower).map(|(_, v)| *v)
}

/// Levenshtein distance ≤ 1 (substitution, insertion, deletion). Early-exits at 2.
fn within_one_edit(a: &str, b: &str) -> bool {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (la, lb) = (a.len(), b.len());
    if la.abs_diff(lb) > 1 {
        return false;
    }
    if la == lb {
        let diffs = a.iter().zip(&b).filter(|(x, y)| x != y).count();
        return diffs <= 1;
    }
    // Lengths differ by exactly one: the longer must contain the shorter plus one char.
    let (long, short) = if la > lb { (&a, &b) } else { (&b, &a) };
    let mut i = 0;
    let mut j = 0;
    let mut skipped = false;
    while i < long.len() && j < short.len() {
        if long[i] == short[j] {
            i += 1;
            j += 1;
        } else if skipped {
            return false;
        } else {
            skipped = true;
            i += 1;
        }
    }
    true
}

fn preserve_case(orig: &str, repl: &str) -> String {
    let chars: Vec<char> = orig.chars().collect();
    if chars.len() > 1 && chars.iter().all(|c| c.is_uppercase()) {
        return repl.to_uppercase();
    }
    if chars.first().is_some_and(|c| c.is_uppercase())
        && chars.iter().skip(1).all(|c| !c.is_uppercase())
    {
        let mut it = repl.chars();
        return match it.next() {
            Some(f) => f.to_uppercase().collect::<String>() + it.as_str(),
            None => String::new(),
        };
    }
    repl.to_string()
}

/// Fixes one word token. Returns `None` when the token is left alone.
fn fix_word(word: &str, prev: Option<char>, next: Option<char>) -> Option<String> {
    if word.len() < 2 || word.contains('\'') {
        return None;
    }
    // Never touch path/user/URL fragments or identifiers.
    if matches!(prev, Some('/' | '\\' | '@' | ':')) || matches!(next, Some('/' | '\\')) {
        return None;
    }
    let lower = word.to_lowercase();
    if let Some(fix) = typo_lookup(&lower) {
        return Some(preserve_case(word, fix));
    }
    if word.chars().skip(1).any(|c| c.is_uppercase()) {
        return None;
    }
    if word.len() < 4 || lower.chars().all(|c| c.is_uppercase()) {
        return None;
    }
    if in_words(&lower) {
        return None;
    }
    let mut found: Option<&'static str> = None;
    for w in WORDS {
        if within_one_edit(&lower, w) {
            if found.is_some() {
                return None; // ambiguous: leave it alone
            }
            found = Some(w);
        }
    }
    found.map(|w| preserve_case(word, w))
}

/// Local dictionary + heuristic spelling pass. Preserves whitespace, punctuation, inline/fenced
/// code (between backticks), URLs/paths and CamelCase/underscore identifiers. Returns the new
/// text and the number of words changed. Idempotent: a second pass changes nothing.
pub(crate) fn spell_fix(text: &str) -> (String, usize) {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut count = 0usize;
    let mut i = 0usize;
    let mut in_code = false;
    let mut prev: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if c == '`' {
            in_code = !in_code;
            out.push(c);
            prev = Some(c);
            i += 1;
            continue;
        }
        if !c.is_alphabetic() || in_code {
            out.push(c);
            prev = Some(c);
            i += 1;
            continue;
        }
        // Consume an apostrophe inside a word so contractions stay whole.
        let start = i;
        while i < chars.len() && (chars[i].is_alphabetic() || chars[i] == '\'') {
            i += 1;
        }
        let word: String = chars[start..i].iter().collect();
        let next = chars.get(i).copied();
        let fixed = fix_word(&word, prev, next);
        match fixed {
            Some(f) => {
                out.push_str(&f);
                count += 1;
            }
            None => out.push_str(&word),
        }
        prev = chars.get(i.saturating_sub(1)).copied();
    }
    (out, count)
}

/// Pulls up to three suggestion strings from a `composer.suggest` reply. Accepts
/// `{suggestions: ["…"]}`, `{suggestions: [{text: "…"}]}`, or `{items: [...]}`.
pub(crate) fn parse_suggestions(v: &Value) -> Vec<String> {
    let arr = v
        .get("suggestions")
        .or_else(|| v.get("items"))
        .and_then(Value::as_array);
    let mut out: Vec<String> = Vec::new();
    for item in arr.into_iter().flatten() {
        let raw = match item {
            Value::String(s) => s.trim().to_string(),
            Value::Object(_) => ["text", "prompt", "suggestion", "label", "action"]
                .iter()
                .find_map(|k| item.get(*k).and_then(Value::as_str))
                .map(|s| s.trim().to_string())
                .unwrap_or_default(),
            _ => String::new(),
        };
        if raw.is_empty() || out.iter().any(|x| x == &raw) {
            continue;
        }
        out.push(raw);
        if out.len() == 3 {
            break;
        }
    }
    out
}

/// Deterministic next-step suggestions from the conversation when the gateway RPC is missing,
/// offline, or returns nothing.
pub(crate) fn local_suggestions(messages: &[Msg]) -> Vec<String> {
    let last = messages
        .iter()
        .rev()
        .find(|m| m.role == "assistant" && !m.content.trim().is_empty())
        .or_else(|| messages.iter().rev().find(|m| !m.content.trim().is_empty()));
    let Some(last) = last else {
        return Vec::new();
    };
    let text = last.content.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    let mut out: Vec<String> = Vec::new();
    fn push(out: &mut Vec<String>, s: &str) {
        if !out.iter().any(|x| x == s) {
            out.push(s.to_string());
        }
    }
    if has(&[
        "?",
        "would you like",
        "should i",
        "do you want",
        "which option",
        "please confirm",
    ]) {
        push(&mut out, "Yes, go ahead");
        push(&mut out, "No, keep it as is");
        push(&mut out, "Explain the options");
    }
    if has(&[
        "test",
        "failed",
        "failure",
        "error",
        "traceback",
        "panic",
        "failing",
    ]) {
        push(&mut out, "Run the tests");
        push(&mut out, "Fix the failing test");
        push(&mut out, "Show the full error");
    }
    if has(&[
        "commit", "git", "push", "branch", "diff", "changed", "modified", "staged",
    ]) {
        push(&mut out, "Commit and push");
        push(&mut out, "Show the diff");
        push(&mut out, "Run the tests");
    }
    if has(&["plan", "next step", "todo", "proposal", "roadmap"]) {
        push(&mut out, "Start implementing");
        push(&mut out, "Refine the plan");
        push(&mut out, "Run the tests");
    }
    if out.len() < 3 {
        push(&mut out, "Continue");
        push(&mut out, "Run the tests");
        push(&mut out, "Commit and push");
    }
    out.truncate(3);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(role: &str, content: &str) -> Msg {
        Msg {
            role: role.into(),
            content: content.into(),
        }
    }

    #[test]
    fn spell_fixes_common_typos() {
        let (out, n) = spell_fix("Teh recieve adress is wierd");
        assert_eq!(out, "The receive address is weird");
        assert_eq!(n, 4);
        let (out, n) = spell_fix("cant wont dont alot");
        assert_eq!(out, "can't won't don't a lot");
        assert_eq!(n, 4);
        // Capitalization: sentence start and ALL CAPS.
        assert_eq!(spell_fix("Teh code").0, "The code");
        assert_eq!(spell_fix("TEH CODE").0, "THE CODE");
    }

    #[test]
    fn spell_fixes_near_miss_words_via_dictionary() {
        let (out, n) = spell_fix("helllo thsi");
        // "thsi" is a transposition (distance 2), so the dictionary pass leaves it.
        assert_eq!(out, "hello thsi");
        assert_eq!(n, 1);
        let (out, n) = spell_fix("a helllo wrold");
        assert_eq!(out, "a hello world");
        assert_eq!(n, 2);
        // Ambiguous or unknown tokens are left alone.
        let (out, n) = spell_fix("xyzzy rust cargo");
        assert_eq!(out, "xyzzy rust cargo");
        assert_eq!(n, 0);
    }

    #[test]
    fn spell_preserves_code_urls_paths_and_identifiers() {
        let src =
            "`teh recieve` https://example.com/teh /recieve @teh snake_case_name MyComponent dont";
        let (out, n) = spell_fix(src);
        assert_eq!(
            out,
            "`teh recieve` https://example.com/teh /recieve @teh snake_case_name MyComponent don't"
        );
        assert_eq!(n, 1);
        // fenced code between backticks is skipped too
        let src = "run ```sh\nteh recieve\n``` now";
        assert_eq!(spell_fix(src).1, 0);
    }

    #[test]
    fn spell_fix_is_idempotent() {
        let (fixed, n) = spell_fix("Teh recieve adress is wierd- wrold");
        assert!(n >= 4);
        let (again, n2) = spell_fix(&fixed);
        assert_eq!(again, fixed);
        assert_eq!(n2, 0);
    }

    #[test]
    fn suggestions_parse_shapes() {
        assert_eq!(
            parse_suggestions(&json!({"suggestions": ["Continue", "Run the tests"]})),
            vec!["Continue", "Run the tests"]
        );
        assert_eq!(
            parse_suggestions(&json!({"suggestions": [{"text": "Yes"}, {"label": "No"}]})),
            vec!["Yes", "No"]
        );
        assert_eq!(
            parse_suggestions(&json!({"items": ["a", "a", "b", "c", "d"]})),
            vec!["a", "b", "c"]
        );
        assert!(parse_suggestions(&json!({})).is_empty());
        assert!(parse_suggestions(&json!({"suggestions": ["  ", ""]})).is_empty());
    }

    #[test]
    fn local_suggestions_follow_last_message() {
        assert!(local_suggestions(&[]).is_empty());
        let s = local_suggestions(&[
            msg("user", "hi"),
            msg("assistant", "2 tests failed with an error."),
        ]);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0], "Run the tests");

        let s = local_suggestions(&[msg("assistant", "Would you like me to apply the patch?")]);
        assert_eq!(s[0], "Yes, go ahead");
        assert!(s.contains(&"No, keep it as is".to_string()));

        let s = local_suggestions(&[msg("assistant", "I changed the files on the branch.")]);
        assert_eq!(s[0], "Commit and push");

        let s = local_suggestions(&[msg("assistant", "Done.")]);
        assert_eq!(s, vec!["Continue", "Run the tests", "Commit and push"]);
    }
}
