//! Research screen: runs the `research-worker` loop from `~/Projects/researcher-loop-rs` (free
//! science APIs + BluePages free skills; never a paid call) on a topic, shows live per-source
//! progress, then the cited digest and the per-item notes.
//!
//! The lib crate is used as a path dependency. Its `runner::run` is one blocking call with no
//! progress, so `run_job` below re-does that loop (same order, same dedupe, same writers from the
//! crate) and reports after every source request. Marked "from runner.rs" where it mirrors it.
//! No gateway call is used: the device fetches the public APIs itself.
use super::*;
use research_worker::{
    adapters, config as rcfg, dataset, date as rdate,
    dedupe::Dedupe,
    digest::{self, TopicDigest},
    http::Client,
    models::{Item, SourceStat},
    planner::{self, Plan, PlanOptions},
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

/// Max queries per run (topic + planned ones). Each costs 9 requests at up to 15 s each.
const MAX_QUERIES: usize = 3;

/// What the worker thread tells the UI.
enum Ev {
    Stage(String),
    Plan(Plan),
    Stats(Vec<SourceStat>),
    Done(Result<Finished, String>),
}

/// Everything the UI shows after a run (mirrors `runner::RunReport`).
struct Finished {
    date: String,
    digest_path: PathBuf,
    dataset_path: PathBuf,
    digest_text: String,
    items: Vec<(Item, String)>,
    stats: Vec<SourceStat>,
    skipped_paid: Vec<String>,
    fetched: usize,
    notes_written: usize,
    rows_added: usize,
    rows_total: usize,
}

struct Job {
    data_dir: PathBuf,
    date: String,
    topic: String,
    per_source: usize,
    plan_first: bool,
    offline: Option<PathBuf>,
    hermes_home: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Tab {
    #[default]
    Digest,
    Items,
    Sources,
}

/// A past run opened from disk: (date, digest text, note files).
type SavedRun = (String, String, Vec<(String, PathBuf)>);

pub(crate) struct State {
    topic: String,
    per_source: usize,
    plan_first: bool,
    rx: Option<mpsc::Receiver<Ev>>,
    cancel: Option<Arc<AtomicBool>>,
    stage: String,
    plan: Option<Plan>,
    stats: Vec<SourceStat>,
    result: Option<Finished>,
    error: String,
    tab: Tab,
    /// Dates that have a saved `library/<date>/digest.md`, newest first.
    runs: Vec<String>,
    /// A past run opened from disk: (date, digest text, note files).
    saved: Option<SavedRun>,
    /// A note opened from a saved run: (file name, markdown).
    note: Option<(String, String)>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            topic: String::new(),
            per_source: rcfg::DEFAULT_PER_SOURCE,
            plan_first: true,
            rx: None,
            cancel: None,
            stage: String::new(),
            plan: None,
            stats: Vec::new(),
            result: None,
            error: String::new(),
            tab: Tab::Digest,
            runs: Vec::new(),
            saved: None,
            note: None,
        }
    }
}

/// Same default as the CLI (`~/.local/share/researcher-loop`), so desktop runs land where the
/// worker's cron job and Library already look. On the phone it is the app-private files dir.
fn data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("RESEARCH_WORKER_DATA_DIR") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    #[cfg(target_os = "android")]
    {
        PathBuf::from("/data/data/ai.hermes.mobile/files/researcher-loop")
    }
    #[cfg(not(target_os = "android"))]
    {
        let home = std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."));
        home.join(".local/share/researcher-loop")
    }
}

fn hermes_home() -> PathBuf {
    let home = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    home.join(".hermes")
}

/// Queries to run: the topic first, then planned ones, deduped, capped.
fn queries_for(topic: &str, plan: Option<&Plan>) -> Vec<String> {
    let mut out: Vec<String> = vec![topic.trim().to_string()];
    if let Some(p) = plan {
        for q in &p.queries {
            let q = q.trim();
            if !q.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(q)) {
                out.push(q.to_string());
            }
        }
    }
    out.truncate(MAX_QUERIES);
    out
}

