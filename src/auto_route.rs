//! Auto-use router: pure port of the OG scorer (`hermes_cli/auto_router.py`).
//!
//! Same constants, same scoring, same tie-break, same block format, so the desktop shortlist
//! matches what the gateway injects server-side. No I/O here: the caller supplies the catalog.
//! Triggers are matched on token runs, so phrase matching is equivalent to the upstream regex
//! (`w\W+w` with boundaries) without pulling in a regex crate.

/// kind order used for ties and display: plugin, skill, app, mcp, agent.
pub const KIND_ORDER: [&str; 5] = ["plugin", "skill", "app", "mcp", "agent"];
pub const DEFAULT_LIMIT: usize = 5;
pub const DEFAULT_MIN_SCORE: f64 = 2.0;

// Match weights. Changing any of these changes the injected text, so keep them named and tested.
const WEIGHT_PHRASE: f64 = 3.0;
const WEIGHT_WORD: f64 = 2.0;
const WEIGHT_SUBSTRING: f64 = 1.0;
const WEIGHT_NAME: f64 = 2.5;
const WEIGHT_NAME_TOKEN: f64 = 1.0;
const WEIGHT_TAG: f64 = 1.5;
const ALWAYS_SCORE: f64 = 100.0;

const DESC_LIMIT: usize = 140;
const MAX_TRIGGERS: usize = 24;
const MAX_DESC_KEYWORDS: usize = 12;
const MAX_TAG_HITS: usize = 3;
const LINK_FLOOR: f64 = 0.5;
const LINK_STRIP: f64 = 0.5;

const BLOCK_HEADER: &str =
    "Auto-selected for this task (matched from the user's message; use when relevant):";

/// Filler words that never make a useful trigger or match a task (upstream `_STOPWORDS`).
const STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "been", "being", "but", "by", "can", "could", "did",
    "do", "does", "for", "from", "had", "has", "have", "how", "i", "if", "in", "into", "is", "it",
    "its", "just", "like", "make", "made", "me", "more", "most", "my", "no", "not", "of", "on",
    "or", "our", "out", "over", "please", "run", "runs", "same", "she", "should", "so", "some",
    "such", "than", "that", "the", "their", "them", "then", "there", "these", "they", "this",
    "those", "through", "to", "too", "under", "until", "up", "use", "used", "uses", "using",
    "very", "was", "we", "were", "what", "when", "where", "which", "while", "who", "why", "will",
    "with", "without", "would", "you", "your", "yours", "also", "about", "after", "all", "any",
    "because", "before", "between", "both", "each", "few", "other", "own", "only", "new", "get",
    "got", "let", "lets", "want", "wants", "need", "needs", "help", "helps", "via", "per", "etc",
    "e.g", "eg", "ie",
];

