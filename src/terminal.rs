//! Terminal screen. WORKER-OWNED FILE: edit only this file (see WORKERS.md). Everything in the parent module is reachable via `super::*`.
//!
//! Desktop: a real PTY terminal emulator widget in egui (portable-pty + vte), running the user's
//! shell or `hermes chat` in $HOME. The emulator is a small VT100/xterm subset: grid, scrollback,
//! cursor addressing, erase, SGR colours (fg + bold + underline), OSC title, DSR replies.
//! Phone: no PTY can be spawned in the app, so commands run on the gateway host through the real
//! gateway methods `shell.exec` (needs a session id) and `cli.exec` (hermes CLI argv), plus
//! `terminal.resize` to tell the session the phone's column width.
use super::*;

#[derive(Default)]
pub(crate) struct State {
    #[cfg(not(target_os = "android"))]
    term: Option<pty::PtyTerm>,
    #[cfg(not(target_os = "android"))]
    err: String,
    #[cfg(not(target_os = "android"))]
    view_back: usize,

    #[cfg(target_os = "android")]
    cmd: String,
    #[cfg(target_os = "android")]
    use_cli: bool,
    #[cfg(target_os = "android")]
    out: Vec<(String, String)>,
    #[cfg(target_os = "android")]
    rx: Option<Answer>,
    #[cfg(target_os = "android")]
    resized_to: usize,
}

// ───────────────────────────── desktop PTY emulator ─────────────────────────────
#[cfg(not(target_os = "android"))]
mod pty {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::mpsc::{channel, Receiver, TryRecvError};

    const MAX_SCROLLBACK: usize = 2000;
    pub(super) const FONT_SIZE: f32 = 14.0;

    #[derive(Clone, Copy, PartialEq)]
    pub(super) struct Cell {
        pub(super) ch: char,
        pub(super) fg: Option<Color32>,
        pub(super) bold: bool,
        pub(super) underline: bool,
    }

    impl Default for Cell {
        fn default() -> Self {
            Self {
                ch: ' ',
                fg: None,
                bold: false,
                underline: false,
            }
        }
    }

    /// Screen grid + parser. `vte::Parser` calls `Perform` on self; the parser is kept in an
    /// Option so `feed` can take it out and hand `&mut self` to `advance` without a double borrow.
    pub(super) struct Grid {
        rows: usize,
        cols: usize,
        cells: Vec<Vec<Cell>>,
        scrollback: Vec<Vec<Cell>>,
        cursor_r: usize,
        cursor_c: usize,
        saved_cursor: Option<(usize, usize)>,
        pending_wrap: bool,
        fg: Option<Color32>,
        bold: bool,
        underline: bool,
        title: String,
        parser: Option<vte::Parser>,
        /// Replies the emulator must send back to the PTY (DSR cursor position).
        pub(super) responses: Vec<u8>,
    }

    impl Grid {
        pub(super) fn new(rows: usize, cols: usize) -> Self {
            let rows = rows.max(1);
            let cols = cols.max(1);
            Self {
                rows,
                cols,
                cells: vec![vec![Cell::default(); cols]; rows],
                scrollback: Vec::new(),
                cursor_r: 0,
                cursor_c: 0,
                saved_cursor: None,
                pending_wrap: false,
                fg: None,
                bold: false,
                underline: false,
                title: String::new(),
                parser: Some(vte::Parser::new()),
                responses: Vec::new(),
            }
        }

        pub(super) fn rows(&self) -> usize {
            self.rows
        }

        pub(super) fn cols(&self) -> usize {
            self.cols
        }

        pub(super) fn scrollback_len(&self) -> usize {
            self.scrollback.len()
        }

        pub(super) fn cursor(&self) -> (usize, usize) {
            (self.cursor_r, self.cursor_c)
        }

        pub(super) fn title(&self) -> &str {
            &self.title
        }

        pub(super) fn feed(&mut self, bytes: &[u8]) {
            let mut p = self.parser.take().unwrap_or_default();
            p.advance(self, bytes);
            self.parser = Some(p);
        }

        pub(super) fn resize(&mut self, rows: usize, cols: usize) {
            let rows = rows.max(1);
            let cols = cols.max(1);
            if rows == self.rows && cols == self.cols {
                return;
            }
            for row in &mut self.cells {
                row.resize(cols, Cell::default());
            }
            self.cells.resize(rows, vec![Cell::default(); cols]);
            self.rows = rows;
            self.cols = cols;
            self.cursor_r = self.cursor_r.min(rows - 1);
            self.cursor_c = self.cursor_c.min(cols - 1);
            self.pending_wrap = false;
        }

        /// Rows on screen for the given scrollback offset (0 = live screen). Mixed scrollback +
        /// live rows, exactly like a terminal scrolled back.
        pub(super) fn visible(&self, view_back: usize) -> Vec<&[Cell]> {
            let sb = self.scrollback.len();
            let back = view_back.min(sb);
            let start = sb - back;
            (0..self.rows)
                .map(|i| {
                    let idx = start + i;
                    if idx < sb {
                        self.scrollback[idx].as_slice()
                    } else {
                        self.cells[idx - sb].as_slice()
                    }
                })
                .collect()
        }

        fn clear_all(&mut self) {
            for row in &mut self.cells {
                *row = vec![Cell::default(); self.cols];
            }
            self.scrollback.clear();
            self.cursor_r = 0;
            self.cursor_c = 0;
            self.pending_wrap = false;
        }

