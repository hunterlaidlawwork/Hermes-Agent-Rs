//! Markdown renderer: hand-written CommonMark-subset parser + egui painter. WORKER-OWNED FILE (see WORKERS.md).
//! Everything in the parent module is reachable via `super::*`. No crates added: the parser is local so it
//! builds for aarch64-linux-android without a dependency fetch, and the renderer only touches egui.
#![allow(dead_code)] // wired by transcript.rs (another worker's file); the helpers read as unused until then
use super::*;

// ── shared palette (also used by toolcards) ─────────────────────────────────────────────────
/// Colours picked from the app's two looks. `desktop` is true when the desktop violet visuals are active.
pub(crate) struct Look {
    pub(crate) desktop: bool,
    pub(crate) fg: Color32,
    pub(crate) head: Color32,
    pub(crate) muted: Color32,
    pub(crate) accent: Color32,
    pub(crate) card: Color32,
    pub(crate) border: Color32,
    pub(crate) code_bg: Color32,
    pub(crate) ok: Color32,
    pub(crate) warn: Color32,
    pub(crate) err: Color32,
}

/// Reads the active visuals (phone black/Lora look vs desktop violet/Oswald look). Pure: no app state.
pub(crate) fn look(ui: &egui::Ui) -> Look {
    // desktop_visuals() sets panel_fill to D_BG; phone_visuals() sets it to pure black.
    if ui.visuals().panel_fill == D_BG {
        Look {
            desktop: true,
            fg: D_FG,
            head: D_HEAD,
            muted: D_SUB,
            accent: Color32::from_rgb(0x9d, 0x7c, 0xff),
            card: D_CARD,
            border: D_BORDER,
            code_bg: D_PANEL,
            ok: Color32::from_rgb(0x3f, 0xc9, 0x7a),
            warn: Color32::from_rgb(0xe0, 0xa8, 0x3c),
            err: Color32::from_rgb(0xf8, 0x51, 0x49),
        }
    } else {
        Look {
            desktop: false,
            fg: Color32::from_rgb(236, 236, 238),
            head: Color32::WHITE,
            muted: MUTED,
            accent: ACCENT,
            card: CARD,
            border: Color32::from_rgb(52, 52, 56),
            code_bg: Color32::from_rgb(20, 20, 22),
            ok: Color32::from_rgb(70, 200, 110),
            warn: Color32::from_rgb(230, 170, 60),
            err: Color32::from_rgb(245, 100, 95),
        }
    }
}