#[derive(Clone, Debug, PartialEq)]
pub struct AutoEntry {
    pub kind: String,
    pub name: String,
    pub description: String,
    pub triggers: Vec<String>,
    pub intent: String,
    pub always: bool,
    pub tools: Vec<String>,
    pub tags: Vec<String>,
    pub skills: Vec<String>,
    pub invoke: String,
    pub source: String,
    /// For an app: the owning plugin's name.
    pub parent: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub entry: AutoEntry,
    pub score: f64,
    pub matched: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Route {
    pub query: String,
    pub matches: Vec<Match>,
    pub block: String,
}

fn norm(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn tokens(value: &str) -> Vec<String> {
    value
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

fn is_stopword(word: &str) -> bool {
    STOPWORDS.contains(&word)
}

/// Order-preserving distinct non-stopword keywords (len >= 4), capped.
fn keywords(text: &str, limit: usize) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for word in tokens(text) {
        if word.len() < 4 || is_stopword(&word) || seen.contains(&word) {
            continue;
        }
        seen.insert(word.clone());
        out.push(word);
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// True when `words` appear as a contiguous token run in `low` (equivalent to the upstream
/// `(?<![a-z0-9])w1\W+w2(?![a-z0-9])` pattern: tokens are already split on non-alphanumerics).
fn phrase_hit(words: &[String], low_tokens: &[String]) -> bool {
    if words.is_empty() || words.len() > low_tokens.len() {
        return false;
    }
    low_tokens.windows(words.len()).any(|w| w == words)
}

fn trigger_score(trigger: &str, low: &str, low_tokens: &[String]) -> f64 {
    let raw = norm(trigger);
    let words = tokens(&raw);
    if words.is_empty() {
        return 0.0;
    }
    let punctuated = raw.chars().any(|c| !(c.is_alphanumeric() || c == ' '));
    if words.len() > 1 || punctuated {
        return if phrase_hit(&words, low_tokens) {
            WEIGHT_PHRASE
        } else {
            0.0
        };
    }
    let word = &words[0];
    if word.len() < 2 || is_stopword(word) {
        return 0.0;
    }
    if low_tokens.iter().any(|t| t == word) {
        return WEIGHT_WORD;
    }
    if word.len() >= 4 && low.contains(word) {
        return WEIGHT_SUBSTRING;
    }
    0.0
}

fn name_score(name: &str, low: &str, low_tokens: &[String]) -> f64 {
    let words: Vec<String> = tokens(name)
        .into_iter()
        .filter(|w| !is_stopword(w))
        .collect();
    if words.is_empty() {
        return 0.0;
    }
    if phrase_hit(&words, low_tokens) {
        return WEIGHT_NAME;
    }
    if words.len() == 1 {
        let word = &words[0];
        if word.len() >= 5 && low_tokens.iter().any(|t| t == word) {
            return WEIGHT_NAME;
        }
        if word.len() >= 5 && low.contains(word) {
            return WEIGHT_NAME_TOKEN;
        }
        return 0.0;
    }
    let hits = words
        .iter()
        .filter(|w| w.len() >= 5 && low_tokens.iter().any(|t| t.as_str() == w.as_str()))
        .count();
    WEIGHT_NAME_TOKEN * (hits.min(2) as f64)
}

fn shorten(text: &str, limit: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        return flat;
    }
    let cut: String = flat.chars().take(limit).collect();
    let head = cut.trim_end_matches([' ', ',', ';', ':']).trim_end();
    let head = if head.is_empty() { cut.as_str() } else { head };
    format!("{head}…")
}

pub fn score_entry(entry: &AutoEntry, text: &str) -> Match {
    let low = norm(text);
    let low_tokens = tokens(&low);
    let mut score = 0.0f64;
    let mut matched: Vec<String> = Vec::new();
    if entry.always {
        score += ALWAYS_SCORE;
        matched.push("always".to_string());
    }
    for trigger in entry.triggers.iter().take(MAX_TRIGGERS) {
        let weight = trigger_score(trigger, &low, &low_tokens);
        if weight > 0.0 {
            score += weight;
            matched.push(norm(trigger));
        }
    }
    let name_weight = name_score(&entry.name, &low, &low_tokens);
    if name_weight > 0.0 {
        score += name_weight;
        matched.push(entry.name.clone());
    }
    let mut tag_hits = 0usize;
    for tag in &entry.tags {
        let tag_words = tokens(tag);
        if tag_words.is_empty() {
            continue;
        }
        let hit = if tag_words.len() == 1 {
            let w = &tag_words[0];
            w.len() >= 3 && !is_stopword(w) && low_tokens.iter().any(|t| t == w)
        } else {
            let sig: Vec<&str> = tag_words
                .iter()
                .map(String::as_str)
                .filter(|w| w.len() >= 2 && !is_stopword(w))
                .collect();
            !sig.is_empty() && sig.iter().all(|w| low_tokens.iter().any(|t| t == w))
        };
        if hit && tag_hits < MAX_TAG_HITS {
            score += WEIGHT_TAG;
            matched.push(tag.clone());
            tag_hits += 1;
        }
    }
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    matched.retain(|m| seen.insert(m.clone()));
    Match {
        entry: entry.clone(),
        score: (score * 1000.0).round() / 1000.0,
        matched,
    }
}

pub fn match_entries(
    text: &str,
    entries: &[AutoEntry],
    limit: usize,
    min_score: f64,
) -> Vec<Match> {
    if limit == 0 {
        return Vec::new();
    }
    let mut scored: Vec<Match> = entries
        .iter()
        .map(|e| score_entry(e, text))
        .filter(|m| m.score >= min_score)
        .collect();
    let order = |kind: &str| {
        KIND_ORDER
            .iter()
            .position(|k| *k == kind)
            .unwrap_or(KIND_ORDER.len())
    };
    scored.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| order(&a.entry.kind).cmp(&order(&b.entry.kind)))
            .then_with(|| {
                a.entry
                    .name
                    .to_lowercase()
                    .cmp(&b.entry.name.to_lowercase())
            })
            .then_with(|| a.entry.name.cmp(&b.entry.name))
    });
    scored.truncate(limit);
    scored
}