        fn reset(&mut self) {
            for row in &mut self.cells {
                *row = vec![Cell::default(); self.cols];
            }
            self.cursor_r = 0;
            self.cursor_c = 0;
            self.saved_cursor = None;
            self.pending_wrap = false;
            self.fg = None;
            self.bold = false;
            self.underline = false;
        }

        fn linefeed(&mut self) {
            if self.cursor_r + 1 >= self.rows {
                self.scroll_up(1);
            } else {
                self.cursor_r += 1;
            }
        }

        fn scroll_up(&mut self, n: usize) {
            if self.rows == 0 {
                return;
            }
            for _ in 0..n.min(self.rows) {
                let row = self.cells.remove(0);
                if self.scrollback.len() >= MAX_SCROLLBACK {
                    self.scrollback.remove(0);
                }
                self.scrollback.push(row);
                self.cells.push(vec![Cell::default(); self.cols]);
            }
        }

        fn scroll_down(&mut self, n: usize) {
            if self.rows == 0 {
                return;
            }
            for _ in 0..n.min(self.rows) {
                self.cells.pop();
                self.cells.insert(0, vec![Cell::default(); self.cols]);
            }
        }

        fn sgr(&mut self, ps: &[u16]) {
            if ps.is_empty() {
                self.fg = None;
                self.bold = false;
                self.underline = false;
                return;
            }
            let mut i = 0;
            while i < ps.len() {
                match ps[i] {
                    0 => {
                        self.fg = None;
                        self.bold = false;
                        self.underline = false;
                    }
                    1 => self.bold = true,
                    4 => self.underline = true,
                    22 => self.bold = false,
                    24 => self.underline = false,
                    30..=37 => self.fg = Some(ansi_color(ps[i] as u8)),
                    39 => self.fg = None,
                    90..=97 => self.fg = Some(ansi_color((ps[i] - 90 + 8) as u8)),
                    38 => {
                        if ps.get(i + 1) == Some(&5) {
                            if let Some(&n) = ps.get(i + 2) {
                                self.fg = Some(color_256(n as u8));
                            }
                            i += 2;
                        } else if ps.get(i + 1) == Some(&2) {
                            let r = ps.get(i + 2).copied().unwrap_or(0) as u8;
                            let g = ps.get(i + 3).copied().unwrap_or(0) as u8;
                            let b = ps.get(i + 4).copied().unwrap_or(0) as u8;
                            self.fg = Some(Color32::from_rgb(r, g, b));
                            i += 4;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
        }

        /// Plain text of one live row (tests).
        pub(super) fn line_text(&self, row: usize) -> String {
            self.cells
                .get(row)
                .map(|r| {
                    r.iter()
                        .map(|c| c.ch)
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .unwrap_or_default()
        }

        /// Everything in scrollback + live screen, newline-joined, for the Copy button / tests.
        pub(super) fn full_text(&self) -> String {
            let mut out = String::new();
            for row in &self.scrollback {
                let line: String = row.iter().map(|c| c.ch).collect();
                out.push_str(line.trim_end());
                out.push('\n');
            }
            for row in 0..self.rows {
                out.push_str(&self.line_text(row));
                out.push('\n');
            }
            out
        }
    }

    impl vte::Perform for Grid {
        fn print(&mut self, c: char) {
            if self.rows == 0 || self.cols == 0 {
                return;
            }
            if self.pending_wrap {
                self.pending_wrap = false;
                self.cursor_c = 0;
                self.linefeed();
            }
            let (r, col) = (self.cursor_r, self.cursor_c);
            self.cells[r][col] = Cell {
                ch: c,
                fg: self.fg,
                bold: self.bold,
                underline: self.underline,
            };
            if self.cursor_c + 1 >= self.cols {
                self.pending_wrap = true;
            } else {
                self.cursor_c += 1;
            }
        }

        fn execute(&mut self, byte: u8) {
            match byte {
                b'\r' => {
                    self.cursor_c = 0;
                    self.pending_wrap = false;
                }
                b'\n' | 0x0b | 0x0c => {
                    self.pending_wrap = false;
                    self.linefeed();
                }
                0x08 => {
                    self.cursor_c = self.cursor_c.saturating_sub(1);
                    self.pending_wrap = false;
                }
                b'\t' if self.cols > 0 => {
                    let next = ((self.cursor_c / 8) + 1) * 8;
                    self.cursor_c = next.min(self.cols - 1);
                    self.pending_wrap = false;
                }
                _ => {}
            }
        }

        fn csi_dispatch(
            &mut self,
            params: &vte::Params,
            _intermediates: &[u8],
            _ignore: bool,
            action: char,
        ) {
            if self.rows == 0 || self.cols == 0 {
                return;
            }
            let ps: Vec<u16> = params
                .iter()
                .map(|p| p.first().copied().unwrap_or(0))
                .collect();
            let arg = |i: usize, d: u16| -> u16 {
                match ps.get(i).copied().unwrap_or(0) {
                    0 => d,
                    v => v,
                }
            };
            match action {
                'A' => self.cursor_r = self.cursor_r.saturating_sub(arg(0, 1) as usize),
                'B' => self.cursor_r = (self.cursor_r + arg(0, 1) as usize).min(self.rows - 1),
                'C' => {
                    self.cursor_c = (self.cursor_c + arg(0, 1) as usize).min(self.cols - 1);
                    self.pending_wrap = false;
                }
                'D' => {
                    self.cursor_c = self.cursor_c.saturating_sub(arg(0, 1) as usize);
                    self.pending_wrap = false;
                }
                'E' => {
                    self.cursor_r = (self.cursor_r + arg(0, 1) as usize).min(self.rows - 1);
                    self.cursor_c = 0;
                }
                'F' => {
                    self.cursor_r = self.cursor_r.saturating_sub(arg(0, 1) as usize);
                    self.cursor_c = 0;
                }
                'G' => {
                    self.cursor_c = (arg(0, 1) as usize - 1).min(self.cols - 1);
                    self.pending_wrap = false;
                }
                'd' => self.cursor_r = (arg(0, 1) as usize - 1).min(self.rows - 1),
                'H' | 'f' => {
                    self.cursor_r = (arg(0, 1) as usize - 1).min(self.rows - 1);
                    self.cursor_c = (arg(1, 1) as usize - 1).min(self.cols - 1);
                    self.pending_wrap = false;
                }
                'J' => {
                    let mode = ps.first().copied().unwrap_or(0);
                    let (r, c) = (self.cursor_r, self.cursor_c);
                    match mode {
                        0 => {
                            for x in c..self.cols {
                                self.cells[r][x] = Cell::default();
                            }
                            for y in r + 1..self.rows {
                                self.cells[y] = vec![Cell::default(); self.cols];
                            }
                        }
                        1 => {
                            for y in 0..r {
                                self.cells[y] = vec![Cell::default(); self.cols];
                            }
                            for x in 0..=c.min(self.cols - 1) {
                                self.cells[r][x] = Cell::default();
                            }
                        }
                        2 => {
                            for row in &mut self.cells {
                                *row = vec![Cell::default(); self.cols];
                            }
                        }
                        3 => self.clear_all(),
                        _ => {}
                    }
                    self.pending_wrap = false;
                }
                'K' => {
                    let mode = ps.first().copied().unwrap_or(0);
                    let (r, c) = (self.cursor_r, self.cursor_c);
                    match mode {
                        0 => {
                            for x in c..self.cols {
                                self.cells[r][x] = Cell::default();
                            }
                        }
                        1 => {
                            for x in 0..=c.min(self.cols - 1) {
                                self.cells[r][x] = Cell::default();
                            }
                        }
                        2 => self.cells[r] = vec![Cell::default(); self.cols],
                        _ => {}
                    }
                    self.pending_wrap = false;
                }
                'L' => {
                    let n = arg(0, 1) as usize;
                    let r = self.cursor_r;
                    for _ in 0..n.min(self.rows - r) {
                        self.cells.insert(r, vec![Cell::default(); self.cols]);
                        self.cells.pop();
                    }
                }
                'M' => {
                    let n = arg(0, 1) as usize;
                    let r = self.cursor_r;
                    for _ in 0..n.min(self.rows - r) {
                        self.cells.remove(r);
                        self.cells.push(vec![Cell::default(); self.cols]);
                    }
                }
                'P' => {
                    let n = (arg(0, 1) as usize).min(self.cols - self.cursor_c);
                    let row = &mut self.cells[self.cursor_r];
                    row.drain(self.cursor_c..self.cursor_c + n);
                    row.resize(self.cols, Cell::default());
                }
                '@' => {
                    let n = (arg(0, 1) as usize).min(self.cols - self.cursor_c);
                    let row = &mut self.cells[self.cursor_r];
                    for _ in 0..n {
                        row.insert(self.cursor_c, Cell::default());
                    }
                    row.truncate(self.cols);
                }
                'S' => self.scroll_up(arg(0, 1) as usize),
                'T' => self.scroll_down(arg(0, 1) as usize),
                'm' => self.sgr(&ps),
                's' => self.saved_cursor = Some((self.cursor_r, self.cursor_c)),
                'u' => {
                    if let Some((r, c)) = self.saved_cursor {
                        self.cursor_r = r.min(self.rows - 1);
                        self.cursor_c = c.min(self.cols - 1);
                    }
                }
                'n' => {
                    let mode = ps.first().copied().unwrap_or(0);
                    if mode == 6 {
                        let resp = format!("\x1b[{};{}R", self.cursor_r + 1, self.cursor_c + 1);
                        self.responses.extend_from_slice(resp.as_bytes());
                    } else if mode == 5 {
                        self.responses.extend_from_slice(b"\x1b[0n");
                    }
                }
                _ => {}
            }
        }

        fn esc_dispatch(&mut self, _intermediates: &[u8], _ignore: bool, byte: u8) {
            match byte {
                b'M' => {
                    if self.cursor_r == 0 {
                        self.scroll_down(1);
                    } else {
                        self.cursor_r -= 1;
                    }
                }
                b'D' => {
                    self.pending_wrap = false;
                    self.linefeed();
                }
                b'E' => {
                    self.cursor_c = 0;
                    self.pending_wrap = false;
                    self.linefeed();
                }
                b'7' => self.saved_cursor = Some((self.cursor_r, self.cursor_c)),
                b'8' => {
                    if let Some((r, c)) = self.saved_cursor {
                        self.cursor_r = r.min(self.rows - 1);
                        self.cursor_c = c.min(self.cols - 1);
                    }
                }
                b'c' => self.reset(),
                _ => {}
            }
        }

        fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
            if params.len() >= 2 && (params[0] == b"0" || params[0] == b"2") {
                self.title = String::from_utf8_lossy(params[1]).into_owned();
            }
        }
    }

    fn ansi_color(n: u8) -> Color32 {
        match n {
            0 => Color32::from_rgb(0x3b, 0x3b, 0x4a),
            1 => Color32::from_rgb(0xe0, 0x6c, 0x75),
            2 => Color32::from_rgb(0x98, 0xc3, 0x79),
            3 => Color32::from_rgb(0xe5, 0xc0, 0x7b),
            4 => Color32::from_rgb(0x61, 0xaf, 0xef),
            5 => Color32::from_rgb(0xc6, 0x78, 0xdd),
            6 => Color32::from_rgb(0x56, 0xc8, 0xd8),
            7 => Color32::from_rgb(0xd0, 0xd0, 0xd8),
            8 => Color32::from_rgb(0x6b, 0x6b, 0x7b),
            9 => Color32::from_rgb(0xff, 0x8a, 0x8a),
            10 => Color32::from_rgb(0xb5, 0xe8, 0x90),
            11 => Color32::from_rgb(0xff, 0xd6, 0x8a),
            12 => Color32::from_rgb(0x8a, 0xc4, 0xff),
            13 => Color32::from_rgb(0xdc, 0x9b, 0xf0),
            14 => Color32::from_rgb(0x7f, 0xe0, 0xf0),
            _ => Color32::from_rgb(0xff, 0xff, 0xff),
        }
    }

    fn color_256(n: u8) -> Color32 {
        match n {
            0..=15 => ansi_color(n),
            16..=231 => {
                let i = n - 16;
                let step = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                Color32::from_rgb(step(i / 36), step((i / 6) % 6), step(i % 6))
            }
            _ => {
                let g = 8 + (n - 232) * 10;
                Color32::from_rgb(g, g, g)
            }
        }
    }

    #[derive(Clone, Copy)]
    pub(super) enum Kind {
        Shell,
        Hermes,
    }

    pub(super) struct PtyTerm {
        pub(super) grid: Grid,
        master: Box<dyn portable_pty::MasterPty + Send>,
        writer: Box<dyn Write + Send>,
        child: Box<dyn portable_pty::Child + Send + Sync>,
        rx: Receiver<Vec<u8>>,
        closed: bool,
        exit_code: Option<u32>,
    }

    impl PtyTerm {
        pub(super) fn spawn(
            kind: Kind,
            rows: u16,
            cols: u16,
            ctx: egui::Context,
        ) -> Result<PtyTerm, String> {
            use portable_pty::{native_pty_system, CommandBuilder, PtySize};
            let size = PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            };
            let pair = native_pty_system()
                .openpty(size)
                .map_err(|e| format!("openpty: {e}"))?;
            let (program, args) = match kind {
                Kind::Shell => {
                    let sh = std::env::var("SHELL")
                        .ok()
                        .filter(|s| std::path::Path::new(s).exists())
                        .unwrap_or_else(|| "/bin/bash".into());
                    (sh, vec!["-l".to_string()])
                }
                Kind::Hermes => ("hermes".to_string(), vec!["chat".to_string()]),
            };
            let mut cmd = CommandBuilder::new(&program);
            cmd.args(&args);
            if let Some(home) = std::env::var_os("HOME") {
                cmd.cwd(home);
            }
            cmd.env("TERM", "xterm-256color");
            cmd.env("COLORTERM", "truecolor");
            let child = pair
                .slave
                .spawn_command(cmd)
                .map_err(|e| format!("spawn {program}: {e}"))?;
            drop(pair.slave);
            let mut reader = pair
                .master
                .try_clone_reader()
                .map_err(|e| format!("reader: {e}"))?;
            let writer = pair
                .master
                .take_writer()
                .map_err(|e| format!("writer: {e}"))?;
            let (tx, rx) = channel::<Vec<u8>>();
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send(buf[..n].to_vec()).is_err() {
                                break;
                            }
                            ctx.request_repaint();
                        }
                    }
                }
                ctx.request_repaint();
            });
            Ok(PtyTerm {
                grid: Grid::new(rows as usize, cols as usize),
                master: pair.master,
                writer,
                child,
                rx,
                closed: false,
                exit_code: None,
            })
        }