// ── parser AST ──────────────────────────────────────────────────────────────────────────────
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Inline {
    Text(String),
    Bold(Vec<Inline>),
    Italic(Vec<Inline>),
    Strike(Vec<Inline>),
    Code(String),
    Link {
        label: Vec<Inline>,
        url: String,
    },
    Latex(String),
    /// Soft line break inside a paragraph. Chat text treats a newline as visible; one newline is enough.
    Break,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ColAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct List {
    pub(crate) ordered: bool,
    pub(crate) start: u64,
    pub(crate) items: Vec<ListItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ListItem {
    pub(crate) task: Option<bool>,
    pub(crate) content: Vec<Inline>,
    /// Nested blocks (normally one nested list) under this item.
    pub(crate) sub: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Block {
    Heading {
        level: u8,
        content: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    Code {
        lang: String,
        code: String,
    },
    Quote(Vec<Block>),
    Rule,
    List(List),
    Table {
        head: Vec<Vec<Inline>>,
        aligns: Vec<ColAlign>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
    Latex(String),
}

// ── block parser ────────────────────────────────────────────────────────────────────────────
/// Parses the CommonMark subset the transcript sees: headings, paragraphs, fences, blockquotes,
/// (nested/task/ordered) lists, tables, rules, `$$` math and inline formatting.
pub(crate) fn parse(text: &str) -> Vec<Block> {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    parse_blocks(&lines)
}

fn parse_blocks(lines: &[&str]) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        let trimmed = line.trim_start();
        let ind = indent_of(line);

        // Fenced code block (``` or ~~~).
        if ind <= 3 {
            if let Some(fence_ch) = fence_start(trimmed) {
                let run = trimmed.chars().take_while(|c| *c == fence_ch).count();
                let info = trimmed[run..].trim();
                let lang = info.split_whitespace().next().unwrap_or("").to_string();
                let mut body: Vec<&str> = Vec::new();
                let mut j = i + 1;
                while j < lines.len() {
                    let t = lines[j].trim_start();
                    let closes = indent_of(lines[j]) <= 3
                        && t.starts_with(fence_ch)
                        && t.trim_end().chars().all(|c| c == fence_ch)
                        && t.chars().take_while(|c| *c == fence_ch).count() >= run;
                    if closes {
                        j += 1;
                        break;
                    }
                    body.push(lines[j]);
                    j += 1;
                }
                let code = body.join("\n");
                out.push(Block::Code {
                    lang,
                    code: code.trim_end_matches('\n').to_string(),
                });
                i = j;
                continue;
            }
        }

        // ATX heading.
        if ind <= 3 && trimmed.starts_with('#') {
            let level = trimmed.chars().take_while(|c| *c == '#').count();
            let after = &trimmed[level..];
            if level <= 6 && (after.is_empty() || after.starts_with(' ') || after.starts_with('\t'))
            {
                let content = strip_closing_hashes(after.trim());
                out.push(Block::Heading {
                    level: level as u8,
                    content: parse_inline(content),
                });
                i += 1;
                continue;
            }
        }

        // Horizontal rule.
        if ind <= 3 && is_rule(trimmed) {
            out.push(Block::Rule);
            i += 1;
            continue;
        }

        // Blockquote: strip one `>` and an optional space, then parse the inner lines as blocks.
        if ind <= 3 && trimmed.starts_with('>') {
            let mut inner: Vec<&str> = Vec::new();
            let mut j = i;
            while j < lines.len() {
                let t = lines[j].trim_start();
                if let Some(rest) = t.strip_prefix('>') {
                    inner.push(rest.strip_prefix(' ').unwrap_or(rest));
                    j += 1;
                } else if lines[j].trim().is_empty() {
                    break;
                } else if inner.last().is_some_and(|l| !l.trim().is_empty()) {
                    // lazy continuation line
                    inner.push(lines[j]);
                    j += 1;
                } else {
                    break;
                }
            }
            out.push(Block::Quote(parse_blocks(&inner)));
            i = j;
            continue;
        }

        // Display math: $$ ... $$ (single line or fenced by $$ lines), also \[ ... \].
        if ind <= 3 {
            if let Some(math) = math_block_start(trimmed) {
                let mut body = String::new();
                if let Some((inline_math, is_inline)) = math {
                    if is_inline {
                        out.push(Block::Latex(inline_math));
                        i += 1;
                        continue;
                    }
                } else {
                    let mut j = i + 1;
                    while j < lines.len() {
                        if lines[j].trim() == "$$" || lines[j].trim() == "\\]" {
                            j += 1;
                            break;
                        }
                        if !body.is_empty() {
                            body.push('\n');
                        }
                        body.push_str(lines[j]);
                        j += 1;
                    }
                    out.push(Block::Latex(body.trim().to_string()));
                    i = j;
                    continue;
                }
            }
        }

        // Table: a row with `|` followed by a delimiter row.
        if line.contains('|') && i + 1 < lines.len() && is_table_sep(lines[i + 1]) {
            let head_cells = split_row(line);
            let aligns: Vec<ColAlign> = split_row(lines[i + 1])
                .iter()
                .map(|c| cell_align(c))
                .collect();
            let ncols = head_cells.len().max(1);
            let mut head: Vec<Vec<Inline>> = head_cells.iter().map(|c| parse_inline(c)).collect();
            let mut j = i + 2;
            let mut rows: Vec<Vec<Vec<Inline>>> = Vec::new();
            while j < lines.len() {
                let t = lines[j].trim();
                if t.is_empty() || !t.contains('|') || is_table_sep(lines[j]) {
                    break;
                }
                let cells = split_row(lines[j]);
                let mut row: Vec<Vec<Inline>> = cells.iter().map(|c| parse_inline(c)).collect();
                while row.len() < ncols {
                    row.push(Vec::new());
                }
                row.truncate(ncols);
                rows.push(row);
                j += 1;
            }
            while head.len() < ncols {
                head.push(Vec::new());
            }
            head.truncate(ncols);
            let mut aligns = aligns;
            aligns.truncate(ncols);
            while aligns.len() < ncols {
                aligns.push(ColAlign::Left);
            }
            out.push(Block::Table { head, aligns, rows });
            i = j;
            continue;
        }

        // List block: collect the whole region (list items + indented continuations), then build the tree.
        if list_line(line).is_some() {
            let base = ind;
            let mut raw: Vec<ListLine> = Vec::new();
            let mut j = i;
            while j < lines.len() {
                let l = lines[j];
                if l.trim().is_empty() {
                    // A blank line keeps the list alive only if a list item or deeper indented text follows.
                    let mut k = j;
                    while k < lines.len() && lines[k].trim().is_empty() {
                        k += 1;
                    }
                    if k < lines.len() && list_line(lines[k]).is_some() {
                        j = k;
                        continue;
                    }
                    break;
                }
                if let Some(ll) = list_line(l) {
                    raw.push(ll);
                    j += 1;
                } else if indent_of(l) > base {
                    raw.push(ListLine {
                        indent: indent_of(l),
                        kind: None,
                        text: l.trim().to_string(),
                    });
                    j += 1;
                } else {
                    break;
                }
            }
            let mut pos = 0usize;
            for b in parse_list_region(&raw, &mut pos) {
                out.push(b);
            }
            i = j;
            continue;
        }

        // Paragraph: consume lines until a blank line or the start of another block.
        let mut para: Vec<&str> = vec![line.trim()];
        let mut j = i + 1;
        while j < lines.len() {
            let t = lines[j].trim();
            if t.is_empty() || starts_block(lines, j) {
                break;
            }
            para.push(t);
            j += 1;
        }
        out.push(Block::Paragraph(parse_inline(&para.join("\n"))));
        i = j;
    }
    out
}

fn starts_block(lines: &[&str], j: usize) -> bool {
    let line = lines[j];
    let trimmed = line.trim_start();
    let ind = indent_of(line);
    if ind <= 3 && fence_start(trimmed).is_some() {
        return true;
    }
    if ind <= 3 && trimmed.starts_with('#') {
        let level = trimmed.chars().take_while(|c| *c == '#').count();
        if level <= 6 && (trimmed.len() == level || trimmed[level..].starts_with(' ')) {
            return true;
        }
    }
    if ind <= 3 && is_rule(trimmed) {
        return true;
    }
    if ind <= 3
        && (trimmed.starts_with('>') || trimmed.starts_with("$$") || trimmed.starts_with("\\["))
    {
        return true;
    }
    if list_line(line).is_some() {
        return true;
    }
    if line.contains('|') && j + 1 < lines.len() && is_table_sep(lines[j + 1]) {
        return true;
    }
    false
}

fn indent_of(line: &str) -> usize {
    let mut n = 0usize;
    for c in line.chars() {
        match c {
            ' ' => n += 1,
            '\t' => n += 4,
            _ => break,
        }
    }
    n
}

fn fence_start(trimmed: &str) -> Option<char> {
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let run = trimmed.chars().take_while(|c| *c == ch).count();
    if run >= 3 {
        Some(ch)
    } else {
        None
    }
}

fn is_rule(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() < 3 {
        return false;
    }
    let first = compact.chars().next().unwrap_or(' ');
    matches!(first, '-' | '*' | '_') && compact.chars().all(|c| c == first)
}

fn strip_closing_hashes(s: &str) -> &str {
    let trimmed = s.trim_end();
    let without = trimmed.trim_end_matches('#');
    if without.len() != trimmed.len() {
        // Only a closing sequence that is preceded by a space (or is the whole text) counts.
        if without.is_empty() || without.ends_with(' ') || without.ends_with('\t') {
            return without.trim_end();
        }
    }
    trimmed
}

/// `Some(None)` = a fenced math block starts here; `Some(Some((body, true)))` = single-line `$$x$$`.
fn math_block_start(trimmed: &str) -> Option<Option<(String, bool)>> {
    if trimmed == "$$" || trimmed == "\\[" {
        return Some(None);
    }
    if let Some(rest) = trimmed.strip_prefix("$$") {
        if let Some(body) = rest.strip_suffix("$$") {
            if !body.trim().is_empty() {
                return Some(Some((body.trim().to_string(), true)));
            }
        }
    }
    if let Some(rest) = trimmed.strip_prefix("\\[") {
        if let Some(body) = rest.strip_suffix("\\]") {
            if !body.trim().is_empty() {
                return Some(Some((body.trim().to_string(), true)));
            }
        }
    }
    None
}

fn is_table_sep(line: &str) -> bool {
    let t = line.trim();
    if !t.contains('-') || !t.contains('|') {
        return false;
    }
    let cells = split_row(t);
    !cells.is_empty()
        && cells.iter().all(|c| {
            let c = c.trim();
            let c = c.strip_prefix(':').unwrap_or(c);
            let c = c.strip_suffix(':').unwrap_or(c);
            !c.is_empty() && c.chars().all(|ch| ch == '-')
        })
}

fn split_row(line: &str) -> Vec<String> {
    let mut t = line.trim();
    if let Some(rest) = t.strip_prefix('|') {
        t = rest;
    }
    if let Some(rest) = t.strip_suffix('|') {
        t = rest;
    }
    let mut cells: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = t.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if chars.peek() == Some(&'|') => {
                cur.push('|');
                chars.next();
            }
            '|' => {
                cells.push(cur.trim().to_string());
                cur = String::new();
            }
            _ => cur.push(ch),
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn cell_align(cell: &str) -> ColAlign {
    let c = cell.trim();
    let left = c.starts_with(':');
    let right = c.ends_with(':');
    match (left, right) {
        (true, true) => ColAlign::Center,
        (false, true) => ColAlign::Right,
        _ => ColAlign::Left,
    }
}

// ── list parser ─────────────────────────────────────────────────────────────────────────────
#[derive(Debug, Clone, Copy, PartialEq)]
enum LiKind {
    Bullet,
    Ordered(u64),
    Task(bool),
}

#[derive(Debug, Clone)]
struct ListLine {
    indent: usize,
    kind: Option<LiKind>,
    text: String,
}

/// Recognises one list item line: `- x`, `* x`, `+ x`, `1. x`, `1) x` and task items `- [ ] x` / `- [x] x`.
fn list_line(line: &str) -> Option<ListLine> {
    let indent = indent_of(line);
    let rest = line.trim_start_matches([' ', '\t']);
    if rest.is_empty() {
        return None;
    }
    let first = rest.chars().next()?;
    if matches!(first, '-' | '*' | '+') {
        let after = &rest[1..];
        if let Some(text) = after.strip_prefix(' ') {
            let text = text.trim_start();
            if let Some((done, body)) = task_prefix(text) {
                return Some(ListLine {
                    indent,
                    kind: Some(LiKind::Task(done)),
                    text: body.to_string(),
                });
            }
            return Some(ListLine {
                indent,
                kind: Some(LiKind::Bullet),
                text: text.to_string(),
            });
        }
        if after.is_empty() {
            return Some(ListLine {
                indent,
                kind: Some(LiKind::Bullet),
                text: String::new(),
            });
        }
        return None;
    }
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() {
        let after = &rest[digits.len()..];
        let num = digits.parse::<u64>().unwrap_or(1);
        if let Some(body) = after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))
        {
            return Some(ListLine {
                indent,
                kind: Some(LiKind::Ordered(num)),
                text: body.trim_start().to_string(),
            });
        }
        if after == "." || after == ")" {
            return Some(ListLine {
                indent,
                kind: Some(LiKind::Ordered(num)),
                text: String::new(),
            });
        }
    }
    None
}

fn task_prefix(s: &str) -> Option<(bool, &str)> {
    if let Some(r) = s.strip_prefix("[ ] ") {
        return Some((false, r));
    }
    if let Some(r) = s.strip_prefix("[x] ").or_else(|| s.strip_prefix("[X] ")) {
        return Some((true, r));
    }
    if s == "[ ]" {
        return Some((false, ""));
    }
    if s == "[x]" || s == "[X]" {
        return Some((true, ""));
    }
    None
}

fn parse_list_region(raw: &[ListLine], pos: &mut usize) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    while *pos < raw.len() {
        let base = raw[*pos].indent;
        let ordered = matches!(raw[*pos].kind, Some(LiKind::Ordered(_)));
        let list = parse_list_at(raw, pos, base, ordered);
        if list.items.is_empty() {
            *pos += 1;
        } else {
            out.push(Block::List(list));
        }
    }
    out
}

fn parse_list_at(raw: &[ListLine], pos: &mut usize, base: usize, ordered: bool) -> List {
    let mut items: Vec<ListItem> = Vec::new();
    let mut start = 1u64;
    while *pos < raw.len() {
        let line = raw[*pos].clone();
        if line.indent < base {
            break;
        }
        if line.indent > base {
            // Continuation text directly after an item line.
            if let Some(last) = items.last_mut() {
                if !last.content.is_empty() {
                    last.content.push(Inline::Break);
                }
                last.content.extend(parse_inline(&line.text));
            }
            *pos += 1;
            continue;
        }
        match line.kind {
            Some(LiKind::Bullet) | Some(LiKind::Task(_)) if ordered => break,
            Some(LiKind::Ordered(_)) if !ordered => break,
            None => break,
            _ => {}
        }
        let (task, content) = match line.kind {
            Some(LiKind::Task(done)) => (Some(done), parse_inline(&line.text)),
            Some(LiKind::Ordered(n)) => {
                if items.is_empty() {
                    start = n;
                }
                (None, parse_inline(&line.text))
            }
            Some(LiKind::Bullet) => (None, parse_inline(&line.text)),
            None => (None, Vec::new()),
        };
        *pos += 1;
        let mut item = ListItem {
            task,
            content,
            sub: Vec::new(),
        };
        let mut sub_raw: Vec<ListLine> = Vec::new();
        while *pos < raw.len() && raw[*pos].indent > base {
            let l = raw[*pos].clone();
            if l.kind.is_none() && sub_raw.is_empty() {
                if !item.content.is_empty() {
                    item.content.push(Inline::Break);
                }
                item.content.extend(parse_inline(&l.text));
            } else {
                sub_raw.push(l);
            }
            *pos += 1;
        }
        if !sub_raw.is_empty() {
            let mut sub_pos = 0usize;
            item.sub = parse_list_region(&sub_raw, &mut sub_pos);
        }
        items.push(item);
    }
    List {
        ordered,
        start,
        items,
    }
}

// ── inline parser ───────────────────────────────────────────────────────────────────────────
pub(crate) fn parse_inline(text: &str) -> Vec<Inline> {
    let chars: Vec<char> = text.chars().collect();
    parse_inline_chars(&chars)
}

fn parse_inline_chars(c: &[char]) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::new();
    let mut buf = String::new();
    let mut i = 0usize;
    while i < c.len() {
        let ch = c[i];
        match ch {
            '\\' if i + 1 < c.len() && c[i + 1].is_ascii_punctuation() => {
                buf.push(c[i + 1]);
                i += 2;
            }
            '`' => {
                let run = count_run(c, i, '`');
                if let Some((end, content)) = find_code_span(c, i + run, run) {
                    flush_text(&mut out, &mut buf);
                    out.push(Inline::Code(content));
                    i = end;
                } else {
                    for _ in 0..run {
                        buf.push('`');
                    }
                    i += run;
                }
            }
            '*' | '_' => {
                let underscore = ch == '_';
                let prev_alnum = i > 0 && c[i - 1].is_alphanumeric();
                // Bold: ** or __
                if i + 1 < c.len() && c[i + 1] == ch {
                    let inner_start = i + 2;
                    let opener_ok = inner_start < c.len() && !c[inner_start].is_whitespace();
                    if !(underscore && prev_alnum) && opener_ok {
                        if let Some(close) = find_pair(c, inner_start, &[ch, ch]) {
                            flush_text(&mut out, &mut buf);
                            out.push(Inline::Bold(parse_inline_chars(&c[inner_start..close])));
                            i = close + 2;
                            continue;
                        }
                    }
                    if !(underscore && prev_alnum) && !opener_ok {
                        // "** x" is not emphasis.
                        buf.push(ch);
                        buf.push(ch);
                        i += 2;
                        continue;
                    }
                    buf.push(ch);
                    buf.push(ch);
                    i += 2;
                    continue;
                }
                // Italic: * or _
                let inner_start = i + 1;
                let opener_ok = inner_start < c.len() && !c[inner_start].is_whitespace();
                if !(underscore && prev_alnum) && opener_ok {
                    if let Some(close) = find_single(c, inner_start, ch) {
                        let closer_ok =
                            !underscore || !(close + 1 < c.len() && c[close + 1].is_alphanumeric());
                        if closer_ok && close > inner_start {
                            flush_text(&mut out, &mut buf);
                            out.push(Inline::Italic(parse_inline_chars(&c[inner_start..close])));
                            i = close + 1;
                            continue;
                        }
                    }
                }
                buf.push(ch);
                i += 1;
            }
            '~' if i + 1 < c.len() && c[i + 1] == '~' => {
                let inner_start = i + 2;
                let opener_ok = inner_start < c.len() && !c[inner_start].is_whitespace();
                if opener_ok {
                    if let Some(close) = find_pair(c, inner_start, &['~', '~']) {
                        flush_text(&mut out, &mut buf);
                        out.push(Inline::Strike(parse_inline_chars(&c[inner_start..close])));
                        i = close + 2;
                        continue;
                    }
                }
                buf.push('~');
                i += 1;
            }
            '!' if i + 1 < c.len() && c[i + 1] == '[' => {
                // Images are not fetched here; show them as a link labelled with the alt text.
                if let Some((label, url, end)) = parse_link(c, i + 1) {
                    flush_text(&mut out, &mut buf);
                    let mut l = vec![Inline::Text("image: ".to_string())];
                    l.extend(parse_inline(&label));
                    out.push(Inline::Link { label: l, url });
                    i = end;
                    continue;
                }
                buf.push('!');
                i += 1;
            }
            '[' => {
                if let Some((label, url, end)) = parse_link(c, i) {
                    flush_text(&mut out, &mut buf);
                    out.push(Inline::Link {
                        label: parse_inline(&label),
                        url,
                    });
                    i = end;
                    continue;
                }
                buf.push('[');
                i += 1;
            }
            '<' => {
                if let Some(close) = c[i + 1..].iter().position(|&x| x == '>') {
                    let inner: String = c[i + 1..i + 1 + close].iter().collect();
                    let inner = inner.trim();
                    let is_url = inner.starts_with("http://")
                        || inner.starts_with("https://")
                        || inner.starts_with("mailto:");
                    if is_url && !inner.contains(' ') {
                        flush_text(&mut out, &mut buf);
                        out.push(Inline::Link {
                            label: vec![Inline::Text(inner.to_string())],
                            url: inner.to_string(),
                        });
                        i = i + 1 + close + 1;
                        continue;
                    }
                }
                buf.push('<');
                i += 1;
            }
            '$' => {
                if let Some(close) = find_math(c, i + 1) {
                    flush_text(&mut out, &mut buf);
                    out.push(Inline::Latex(c[i + 1..close].iter().collect()));
                    i = close + 1;
                    continue;
                }
                buf.push('$');
                i += 1;
            }
            'h' if starts_url(c, i) => {
                let end = url_end(c, i);
                let url: String = c[i..end].iter().collect();
                flush_text(&mut out, &mut buf);
                out.push(Inline::Link {
                    label: vec![Inline::Text(url.clone())],
                    url,
                });
                i = end;
            }
            '\n' => {
                flush_text(&mut out, &mut buf);
                out.push(Inline::Break);
                i += 1;
            }
            _ => {
                buf.push(ch);
                i += 1;
            }
        }
    }
    flush_text(&mut out, &mut buf);
    out
}