/// The loop from `runner::run`, with progress events. Writes nothing when cancelled.
fn run_job(
    job: &Job,
    tx: &mpsc::Sender<Ev>,
    cancel: &AtomicBool,
    ctx: &egui::Context,
) -> Result<Finished, String> {
    let send = |e: Ev| {
        let _ = tx.send(e);
        ctx.request_repaint();
    };
    let client = Client::new(rcfg::HTTP_TIMEOUT_SECS, job.offline.clone());

    let mut plan = None;
    if job.plan_first {
        send(Ev::Stage("Planning queries with a free model".into()));
        let p = planner::plan(&PlanOptions {
            data_dir: job.data_dir.clone(),
            date: job.date.clone(),
            topic: job.topic.clone(),
            offline: job.offline.clone(),
            hermes_home: job.hermes_home.clone(),
            profile: "researcher".into(),
        });
        send(Ev::Plan(p.clone()));
        let _ = planner::save_plan(&p, &job.data_dir);
        plan = Some(p);
    }
    let topics = queries_for(&job.topic, plan.as_ref());

    let mut stats: Vec<SourceStat> = rcfg::SOURCES
        .iter()
        .map(|s| SourceStat {
            source: (*s).to_string(),
            ok: true,
            ..Default::default()
        })
        .collect();
    let mut dedupe = Dedupe::new();
    let mut picked: Vec<(Item, String)> = Vec::new();
    let mut topic_digests: Vec<TopicDigest> = Vec::new();
    let mut skipped_paid: Vec<String> = Vec::new();

    for topic in &topics {
        let mut t_items: Vec<Item> = Vec::new();
        for (i, source) in rcfg::SOURCES.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err("Stopped before anything was written".into());
            }
            send(Ev::Stage(format!("{source}: {topic}")));
            let st = &mut stats[i];
            st.requests += 1;
            let outcome = adapters::search(source, topic, job.per_source, &client);
            st.fetched += outcome.count;
            if !outcome.ok {
                st.ok = false;
            }
            if let Some(e) = &outcome.error {
                if !st.errors.iter().any(|x| x == e) {
                    st.errors.push(e.clone());
                }
            }
            for n in &outcome.notes {
                st.notes.push(format!("[{topic}] {n}"));
            }
            for p in &outcome.skipped_paid {
                if !st.skipped_paid.contains(p) {
                    st.skipped_paid.push(p.clone());
                }
                if !skipped_paid.contains(p) {
                    skipped_paid.push(p.clone());
                }
            }
            for item in outcome.items {
                if dedupe.admit(&item.dedupe_key) {
                    st.unique += 1;
                    picked.push((item.clone(), topic.clone()));
                    t_items.push(item);
                }
            }
            send(Ev::Stats(stats.clone()));
        }
        topic_digests.push(TopicDigest {
            topic: topic.clone(),
            items: t_items,
        });
    }

    if picked.is_empty() {
        return Err("No items came back from any source (see Sources for each error)".into());
    }
    send(Ev::Stage("Writing digest, notes and dataset".into()));
    let library_dir = job.data_dir.join("library");
    let dataset_path = job
        .data_dir
        .join("datasets")
        .join(format!("researcher-{}.jsonl", job.date));
    let paths = digest::write_library(
        &library_dir,
        &job.date,
        &topic_digests,
        &stats,
        &skipped_paid,
        client.is_offline(),
    )
    .map_err(|e| format!("writing library: {e}"))?;
    let refs: Vec<(&Item, &str)> = picked.iter().map(|(i, t)| (i, t.as_str())).collect();
    let app = dataset::append_rows(&dataset_path, &refs, &job.date)
        .map_err(|e| format!("writing dataset: {e}"))?;
    let digest_text =
        std::fs::read_to_string(&paths.digest_path).map_err(|e| format!("reading digest: {e}"))?;
    Ok(Finished {
        date: job.date.clone(),
        digest_path: paths.digest_path,
        dataset_path,
        digest_text,
        fetched: stats.iter().map(|s| s.fetched).sum(),
        items: picked,
        stats,
        skipped_paid,
        notes_written: paths.item_notes_written,
        rows_added: app.rows_added,
        rows_total: app.file_rows_after,
    })
}