        pub(super) fn write(&mut self, data: &[u8]) {
            let _ = self.writer.write_all(data);
            let _ = self.writer.flush();
        }

        pub(super) fn resize(&mut self, rows: u16, cols: u16) {
            if rows == 0 || cols == 0 {
                return;
            }
            let _ = self.master.resize(portable_pty::PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
            self.grid.resize(rows as usize, cols as usize);
        }

        /// Pull all pending PTY output into the grid. Returns true when something arrived.
        pub(super) fn drain(&mut self) -> bool {
            let mut got = false;
            loop {
                match self.rx.try_recv() {
                    Ok(bytes) => {
                        self.grid.feed(&bytes);
                        got = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.closed = true;
                        break;
                    }
                }
            }
            if !self.grid.responses.is_empty() {
                let r = std::mem::take(&mut self.grid.responses);
                self.write(&r);
            }
            if self.closed && self.exit_code.is_none() {
                if let Ok(Some(st)) = self.child.try_wait() {
                    self.exit_code = Some(st.exit_code());
                }
            }
            got
        }

        pub(super) fn exited(&self) -> Option<u32> {
            if self.closed {
                Some(self.exit_code.unwrap_or(0))
            } else {
                None
            }
        }

        pub(super) fn clear(&mut self) {
            self.grid.clear_all();
        }

        pub(super) fn full_text(&self) -> String {
            self.grid.full_text()
        }
    }