fn flush_text(out: &mut Vec<Inline>, buf: &mut String) {
    if !buf.is_empty() {
        out.push(Inline::Text(std::mem::take(buf)));
    }
}

fn count_run(c: &[char], i: usize, ch: char) -> usize {
    c[i..].iter().take_while(|x| **x == ch).count()
}

/// Finds a closing backtick run of exactly `run` backticks; returns (index after closer, span text).
fn find_code_span(c: &[char], from: usize, run: usize) -> Option<(usize, String)> {
    let mut i = from;
    while i < c.len() {
        if c[i] == '`' {
            let n = count_run(c, i, '`');
            if n == run {
                let raw: String = c[from..i].iter().collect();
                let text = if raw.len() >= 2
                    && raw.starts_with(' ')
                    && raw.ends_with(' ')
                    && !raw.trim().is_empty()
                {
                    raw[1..raw.len() - 1].to_string()
                } else {
                    raw
                };
                return Some((i + n, text));
            }
            i += n;
        } else {
            i += 1;
        }
    }
    None
}

/// Finds `pat` starting at/after `from`; skips backslash-escaped chars, requires non-empty content
/// and a closer that is not preceded by whitespace.
fn find_pair(c: &[char], from: usize, pat: &[char]) -> Option<usize> {
    let mut i = from;
    while i + pat.len() <= c.len() {
        if c[i] == '\\' {
            i += 2;
            continue;
        }
        if c[i..i + pat.len()] == *pat && i > from && !c[i - 1].is_whitespace() {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Finds a single-char closer, skipping `**`/`__` pairs (those belong to bold).
fn find_single(c: &[char], from: usize, ch: char) -> Option<usize> {
    let mut i = from;
    while i < c.len() {
        if c[i] == '\\' {
            i += 2;
            continue;
        }
        if c[i] == ch {
            if i + 1 < c.len() && c[i + 1] == ch {
                i += 2;
                continue;
            }
            if i > from && !c[i - 1].is_whitespace() {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// Closing `$` for inline math on the same line; content must not be space padded.
fn find_math(c: &[char], from: usize) -> Option<usize> {
    if from >= c.len() || c[from].is_whitespace() || c[from] == '$' {
        return None;
    }
    let mut i = from;
    while i < c.len() {
        match c[i] {
            '\\' => {
                i += 2;
                continue;
            }
            '\n' => return None,
            '$' if i > from && !c[i - 1].is_whitespace() => {
                if i + 1 < c.len() && c[i + 1] == '$' {
                    i += 2;
                    continue;
                }
                return Some(i);
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// `[label](url)` starting at `open` (the `[`). Returns (label, url, index after `)`).
fn parse_link(c: &[char], open: usize) -> Option<(String, String, usize)> {
    if c.get(open) != Some(&'[') {
        return None;
    }
    let mut depth = 0usize;
    let mut i = open;
    let mut close = None;
    while i < c.len() {
        match c[i] {
            '\\' => {
                i += 2;
                continue;
            }
            '[' => depth += 1,
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    let close = close?;
    if c.get(close + 1) != Some(&'(') {
        return None;
    }
    let mut pdepth = 0usize;
    let mut j = close + 1;
    let mut pclose = None;
    while j < c.len() {
        match c[j] {
            '(' => pdepth += 1,
            ')' => {
                pdepth = pdepth.saturating_sub(1);
                if pdepth == 0 {
                    pclose = Some(j);
                    break;
                }
            }
            '\n' => return None,
            _ => {}
        }
        j += 1;
    }
    let pclose = pclose?;
    let label: String = c[open + 1..close].iter().collect();
    let raw: String = c[close + 2..pclose].iter().collect();
    let raw = raw.trim();
    let url_part = match raw.find(char::is_whitespace) {
        Some(k) => &raw[..k],
        None => raw,
    };
    let url = url_part
        .trim_start_matches('<')
        .trim_end_matches('>')
        .to_string();
    Some((label, url, pclose + 1))
}

fn starts_url(c: &[char], i: usize) -> bool {
    let rest: String = c[i..(i + 8).min(c.len())].iter().collect();
    if !(rest.starts_with("http://") || rest.starts_with("https://")) {
        return false;
    }
    if i > 0 {
        let p = c[i - 1];
        if !(p.is_whitespace() || p == '(' || p == '[') {
            return false;
        }
    }
    true
}

fn url_end(c: &[char], i: usize) -> usize {
    let mut j = i;
    while j < c.len() {
        let ch = c[j];
        if ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '`') {
            break;
        }
        j += 1;
    }
    while j > i && matches!(c[j - 1], '.' | ',' | ';' | ':' | '!' | '?' | ')') {
        j -= 1;
    }
    j
}

// ── egui renderer ───────────────────────────────────────────────────────────────────────────
#[derive(Clone, Copy)]
struct Txt {
    size: f32,
    color: Color32,
}

#[derive(Clone, Copy)]
struct MdStyle {
    size: f32,
    color: Color32,
    bold: bool,
    italic: bool,
    strike: bool,
    link: bool,
}

struct LinkSpan {
    start: usize,
    end: usize,
    url: String,
}

/// Renders assistant text as markdown. Pure function: no app state.
pub(crate) fn render(ui: &mut egui::Ui, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    let blocks = parse(text);
    let look = look(ui);
    let txt = Txt {
        size: if look.desktop { 17.0 } else { 18.0 },
        color: look.fg,
    };
    render_blocks(ui, &blocks, &look, txt);
}

fn render_blocks(ui: &mut egui::Ui, blocks: &[Block], look: &Look, txt: Txt) {
    for (n, b) in blocks.iter().enumerate() {
        if n > 0 {
            ui.add_space(8.0);
        }
        render_block(ui, b, look, txt);
    }
}

fn render_block(ui: &mut egui::Ui, block: &Block, look: &Look, txt: Txt) {
    match block {
        Block::Heading { level, content } => {
            let size = match level {
                1 => 28.0,
                2 => 24.0,
                3 => 21.0,
                4 => 19.0,
                5 => 17.0,
                _ => 16.0,
            };
            let st = MdStyle {
                size,
                color: look.head,
                bold: true,
                italic: false,
                strike: false,
                link: false,
            };
            let (job, links) = job_of_styled(content, &st, look, ui.available_width());
            text_label(ui, job, links, look);
        }
        Block::Paragraph(content) => {
            let st = MdStyle {
                size: txt.size,
                color: txt.color,
                bold: false,
                italic: false,
                strike: false,
                link: false,
            };
            let (job, links) = job_of_styled(content, &st, look, ui.available_width());
            text_label(ui, job, links, look);
        }
        Block::Code { lang, code } => render_code(ui, lang, code, look),
        Block::Quote(inner) => render_quote(ui, inner, look, txt),
        Block::Rule => {
            ui.add_space(2.0);
            ui.add(egui::Separator::default().horizontal().spacing(6.0));
            ui.add_space(2.0);
        }
        Block::List(list) => render_list(ui, list, look, txt, 0),
        Block::Table { head, aligns, rows } => render_table(ui, head, aligns, rows, look, txt),
        Block::Latex(body) => {
            egui::Frame::new()
                .fill(look.code_bg)
                .corner_radius(8)
                .stroke(Stroke::new(1.0, look.border))
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let job = egui::text::LayoutJob::simple(
                        body.clone(),
                        FontId::new(
                            if look.desktop { 14.0 } else { 15.0 },
                            FontFamily::Monospace,
                        ),
                        look.fg,
                        ui.available_width(),
                    );
                    ui.add(egui::Label::new(job).wrap().selectable(true));
                });
        }
    }
}

fn job_of(
    inlines: &[Inline],
    txt: Txt,
    look: &Look,
    max_width: f32,
) -> (egui::text::LayoutJob, Vec<LinkSpan>) {
    let st = MdStyle {
        size: txt.size,
        color: txt.color,
        bold: false,
        italic: false,
        strike: false,
        link: false,
    };
    job_of_styled(inlines, &st, look, max_width)
}

fn job_of_styled(
    inlines: &[Inline],
    st: &MdStyle,
    look: &Look,
    max_width: f32,
) -> (egui::text::LayoutJob, Vec<LinkSpan>) {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = max_width.max(40.0);
    let mut links: Vec<LinkSpan> = Vec::new();
    push_inlines(&mut job, inlines, st, look, &mut links);
    if job.sections.is_empty() {
        // epaint assumes at least one section; an empty inline run (e.g. "[](url)") still needs one.
        job.append(" ", 0.0, fmt_for(st, look));
    }
    (job, links)
}

fn fmt_for(st: &MdStyle, look: &Look) -> egui::text::TextFormat {
    let fam = if st.bold {
        bold()
    } else {
        FontFamily::Proportional
    };
    let color = if st.link { look.accent } else { st.color };
    egui::text::TextFormat {
        font_id: FontId::new(st.size, fam),
        color,
        italics: st.italic,
        strikethrough: if st.strike {
            Stroke::new(1.0, color)
        } else {
            Stroke::NONE
        },
        underline: if st.link {
            Stroke::new(1.0, look.accent)
        } else {
            Stroke::NONE
        },
        ..Default::default()
    }
}

fn push_inlines(
    job: &mut egui::text::LayoutJob,
    inlines: &[Inline],
    st: &MdStyle,
    look: &Look,
    links: &mut Vec<LinkSpan>,
) {
    for part in inlines {
        match part {
            Inline::Text(s) => {
                if !s.is_empty() {
                    job.append(s, 0.0, fmt_for(st, look));
                }
            }
            Inline::Bold(v) => push_inlines(job, v, &MdStyle { bold: true, ..*st }, look, links),
            Inline::Italic(v) => push_inlines(
                job,
                v,
                &MdStyle {
                    italic: true,
                    ..*st
                },
                look,
                links,
            ),
            Inline::Strike(v) => push_inlines(
                job,
                v,
                &MdStyle {
                    strike: true,
                    ..*st
                },
                look,
                links,
            ),
            Inline::Code(s) => {
                if !s.is_empty() {
                    let mut f = fmt_for(st, look);
                    f.font_id = FontId::new(st.size * 0.9, FontFamily::Monospace);
                    f.background = look.code_bg;
                    f.background_corner_radius = egui::CornerRadius::same(4);
                    f.background_margin = egui::Margin::symmetric(3, 1);
                    job.append(s, 0.0, f);
                }
            }
            Inline::Latex(s) => {
                if !s.is_empty() {
                    let mut f = fmt_for(st, look);
                    f.font_id = FontId::new(st.size * 0.9, FontFamily::Monospace);
                    f.background = look.code_bg;
                    f.background_corner_radius = egui::CornerRadius::same(4);
                    f.background_margin = egui::Margin::symmetric(3, 1);
                    f.italics = true;
                    job.append(s, 0.0, f);
                }
            }
            Inline::Link { label, url } => {
                let start = job.text.chars().count();
                push_inlines(job, label, &MdStyle { link: true, ..*st }, look, links);
                let end = job.text.chars().count();
                if end > start {
                    links.push(LinkSpan {
                        start,
                        end,
                        url: url.clone(),
                    });
                }
            }
            Inline::Break => job.append("\n", 0.0, fmt_for(st, look)),
        }
    }
}

/// Draws a layout job, making link spans clickable (opens through android::open_url, else egui).
fn text_label(
    ui: &mut egui::Ui,
    job: egui::text::LayoutJob,
    links: Vec<LinkSpan>,
    look: &Look,
) -> egui::Response {
    if links.is_empty() {
        return ui.add(egui::Label::new(job).wrap().selectable(true));
    }
    let resp = ui.add(
        egui::Label::new(job.clone())
            .wrap()
            .sense(Sense::click())
            .selectable(true),
    );
    let pointer = resp.interact_pointer_pos().or_else(|| resp.hover_pos());
    if let Some(pos) = pointer {
        if resp.rect.contains(pos) {
            if let Some(hit) = link_at(ui, &job, &links, resp.rect, pos) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    open_link(ui, &hit);
                }
            }
        }
    }
    let _ = look;
    resp
}

fn link_at(
    ui: &egui::Ui,
    job: &egui::text::LayoutJob,
    links: &[LinkSpan],
    rect: egui::Rect,
    pos: egui::Pos2,
) -> Option<String> {
    // Layout the same job at the same width to map pointer -> character index.
    let galley = ui.painter().layout_job(job.clone());
    let local = pos - rect.min;
    if local.x < 0.0 || local.y < 0.0 {
        return None;
    }
    let cc = galley.cursor_from_pos(local);
    let idx = cc.index.0;
    links
        .iter()
        .find(|l| idx >= l.start && idx < l.end)
        .map(|l| l.url.clone())
}

fn open_link(ui: &egui::Ui, url: &str) {
    if url.is_empty() {
        return;
    }
    if !android::open_url(url) {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

fn content_id(ui: &egui::Ui, tag: &str, content: &str) -> egui::Id {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    tag.hash(&mut h);
    content.hash(&mut h);
    // Cursor y keeps two identical blocks apart inside the same parent Ui, and is stable per frame.
    let y = ui.cursor().top().max(0.0) as i32;
    ui.make_persistent_id((tag, h.finish(), y))
}

fn render_code(ui: &mut egui::Ui, lang: &str, code: &str, look: &Look) {
    let id = content_id(ui, "mdcode", &format!("{lang}\n{code}"));
    egui::Frame::new()
        .fill(look.code_bg)
        .corner_radius(10)
        .stroke(Stroke::new(1.0, look.border))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let label = if lang.is_empty() { "code" } else { lang };
                ui.label(
                    RichText::new(label)
                        .color(look.muted)
                        .size(12.0)
                        .monospace(),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let now = ui.input(|i| i.time);
                    let copied_at: f64 = ui
                        .ctx()
                        .data(|d| d.get_temp(id.with("copy")).unwrap_or(0.0));
                    let copied = copied_at > 0.0 && now - copied_at < 1.6;
                    if copied {
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(200));
                    }
                    let label = if copied { "Copied" } else { "Copy" };
                    let h = if look.desktop { 26.0 } else { 44.0 };
                    let btn = egui::Button::new(RichText::new(label).size(13.0).color(look.fg))
                        .fill(look.card)
                        .stroke(Stroke::new(1.0, look.border))
                        .corner_radius(6)
                        .min_size(egui::vec2(64.0, h));
                    if ui.add(btn).clicked() {
                        ui.ctx().copy_text(code.to_string());
                        ui.ctx().data_mut(|d| d.insert_temp(id.with("copy"), now));
                    }
                });
            });
            let font = FontId::new(
                if look.desktop { 14.0 } else { 15.0 },
                FontFamily::Monospace,
            );
            let job = egui::text::LayoutJob::simple(
                code.to_string(),
                font,
                look.fg,
                ui.available_width(),
            );
            // Long blocks scroll inside the card instead of pushing the transcript off screen.
            if code.lines().count() > 24 {
                egui::ScrollArea::vertical()
                    .id_salt(id.with("scroll"))
                    .max_height(380.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(job).wrap().selectable(true));
                    });
            } else {
                ui.add(egui::Label::new(job).wrap().selectable(true));
            }
        });
}

fn render_quote(ui: &mut egui::Ui, inner: &[Block], look: &Look, txt: Txt) {
    let top = ui.cursor().top();
    let left = ui.cursor().left();
    let qt = Txt {
        size: txt.size,
        color: look.muted,
    };
    ui.horizontal_top(|ui| {
        ui.add_space(14.0);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            render_blocks(ui, inner, look, qt);
        });
    });
    let bottom = ui.cursor().top() - 6.0;
    if bottom > top {
        let bar =
            egui::Rect::from_min_max(egui::pos2(left + 3.0, top), egui::pos2(left + 6.0, bottom));
        ui.painter()
            .rect_filled(bar, 1.5, look.accent.gamma_multiply(0.55));
    }
}