fn expand_links(scored: &[Match], entries: &[AutoEntry], limit: usize) -> Vec<Match> {
    let entries_by_key: std::collections::HashMap<(String, String), AutoEntry> = entries
        .iter()
        .map(|e| ((e.kind.clone(), e.name.clone()), e.clone()))
        .collect();
    let mut by_key: std::collections::HashMap<(String, String), Match> = scored
        .iter()
        .map(|m| ((m.entry.kind.clone(), m.entry.name.clone()), m.clone()))
        .collect();
    for _ in 0..2 {
        let mut changed = false;
        let current: Vec<Match> = by_key.values().cloned().collect();
        for m in current {
            let mut candidates: Vec<((String, String), String)> = Vec::new();
            if m.entry.kind == "app" && !m.entry.parent.is_empty() {
                candidates.push((
                    ("plugin".to_string(), m.entry.parent.clone()),
                    format!("engine:{}", m.entry.name),
                ));
            }
            if m.entry.kind == "plugin" {
                for skill_name in &m.entry.skills {
                    candidates.push((
                        ("skill".to_string(), skill_name.clone()),
                        format!("linked:{}", m.entry.name),
                    ));
                }
            }
            for (key, label) in candidates {
                let Some(target) = entries_by_key.get(&key) else {
                    continue;
                };
                let linked_score = (m.score - LINK_STRIP).max(LINK_FLOOR);
                let linked_score = (linked_score * 1000.0).round() / 1000.0;
                let existing = by_key.get(&key).cloned();
                if let Some(existing) = &existing {
                    if existing.score >= linked_score {
                        continue;
                    }
                    let mut merged = existing.matched.clone();
                    for part in std::iter::once(label.as_str())
                        .chain(existing.matched.iter().map(String::as_str))
                    {
                        if !merged.iter().any(|x| x == part) {
                            merged.push(part.to_string());
                        }
                    }
                    by_key.insert(
                        key,
                        Match {
                            entry: target.clone(),
                            score: linked_score,
                            matched: merged,
                        },
                    );
                } else {
                    by_key.insert(
                        key,
                        Match {
                            entry: target.clone(),
                            score: linked_score,
                            matched: vec![label],
                        },
                    );
                }
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut out: Vec<Match> = by_key.into_values().collect();
    let order = |kind: &str| {
        KIND_ORDER
            .iter()
            .position(|k| *k == kind)
            .unwrap_or(KIND_ORDER.len())
    };
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| order(&a.entry.kind).cmp(&order(&b.entry.kind)))
            .then_with(|| {
                a.entry
                    .name
                    .to_lowercase()
                    .cmp(&b.entry.name.to_lowercase())
            })
            .then_with(|| a.entry.name.cmp(&b.entry.name))
    });
    out.truncate(limit);
    out
}

pub fn render_block(matches: &[Match]) -> String {
    if matches.is_empty() {
        return String::new();
    }
    let mut lines = vec![BLOCK_HEADER.to_string()];
    for m in matches {
        let e = &m.entry;
        let mut line = format!("- {} {}", e.kind, e.name);
        let desc = shorten(&e.description, DESC_LIMIT);
        if !desc.is_empty() {
            line.push_str(" — ");
            line.push_str(&desc);
        }
        if !e.invoke.is_empty() {
            line.push_str("; ");
            line.push_str(&e.invoke);
        }
        lines.push(line);
    }
    lines.join("\n")
}