    impl Drop for PtyTerm {
        fn drop(&mut self) {
            let _ = self.child.kill();
        }
    }

    /// egui key event -> bytes for the PTY. Printable text arrives via `Event::Text`, not here.
    pub(super) fn encode_key(key: egui::Key, mods: &egui::Modifiers) -> Vec<u8> {
        use egui::Key;
        let ctrl = mods.ctrl || mods.command;
        if ctrl && !mods.alt {
            // Control chars for Ctrl+letter, Ctrl+Space and the classic Ctrl+[ \ ] -.
            let name = key.name();
            if name.len() == 1 {
                let b = name.as_bytes()[0];
                if b.is_ascii_alphabetic() {
                    return vec![(b.to_ascii_lowercase() - b'a') + 1];
                }
            }
            match key {
                Key::Space => return vec![0],
                Key::OpenBracket => return vec![0x1b],
                Key::Backslash => return vec![0x1c],
                Key::CloseBracket => return vec![0x1d],
                Key::Minus => return vec![0x1f],
                _ => {}
            }
        }
        if mods.alt {
            // Esc-prefixed meta keys.
            let seq = encode_plain(key, mods);
            if !seq.is_empty() {
                let mut out = vec![0x1b];
                out.extend_from_slice(&seq);
                return out;
            }
        }
        encode_plain(key, mods)
    }