fn render_list(ui: &mut egui::Ui, list: &List, look: &Look, txt: Txt, depth: usize) {
    let indent = depth as f32 * 16.0;
    let marker_w = if list.ordered { 28.0 } else { 18.0 };
    let n = list.items.len();
    for (idx, item) in list.items.iter().enumerate() {
        ui.horizontal_top(|ui| {
            ui.add_space(indent);
            let (r, p) = ui.allocate_painter(egui::vec2(marker_w, txt.size + 4.0), Sense::hover());
            match item.task {
                Some(done) => draw_checkbox(&p, r.rect, done, look),
                None if list.ordered => {
                    let num = format!("{}.", list.start + idx as u64);
                    p.text(
                        egui::pos2(r.rect.right() - 5.0, r.rect.center().y),
                        Align2::RIGHT_CENTER,
                        num,
                        FontId::new(txt.size * 0.95, FontFamily::Proportional),
                        look.muted,
                    );
                }
                None => {
                    p.text(
                        egui::pos2(r.rect.left() + 7.0, r.rect.center().y),
                        Align2::CENTER_CENTER,
                        "•",
                        FontId::new(txt.size, FontFamily::Proportional),
                        look.muted,
                    );
                }
            }
            let style = MdStyle {
                size: txt.size,
                color: if item.task == Some(true) {
                    look.muted
                } else {
                    txt.color
                },
                bold: false,
                italic: false,
                strike: item.task == Some(true),
                link: false,
            };
            let (job, links) = job_of_styled(&item.content, &style, look, ui.available_width());
            text_label(ui, job, links, look);
        });
        if !item.sub.is_empty() {
            ui.horizontal_top(|ui| {
                ui.add_space(indent);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    for b in &item.sub {
                        match b {
                            Block::List(sub) => render_list(ui, sub, look, txt, depth + 1),
                            other => render_block(ui, other, look, txt),
                        }
                    }
                });
            });
        }
        if idx + 1 < n {
            ui.add_space(3.0);
        }
    }
}