/// Dates with a saved digest, newest first.
fn list_runs(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir.join("library"))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().join("digest.md").is_file())
                .filter_map(|e| e.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.cmp(a));
    v
}

/// Digest text + note files of one saved run.
fn load_saved(dir: &Path, date: &str) -> Result<(String, Vec<(String, PathBuf)>), String> {
    // Dates only: the value comes from a directory listing, but never let it climb out.
    if date.contains('/') || date.contains("..") {
        return Err("bad run name".into());
    }
    let day = dir.join("library").join(date);
    let text = std::fs::read_to_string(day.join("digest.md"))
        .map_err(|e| format!("{}: {e}", day.join("digest.md").display()))?;
    let mut notes: Vec<(String, PathBuf)> = std::fs::read_dir(day.join("items"))
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().into_string().ok().map(|n| (n, e.path())))
                .filter(|(n, _)| n.ends_with(".md"))
                .collect()
        })
        .unwrap_or_default();
    notes.sort();
    Ok((text, notes))
}

fn citation(i: &Item) -> String {
    let mut s = format!("{}. {}. {}.", i.title, i.source, i.url);
    if let Some(d) = &i.doi {
        s.push_str(&format!(" https://doi.org/{d}"));
    }
    s
}

fn open_link(ui: &egui::Ui, url: &str) {
    if !android::open_url(url) {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

impl HermesApp {
    /// Called each time the user navigates to this screen: refresh the saved-run list.
    pub(crate) fn research_open(&mut self) {
        self.research.runs = list_runs(&data_dir());
    }

    fn research_start(&mut self, ctx: &egui::Context) {
        let topic = self.research.topic.trim().to_string();
        if topic.is_empty() {
            return;
        }
        let job = Job {
            data_dir: data_dir(),
            date: rdate::today(),
            topic,
            per_source: self.research.per_source,
            plan_first: self.research.plan_first,
            offline: None,
            hermes_home: hermes_home(),
        };
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let (c2, ctx2) = (cancel.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = run_job(&job, &tx, &c2, &ctx2);
            let _ = tx.send(Ev::Done(r));
            ctx2.request_repaint();
        });
        let r = &mut self.research;
        r.rx = Some(rx);
        r.cancel = Some(cancel);
        r.stage = "Starting".into();
        r.plan = None;
        r.stats.clear();
        r.result = None;
        r.error.clear();
        r.saved = None;
        r.note = None;
        r.tab = Tab::Digest;
    }

    fn research_poll(&mut self) {
        // Drain first: the receiver borrows `self.research`, so events go in a local vec.
        let mut evs: Vec<Ev> = Vec::new();
        if let Some(rx) = &self.research.rx {
            while let Ok(ev) = rx.try_recv() {
                evs.push(ev);
            }
        }
        if evs.is_empty() {
            return;
        }
        let mut done = false;
        for ev in evs {
            let r = &mut self.research;
            match ev {
                Ev::Stage(s) => r.stage = s,
                Ev::Plan(p) => r.plan = Some(p),
                Ev::Stats(s) => r.stats = s,
                Ev::Done(Ok(f)) => {
                    r.stats = f.stats.clone();
                    r.result = Some(f);
                    done = true;
                }
                Ev::Done(Err(e)) => {
                    r.error = e;
                    done = true;
                }
            }
        }
        if done {
            self.research.rx = None;
            self.research.cancel = None;
            self.research.runs = list_runs(&data_dir());
        }
    }

    pub(crate) fn research_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Research") {
            return;
        }
        self.research_poll();
        let ctx = ui.ctx().clone();
        let wide = self.wide;
        let running = self.research.rx.is_some();
        let card_fill = if wide { D_CARD } else { CARD };
        let btn_h = if wide { 32.0 } else { 44.0 };
        let mut start = false;
        let mut stop = false;
        let mut open_run: Option<String> = None;

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().fill(card_fill).corner_radius(14).inner_margin(12).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Topic").color(MUTED));
                ui.add_enabled(
                    !running,
                    egui::TextEdit::singleline(&mut self.research.topic)
                        .hint_text("What should it look into?")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(!running, |ui| {
                        ui.label(RichText::new("Results per source").color(MUTED));
                        for n in [3usize, 5, 8] {
                            ui.selectable_value(&mut self.research.per_source, n, n.to_string());
                        }
                        ui.checkbox(&mut self.research.plan_first, "Plan queries with a free model");
                        if ui.button("Today's topic").clicked() {
                            self.research.topic = rcfg::topic_for_day(&rdate::today()).to_string();
                        }
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if running {
                        ui.spinner();
                        if ui.add(egui::Button::new("Stop").min_size(egui::vec2(80.0, btn_h))).clicked() {
                            stop = true;
                        }
                        ui.add(egui::Label::new(RichText::new(&self.research.stage).color(MUTED)).truncate());
                    } else {
                        let can = !self.research.topic.trim().is_empty();
                        let b = egui::Button::new(RichText::new("Start research").strong())
                            .fill(if wide { D_PRIMARY } else { ACCENT })
                            .min_size(egui::vec2(150.0, btn_h));
                        if ui.add_enabled(can, b).clicked() {
                            start = true;
                        }
                    }
                });
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "Runs on this device against free public sources (arXiv, OpenAlex, PubMed, GitHub, BluePages free skills...). No paid API, no payment. Saves to {}",
                            data_dir().join("library").display()
                        ))
                        .size(12.5)
                        .color(MUTED),
                    )
                    .wrap(),
                );
            });
            ui.add_space(8.0);

            if !self.research.error.is_empty() {
                ui.label(RichText::new(format!("Failed: {}", self.research.error)).color(Color32::LIGHT_RED));
                ui.add_space(6.0);
            }
            if let Some(p) = &self.research.plan {
                let how = match &p.fallback_reason {
                    Some(r) => format!("Plan: fixed queries ({r})"),
                    None => format!("Plan by {} ({})", p.provider, p.model),
                };
                ui.add(egui::Label::new(RichText::new(how).size(13.0).color(MUTED)).wrap());
            }

            // Live view while running, finished view after.
            if running || self.research.result.is_some() {
                self.research_result_ui(ui, running);
            } else if let Some((date, text, notes)) = self.research.saved.clone() {
                self.research_saved_ui(ui, &date, &text, &notes);
            } else if self.research.error.is_empty() {
                ui.add_space(4.0);
                if self.research.runs.is_empty() {
                    ui.label(RichText::new("No research runs yet.").color(MUTED));
                }
            }

            if !running && !self.research.runs.is_empty() {
                ui.add_space(10.0);
                ui.label(RichText::new("Saved runs").strong());
                for d in &self.research.runs {
                    if ui.add(egui::Button::new(d.as_str()).min_size(egui::vec2(0.0, btn_h))).clicked() {
                        open_run = Some(d.clone());
                    }
                }
            }
        });

        if stop {
            if let Some(c) = &self.research.cancel {
                c.store(true, Ordering::Relaxed);
                self.research.stage = "Stopping after the current request".into();
            }
        }
        if start {
            self.research_start(&ctx);
        }
        if let Some(d) = open_run {
            match load_saved(&data_dir(), &d) {
                Ok((text, notes)) => {
                    self.research.result = None;
                    self.research.error.clear();
                    self.research.note = None;
                    self.research.saved = Some((d, text, notes));
                }
                Err(e) => self.research.error = e,
            }
        }
    }

    fn research_result_ui(&mut self, ui: &mut egui::Ui, running: bool) {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let mut tab = self.research.tab;
            ui.selectable_value(&mut tab, Tab::Digest, "Digest");
            let n = self
                .research
                .result
                .as_ref()
                .map(|r| r.items.len())
                .unwrap_or(0);
            ui.selectable_value(&mut tab, Tab::Items, format!("Items ({n})"));
            ui.selectable_value(&mut tab, Tab::Sources, "Sources");
            self.research.tab = tab;
        });
        ui.separator();
        match self.research.tab {
            Tab::Digest => match &self.research.result {
                Some(f) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("Run {}", f.date)).strong());
                        if ui.button("Copy digest").clicked() {
                            ui.ctx().copy_text(f.digest_text.clone());
                        }
                        ui.label(
                            RichText::new(format!(
                                "{} notes, dataset +{} rows ({} total)",
                                f.notes_written, f.rows_added, f.rows_total
                            ))
                            .size(13.0)
                            .color(MUTED),
                        );
                    });
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "{} · dataset {}",
                                f.digest_path.display(),
                                f.dataset_path.display()
                            ))
                            .size(12.0)
                            .color(MUTED),
                        )
                        .wrap(),
                    );
                    markdown::render(ui, &f.digest_text);
                }
                None => {
                    ui.label(
                        RichText::new("The digest appears when every source has answered.")
                            .color(MUTED),
                    );
                }
            },
            Tab::Items => match &self.research.result {
                Some(f) => {
                    for (idx, (it, topic)) in f.items.iter().enumerate() {
                        item_card(ui, idx, it, topic, self.wide);
                    }
                }
                None => {
                    ui.label(RichText::new("Items are listed when the run finishes.").color(MUTED));
                }
            },
            Tab::Sources => {
                sources_ui(ui, &self.research.stats, running);
                if let Some(f) = &self.research.result {
                    if !f.skipped_paid.is_empty() {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                "{} BluePages skills skipped (need payment): {}",
                                f.skipped_paid.len(),
                                f.skipped_paid.join(", ")
                            ))
                            .size(13.0)
                            .color(MUTED),
                        );
                    }
                    ui.label(
                        RichText::new(format!("{} items fetched in total", f.fetched))
                            .size(13.0)
                            .color(MUTED),
                    );
                }
            }
        }
    }

    fn research_saved_ui(
        &mut self,
        ui: &mut egui::Ui,
        date: &str,
        text: &str,
        notes: &[(String, PathBuf)],
    ) {
        ui.add_space(8.0);
        ui.label(RichText::new(format!("Saved run {date}")).strong());
        if let Some((name, body)) = self.research.note.clone() {
            if ui.button("Back to digest").clicked() {
                self.research.note = None;
            }
            ui.label(RichText::new(name).size(13.0).color(MUTED));
            markdown::render(ui, &body);
            return;
        }
        markdown::render(ui, text);
        ui.add_space(8.0);
        egui::CollapsingHeader::new(format!("Notes ({})", notes.len()))
            .id_salt("research_notes")
            .show(ui, |ui| {
                for (name, path) in notes {
                    if ui
                        .add(egui::Button::new(name.as_str()).min_size(egui::vec2(0.0, 36.0)))
                        .clicked()
                    {
                        match std::fs::read_to_string(path) {
                            Ok(b) => self.research.note = Some((name.clone(), b)),
                            Err(e) => self.research.error = format!("{}: {e}", path.display()),
                        }
                    }
                }
            });
    }
}