    fn encode_plain(key: egui::Key, mods: &egui::Modifiers) -> Vec<u8> {
        use egui::Key;
        let seq: &[u8] = match key {
            Key::Enter => b"\r",
            Key::Backspace => b"\x7f",
            Key::Tab => {
                if mods.shift {
                    b"\x1b[Z"
                } else {
                    b"\t"
                }
            }
            Key::Escape => b"\x1b",
            Key::ArrowUp => b"\x1b[A",
            Key::ArrowDown => b"\x1b[B",
            Key::ArrowRight => b"\x1b[C",
            Key::ArrowLeft => b"\x1b[D",
            Key::Home => b"\x1b[H",
            Key::End => b"\x1b[F",
            Key::PageUp => b"\x1b[5~",
            Key::PageDown => b"\x1b[6~",
            Key::Insert => b"\x1b[2~",
            Key::Delete => b"\x1b[3~",
            Key::F1 => b"\x1bOP",
            Key::F2 => b"\x1bOQ",
            Key::F3 => b"\x1bOR",
            Key::F4 => b"\x1bOS",
            Key::F5 => b"\x1b[15~",
            Key::F6 => b"\x1b[17~",
            Key::F7 => b"\x1b[18~",
            Key::F8 => b"\x1b[19~",
            Key::F9 => b"\x1b[20~",
            Key::F10 => b"\x1b[21~",
            Key::F11 => b"\x1b[23~",
            Key::F12 => b"\x1b[24~",
            _ => b"",
        };
        seq.to_vec()
    }
}