fn draw_checkbox(p: &egui::Painter, rect: egui::Rect, done: bool, look: &Look) {
    let size = 13.0;
    let c = egui::pos2(rect.left() + 8.0, rect.center().y);
    let r = egui::Rect::from_center_size(c, egui::vec2(size, size));
    let stroke = Stroke::new(1.4, if done { look.accent } else { look.muted });
    p.rect(
        r,
        3.0,
        Color32::TRANSPARENT,
        stroke,
        egui::StrokeKind::Inside,
    );
    if done {
        let tick = Stroke::new(2.0, look.accent);
        p.add(egui::Shape::line(
            vec![
                egui::pos2(r.left() + 2.5, r.center().y),
                egui::pos2(r.center().x - 0.5, r.bottom() - 3.0),
                egui::pos2(r.right() - 2.0, r.top() + 2.5),
            ],
            tick,
        ));
    }
}

fn render_table(
    ui: &mut egui::Ui,
    head: &[Vec<Inline>],
    aligns: &[ColAlign],
    rows: &[Vec<Vec<Inline>>],
    look: &Look,
    txt: Txt,
) {
    let ncols = head.len().max(1);
    let mut seed = String::new();
    for c in head {
        seed.push_str(&format!("{c:?};"));
    }
    seed.push_str(&format!("{}x{}", rows.len(), ncols));
    let id = content_id(ui, "mdtable", &seed);
    let avail = ui.available_width();
    let gap = 14.0;
    let col_w = ((avail - 16.0 - gap * (ncols as f32 - 1.0)) / ncols as f32).max(56.0);
    egui::Frame::new()
        .fill(look.card)
        .corner_radius(8)
        .stroke(Stroke::new(1.0, look.border))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            egui::Grid::new(id)
                .num_columns(ncols)
                .spacing([gap, 5.0])
                .show(ui, |ui| {
                    for (ci, cell) in head.iter().enumerate() {
                        let align = aligns.get(ci).copied().unwrap_or(ColAlign::Left);
                        let st = MdStyle {
                            size: txt.size - 1.0,
                            color: look.head,
                            bold: true,
                            italic: false,
                            strike: false,
                            link: false,
                        };
                        table_cell(ui, cell, col_w, align, &st, look);
                    }
                    ui.end_row();
                    for row in rows {
                        for ci in 0..ncols {
                            let align = aligns.get(ci).copied().unwrap_or(ColAlign::Left);
                            let st = MdStyle {
                                size: txt.size - 1.0,
                                color: txt.color,
                                bold: false,
                                italic: false,
                                strike: false,
                                link: false,
                            };
                            match row.get(ci) {
                                Some(cell) => table_cell(ui, cell, col_w, align, &st, look),
                                None => {
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(col_w, 0.0),
                                        Layout::left_to_right(Align::Min),
                                        |ui| {
                                            ui.set_min_width(col_w);
                                        },
                                    );
                                }
                            }
                        }
                        ui.end_row();
                    }
                });
        });
}