fn sources_ui(ui: &mut egui::Ui, stats: &[SourceStat], running: bool) {
    if stats.is_empty() {
        ui.label(
            RichText::new(if running {
                "Waiting for the first source..."
            } else {
                "No source data."
            })
            .color(MUTED),
        );
        return;
    }
    for s in stats {
        ui.horizontal_wrapped(|ui| {
            let (mark, col) = if s.requests == 0 {
                ("...", MUTED)
            } else if s.ok {
                ("ok", Color32::LIGHT_GREEN)
            } else {
                ("failed", Color32::LIGHT_RED)
            };
            ui.label(RichText::new(&s.source).strong());
            ui.label(RichText::new(mark).color(col));
            ui.label(
                RichText::new(format!("{} fetched, {} new", s.fetched, s.unique)).color(MUTED),
            );
        });
        for e in &s.errors {
            ui.add(egui::Label::new(RichText::new(e).size(12.5).color(Color32::LIGHT_RED)).wrap());
        }
    }
}

fn item_card(ui: &mut egui::Ui, idx: usize, it: &Item, topic: &str, wide: bool) {
    egui::Frame::new()
        .fill(if wide { D_CARD } else { CARD })
        .corner_radius(12)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(&it.title).strong()).wrap());
            let mut meta = vec![it.source.clone()];
            if let Some(p) = &it.published {
                meta.push(p.clone());
            }
            if let Some(e) = &it.extra {
                meta.push(e.clone());
            }
            ui.add(
                egui::Label::new(RichText::new(meta.join(" · ")).size(12.5).color(MUTED)).wrap(),
            );
            if !it.summary.trim().is_empty() {
                egui::CollapsingHeader::new("Summary")
                    .id_salt(("research_item", idx))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(it.summary.trim()).size(14.0)).wrap(),
                        );
                        ui.label(
                            RichText::new(format!("Topic: {topic}"))
                                .size(12.0)
                                .color(MUTED),
                        );
                    });
            }
            ui.horizontal(|ui| {
                let h = if wide { 28.0 } else { 40.0 };
                if ui
                    .add(egui::Button::new("Open").min_size(egui::vec2(70.0, h)))
                    .clicked()
                {
                    open_link(ui, &it.url);
                }
                if ui
                    .add(egui::Button::new("Copy citation").min_size(egui::vec2(110.0, h)))
                    .clicked()
                {
                    ui.ctx().copy_text(citation(it));
                }
            });
        });
    ui.add_space(6.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(q: &[&str]) -> Plan {
        Plan {
            topic: "t".into(),
            date: "2026-01-01".into(),
            provider: "deterministic".into(),
            model: "none".into(),
            queries: q.iter().map(|s| s.to_string()).collect(),
            follow_up_questions: vec![],
            fallback_reason: None,
            attempts: vec![],
        }
    }

    #[test]
    fn queries_put_topic_first_dedupe_and_cap() {
        let p = plan(&["Topic", "a", "b", "c"]);
        let q = queries_for("topic", Some(&p));
        assert_eq!(q, vec!["topic", "a", "b"]);
        assert_eq!(queries_for("  x ", None), vec!["x"]);
    }

    #[test]
    fn saved_run_name_cannot_climb_out() {
        assert!(load_saved(Path::new("/nonexistent"), "../x").is_err());
        assert!(load_saved(Path::new("/nonexistent"), "a/b").is_err());
    }

    #[test]
    fn citation_has_doi_link() {
        let it = Item {
            source: "arxiv".into(),
            title: "T".into(),
            url: "https://a/b".into(),
            doi: Some("10.1/x".into()),
            summary: String::new(),
            published: None,
            extra: None,
            dedupe_key: String::new(),
            id: String::new(),
        };
        assert_eq!(
            citation(&it),
            "T. arxiv. https://a/b. https://doi.org/10.1/x"
        );
    }

    /// End to end against the crate's own recorded fixtures: no network, writes to a temp dir.
    #[test]
    fn offline_run_writes_digest_notes_and_dataset() {
        let fx = PathBuf::from(std::env::var("HOME").unwrap_or_default())
            .join("Projects/researcher-loop-rs/tests/fixtures");
        if !fx.is_dir() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("hermes-research-test-{}", std::process::id()));
        let job = Job {
            data_dir: dir.clone(),
            date: "2026-01-02".into(),
            topic: "agentic research".into(),
            per_source: 3,
            plan_first: false,
            offline: Some(fx),
            hermes_home: dir.join("home"),
        };
        let (tx, rx) = mpsc::channel();
        let ctx = egui::Context::default();
        let f = run_job(&job, &tx, &AtomicBool::new(false), &ctx).expect("run");
        assert!(!f.items.is_empty());
        assert!(f.digest_text.contains("Research digest"));
        assert!(f.digest_path.is_file() && f.dataset_path.is_file());
        assert_eq!(f.notes_written, f.items.len());
        assert!(rx.try_iter().any(|e| matches!(e, Ev::Stats(_))));
        assert_eq!(list_runs(&dir), vec!["2026-01-02"]);
        let (text, notes) = load_saved(&dir, "2026-01-02").expect("saved");
        assert_eq!(text, f.digest_text);
        assert_eq!(notes.len(), f.notes_written);
        // Stop flag: nothing written for a new date.
        let stop = AtomicBool::new(true);
        let job2 = Job {
            date: "2026-01-03".into(),
            data_dir: dir.clone(),
            ..job
        };
        assert!(run_job(&job2, &tx, &stop, &ctx).is_err());
        assert!(!dir.join("library/2026-01-03").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