#[cfg(not(target_os = "android"))]
fn lighten(c: Color32, t: f32) -> Color32 {
    let f = |v: u8| (v as f32 + (255.0 - v as f32) * t).round() as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

#[cfg(not(target_os = "android"))]
fn append_run(
    job: &mut egui::text::LayoutJob,
    run: &mut String,
    font: &egui::FontId,
    color: Color32,
    underline: bool,
) {
    if run.is_empty() {
        return;
    }
    let fmt = egui::TextFormat {
        font_id: font.clone(),
        color,
        underline: if underline {
            Stroke::new(1.0, color)
        } else {
            Stroke::NONE
        },
        ..Default::default()
    };
    job.append(run, 0.0, fmt);
    run.clear();
}

impl HermesApp {
    /// Called each time the user navigates to this screen: kick off loads here.
    pub(crate) fn terminal_open(&mut self) {
        #[cfg(not(target_os = "android"))]
        {
            if self.terminal.term.is_none() {
                self.spawn_terminal(pty::Kind::Shell);
            }
        }
    }

    #[cfg(not(target_os = "android"))]
    fn spawn_terminal(&mut self, kind: pty::Kind) {
        match pty::PtyTerm::spawn(kind, 30, 100, self.ctx.clone()) {
            Ok(t) => {
                self.terminal.term = Some(t);
                self.terminal.err.clear();
                self.terminal.view_back = 0;
                self.status = match kind {
                    pty::Kind::Shell => "Shell started.".into(),
                    pty::Kind::Hermes => "hermes chat started.".into(),
                };
            }
            Err(e) => self.terminal.err = format!("Failed: {e}"),
        }
    }

    #[cfg(not(target_os = "android"))]
    fn terminal_desktop_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if let Some(t) = self.terminal.term.as_mut() {
            if t.drain() {
                self.terminal.view_back = 0;
            }
        }
        if self.header(ui, "Terminal") {
            return;
        }
        let mut action: Option<pty::Kind> = None;
        let mut clear = false;
        let mut copy = false;
        ui.horizontal_wrapped(|ui| {
            if ui.button("Shell").clicked() {
                action = Some(pty::Kind::Shell);
            }
            if ui.button("Hermes CLI").clicked() {
                action = Some(pty::Kind::Hermes);
            }
            if ui.button("Clear").clicked() {
                clear = true;
            }
            if ui.button("Copy").clicked() {
                copy = true;
            }
            if let Some(t) = &self.terminal.term {
                let title = t.grid.title();
                if !title.is_empty() {
                    ui.label(RichText::new(title).color(D_SUB).size(14.0));
                }
            }
        });
        if let Some(kind) = action {
            self.spawn_terminal(kind);
        }
        if !self.terminal.err.is_empty() {
            ui.label(
                RichText::new(&self.terminal.err)
                    .color(Color32::LIGHT_RED)
                    .size(15.0),
            );
        }
        if let Some(t) = self.terminal.term.as_mut() {
            if clear {
                t.clear();
                self.terminal.view_back = 0;
            }
            if copy {
                ctx.copy_text(t.full_text());
            }
            if let Some(code) = t.exited() {
                ui.label(
                    RichText::new(format!(
                        "Process exited (code {code}). Press Shell to start a new one."
                    ))
                    .color(Color32::from_rgb(0xd2, 0x99, 0x22))
                    .size(14.0),
                );
            }
            let font = egui::FontId::monospace(pty::FONT_SIZE);
            let (cw, rh) = ctx.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
            let (cw, rh) = (cw.max(4.0), rh.max(8.0));
            let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click());
            let pad = 6.0;
            let cols = (((resp.rect.width() - 2.0 * pad) / cw).floor() as usize).clamp(20, 400);
            let rows = (((resp.rect.height() - 2.0 * pad) / rh).floor() as usize).clamp(4, 300);
            if t.grid.cols() != cols || t.grid.rows() != rows {
                t.resize(rows as u16, cols as u16);
            }
            if resp.clicked() {
                resp.request_focus();
            }
            let focused = resp.has_focus();
            let mut view_back = self.terminal.view_back;

            if focused {
                let ctrl = ctx.input(|i| i.modifiers.ctrl || i.modifiers.command);
                let events = ctx.input(|i| i.events.clone());
                let mut send: Vec<u8> = Vec::new();
                for ev in events {
                    match ev {
                        egui::Event::Text(text) => {
                            // Enter/Tab arrive as Key; skip their text forms to avoid doubles.
                            if !ctrl
                                && !text.is_empty()
                                && text != "\r"
                                && text != "\n"
                                && text != "\t"
                            {
                                send.extend_from_slice(text.as_bytes());
                            }
                        }
                        egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } => {
                            if modifiers.shift && key == egui::Key::PageUp {
                                view_back = (view_back + rows).min(t.grid.scrollback_len());
                            } else if modifiers.shift && key == egui::Key::PageDown {
                                view_back = view_back.saturating_sub(rows);
                            } else {
                                send.extend_from_slice(&pty::encode_key(key, &modifiers));
                            }
                        }
                        egui::Event::Paste(text) => {
                            let fixed = text.replace("\r\n", "\r").replace('\n', "\r");
                            send.extend_from_slice(fixed.as_bytes());
                        }
                        _ => {}
                    }
                }
                if !send.is_empty() {
                    t.write(&send);
                    view_back = 0;
                }
            }
            if resp.hovered() {
                let dy = ctx.input(|i| i.smooth_scroll_delta.y);
                if dy != 0.0 {
                    let step = (dy.abs() / rh).ceil().max(1.0) as usize;
                    if dy > 0.0 {
                        view_back = (view_back + step).min(t.grid.scrollback_len());
                    } else {
                        view_back = view_back.saturating_sub(step);
                    }
                }
            }
            self.terminal.view_back = view_back;

            painter.rect_filled(resp.rect, 6.0, Color32::from_rgb(0x0b, 0x07, 0x14));
            painter.rect_stroke(
                resp.rect,
                6.0,
                Stroke::new(1.0, D_BORDER),
                egui::StrokeKind::Inside,
            );
            let left = resp.rect.left() + pad;
            let top = resp.rect.top() + pad;
            let visible = t.grid.visible(view_back);
            for (i, cells) in visible.iter().enumerate() {
                let y = top + i as f32 * rh;
                let mut end = cells.len();
                while end > 0 {
                    let c = &cells[end - 1];
                    if c.ch == ' ' && c.fg.is_none() && !c.bold && !c.underline {
                        end -= 1;
                    } else {
                        break;
                    }
                }
                if end == 0 {
                    continue;
                }
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = f32::INFINITY;
                let mut run = String::new();
                let mut cur: Option<(Color32, bool)> = None;
                for cell in &cells[..end] {
                    let base = cell.fg.unwrap_or(D_FG);
                    let color = if cell.bold { lighten(base, 0.35) } else { base };
                    let style = (color, cell.underline);
                    if cur != Some(style) {
                        if let Some((c, u)) = cur {
                            append_run(&mut job, &mut run, &font, c, u);
                        }
                        cur = Some(style);
                    }
                    run.push(cell.ch);
                }
                if let Some((c, u)) = cur {
                    append_run(&mut job, &mut run, &font, c, u);
                }
                let g = painter.layout_job(job);
                painter.galley(egui::pos2(left, y), g, D_FG);
            }
            if view_back == 0 {
                let (cr, cc) = t.grid.cursor();
                if cr < rows && cc < cols {
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(left + cc as f32 * cw, top + cr as f32 * rh),
                        egui::vec2(cw, rh),
                    );
                    if focused {
                        painter.rect_filled(
                            rect,
                            1.0,
                            Color32::from_rgba_unmultiplied(0x6d, 0x28, 0xd9, 160),
                        );
                    } else {
                        painter.rect_stroke(
                            rect,
                            1.0,
                            Stroke::new(1.0, D_SUB),
                            egui::StrokeKind::Inside,
                        );
                    }
                }
            } else {
                painter.text(
                    egui::pos2(resp.rect.right() - 10.0, resp.rect.bottom() - 8.0),
                    egui::Align2::RIGHT_BOTTOM,
                    format!("scrollback {view_back} · Shift+PageDown to return"),
                    egui::FontId::proportional(12.0),
                    D_SUB,
                );
            }
        } else if self.terminal.err.is_empty() {
            ui.label(RichText::new("Starting shell…").color(MUTED));
        }
    }

    #[cfg(target_os = "android")]
    fn terminal_phone_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(rx) = &self.terminal.rx {
            if let Ok(r) = rx.try_recv() {
                self.terminal.rx = None;
                let output = match r {
                    Ok(v) => {
                        if self.terminal.use_cli {
                            if v["blocked"].as_bool() == Some(true) {
                                format!("Blocked: {}", text_of(&v["hint"]))
                            } else {
                                let mut s = text_of(&v["output"]);
                                let code = v["code"].as_i64().unwrap_or(0);
                                if code != 0 {
                                    s.push_str(&format!("\n[exit {code}]"));
                                }
                                if s.trim().is_empty() {
                                    s = "(no output)".into();
                                }
                                s
                            }
                        } else {
                            let mut s = text_of(&v["stdout"]);
                            let err = text_of(&v["stderr"]);
                            if !err.trim().is_empty() {
                                if !s.is_empty() {
                                    s.push('\n');
                                }
                                s.push_str(&err);
                            }
                            let code = v["code"].as_i64().unwrap_or(0);
                            if code != 0 {
                                s.push_str(&format!("\n[exit {code}]"));
                            }
                            if s.trim().is_empty() {
                                s = "(no output)".into();
                            }
                            s
                        }
                    }
                    Err(e) => format!("Failed: {e}"),
                };
                if let Some(last) = self.terminal.out.last_mut() {
                    last.1 = output;
                }
            }
        }
        if self.header(ui, "Terminal") {
            return;
        }
        ui.add(
            egui::Label::new(
                RichText::new("Remote terminal: commands run on the gateway host via shell.exec (or hermes CLI via cli.exec).")
                    .color(MUTED)
                    .size(14.0),
            )
            .wrap(),
        );
        let sid = self.sid.clone().or_else(|| self.util_sid.clone());
        // Keep the session's column count in step with the phone width; terminal.resize is the
        // gateway's session method for exactly that.
        let cols = ((ui.available_width() / 8.0) as usize).clamp(40, 200);
        if self.terminal.resized_to != cols {
            if let (Some(c), Some(sid)) = (self.client.clone(), sid.clone()) {
                let _ = c.call("terminal.resize", json!({"session_id": sid, "cols": cols}));
                self.terminal.resized_to = cols;
            }
        }
        let mut run = false;
        ui.add_enabled_ui(self.terminal.rx.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                let w = (ui.available_width() - 190.0).max(120.0);
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.terminal.cmd)
                        .hint_text("command")
                        .desired_width(w)
                        .min_size(egui::vec2(w, 44.0)),
                );
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    run = true;
                }
                ui.checkbox(&mut self.terminal.use_cli, "hermes CLI");
                if ui
                    .add(egui::Button::new("Run").min_size(egui::vec2(64.0, 44.0)))
                    .clicked()
                {
                    run = true;
                }
            });
        });
        if self.terminal.rx.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Running on gateway…").color(MUTED).size(14.0));
            });
        }
        if run && !self.terminal.cmd.trim().is_empty() {
            let cmd = self.terminal.cmd.trim().to_string();
            let mut push = true;
            if let Some(c) = &self.client {
                if self.terminal.use_cli {
                    let argv: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
                    let rx = c.call("cli.exec", json!({"argv": argv, "timeout": 60}));
                    self.terminal.rx = Some(rx);
                    self.terminal
                        .out
                        .push((format!("$ hermes {cmd}"), "Running…".into()));
                } else if let Some(sid) = sid.clone() {
                    let rx = c.call("shell.exec", json!({"session_id": sid, "command": cmd}));
                    self.terminal.rx = Some(rx);
                    self.terminal
                        .out
                        .push((format!("$ {cmd}"), "Running…".into()));
                } else {
                    self.terminal.out.push((
                        format!("$ {cmd}"),
                        "Failed: no gateway session yet — open a chat first".into(),
                    ));
                    push = false;
                }
            } else {
                self.terminal
                    .out
                    .push((format!("$ {cmd}"), "Failed: not connected".into()));
                push = false;
            }
            if push {
                self.terminal.cmd.clear();
            }
        }
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                if self.terminal.out.is_empty() {
                    ui.label(RichText::new("No commands yet.").color(MUTED).size(15.0));
                }
                for (cmd, out) in &self.terminal.out {
                    ui.label(
                        RichText::new(cmd)
                            .monospace()
                            .color(Color32::from_rgb(0x9a, 0x92, 0xa8))
                            .size(13.0)
                            .strong(),
                    );
                    egui::Frame::new()
                        .fill(Color32::from_rgb(8, 8, 12))
                        .corner_radius(10)
                        .inner_margin(10)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                egui::Label::new(RichText::new(out).monospace().size(12.5))
                                    .wrap()
                                    .selectable(true),
                            );
                        });
                    ui.add_space(4.0);
                }
            });
    }

    pub(crate) fn terminal_ui(&mut self, ui: &mut egui::Ui) {
        #[cfg(target_os = "android")]
        self.terminal_phone_ui(ui);
        #[cfg(not(target_os = "android"))]
        self.terminal_desktop_ui(ui);
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::pty::*;

    fn grid(rows: usize, cols: usize, input: &[u8]) -> Grid {
        let mut g = Grid::new(rows, cols);
        g.feed(input);
        g
    }

    #[test]
    fn plain_text_and_crlf() {
        let g = grid(4, 20, b"hello\r\nworld");
        assert_eq!(g.line_text(0), "hello");
        assert_eq!(g.line_text(1), "world");
        assert_eq!(g.cursor(), (1, 5));
    }

    #[test]
    fn linefeed_scrolls_into_scrollback() {
        let g = grid(2, 10, b"one\r\ntwo\r\nthree");
        assert_eq!(g.scrollback_len(), 1);
        assert_eq!(g.line_text(0), "two");
        assert_eq!(g.line_text(1), "three");
        let vis = g.visible(1);
        let top: String = vis[0].iter().map(|c| c.ch).collect();
        assert!(top.starts_with("one"));
    }

    #[test]
    fn cursor_addressing_and_erase() {
        let g = grid(4, 12, b"abcd\x1b[2;3HXY\x1b[1;2H\x1b[K");
        assert_eq!(g.line_text(0), "a");
        assert_eq!(g.line_text(1), "  XY");
        assert_eq!(g.cursor(), (0, 1));
    }

    #[test]
    fn erase_display_and_clear() {
        let mut g = grid(3, 8, b"aaaa\r\nbbbb\r\ncccc");
        g.feed(b"\x1b[2J");
        assert_eq!(g.line_text(0), "");
        assert_eq!(g.line_text(1), "");
        assert_eq!(g.line_text(2), "");
        assert_eq!(g.full_text().trim(), "");
    }

    #[test]
    fn wrap_at_right_margin() {
        let g = grid(3, 5, b"abcdefg");
        assert_eq!(g.line_text(0), "abcde");
        assert_eq!(g.line_text(1), "fg");
    }

    #[test]
    fn backspace_and_tab() {
        let g = grid(2, 20, b"ab\x08X\tY");
        assert_eq!(g.line_text(0), "aX      Y");
    }

    #[test]
    fn sgr_colors_and_reset() {
        let mut g = Grid::new(2, 10);
        g.feed(b"\x1b[31mR\x1b[1;92mG\x1b[0mN");
        let row = g.visible(0);
        assert_eq!(row[0][0].ch, 'R');
        assert!(row[0][0].fg.is_some());
        assert!(row[0][1].bold);
        assert!(row[0][1].fg.is_some());
        assert_ne!(row[0][0].fg, row[0][1].fg);
        assert_eq!(row[0][2].fg, None);
        assert!(!row[0][2].bold);
        // 256-colour and truecolour forms.
        g.feed(b"\x1b[38;5;196mX\x1b[38;2;1;2;3mY");
        let row = g.visible(0);
        assert_eq!(row[0][3].fg, Some(egui::Color32::from_rgb(255, 0, 0)));
        assert_eq!(row[0][4].fg, Some(egui::Color32::from_rgb(1, 2, 3)));
    }

    #[test]
    fn osc_sets_title() {
        let g = grid(2, 10, b"\x1b]0;my-title\x07ok");
        assert_eq!(g.title(), "my-title");
        assert_eq!(g.line_text(0), "ok");
    }

    #[test]
    fn dsr_reports_cursor() {
        let mut g = Grid::new(4, 10);
        g.feed(b"ab\x1b[6n");
        assert_eq!(String::from_utf8_lossy(&g.responses), "\x1b[1;3R");
    }

    #[test]
    fn save_and_restore_cursor() {
        let g = grid(4, 10, b"ab\x1b7cd\x1b[2;1Hxy\x1b8Z");
        assert_eq!(g.line_text(0), "abZd");
        assert_eq!(g.line_text(1), "xy");
    }

    #[test]
    fn resize_keeps_content_in_bounds() {
        let mut g = grid(3, 10, b"hello");
        g.resize(2, 4);
        assert_eq!(g.rows(), 2);
        assert_eq!(g.cols(), 4);
        assert_eq!(g.line_text(0), "hell");
        assert_eq!(g.cursor(), (0, 3));
        g.feed(b"!\x1b[2;1Hok");
        assert_eq!(g.line_text(1), "ok");
    }

    #[test]
    fn key_encoding() {
        use egui::{Key, Modifiers};
        let none = Modifiers::NONE;
        assert_eq!(encode_key(Key::Enter, &none), b"\r");
        assert_eq!(encode_key(Key::Backspace, &none), vec![0x7f]);
        assert_eq!(encode_key(Key::ArrowUp, &none), b"\x1b[A");
        assert_eq!(encode_key(Key::ArrowLeft, &none), b"\x1b[D");
        assert_eq!(encode_key(Key::PageDown, &none), b"\x1b[6~");
        assert_eq!(encode_key(Key::Delete, &none), b"\x1b[3~");
        assert_eq!(encode_key(Key::F5, &none), b"\x1b[15~");
        assert!(encode_key(Key::A, &none).is_empty());
        let ctrl = Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        assert_eq!(encode_key(Key::C, &ctrl), vec![0x03]);
        assert_eq!(encode_key(Key::D, &ctrl), vec![0x04]);
        assert_eq!(encode_key(Key::Space, &ctrl), vec![0]);
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        assert_eq!(encode_key(Key::Tab, &shift), b"\x1b[Z");
    }
}