fn table_cell(
    ui: &mut egui::Ui,
    inlines: &[Inline],
    width: f32,
    align: ColAlign,
    st: &MdStyle,
    look: &Look,
) {
    ui.allocate_ui_with_layout(egui::vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_min_width(width);
        ui.set_max_width(width);
        let (mut job, links) = job_of_styled(inlines, st, look, width);
        job.halign = match align {
            ColAlign::Left => egui::Align::LEFT,
            ColAlign::Center => egui::Align::Center,
            ColAlign::Right => egui::Align::RIGHT,
        };
        text_label(ui, job, links, look);
    });
}

// ── tests ───────────────────────────────────────────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Inline {
        Inline::Text(s.to_string())
    }

    #[test]
    fn empty_input_has_no_blocks() {
        assert!(parse("").is_empty());
        assert!(parse("\n  \n").is_empty());
    }

    #[test]
    fn paragraph_keeps_line_breaks() {
        let b = parse("hello world\nsecond line\n\nnext paragraph");
        assert_eq!(
            b,
            vec![
                Block::Paragraph(vec![t("hello world"), Inline::Break, t("second line")]),
                Block::Paragraph(vec![t("next paragraph")]),
            ]
        );
    }

    #[test]
    fn headings_levels_and_closing_hashes() {
        let b = parse("# One\n## Two ##\n###### six\n####### not a heading\n#not");
        assert_eq!(
            b,
            vec![
                Block::Heading {
                    level: 1,
                    content: vec![t("One")]
                },
                Block::Heading {
                    level: 2,
                    content: vec![t("Two")]
                },
                Block::Heading {
                    level: 6,
                    content: vec![t("six")]
                },
                Block::Paragraph(vec![t("####### not a heading"), Inline::Break, t("#not")]),
            ]
        );
    }

    #[test]
    fn heading_with_csharp_keeps_hash() {
        let b = parse("# C#");
        assert_eq!(
            b,
            vec![Block::Heading {
                level: 1,
                content: vec![t("C#")]
            }]
        );
    }

    #[test]
    fn fenced_code_with_language() {
        let b = parse("before\n```rust\nfn main() {\n    println!();\n}\n```\nafter");
        assert_eq!(
            b,
            vec![
                Block::Paragraph(vec![t("before")]),
                Block::Code {
                    lang: "rust".into(),
                    code: "fn main() {\n    println!();\n}".into()
                },
                Block::Paragraph(vec![t("after")]),
            ]
        );
    }

    #[test]
    fn unclosed_fence_takes_the_rest() {
        let b = parse("```\nline1\nline2");
        assert_eq!(
            b,
            vec![Block::Code {
                lang: "".into(),
                code: "line1\nline2".into()
            }]
        );
    }

    #[test]
    fn tilde_fence_and_fence_inside_text() {
        let b = parse("~~~python\nprint(1)\n~~~");
        assert_eq!(
            b,
            vec![Block::Code {
                lang: "python".into(),
                code: "print(1)".into()
            }]
        );
        let p = parse("a ``` b");
        assert_eq!(p, vec![Block::Paragraph(vec![t("a ``` b")])]);
    }

    #[test]
    fn inline_bold_italic_strike_code() {
        assert_eq!(
            parse_inline("**bold** and *it* and ~~gone~~ and `x+y`"),
            vec![
                t(""),
                Inline::Bold(vec![t("bold")]),
                t(" and "),
                Inline::Italic(vec![t("it")]),
                t(" and "),
                Inline::Strike(vec![t("gone")]),
                t(" and "),
                Inline::Code("x+y".into()),
            ]
            .into_iter()
            .filter(|i| *i != t(""))
            .collect::<Vec<_>>()
        );
    }

    #[test]
    fn nested_emphasis_and_underscores() {
        assert_eq!(
            parse_inline("**bold *inner* text**"),
            vec![Inline::Bold(vec![
                t("bold "),
                Inline::Italic(vec![t("inner")]),
                t(" text")
            ])]
        );
        // snake_case must stay literal
        assert_eq!(
            parse_inline("call read_file now"),
            vec![t("call read_file now")]
        );
        assert_eq!(
            parse_inline("_em_ here"),
            vec![Inline::Italic(vec![t("em")]), t(" here")]
        );
    }

    #[test]
    fn unmatched_delimiters_stay_text() {
        assert_eq!(parse_inline("2 * 3 * 4"), vec![t("2 * 3 * 4")]);
        assert_eq!(parse_inline("**open"), vec![t("**open")]);
        assert_eq!(parse_inline("a ` b"), vec![t("a ` b")]);
    }

    #[test]
    fn code_span_with_double_backticks() {
        assert_eq!(
            parse_inline("``a ` b``"),
            vec![Inline::Code("a ` b".into())]
        );
        assert_eq!(
            parse_inline("` spaced `"),
            vec![Inline::Code("spaced".into())]
        );
    }

    #[test]
    fn links_and_autolinks() {
        assert_eq!(
            parse_inline("see [the docs](https://example.com/a) now"),
            vec![
                t("see "),
                Inline::Link {
                    label: vec![t("the docs")],
                    url: "https://example.com/a".into()
                },
                t(" now"),
            ]
        );
        assert_eq!(
            parse_inline("<https://example.com>"),
            vec![Inline::Link {
                label: vec![t("https://example.com")],
                url: "https://example.com".into()
            }]
        );
        assert_eq!(
            parse_inline("go to https://example.com/x."),
            vec![
                t("go to "),
                Inline::Link {
                    label: vec![t("https://example.com/x")],
                    url: "https://example.com/x".into()
                },
                t("."),
            ]
        );
        assert_eq!(parse_inline("[not a link]"), vec![t("[not a link]")]);
        assert_eq!(
            parse_inline("[**bold** link](https://x.y)"),
            vec![Inline::Link {
                label: vec![Inline::Bold(vec![t("bold")]), t(" link")],
                url: "https://x.y".into()
            }]
        );
    }

    #[test]
    fn bullet_list_basic() {
        let b = parse("- one\n- two\n- three");
        assert_eq!(
            b,
            vec![Block::List(List {
                ordered: false,
                start: 1,
                items: vec![
                    ListItem {
                        task: None,
                        content: vec![t("one")],
                        sub: vec![]
                    },
                    ListItem {
                        task: None,
                        content: vec![t("two")],
                        sub: vec![]
                    },
                    ListItem {
                        task: None,
                        content: vec![t("three")],
                        sub: vec![]
                    },
                ],
            })]
        );
    }

    #[test]
    fn nested_list_two_levels() {
        let b = parse("- one\n  - child a\n  - child b\n- two");
        let Block::List(list) = &b[0] else {
            panic!("expected list")
        };
        assert_eq!(list.items.len(), 2);
        assert_eq!(list.items[0].content, vec![t("one")]);
        let sub = match &list.items[0].sub[0] {
            Block::List(l) => l,
            other => panic!("expected nested list, got {other:?}"),
        };
        assert_eq!(sub.items.len(), 2);
        assert_eq!(sub.items[0].content, vec![t("child a")]);
        assert_eq!(sub.items[1].content, vec![t("child b")]);
        assert_eq!(list.items[1].content, vec![t("two")]);
    }

    #[test]
    fn ordered_list_start_and_switch() {
        let b = parse("3. third\n4. fourth");
        assert_eq!(
            b,
            vec![Block::List(List {
                ordered: true,
                start: 3,
                items: vec![
                    ListItem {
                        task: None,
                        content: vec![t("third")],
                        sub: vec![]
                    },
                    ListItem {
                        task: None,
                        content: vec![t("fourth")],
                        sub: vec![]
                    },
                ],
            })]
        );
        // switching marker kind starts a new list
        let b2 = parse("- a\n1. b");
        assert_eq!(b2.len(), 2);
    }

    #[test]
    fn task_list() {
        let b = parse("- [ ] todo\n- [x] done\n- [X] also done");
        let Block::List(list) = &b[0] else {
            panic!("expected list")
        };
        assert_eq!(list.items[0].task, Some(false));
        assert_eq!(list.items[0].content, vec![t("todo")]);
        assert_eq!(list.items[1].task, Some(true));
        assert_eq!(list.items[1].content, vec![t("done")]);
        assert_eq!(list.items[2].task, Some(true));
    }

    #[test]
    fn list_continuation_text_joins_with_break() {
        let b = parse("- first line\n  second line");
        let Block::List(list) = &b[0] else {
            panic!("expected list")
        };
        assert_eq!(
            list.items[0].content,
            vec![t("first line"), Inline::Break, t("second line")]
        );
    }

    #[test]
    fn blockquote_nested_blocks() {
        let b = parse("> quoted **text**\n> - item\n> > nested");
        let Block::Quote(inner) = &b[0] else {
            panic!("expected quote")
        };
        assert_eq!(
            inner[0],
            Block::Paragraph(vec![t("quoted "), Inline::Bold(vec![t("text")])])
        );
        assert!(matches!(inner[1], Block::List(_)));
        assert!(matches!(inner[2], Block::Quote(_)));
    }

    #[test]
    fn horizontal_rules() {
        assert_eq!(parse("---"), vec![Block::Rule]);
        assert_eq!(parse("* * *"), vec![Block::Rule]);
        assert_eq!(parse("___"), vec![Block::Rule]);
        // "- item" is a list, not a rule
        assert!(matches!(parse("- item")[0], Block::List(_)));
        // rule ends a paragraph
        assert_eq!(parse("above\n\n---\n\nbelow").len(), 3);
    }

    #[test]
    fn table_with_alignment() {
        let b =
            parse("| Name | Count | Note |\n|:-----|------:|:----:|\n| a | 1 | x |\n| b | 2 | y |");
        let Block::Table { head, aligns, rows } = &b[0] else {
            panic!("expected table")
        };
        assert_eq!(
            head,
            &vec![vec![t("Name")], vec![t("Count")], vec![t("Note")]]
        );
        assert_eq!(
            aligns,
            &vec![ColAlign::Left, ColAlign::Right, ColAlign::Center]
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0], vec![t("a")]);
        assert_eq!(rows[1][1], vec![t("2")]);
    }

    #[test]
    fn table_short_rows_are_padded() {
        let b = parse("a | b\n--|--\n1 |");
        let Block::Table { rows, .. } = &b[0] else {
            panic!("expected table")
        };
        assert_eq!(rows[0].len(), 2);
        assert_eq!(rows[0][1], Vec::<Inline>::new());
    }

    #[test]
    fn inline_and_block_latex() {
        assert_eq!(
            parse_inline("energy $E = mc^2$ here"),
            vec![t("energy "), Inline::Latex("E = mc^2".into()), t(" here")]
        );
        assert_eq!(parse_inline("costs $5 and $6"), vec![t("costs $5 and $6")]);
        assert_eq!(parse("$$\nx^2\n$$"), vec![Block::Latex("x^2".into())]);
        assert_eq!(parse("$$a+b$$"), vec![Block::Latex("a+b".into())]);
    }

    #[test]
    fn backslash_escapes() {
        assert_eq!(parse_inline("\\*not italic\\*"), vec![t("*not italic*")]);
    }

    #[test]
    fn image_becomes_labelled_link() {
        assert_eq!(
            parse_inline("![alt text](https://example.com/a.png)"),
            vec![Inline::Link {
                label: vec![t("image: "), t("alt text")],
                url: "https://example.com/a.png".into(),
            }]
        );
    }

    // Headless egui frames: no window, but the real layout/paint path runs, so panics and id clashes show up.
    fn shape_text(out: &egui::FullOutput) -> String {
        fn walk(shape: &egui::Shape, s: &mut String) {
            match shape {
                egui::Shape::Text(t) => {
                    s.push_str(t.galley.text());
                    s.push('\n');
                }
                egui::Shape::Vec(v) => {
                    for sh in v {
                        walk(sh, s);
                    }
                }
                _ => {}
            }
        }
        let mut s = String::new();
        for cs in &out.shapes {
            walk(&cs.shape, &mut s);
        }
        s
    }

    const SAMPLE: &str = r#"# Heading One