/// Score `entries` for `text`: up to `limit` matches with links expanded, plus the block.
pub fn route(text: &str, entries: &[AutoEntry], limit: usize, min_score: f64) -> Route {
    let scored = match_entries(text, entries, limit.saturating_mul(2).max(limit), min_score);
    let matches = expand_links(&scored, entries, limit);
    let block = render_block(&matches);
    Route {
        query: text.to_string(),
        matches,
        block,
    }
}

// ── catalog entry constructors (mirrors the upstream collectors' field mapping) ─────────────

pub fn plugin_entry(
    name: &str,
    description: &str,
    triggers: Vec<String>,
    skills: Vec<String>,
) -> AutoEntry {
    let invoke = if skills.is_empty() {
        format!("hermes plugin {name}")
    } else {
        format!("hermes plugin {name} / skill {}", skills[0])
    };
    AutoEntry {
        kind: "plugin".to_string(),
        name: name.to_string(),
        description: description.to_string(),
        triggers,
        intent: String::new(),
        always: false,
        tools: Vec::new(),
        tags: Vec::new(),
        skills,
        invoke,
        source: String::new(),
        parent: String::new(),
    }
}

/// Backfill triggers the way the upstream collector does when a plugin has no `auto` block:
/// name tokens, then description keywords (capped at MAX_TRIGGERS, deduped, order kept).
pub fn plugin_triggers(name: &str, description: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tokens(name) {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    for k in keywords(description, MAX_DESC_KEYWORDS) {
        if !out.contains(&k) {
            out.push(k);
        }
    }
    out.truncate(MAX_TRIGGERS);
    out
}

pub fn skill_entry(name: &str, description: &str, tags: &[String]) -> AutoEntry {
    let mut triggers: Vec<String> = Vec::new();
    for t in tokens(name) {
        if t.len() >= 4 && !is_stopword(&t) && !triggers.contains(&t) {
            triggers.push(t);
        }
    }
    for t in tags {
        if t.len() >= 3 && !is_stopword(t) && !triggers.contains(t) {
            triggers.push(t.clone());
        }
    }
    for k in keywords(description, MAX_DESC_KEYWORDS) {
        if !triggers.contains(&k) {
            triggers.push(k);
        }
    }
    triggers.truncate(MAX_TRIGGERS);
    AutoEntry {
        kind: "skill".to_string(),
        name: name.to_string(),
        description: description.to_string(),
        triggers,
        intent: String::new(),
        always: false,
        tools: Vec::new(),
        tags: tags.to_vec(),
        skills: Vec::new(),
        invoke: format!("skill_view(name=\"{name}\")"),
        source: String::new(),
        parent: String::new(),
    }
}

pub fn mcp_entry(name: &str, description: &str, tools: &[String]) -> AutoEntry {
    let mut triggers: Vec<String> = Vec::new();
    for t in tokens(name) {
        if !triggers.contains(&t) {
            triggers.push(t);
        }
    }
    for t in tools {
        if !triggers.contains(t) {
            triggers.push(t.clone());
        }
    }
    for k in keywords(description, MAX_DESC_KEYWORDS) {
        if !triggers.contains(&k) {
            triggers.push(k);
        }
    }
    triggers.truncate(MAX_TRIGGERS);
    AutoEntry {
        kind: "mcp".to_string(),
        name: name.to_string(),
        description: description.to_string(),
        triggers,
        intent: String::new(),
        always: false,
        tools: tools.to_vec(),
        tags: Vec::new(),
        skills: Vec::new(),
        invoke: format!("MCP server {name}"),
        source: "config.yaml:mcp_servers".to_string(),
        parent: String::new(),
    }
}

pub fn agent_entry(name: &str, description: &str) -> AutoEntry {
    let mut triggers: Vec<String> = Vec::new();
    for t in tokens(name) {
        if !triggers.contains(&t) {
            triggers.push(t);
        }
    }
    for k in keywords(description, MAX_DESC_KEYWORDS) {
        if !triggers.contains(&k) {
            triggers.push(k);
        }
    }
    triggers.truncate(MAX_TRIGGERS);
    AutoEntry {
        kind: "agent".to_string(),
        name: name.to_string(),
        description: description.to_string(),
        triggers,
        intent: String::new(),
        always: false,
        tools: Vec::new(),
        tags: Vec::new(),
        skills: Vec::new(),
        invoke: format!("hermes -p {name}"),
        source: String::new(),
        parent: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: &str, name: &str, triggers: &[&str], description: &str) -> AutoEntry {
        AutoEntry {
            kind: kind.into(),
            name: name.into(),
            description: description.into(),
            triggers: triggers.iter().map(|s| s.to_string()).collect(),
            intent: String::new(),
            always: false,
            tools: Vec::new(),
            tags: Vec::new(),
            skills: Vec::new(),
            invoke: String::new(),
            source: String::new(),
            parent: String::new(),
        }
    }

    #[test]
    fn weights_and_floor_match_upstream() {
        let e = entry(
            "skill",
            "imgrid",
            &["image grid", "image-grid", "grid", "imgrid"],
            "desc",
        );
        let m = score_entry(&e, "make an image grid of a fox");
        assert_eq!(m.score, 8.0);
        assert_eq!(m.matched, vec!["image grid", "image-grid", "grid"]);

        // Real host-exec manifest: two phrases, 3.0 each, 6.0 total, in trigger order.
        let host = entry(
            "plugin",
            "host-exec",
            &[
                "host-exec",
                "host exec",
                "host command",
                "host commands",
                "on the host",
                "host machine",
                "run on host",
                "host bridge",
                "localhost command",
                "allowlist command",
                "path jail",
                "sandbox escape",
                "run a command on the host",
            ],
            "d",
        );
        let m = score_entry(&host, "run a command on the host");
        assert_eq!(m.score, 6.0);
        assert_eq!(m.matched, vec!["on the host", "run a command on the host"]);

        let below = score_entry(&e, "zzz");
        assert_eq!(below.score, 0.0);
        assert!(match_entries("zzz", std::slice::from_ref(&e), 5, DEFAULT_MIN_SCORE).is_empty());
    }

    #[test]
    fn substring_requires_four_chars_and_is_weaker_than_a_word() {
        let e = entry("skill", "abc", &["ab"], "d");
        assert_eq!(score_entry(&e, "a ab").score, 2.0); // "ab" is a whole word
        let e2 = entry("skill", "abcd", &["abc"], "d");
        assert_eq!(score_entry(&e2, "xabcdy").score, 0.0); // "abc" is 3 chars: no substring
        let e3 = entry("skill", "abcde", &["abcd"], "d");
        assert_eq!(score_entry(&e3, "xabcdy").score, 1.0); // 4-char substring
    }

    #[test]
    fn always_beats_everything_and_caps_the_shortlist() {
        let mut a = entry("plugin", "always-one", &[], "d");
        a.always = true;
        let plain: Vec<AutoEntry> = (0..8)
            .map(|i| entry("skill", &format!("skill-{i}"), &["common"], "d"))
            .collect();
        let mut all = vec![a];
        all.extend(plain);
        let m = route("common", &all, 5, DEFAULT_MIN_SCORE);
        assert_eq!(m.matches.len(), 5);
        assert_eq!(m.matches[0].entry.name, "always-one");
        assert_eq!(m.matches[0].score, 100.0);
    }

    #[test]
    fn kind_breaks_ties_before_name() {
        let a = entry("plugin", "zz", &["quirk"], "d");
        let b = entry("skill", "aa", &["quirk"], "d");
        let m = route("quirk", &[a, b], 5, DEFAULT_MIN_SCORE);
        assert_eq!(m.matches[0].entry.kind, "plugin");
        assert_eq!(m.matches[0].entry.name, "zz");
    }

    #[test]
    fn link_expansion_adds_plugin_skills_and_app_owner_under_the_source() {
        let plugin = AutoEntry {
            kind: "plugin".into(),
            name: "rustadobe".into(),
            description: "Drive the apps.".into(),
            triggers: vec!["texture".into()],
            intent: String::new(),
            always: false,
            tools: Vec::new(),
            tags: Vec::new(),
            skills: vec!["rust-adobe".into()],
            invoke: String::new(),
            source: String::new(),
            parent: String::new(),
        };
        let skill = skill_entry("rust-adobe", "Use when working with the suite.", &[]);
        let app = AutoEntry {
            kind: "app".into(),
            name: "texturecraft".into(),
            description: "Textures.".into(),
            triggers: vec!["texture atlas".into()],
            intent: String::new(),
            always: false,
            tools: Vec::new(),
            tags: Vec::new(),
            skills: Vec::new(),
            invoke: String::new(),
            source: String::new(),
            parent: "rustadobe".into(),
        };
        let m = route("texture atlas", &[plugin, skill, app], 5, DEFAULT_MIN_SCORE);
        let names: Vec<(String, String)> = m
            .matches
            .iter()
            .map(|m| (m.entry.kind.clone(), m.entry.name.clone()))
            .collect();
        assert_eq!(names[0].0, "app");
        assert_eq!(names[0].1, "texturecraft");
        assert!(names.contains(&("skill".to_string(), "rust-adobe".to_string())));
        assert!(names.contains(&("plugin".to_string(), "rustadobe".to_string())));
        let app_score = m.matches[0].score;
        let plugin_match = m
            .matches
            .iter()
            .find(|m| m.entry.name == "rustadobe")
            .unwrap();
        assert!(plugin_match.score < app_score);
        assert!(plugin_match.score > 2.0); // linked at app - 0.5, above its own 2.0
        assert!(plugin_match
            .matched
            .iter()
            .any(|x| x == "engine:texturecraft"));
        let skill_score = m
            .matches
            .iter()
            .find(|m| m.entry.name == "rust-adobe")
            .unwrap()
            .score;
        assert!(skill_score < plugin_match.score);
    }

    #[test]
    fn block_format_and_empty() {
        let mut e = entry(
            "skill",
            "imgrid",
            &["image-grid", "grid"],
            "Use when splitting a generated grid image into tiles, packing tiles into a sheet, or turning long text into a PNG for a vision model. Saves generations and tokens; every estimate is labelled.",
        );
        e.invoke = "skill_view(name=\"imgrid\")".into();
        let m = route(
            "make an image grid of a fox",
            &[e.clone()],
            5,
            DEFAULT_MIN_SCORE,
        );
        assert!(m.block.starts_with(BLOCK_HEADER));
        assert!(m.block.contains("- skill imgrid — "));
        assert!(m.block.contains("skill_view(name=\"imgrid\")"));
        assert!(m.block.contains("…"));
        assert_eq!(route("xyzzy", &[e.clone()], 5, DEFAULT_MIN_SCORE).block, "");
    }

    #[test]
    fn short_desc_is_not_truncated() {
        let mut e = entry("skill", "x", &["grid"], "short desc");
        e.invoke = "skill_view(name=\"x\")".into();
        let m = route("grid", &[e], 5, DEFAULT_MIN_SCORE);
        assert!(m.block.contains("— short desc; skill_view"));
        assert!(!m.block.contains("…"));
    }

    #[test]
    fn plugin_triggers_backfill_uses_name_and_keywords() {
        let t = plugin_triggers(
            "rustadobe",
            "Drive the 19 apps through craft-bridge: texture, photo, vector.",
        );
        assert_eq!(t[0], "rustadobe");
        assert!(t.contains(&"texture".to_string()));
        assert!(t.contains(&"vector".to_string()));
        assert!(t.len() <= MAX_TRIGGERS);
    }

    #[test]
    fn mcp_and_agent_entries_score() {
        let m = mcp_entry(
            "fetch",
            "Search the web and fetch pages",
            &["fetch".to_string(), "search".to_string()],
        );
        assert_eq!(score_entry(&m, "fetch a page").score, 2.0 + 2.5); // trigger word + name word
        let a = agent_entry("writer", "Writes copy and reports");
        assert_eq!(score_entry(&a, "ask the writer").score, 2.0 + 2.5); // trigger word + name word
        assert_eq!(a.invoke, "hermes -p writer");
    }
}