Some **bold**, *italic*, ~~strike~~, `inline code`, [a link](https://example.com) and $E = mc^2$.

```rust
fn main() {
    println!("hi");
}
```

- item one
  - nested a
  - nested b
- item two
  - [x] done task
  - [ ] open task

1. first
2. second

> quoted **text**
> > nested quote

| Name | Count |
|:-----|------:|
| a | 1 |
| b | 2 |

---

$$
\int_0^1 x\,dx = \frac{1}{2}
$$
"#;

    #[test]
    fn renders_markdown_headless_on_phone_and_desktop() {
        for wide in [false, true] {
            let ctx = egui::Context::default();
            if wide {
                ctx.set_visuals(crate::desktop_visuals());
                crate::install_fonts(&ctx, true);
            } else {
                crate::install_theme(&ctx);
            }
            let w = if wide { 900.0 } else { 390.0 };
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(w, 1800.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                render(ui, SAMPLE);
            });
            out.textures_delta.clear();
            let text = shape_text(&out);
            for needle in [
                "Heading One",
                "inline code",
                "fn main()",
                "item one",
                "nested a",
                "done task",
                "first",
                "quoted",
                "Count",
                "\\int_0^1",
            ] {
                assert!(
                    text.contains(needle),
                    "wide={wide}: missing {needle:?} in rendered text"
                );
            }
        }
    }

    #[test]
    fn renders_edge_cases_without_panicking() {
        let ctx = egui::Context::default();
        crate::install_theme(&ctx);
        for sample in [
            "",
            "   ",
            "[](https://x.y)",
            "```",
            "$$",
            "|",
            "- ",
            ">",
            "**",
            "[a](",
            "<https://x.y>",
        ] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(360.0, 900.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                render(ui, sample);
            });
            out.textures_delta.clear();
        }
    }

    /// Clicking a link span must emit an OpenUrl platform command (android::open_url is a no-op stub here).
    #[test]
    fn link_click_opens_url_headless() {
        let ctx = egui::Context::default();
        crate::install_theme(&ctx);
        let link = "https://example.com/xy";
        let run = |events: Vec<egui::Event>| -> egui::FullOutput {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(390.0, 400.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                render(ui, link);
            });
            out.textures_delta.clear();
            out
        };
        let out = run(vec![]);
        // Find the painted link text rect.
        let mut rect = None;
        for cs in &out.shapes {
            if let egui::Shape::Text(t) = &cs.shape {
                if t.galley.text().contains(link) {
                    rect = Some(t.visual_bounding_rect());
                }
            }
        }
        let rect = rect.expect("link text painted");
        let pos = rect.center();
        let _ = run(vec![egui::Event::PointerMoved(pos)]);
        let _ = run(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        }]);
        let out = run(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }]);
        let out2 = run(vec![]);
        let mut opened: Vec<String> = Vec::new();
        for o in [&out, &out2] {
            for cmd in &o.platform_output.commands {
                if let egui::OutputCommand::OpenUrl(u) = cmd {
                    opened.push(u.url.clone());
                }
            }
        }
        assert_eq!(
            opened,
            vec![link.to_string()],
            "clicking the link opens its URL"
        );
    }
}
