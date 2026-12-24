//! Interface: barra lateral com o resumo ao vivo e uma página por recurso.
use crate::collect::*;
use crate::memmap;
use crate::sys;
use eframe::egui::*;
use egui_extras::{Column, TableBuilder};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const PAGE: Color32 = Color32::from_rgb(0x11, 0x11, 0x11);
const SURFACE: Color32 = Color32::from_rgb(0x19, 0x19, 0x19);
const RAISED: Color32 = Color32::from_rgb(0x26, 0x26, 0x26);
const GRID: Color32 = Color32::from_rgb(0x30, 0x30, 0x30);
const INK: Color32 = Color32::from_rgb(0xef, 0xef, 0xef);
const INK2: Color32 = Color32::from_rgb(0x9c, 0x9c, 0x9c);
const BLUE: Color32 = Color32::from_rgb(0x33, 0x8c, 0xed);
const ORANGE: Color32 = Color32::from_rgb(0xe7, 0x66, 0x24);
const AQUA: Color32 = Color32::from_rgb(0x00, 0xa8, 0x88);
const YELLOW: Color32 = Color32::from_rgb(0xd2, 0x8e, 0x05);
const MAGENTA: Color32 = Color32::from_rgb(0xe2, 0x4d, 0x8b);
const WARNING: Color32 = Color32::from_rgb(0xfb, 0xb3, 0x15);
const CRITICAL: Color32 = Color32::from_rgb(0xdc, 0x3c, 0x3d);

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Cpu,
    Mem,
    Gpu,
    Io,
    Procs,
}

#[derive(Clone, Copy, PartialEq)]
enum Col {
    Name,
    Pid,
    Cpu,
    Ram,
    Ws,
    Commit,
    Gpu,
    Vram,
    Io,
    Threads,
    Handles,
}

type Key = (u32, i64);

struct Detail {
    key: Key,
    info: sys::ProcInfo,
    report: Arc<Mutex<Option<Result<memmap::Report, String>>>>,
    running: bool,
}

impl Detail {
    fn new(r: &sys::RawProc) -> Self {
        Self { key: (r.pid, r.create_time), info: sys::proc_info(r.pid), report: Arc::default(), running: false }
    }
}

struct App {
    shared: Arc<Mutex<Shared>>,
    interval: Arc<AtomicU64>,
    tab: Tab,
    admin: bool,
    filter: String,
    sort: (Col, bool),
    grouped: bool,
    open: HashSet<String>,
    detail: Option<Detail>,
    kill: Option<Vec<(Key, String)>>,
    message: Option<String>,
    owners: Arc<Mutex<Option<HashMap<[u8; 4], Vec<String>>>>>,
    owners_started: bool,
    start_pid: Option<u32>,
}

pub fn run() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    let tab = match args.iter().position(|a| a == "--tab").and_then(|i| args.get(i + 1)).map(String::as_str) {
        Some("mem") => Tab::Mem,
        Some("gpu") => Tab::Gpu,
        Some("io") => Tab::Io,
        Some("procs") => Tab::Procs,
        _ => Tab::Cpu,
    };
    // --pid N abre direto nos detalhes daquele processo
    let pid: Option<u32> = args.iter().position(|a| a == "--pid").and_then(|i| args.get(i + 1)).and_then(|p| p.parse().ok());
    let tab = if pid.is_some() { Tab::Procs } else { tab };
    let opts = eframe::NativeOptions {
        viewport: ViewportBuilder::default().with_inner_size([1240.0, 800.0]).with_min_inner_size([940.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "PW Monitor",
        opts,
        Box::new(move |cc| {
            style(&cc.egui_ctx);
            let shared = Arc::new(Mutex::new(Shared::default()));
            let interval = Arc::new(AtomicU64::new(1000));
            let ctx = cc.egui_ctx.clone();
            spawn(shared.clone(), interval.clone(), move || ctx.request_repaint());
            Ok(Box::new(App {
                shared,
                interval,
                tab,
                admin: sys::is_admin(),
                filter: String::new(),
                sort: (Col::Ram, true),
                grouped: true,
                open: HashSet::new(),
                detail: None,
                kill: None,
                message: None,
                owners: Arc::default(),
                owners_started: false,
                start_pid: pid,
            }))
        }),
    )
}

fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

fn style(ctx: &Context) {
    let mut f = FontDefinitions::default();
    let fallback = f.families[&FontFamily::Proportional].clone();
    let dir = format!("{}\\Fonts", std::env::var("SystemRoot").unwrap_or("C:\\Windows".into()));
    let mut semi = fallback.clone();
    for (name, file) in [("segoe", "segoeui.ttf"), ("segoe-semi", "seguisb.ttf")] {
        if let Ok(b) = std::fs::read(format!("{dir}\\{file}")) {
            f.font_data.insert(name.into(), Arc::new(FontData::from_owned(b)));
            if name == "segoe" {
                f.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, name.into());
            } else {
                semi.insert(0, name.into());
            }
        }
    }
    f.families.insert(FontFamily::Name("semibold".into()), semi);
    ctx.set_fonts(f);
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.interaction.selectable_labels = false;
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(10.0, 5.0);
        for (k, size) in [(TextStyle::Body, 13.5), (TextStyle::Button, 13.5), (TextStyle::Small, 12.0)] {
            s.text_styles.insert(k, FontId::proportional(size));
        }
        let v = &mut s.visuals;
        v.panel_fill = PAGE;
        v.window_fill = SURFACE;
        v.extreme_bg_color = RAISED;
        v.faint_bg_color = SURFACE;
        v.override_text_color = Some(INK);
        v.selection.bg_fill = Color32::from_rgb(0x17, 0x57, 0xac);
        v.window_stroke = Stroke::new(1.0, GRID);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, GRID);
    });
}

// ---------- formatação ----------

fn dec(v: f64, places: usize) -> String {
    format!("{v:.places$}").replace('.', ",")
}
fn bytes(b: u64) -> String {
    let b = b as f64;
    match b {
        x if x >= 1e9 => format!("{} GB", dec(x / (1u64 << 30) as f64, 2)),
        x if x >= 1e6 => format!("{} MB", dec(x / (1 << 20) as f64, 0)),
        x if x > 0.0 => format!("{} KB", dec(x / 1024.0, 0)),
        _ => "0".into(),
    }
}
fn rate(b: f64) -> String {
    match b {
        x if x >= 1e6 => format!("{} MB/s", dec(x / 1048576.0, 1)),
        x if x >= 1024.0 => format!("{} KB/s", dec(x / 1024.0, 0)),
        _ => "0".into(),
    }
}
fn pct(v: f64) -> String {
    format!("{}%", dec(v, if v < 10.0 { 1 } else { 0 }))
}
fn opt(v: Option<u32>, unit: &str) -> String {
    v.map_or("não informado".into(), |x| format!("{x} {unit}"))
}

fn describe(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().as_str() {
        "vmmemwsl" | "vmmem" => "Máquina virtual do WSL/Docker. Para liberar: wsl --shutdown",
        "memory compression" => "Páginas de outros programas que o Windows comprimiu em vez de mandar para o disco",
        "msmpeng.exe" => "Antivírus Microsoft Defender",
        "dwm.exe" => "Compositor de janelas do Windows",
        "system" => "Kernel do Windows e drivers",
        "registry" => "Registro do Windows carregado na memória",
        "secure system" => "Área isolada por virtualização (VBS)",
        "lsass.exe" => "Autenticação e senhas do Windows",
        "searchindexer.exe" => "Indexação da pesquisa do Windows",
        "csrss.exe" | "wininit.exe" | "services.exe" | "smss.exe" => "Componente essencial do Windows",
        "msedgewebview2.exe" => "Navegador embutido usado por outros aplicativos",
        _ => return None,
    })
}

fn tag_hint(tag: &[u8; 4]) -> Option<&'static str> {
    Some(match tag {
        b"EtwB" => "Buffers de rastreamento (ETW): alguma ferramenta está gravando eventos",
        b"FMfn" => "Cache de nomes de arquivos dos filtros de disco",
        b"MmSt" => "Controle de arquivos mapeados",
        b"HalD" => "Buffers de DMA dos dispositivos",
        b"NtfF" | b"Ntff" | b"Ntfx" => "Metadados de arquivos do NTFS",
        b"File" => "Arquivos abertos",
        b"Thre" => "Threads",
        b"Proc" => "Processos",
        b"Toke" => "Tokens de segurança",
        b"smNp" | b"smCB" | b"smBt" => "Compressão de memória",
        b"Gpbm" | b"Gh05" => "Bitmaps e superfícies de janelas",
        b"CM31" | b"CM25" => "Registro do Windows",
        _ => return None,
    })
}

// ---------- componentes ----------

struct Series<'a> {
    data: Option<&'a VecDeque<f32>>,
    color: Color32,
    label: &'a str,
}

/// Linha do tempo com o instante atual à direita, mira e valores ao passar o mouse.
fn chart(ui: &mut Ui, h: f32, series: &[Series], range: (f32, f32), step_s: f32, fmt: impl Fn(f64) -> String) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4, SURFACE);
    let plot = rect.shrink2(vec2(0.0, 6.0));
    for i in 0..3 {
        p.hline(rect.x_range(), lerp(plot.y_range(), i as f32 / 2.0), Stroke::new(1.0, GRID));
    }
    let span = (range.1 - range.0).max(1e-6);
    let dx = plot.width() / (HISTORY - 1) as f32;
    let y = |v: f32| plot.bottom() - ((v - range.0) / span).clamp(0.0, 1.0) * plot.height();
    for s in series {
        let Some(d) = s.data else { continue };
        let x0 = plot.right() - (d.len() - 1) as f32 * dx;
        let pts: Vec<Pos2> = d.iter().enumerate().map(|(i, v)| pos2(x0 + i as f32 * dx, y(*v))).collect();
        if series.len() == 1 && h > 50.0 {
            let mut m = Mesh::default();
            let c = s.color.gamma_multiply(0.14);
            for (i, q) in pts.iter().enumerate() {
                m.colored_vertex(*q, c);
                m.colored_vertex(pos2(q.x, plot.bottom()), c);
                if i > 0 {
                    let k = i as u32 * 2;
                    m.add_triangle(k - 2, k - 1, k);
                    m.add_triangle(k - 1, k, k + 1);
                }
            }
            p.add(Shape::mesh(m));
        }
        p.add(Shape::line(pts, Stroke::new(if h > 50.0 { 2.0 } else { 1.5 }, s.color)));
    }
    if h > 50.0 {
        let small = FontId::proportional(11.0);
        for (v, a, yy) in [(range.1, Align2::LEFT_TOP, plot.top() + 1.0), (range.0, Align2::LEFT_BOTTOM, plot.bottom() - 1.0)] {
            p.text(pos2(rect.left() + 6.0, yy), a, fmt(v as f64), small.clone(), INK2);
        }
    }
    if let Some(m) = resp.hover_pos() {
        let back = ((plot.right() - m.x) / dx).round().max(0.0) as usize;
        let x = plot.right() - back as f32 * dx;
        let at = |s: &Series| s.data.and_then(|d| d.len().checked_sub(back + 1).map(|i| d[i]));
        if series.iter().any(|s| at(s).is_some()) {
            p.vline(x, rect.y_range(), Stroke::new(1.0, INK2));
            for s in series {
                if let Some(v) = at(s) {
                    p.circle(pos2(x, y(v)), 4.0, s.color, Stroke::new(2.0, SURFACE));
                }
            }
            resp.on_hover_ui_at_pointer(|ui| {
                let secs = back as f32 * step_s;
                ui.label(
                    RichText::new(if back == 0 { "agora".into() } else { format!("há {} s", dec(secs as f64, 0)) }).small().color(INK2),
                );
                for s in series {
                    if let Some(v) = at(s) {
                        ui.horizontal(|ui| {
                            swatch(ui, s.color);
                            ui.label(format!("{} {}", s.label, fmt(v as f64)));
                        });
                    }
                }
            });
        }
    }
}

fn swatch(ui: &mut Ui, c: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
    ui.painter().rect_filled(r, 2, c);
}

fn legend(ui: &mut Ui, items: &[(Color32, String)]) {
    ui.horizontal(|ui| {
        for (c, t) in items {
            swatch(ui, *c);
            ui.label(RichText::new(t).color(INK2));
            ui.add_space(8.0);
        }
    });
}

fn meter(ui: &mut Ui, width: f32, frac: f64, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
    ui.painter().rect_filled(r, 3, RAISED);
    let w = (r.width() * frac.clamp(0.0, 1.0) as f32).max(if frac > 0.0 { 2.0 } else { 0.0 });
    ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(w, 6.0)), 3, color);
}

fn section(ui: &mut Ui, t: &str) {
    ui.add_space(14.0);
    ui.label(RichText::new(t).font(semibold(15.0)));
}

fn title(ui: &mut Ui, t: &str, sub: &str) {
    ui.label(RichText::new(t).font(semibold(22.0)));
    ui.label(RichText::new(sub).color(INK2));
    ui.add_space(8.0);
}

/// Pares rótulo/valor que quebram de linha conforme a largura.
fn facts(ui: &mut Ui, items: &[(&str, String)]) {
    let cols = ((ui.available_width() / 165.0) as usize).max(1);
    let w = ui.available_width() / cols as f32 - 8.0;
    for row in items.chunks(cols) {
        ui.horizontal(|ui| {
            for (k, v) in row {
                ui.allocate_ui_with_layout(vec2(w, 38.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(w);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add(Label::new(RichText::new(*k).small().color(INK2)).truncate());
                    ui.add(Label::new(RichText::new(v).font(semibold(15.0))).truncate());
                });
            }
        });
    }
}

fn card<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new().fill(SURFACE).corner_radius(6).inner_margin(12).show(ui, f).inner
}

fn nice_max(d: Option<&VecDeque<f32>>, floor: f32) -> f32 {
    let m = d.map_or(0.0, |d| d.iter().copied().fold(0.0, f32::max));
    (m * 1.15).max(floor)
}

struct Group<'a> {
    name: &'a str,
    list: Vec<&'a Proc>,
}

fn group(procs: &[Proc]) -> Vec<Group<'_>> {
    let mut m: HashMap<&str, Vec<&Proc>> = HashMap::new();
    for p in procs {
        m.entry(&p.raw.name).or_default().push(p);
    }
    m.into_iter().map(|(name, list)| Group { name, list }).collect()
}

fn ram_sum(l: &[&Proc]) -> u64 {
    l.iter().map(|p| p.ram()).sum()
}

/// (valor numérico para ordenar, texto da célula)
fn cell(l: &[&Proc], c: Col) -> (f64, String) {
    let sum = |f: &dyn Fn(&Proc) -> f64| l.iter().map(|p| f(p)).sum::<f64>();
    let blank = |v: f64, s: String| (v, if v < 0.05 { String::new() } else { s });
    match c {
        Col::Name => (0.0, l[0].raw.name.clone()),
        Col::Pid if l.len() > 1 => (l.len() as f64, format!("{} proc.", l.len())),
        Col::Pid => (l[0].raw.pid as f64, l[0].raw.pid.to_string()),
        Col::Cpu => {
            let v = sum(&|p| p.cpu);
            blank(v, pct(v))
        }
        Col::Ram => {
            let v = ram_sum(l);
            (v as f64, bytes(v))
        }
        Col::Ws => {
            let v = sum(&|p| p.raw.ws as f64);
            (v, bytes(v as u64))
        }
        Col::Commit => {
            let v = sum(&|p| p.raw.commit as f64);
            (v, bytes(v as u64))
        }
        Col::Gpu => {
            let v = sum(&|p| p.gpu).min(100.0);
            blank(v, pct(v))
        }
        Col::Vram => {
            let v = sum(&|p| p.vram as f64);
            blank(v, bytes(v as u64))
        }
        Col::Io => {
            let v = sum(&|p| p.io);
            (v, if v < 1024.0 { String::new() } else { rate(v) })
        }
        Col::Threads => {
            let v = sum(&|p| p.raw.threads as f64);
            (v, dec(v, 0))
        }
        Col::Handles => {
            let v = sum(&|p| p.raw.handles as f64);
            (v, dec(v, 0))
        }
    }
}

fn order(a: &[&Proc], b: &[&Proc], (col, desc): (Col, bool)) -> std::cmp::Ordering {
    let o = if col == Col::Name {
        a[0].raw.name.to_lowercase().cmp(&b[0].raw.name.to_lowercase())
    } else {
        cell(a, col).0.total_cmp(&cell(b, col).0)
    };
    let o = if desc { o.reverse() } else { o };
    o.then(a[0].raw.pid.cmp(&b[0].raw.pid))
}

// ---------- páginas ----------

impl eframe::App for App {
    fn ui(&mut self, root: &mut Ui, _: &mut eframe::Frame) {
        let shared = self.shared.clone();
        let sh = shared.lock().unwrap();
        let s = sh.snap.clone();
        let info = sh.info.clone();
        if s.procs.is_empty() {
            root.centered_and_justified(|ui| ui.label(RichText::new("Lendo os sensores...").color(INK2)));
            return;
        }
        if let Some(p) = self.start_pid.take().and_then(|pid| s.procs.iter().find(|p| p.raw.pid == pid)) {
            self.detail = Some(Detail::new(&p.raw));
        }
        Panel::left("nav")
            .exact_size(200.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(SURFACE).inner_margin(8))
            .show(root, |ui| {
                self.nav(ui, &sh, &s);
            });
        if self.tab == Tab::Procs && self.detail.is_some() {
            Panel::right("detail").default_size(380.0).min_size(300.0).frame(Frame::new().fill(SURFACE).inner_margin(14)).show(
                root,
                |ui| {
                    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.detail(ui, &s));
                },
            );
        }
        let step = self.interval.load(Ordering::Relaxed) as f32 / 1000.0;
        CentralPanel::default().frame(Frame::new().fill(PAGE).inner_margin(18)).show(root, |ui| match self.tab {
            Tab::Procs => self.procs(ui, &s),
            _ => {
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.set_max_width(ui.available_width() - 10.0);
                    match self.tab {
                        Tab::Cpu => cpu_page(ui, &sh, &s, &info, step),
                        Tab::Mem => self.mem(ui, &sh, &s, &info, step),
                        Tab::Gpu => self.gpu(ui, &sh, &s, &info, step),
                        _ => io_page(ui, &sh, &s, step),
                    }
                });
            }
        });
        drop(sh);
        self.dialogs(root.ctx());
    }
}

impl App {
    fn nav(&mut self, ui: &mut Ui, sh: &Shared, s: &Snapshot) {
        let ghz = sh.hist.get("ghz").and_then(|h| h.back()).copied().unwrap_or(0.0) as f64;
        let g = s.gpus.first();
        let net: f64 = s.nets.iter().map(|n| n.down + n.up).sum();
        let items = [
            (
                Tab::Cpu,
                "CPU",
                format!("{}  {} GHz{}", pct(s.cpu.load), dec(ghz, 2), s.cpu.temp.map_or(String::new(), |t| format!("  {t:.0} °C"))),
                "cpu",
                100.0,
            ),
            (Tab::Mem, "Memória", format!("{} de {}", bytes(s.mem.in_use), bytes(s.mem.total)), "mem", s.mem.total as f32),
            (
                Tab::Gpu,
                "GPU",
                g.map_or("sem sensores".into(), |g| format!("{}  {}", opt(g.util, "%"), opt(g.temp, "°C"))),
                "gpu0.util",
                100.0,
            ),
            (Tab::Io, "Disco e rede", rate(net), "net", nice_max(sh.hist.get("net"), 1e5)),
            (Tab::Procs, "Processos", format!("{} em execução", s.procs.len()), "", 1.0),
        ];
        for (tab, name, value, key, max) in items {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::click());
            resp.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, self.tab == tab, name));
            let p = ui.painter_at(r);
            if self.tab == tab {
                p.rect_filled(r, 6, RAISED);
            } else if resp.hovered() {
                p.rect_filled(r, 6, Color32::from_rgb(0x20, 0x20, 0x20));
            }
            if resp.has_focus() {
                p.rect_stroke(r, 6, Stroke::new(1.0, BLUE), StrokeKind::Inside);
            }
            p.text(r.min + vec2(10.0, 7.0), Align2::LEFT_TOP, name, semibold(14.0), INK);
            p.text(r.min + vec2(10.0, 26.0), Align2::LEFT_TOP, value, FontId::proportional(12.5), INK2);
            if let Some(d) = sh.hist.get(key) {
                let a = Rect::from_min_max(r.min + vec2(10.0, 44.0), r.max - vec2(10.0, 6.0));
                let dx = a.width() / (HISTORY - 1) as f32;
                let x0 = a.right() - (d.len() - 1) as f32 * dx;
                let pts = d.iter().enumerate().map(|(i, v)| pos2(x0 + i as f32 * dx, a.bottom() - (v / max).clamp(0.0, 1.0) * a.height()));
                p.add(Shape::line(pts.collect(), Stroke::new(1.5, BLUE)));
            }
            if resp.clicked() {
                self.tab = tab;
            }
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.label(RichText::new(format!("Coleta: {} ms", dec(s.cost_ms, 0))).small().color(INK2));
            if self.admin {
                ui.label(RichText::new("Modo administrador").small().color(INK2));
            } else if ui
                .button("Reabrir como admin")
                .on_hover_text("Libera a temperatura da CPU e a análise de memória de processos do sistema")
                .clicked()
                && sys::relaunch_as_admin()
            {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let mut ms = self.interval.load(Ordering::Relaxed);
                for (v, t) in [(500, "0,5 s"), (1000, "1 s"), (2000, "2 s")] {
                    if ui.selectable_value(&mut ms, v, t).clicked() {
                        self.interval.store(v, Ordering::Relaxed);
                    }
                }
            });
            ui.label(RichText::new("Atualizar a cada").small().color(INK2));
        });
    }

    fn mem(&mut self, ui: &mut Ui, sh: &Shared, s: &Snapshot, info: &Static, step: f32) {
        let m = &s.mem;
        title(
            ui,
            &format!("{} em uso de {}", bytes(m.in_use), bytes(m.total)),
            &format!(
                "{} disponíveis na hora ({} em cache, que o Windows devolve quando alguém pede)",
                bytes(m.standby + m.free),
                bytes(m.standby)
            ),
        );
        let parts = [
            ("Programas", m.processes, BLUE, "RAM privada somada de todos os processos"),
            ("Memória comprimida", m.compressed, ORANGE, "Páginas de programas parados que o Windows comprimiu"),
            ("Kernel e drivers", m.nonpaged + m.paged + m.drivers, AQUA, "Pools do kernel e código dos drivers, detalhados abaixo"),
            ("Cache ativo do sistema", m.sys_cache, YELLOW, "Arquivos que o kernel está usando agora"),
            (
                "Compartilhada e outros",
                m.other,
                MAGENTA,
                "Calculado por diferença: DLLs e memória compartilhada entre programas, tabelas de páginas, pilhas do kernel e memória travada por drivers. O Windows não diz de quem é cada parte.",
            ),
            ("Modificada", m.modified, Color32::from_gray(0x80), "Esperando ser gravada no disco antes de ser liberada"),
            ("Em cache", m.standby, Color32::from_gray(0x55), "Cópias de arquivos já lidos. Conta como disponível"),
            ("Livre", m.free, Color32::from_gray(0x33), "Sem uso nenhum"),
        ];
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
        let mut x = r.left();
        for (name, v, c, tip) in &parts {
            let w = r.width() * *v as f32 / m.total as f32;
            let seg = Rect::from_min_max(pos2(x, r.top()), pos2((x + w - 2.0).max(x + 0.5), r.bottom()));
            ui.painter().rect_filled(seg, 2, *c);
            ui.interact(seg, ui.id().with(name), Sense::hover()).on_hover_text(format!("{name}: {}\n{tip}", bytes(*v)));
            x += w;
        }
        ui.add_space(4.0);
        let cols = ((ui.available_width() / 210.0) as usize).clamp(2, 4);
        let w = ui.available_width() / cols as f32 - 8.0;
        for row in parts.chunks(cols) {
            ui.horizontal(|ui| {
                for (name, v, c, tip) in row {
                    let r = ui.allocate_ui_with_layout(vec2(w, 20.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_width(w);
                        swatch(ui, *c);
                        ui.label(RichText::new(*name).color(INK2));
                        ui.label(bytes(*v));
                    });
                    r.response.on_hover_text(*tip);
                }
            });
        }

        let mut groups = group(&s.procs);
        groups.sort_by(|a, b| order(&a.list, &b.list, (Col::Ram, true)));
        let top = groups.first().map_or(1, |g| ram_sum(&g.list)).max(1);
        if !self.owners_started && !s.pool.is_empty() {
            self.owners_started = true;
            let (out, tags, ctx) = (self.owners.clone(), s.pool.iter().map(|t| t.tag).collect::<Vec<_>>(), ui.ctx().clone());
            std::thread::spawn(move || {
                let r = sys::tag_owners(&tags);
                *out.lock().unwrap() = Some(r);
                ctx.request_repaint();
            });
        }
        ui.columns(2, |c| {
            let ui = &mut c[0];
            section(ui, "Quem está usando");
            ui.label(RichText::new("RAM que volta se o programa fechar. Clique para ver os processos.").small().color(INK2));
            for g in groups.iter().take(16) {
                let v = ram_sum(&g.list);
                let label = if g.list.len() > 1 { format!("{} ({})", g.name, g.list.len()) } else { g.name.to_string() };
                if bar_row(ui, &label, describe(g.name).unwrap_or(""), v, top, BLUE).clicked() {
                    self.tab = Tab::Procs;
                    self.filter = g.name.to_string();
                    self.grouped = false;
                }
            }
            let ui = &mut c[1];
            section(ui, "Dentro do kernel");
            let owners = self.owners.lock().unwrap();
            ui.label(
                RichText::new(if s.pool.is_empty() {
                    "O Windows não liberou esta leitura."
                } else if owners.is_none() {
                    "Memória alocada por drivers. Identificando os donos..."
                } else {
                    "Memória alocada por drivers, por etiqueta. O dono é uma estimativa."
                })
                .small()
                .color(INK2),
            );
            let top = s.pool.first().map_or(1, |t| t.paged + t.nonpaged).max(1);
            for t in s.pool.iter().take(16) {
                let own = owners.as_ref().and_then(|o| o.get(&t.tag));
                let who = match own {
                    Some(v) if v.is_empty() => format!("Etiqueta {}", String::from_utf8_lossy(&t.tag)),
                    Some(v) if v.len() > 3 => format!("etiqueta comum a {} drivers", v.len()),
                    Some(v) => v.join(", "),
                    None => String::new(),
                };
                let tag = String::from_utf8_lossy(&t.tag).to_string();
                let label = tag_hint(&t.tag)
                    .map_or(if who.is_empty() { tag.clone() } else { who.clone() }, |h| h.split(':').next().unwrap().to_string());
                let tip = format!(
                    "Etiqueta: {tag}\nDriver: {who}\nNão paginável: {}\nPaginável: {} (parte pode estar no disco)\n{}",
                    bytes(t.nonpaged),
                    bytes(t.paged),
                    tag_hint(&t.tag).unwrap_or("")
                );
                bar_row(ui, &label, tip.trim(), t.paged + t.nonpaged, top, AQUA);
            }
        });

        section(ui, "Uso ao longo do tempo");
        chart(ui, 110.0, &[Series { data: sh.hist.get("mem"), color: BLUE, label: "Em uso" }], (0.0, m.total as f32), step, |v| {
            bytes(v as u64)
        });
        ui.add_space(8.0);
        facts(
            ui,
            &[
                ("Memória prometida (commit)", format!("{} de {}", bytes(m.commit), bytes(m.commit_limit))),
                ("Pool não paginável", bytes(m.nonpaged)),
                ("Pool paginável na RAM", bytes(m.paged)),
                ("Leituras do disco por falta de RAM", format!("{} pág./s", dec(m.hard_faults, 0))),
                ("RAM usada pela GPU", bytes(s.gpu_shared)),
                ("Reservada pelo hardware", bytes(m.installed - m.total)),
            ],
        );
        section(ui, "Pentes instalados");
        for k in &info.sticks {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} {}", bytes(k.bytes), k.kind)).font(semibold(14.0)));
                ui.label(format!("{} MT/s", k.configured));
                ui.label(RichText::new(format!("{}  {}  {} V", k.part, k.slot, dec(k.millivolts as f64 / 1000.0, 2))).color(INK2));
            });
        }
        if let Some((k, adv)) = info
            .sticks
            .iter()
            .find_map(|k| sys::advertised_speed(&k.part).filter(|a| k.configured > 0 && *a > k.configured + 50).map(|a| (k, a)))
        {
            ui.label(
                RichText::new(format!(
                    "⚠ O modelo indica {adv} MT/s, mas a memória está em {}. O perfil XMP/DOCP pode estar desligado na BIOS.",
                    k.configured
                ))
                .color(WARNING),
            );
        }
    }

    fn gpu(&mut self, ui: &mut Ui, sh: &Shared, s: &Snapshot, info: &Static, step: f32) {
        if s.gpus.is_empty() {
            title(ui, "GPU", "Sensores de clock e temperatura só estão disponíveis em placas NVIDIA. O uso abaixo vem do Windows.");
        }
        for (i, (g, st)) in s.gpus.iter().zip(&info.gpus).enumerate() {
            let h = |k: &str| sh.hist.get(&format!("gpu{i}.{k}"));
            title(ui, &st.name, &format!("Driver {}  VBIOS {}", st.driver, st.vbios));
            facts(
                ui,
                &[
                    ("Temperatura", opt(g.temp, "°C")),
                    ("Uso", opt(g.util, "%")),
                    ("Clock do núcleo", format!("{} / {}", g.core.unwrap_or(0), opt(st.max_core, "MHz"))),
                    ("Clock da memória", format!("{} / {}", g.mem.unwrap_or(0), opt(st.max_mem, "MHz"))),
                    (
                        "Consumo",
                        g.watts
                            .map_or("não informado".into(), |w| format!("{} de {} W", dec(w, 1), dec(st.power_limit.unwrap_or(0.0), 0))),
                    ),
                    ("VRAM", format!("{} de {}", bytes(g.vram_used), bytes(g.vram_total))),
                    (
                        "Ventoinhas",
                        if g.fans.is_empty() {
                            "não informado".into()
                        } else {
                            g.fans
                                .iter()
                                .map(|(p, r)| {
                                    if *p == 0 && r.unwrap_or(0) == 0 {
                                        "parada".into()
                                    } else {
                                        r.map_or(format!("{p}%"), |r| format!("{r} RPM"))
                                    }
                                })
                                .collect::<Vec<_>>()
                                .join(" / ")
                        },
                    ),
                    ("Clock de vídeo", opt(g.video, "MHz")),
                    ("Clock dos shaders", opt(g.shader, "MHz")),
                    ("Controlador de memória", opt(g.mem_util, "%")),
                    ("Codificar / decodificar", format!("{}% / {}%", g.enc.unwrap_or(0), g.dec.unwrap_or(0))),
                    ("Estado de energia", g.pstate.clone()),
                    (
                        "PCIe agora",
                        g.pcie.map_or("não informado".into(), |(a, b)| {
                            format!("{a}.0 x{b}{}", st.pcie_max.map_or(String::new(), |m| format!(" (máx. {}.0)", m.0)))
                        }),
                    ),
                    ("PCIe entrada / saída", format!("{} / {}", rate(g.pcie_rx.unwrap_or(0.0)), rate(g.pcie_tx.unwrap_or(0.0)))),
                    ("Barramento da VRAM", opt(st.bus_width, "bits")),
                    ("Núcleos CUDA", st.cuda_cores.map_or("não informado".into(), |c| c.to_string())),
                    ("Clock limitado por", if g.limits.is_empty() { "nada".into() } else { g.limits.join(", ") }),
                ],
            );
            ui.columns(2, |c| {
                let max_core = st.max_core.unwrap_or(3000) as f32;
                let max_w = st.power_limit.unwrap_or(200.0) as f32;
                let charts: [(&str, &str, f32, &dyn Fn(f64) -> String); 6] = [
                    ("Uso", "util", 100.0, &|v| format!("{v:.0}%")),
                    ("Temperatura", "temp", 100.0, &|v| format!("{v:.0} °C")),
                    ("Clock do núcleo", "core", max_core, &|v| format!("{v:.0} MHz")),
                    ("Consumo", "watts", max_w, &|v| format!("{} W", dec(v, 0))),
                    ("VRAM em uso", "vram", g.vram_total as f32, &|v| bytes(v as u64)),
                    ("Clock da memória", "mem", st.max_mem.unwrap_or(10000) as f32, &|v| format!("{v:.0} MHz")),
                ];
                for (k, (name, key, max, f)) in charts.into_iter().enumerate() {
                    let ui = &mut c[k % 2];
                    section(ui, name);
                    chart(ui, 96.0, &[Series { data: h(key), color: BLUE, label: name }], (0.0, max), step, f);
                }
            });
        }
        ui.columns(2, |c| {
            let ui = &mut c[0];
            section(ui, "Motores da GPU");
            for (n, v) in s.engines.iter().filter(|e| e.1 >= 0.05 || ["3D", "Copy", "VideoDecode", "VideoEncode"].contains(&e.0.as_str())) {
                ui.horizontal(|ui| {
                    let name = match n.as_str() {
                        "Copy" => "Cópia",
                        "VideoDecode" => "Decodificar vídeo",
                        "VideoEncode" => "Codificar vídeo",
                        x => x,
                    };
                    ui.allocate_ui_with_layout(vec2(130.0, 18.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_width(130.0);
                        ui.label(RichText::new(name).color(INK2));
                    });
                    let w = (ui.available_width() - 60.0).max(40.0);
                    meter(ui, w, v / 100.0, BLUE);
                    ui.label(pct(*v));
                });
            }
            let ui = &mut c[1];
            section(ui, "VRAM por programa");
            let mut g = group(&s.procs);
            g.sort_by(|a, b| order(&a.list, &b.list, (Col::Vram, true)));
            let sum = |g: &Group| g.list.iter().map(|p| p.vram).sum::<u64>();
            let top = g.first().map_or(1, &sum).max(1);
            for x in g.iter().filter(|x| sum(x) > 0).take(12) {
                bar_row(ui, x.name, "", sum(x), top, BLUE);
            }
        });
    }

    fn procs(&mut self, ui: &mut Ui, s: &Snapshot) {
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut self.filter).hint_text("Buscar por nome, PID ou serviço").desired_width(260.0));
            if !self.filter.is_empty() && ui.button("Limpar").clicked() {
                self.filter.clear();
            }
            ui.checkbox(&mut self.grouped, "Agrupar por programa");
        });
        ui.add_space(6.0);
        let f = self.filter.to_lowercase();
        let hit = |p: &Proc| {
            f.is_empty()
                || p.raw.name.to_lowercase().contains(&f)
                || p.raw.pid.to_string() == f
                || s.services.get(&p.raw.pid).is_some_and(|v| v.iter().any(|n| n.to_lowercase().contains(&f)))
        };
        // (processos, é filho de um grupo aberto)
        let mut rows: Vec<(Vec<&Proc>, bool)> = vec![];
        if self.grouped {
            let mut g = group(&s.procs);
            g.iter_mut().for_each(|g| g.list.retain(|p| hit(p)));
            g.retain(|g| !g.list.is_empty());
            g.sort_by(|a, b| order(&a.list, &b.list, self.sort));
            for x in g {
                let expand = x.list.len() > 1 && self.open.contains(x.name);
                let mut kids: Vec<_> = if expand { x.list.clone() } else { vec![] };
                rows.push((x.list, false));
                kids.sort_by(|a, b| order(&[*a], &[*b], self.sort));
                rows.extend(kids.into_iter().map(|p| (vec![p], true)));
            }
        } else {
            rows = s.procs.iter().filter(|p| hit(p)).map(|p| (vec![p], false)).collect();
            rows.sort_by(|a, b| order(&a.0, &b.0, self.sort));
        }
        if rows.is_empty() {
            ui.label(RichText::new("Nenhum processo encontrado.").color(INK2));
            return;
        }
        let cols = [
            (Col::Name, "Nome", ""),
            (Col::Pid, "PID", ""),
            (Col::Cpu, "CPU", "Do total do processador"),
            (Col::Ram, "RAM", "Privada: o que volta se o processo fechar"),
            (Col::Ws, "RAM total", "Inclui DLLs e memória compartilhadas com outros processos"),
            (Col::Commit, "Commit", "Memória prometida ao processo, esteja na RAM ou no disco"),
            (Col::Gpu, "GPU", ""),
            (Col::Vram, "VRAM", ""),
            (Col::Io, "E/S", "Leitura e escrita: disco, rede e dispositivos"),
            (Col::Threads, "Threads", ""),
            (Col::Handles, "Handles", "Objetos do Windows abertos"),
        ];
        let sel = self.detail.as_ref().map(|d| d.key);
        let mut pick = None;
        ScrollArea::horizontal().auto_shrink(false).show(ui, |ui| {
            TableBuilder::new(ui)
                .striped(true)
                .sense(Sense::click())
                .auto_shrink(false)
                .cell_layout(Layout::right_to_left(Align::Center))
                .column(Column::remainder().at_least(180.0).clip(true))
                .columns(Column::exact(66.0), cols.len() - 1)
                .header(26.0, |mut h| {
                    for (c, name, tip) in cols {
                        h.col(|ui| {
                            let text =
                                if self.sort.0 == c { format!("{name} {}", if self.sort.1 { "⏷" } else { "⏶" }) } else { name.into() };
                            let draw = |ui: &mut Ui| ui.add(Button::new(RichText::new(text).font(semibold(13.0)).color(INK2)).frame(false));
                            let mut r =
                                if c == Col::Name { ui.with_layout(Layout::left_to_right(Align::Center), draw).inner } else { draw(ui) };
                            if !tip.is_empty() {
                                r = r.on_hover_text(tip);
                            }
                            if r.clicked() {
                                self.sort = (c, if self.sort.0 == c { !self.sort.1 } else { c != Col::Name });
                            }
                        });
                    }
                })
                .body(|b| {
                    b.rows(24.0, rows.len(), |mut row| {
                        let (l, child) = &rows[row.index()];
                        let p = l[0];
                        row.set_selected(l.len() == 1 && sel == Some((p.raw.pid, p.raw.create_time)));
                        for (c, _, _) in cols {
                            row.col(|ui| {
                                if c != Col::Name {
                                    ui.label(cell(l, c).1);
                                    return;
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add_space(if *child { 28.0 } else { 4.0 });
                                    if l.len() > 1 {
                                        ui.label(RichText::new(if self.open.contains(&p.raw.name) { "⏷" } else { "⏵" }).color(INK2));
                                    } else if self.grouped && !child {
                                        ui.add_space(18.0);
                                    }
                                    ui.label(&p.raw.name);
                                    if let Some(v) = s.services.get(&p.raw.pid).filter(|_| l.len() == 1) {
                                        ui.add(Label::new(RichText::new(v.join(", ")).small().color(INK2)).truncate());
                                    }
                                });
                            });
                        }
                        if row.response().clicked() {
                            pick = Some(row.index());
                        }
                    });
                });
        });
        if let Some(i) = pick {
            let (l, _) = &rows[i];
            let r = &l[0].raw;
            if l.len() > 1 {
                if !self.open.remove(&r.name) {
                    self.open.insert(r.name.clone());
                }
            } else {
                self.detail = Some(Detail::new(r));
            }
        }
    }

    fn detail(&mut self, ui: &mut Ui, s: &Snapshot) {
        let Some(d) = &mut self.detail else { return };
        let (pid, ct) = d.key;
        let Some(p) = s.procs.iter().find(|p| (p.raw.pid, p.raw.create_time) == (pid, ct)) else {
            ui.label("Este processo terminou.");
            if ui.button("Fechar").clicked() {
                self.detail = None;
            }
            return;
        };
        let r = &p.raw;
        let mut close = false;
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = ui.button("Fechar").clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(Label::new(RichText::new(&r.name).font(semibold(18.0))).truncate());
                });
            });
        });
        if let Some(t) = describe(&r.name) {
            ui.label(t);
        }
        if let Some(v) = s.services.get(&pid) {
            ui.label(format!("Serviços: {}", v.join(", ")));
        }
        ui.horizontal_wrapped(|ui| {
            if ui.add(Button::new(RichText::new("Finalizar").color(Color32::WHITE)).fill(CRITICAL)).clicked() {
                self.kill = Some(vec![(d.key, r.name.clone())]);
            }
            let same: Vec<_> = s.procs.iter().filter(|q| q.raw.name == r.name).collect();
            if same.len() > 1 && ui.button(format!("Finalizar os {}", same.len())).clicked() {
                self.kill = Some(same.iter().map(|q| ((q.raw.pid, q.raw.create_time), q.raw.name.clone())).collect());
            }
            if let Some(path) = &d.info.path
                && ui.button("Abrir local").clicked()
            {
                sys::reveal(path);
            }
        });
        ui.add_space(8.0);
        let parent = s.procs.iter().find(|q| q.raw.pid == r.parent && q.raw.create_time <= ct);
        facts(
            ui,
            &[
                ("RAM privada", bytes(p.ram())),
                ("RAM total", bytes(r.ws)),
                ("Pico de RAM", bytes(r.ws_peak)),
                ("Commit", bytes(r.commit)),
                ("PID", pid.to_string()),
                ("Aberto por", parent.map_or("processo encerrado".into(), |q| q.raw.name.clone())),
                ("Lido desde o início", bytes(r.read)),
                ("Gravado desde o início", bytes(r.written)),
            ],
        );
        for (k, v) in [("Caminho", &d.info.path), ("Linha de comando", &d.info.cmdline)] {
            if let Some(v) = v {
                ui.label(RichText::new(k).small().color(INK2));
                let short: String = v.chars().take(400).collect();
                ui.add(Label::new(RichText::new(short).small()).wrap().selectable(true));
            }
        }
        section(ui, "O que ocupa a RAM dele");
        let rep = d.report.lock().unwrap().clone();
        let busy = d.running && rep.is_none();
        if ui
            .add_enabled(
                !busy,
                Button::new(if busy {
                    "Analisando..."
                } else if rep.is_some() {
                    "Analisar de novo"
                } else {
                    "Analisar memória"
                }),
            )
            .clicked()
        {
            d.running = true;
            d.report = Arc::default();
            let (out, ctx) = (d.report.clone(), ui.ctx().clone());
            std::thread::spawn(move || {
                let r = memmap::analyze(pid);
                *out.lock().unwrap() = Some(r);
                ctx.request_repaint();
            });
        }
        match rep {
            Some(Err(e)) => {
                ui.label(format!("Não deu para ler: {e}."));
                if !self.admin {
                    ui.label(RichText::new("Reabrir como admin costuma resolver, exceto em processos protegidos.").color(INK2));
                }
            }
            Some(Ok(rep)) => {
                ui.label(
                    RichText::new(format!("{} só dele, {} que podem ser compartilhados", bytes(rep.private), bytes(rep.shared)))
                        .color(INK2),
                );
                let mut kinds: HashMap<memmap::Kind, u64> = HashMap::new();
                for i in &rep.items {
                    *kinds.entry(i.kind).or_default() += i.private + i.shared;
                }
                let mut kinds: Vec<_> = kinds.into_iter().collect();
                kinds.sort_by_key(|k| std::cmp::Reverse(k.1));
                let top = kinds.first().map_or(1, |k| k.1).max(1);
                for (k, v) in &kinds {
                    bar_row(ui, k.label(), "", *v, top, BLUE);
                }
                section(ui, "Maiores DLLs e arquivos");
                let files: Vec<_> = rep.items.iter().filter(|i| !i.path.is_empty()).take(25).collect();
                let top = files.first().map_or(1, |i| i.private + i.shared).max(1);
                for i in files {
                    let tip = format!(
                        "{}\n{}\nSó dele: {}\nCompartilhável: {}\nRegiões: {}",
                        i.path,
                        i.kind.label(),
                        bytes(i.private),
                        bytes(i.shared),
                        i.regions
                    );
                    bar_row(ui, &i.name, &tip, i.private + i.shared, top, AQUA);
                }
            }
            None => {}
        }
        if close {
            self.detail = None;
        }
    }

    fn dialogs(&mut self, ctx: &Context) {
        if let Some(list) = &self.kill {
            let (mut go, mut cancel) = (false, false);
            let m = Modal::new(Id::new("kill")).show(ctx, |ui| {
                ui.set_max_width(380.0);
                let n = list.len();
                let what = if n == 1 {
                    format!("Finalizar {} (PID {})?", list[0].1, list[0].0.0)
                } else {
                    format!("Finalizar os {n} processos de {}?", list[0].1)
                };
                ui.label(RichText::new(what).font(semibold(16.0)));
                ui.label("O que não foi salvo nele será perdido.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    go = ui.add(Button::new(RichText::new("Finalizar").color(Color32::WHITE)).fill(CRITICAL)).clicked();
                    cancel = ui.button("Cancelar").clicked();
                });
            });
            if go {
                let errs: Vec<String> = list
                    .iter()
                    .filter_map(|((pid, ct), n)| sys::kill(*pid, *ct).err().map(|e| format!("{n} ({pid}): {e}")))
                    // ao fechar um grupo, os filhos costumam morrer junto com o pai
                    .filter(|e| list.len() == 1 || !e.contains("já tinha terminado"))
                    .collect();
                if !errs.is_empty() {
                    self.message = Some(errs.into_iter().take(6).collect::<Vec<_>>().join("\n"));
                }
            }
            if go || cancel || m.should_close() {
                self.kill = None;
            }
        }
        if let Some(t) = &self.message {
            let mut ok = false;
            let m = Modal::new(Id::new("msg")).show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.label(RichText::new("Não foi possível finalizar").font(semibold(16.0)));
                ui.label(t);
                ok = ui.button("Entendi").clicked();
            });
            if ok || m.should_close() {
                self.message = None;
            }
        }
    }
}

fn bar_row(ui: &mut Ui, label: &str, tip: &str, v: u64, top: u64, color: Color32) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{label} {}", bytes(v))));
    let p = ui.painter_at(r);
    if resp.hovered() {
        p.rect_filled(r, 4, SURFACE);
    }
    let value = p.text(r.right_top() + vec2(-4.0, 2.0), Align2::RIGHT_TOP, bytes(v), FontId::proportional(13.5), INK);
    let mut job = text::LayoutJob::simple_singleline(label.to_string(), FontId::proportional(13.5), INK);
    job.wrap = text::TextWrapping::truncate_at_width(value.left() - r.left() - 14.0);
    p.galley(r.min + vec2(4.0, 2.0), ui.fonts_mut(|f| f.layout_job(job)), INK);
    let track = Rect::from_min_size(pos2(r.left() + 4.0, r.bottom() - 9.0), vec2(r.width() - 8.0, 4.0));
    let w = (track.width() * v as f32 / top as f32).max(2.0);
    p.rect_filled(Rect::from_min_size(track.min, vec2(w, 4.0)), 2, color);
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

fn cpu_page(ui: &mut Ui, sh: &Shared, s: &Snapshot, info: &Static, step: f32) {
    let c = &s.cpu;
    let t = &info.topo;
    let n: usize = t.cores.iter().map(|c| c.threads.len()).sum();
    title(ui, &t.name, &format!("{} núcleos, {} threads, clock base {} GHz", t.cores.len(), n, dec(c.base_mhz / 1000.0, 2)));

    let none = || info.cpu_sensor_error.unwrap_or("sem leitura").to_string();
    facts(
        ui,
        &[
            ("Temperatura", c.temp.map_or_else(none, |t| format!("{} °C", dec(t, 1)))),
            ("Consumo", c.watts.map_or_else(none, |w| format!("{} W", dec(w, 1)))),
            ("Uso", pct(c.load)),
            ("Clock médio", format!("{} GHz", dec(sh.hist.get("ghz").and_then(|d| d.back()).copied().unwrap_or(0.0) as f64, 2))),
        ],
    );
    ui.add_space(6.0);

    let peak = sh.hist.iter().filter(|(k, _)| k.starts_with("ghz")).flat_map(|(_, d)| d.iter()).copied().fold(0.0f32, f32::max);
    let hi = (peak * 2.0).ceil().max(2.0) / 2.0;
    let cols = ((ui.available_width() / 220.0) as usize).clamp(2, 4);
    let gap = 10.0;
    let w = (ui.available_width() - gap * (cols - 1) as f32) / cols as f32;
    let hybrid = t.cores.iter().any(|x| x.efficiency != t.cores[0].efficiency);
    let best = t.cores.iter().map(|x| x.efficiency).max().unwrap_or(0);
    for (r, row) in t.cores.chunks(cols).enumerate() {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (k, core) in row.iter().enumerate() {
                let i = r * cols + k;
                ui.allocate_ui_with_layout(vec2(w, 10.0), Layout::top_down(Align::Min), |ui| {
                    card(ui, |ui| {
                        ui.set_width(w - 24.0);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.horizontal(|ui| {
                            let kind = if !hybrid {
                                ""
                            } else if core.efficiency == best {
                                " P"
                            } else {
                                " E"
                            };
                            ui.label(RichText::new(format!("Núcleo {i}{kind}")).color(INK2));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(pct(c.core_load(core))).color(INK2))
                                    .on_hover_text("Uso médio das threads deste núcleo");
                            });
                        });
                        ui.label(RichText::new(format!("{} GHz", dec(c.core_mhz(core) / 1000.0, 2))).font(semibold(24.0)));
                        chart(
                            ui,
                            34.0,
                            &[Series { data: sh.hist.get(&format!("ghz{i}")), color: BLUE, label: "Clock" }],
                            (0.0, hi),
                            step,
                            |v| format!("{} GHz", dec(v, 2)),
                        );
                        for th in &core.threads {
                            ui.horizontal(|ui| {
                                ui.add_sized([22.0, 14.0], Label::new(RichText::new(format!("T{th}")).small().color(INK2)));
                                let load = c.threads.get(*th).map_or(0.0, |x| x.0);
                                let w = (ui.available_width() - 40.0).max(20.0);
                                meter(ui, w, load / 100.0, ORANGE);
                                ui.label(RichText::new(pct(load)).small());
                            });
                        }
                    });
                });
            }
        });
        ui.add_space(gap - 6.0);
    }
    legend(ui, &[(BLUE, "clock enquanto o núcleo trabalha".into()), (ORANGE, "uso de cada thread".into())]);

    ui.columns(2, |k| {
        section(&mut k[0], &format!("Uso total: {}", pct(c.load)));
        chart(&mut k[0], 120.0, &[Series { data: sh.hist.get("cpu"), color: BLUE, label: "Uso" }], (0.0, 100.0), step, |v| {
            format!("{v:.0}%")
        });
        let avg = sh.hist.get("ghz").and_then(|d| d.back()).copied().unwrap_or(0.0);
        section(&mut k[1], &format!("Clock médio: {} GHz", dec(avg as f64, 2)));
        chart(&mut k[1], 120.0, &[Series { data: sh.hist.get("ghz"), color: BLUE, label: "Clock" }], (0.0, hi), step, |v| {
            format!("{} GHz", dec(v, 2))
        });
        if c.temp.is_some() || c.watts.is_some() {
            section(&mut k[0], "Temperatura");
            chart(
                &mut k[0],
                96.0,
                &[Series { data: sh.hist.get("cpu.temp"), color: BLUE, label: "Temperatura" }],
                (0.0, 100.0),
                step,
                |v| format!("{} °C", dec(v, 0)),
            );
            section(&mut k[1], "Consumo");
            let w = sh.hist.get("cpu.watts");
            chart(&mut k[1], 96.0, &[Series { data: w, color: BLUE, label: "Consumo" }], (0.0, nice_max(w, 80.0)), step, |v| {
                format!("{} W", dec(v, 0))
            });
        }
    });
    ui.add_space(10.0);
    let up = sys::uptime_secs();
    let mut f = vec![
        ("Tempo no kernel", pct(c.kernel)),
        ("Interrupções", pct(c.interrupt)),
        ("DPC (drivers)", pct(c.dpc)),
        ("Trocas de contexto", format!("{} mil/s", dec(c.ctx_switches / 1000.0, 1))),
        ("Threads esperando CPU", dec(c.queue, 0)),
        ("Threads abertas", s.procs.iter().map(|p| p.raw.threads).sum::<u32>().to_string()),
        ("Handles abertos", s.procs.iter().map(|p| p.raw.handles).sum::<u32>().to_string()),
        ("Ligado há", format!("{}d {}h {}min", up / 86400, up / 3600 % 24, up / 60 % 60)),
    ];
    let names: Vec<(String, String)> = t
        .caches
        .iter()
        .map(|(l, k, size, n)| {
            let sz = if *size >= 1 << 20 { format!("{} MB", size >> 20) } else { format!("{} KB", size >> 10) };
            (format!("Cache L{l} {k}").trim().to_string(), if *n > 1 { format!("{n} x {sz}") } else { sz })
        })
        .collect();
    f.extend(names.iter().map(|(a, b)| (a.as_str(), b.clone())));
    facts(ui, &f);
}

fn io_page(ui: &mut Ui, sh: &Shared, s: &Snapshot, step: f32) {
    title(ui, "Disco e rede", "Taxas de leitura, escrita e tráfego por dispositivo");
    for d in &s.disks {
        section(ui, &format!("Disco {}", d.name));
        facts(
            ui,
            &[
                ("Tempo ativo", pct(d.active)),
                ("Leitura", rate(d.read)),
                ("Escrita", rate(d.write)),
                ("Latência média", format!("{} ms", dec(d.latency_ms, 2))),
                ("Fila", dec(d.queue, 0)),
            ],
        );
        let (r, w) = (sh.hist.get(&format!("disk.r.{}", d.name)), sh.hist.get(&format!("disk.w.{}", d.name)));
        legend(ui, &[(BLUE, "Leitura".into()), (ORANGE, "Escrita".into())]);
        let max = nice_max(r, 1e6).max(nice_max(w, 1e6));
        chart(
            ui,
            90.0,
            &[Series { data: r, color: BLUE, label: "Leitura" }, Series { data: w, color: ORANGE, label: "Escrita" }],
            (0.0, max),
            step,
            rate,
        );
    }
    for n in &s.nets {
        let (d, u) = (sh.hist.get(&format!("net.d.{}", n.name)), sh.hist.get(&format!("net.u.{}", n.name)));
        // Adaptadores virtuais que nunca trafegaram só ocupariam espaço.
        if nice_max(d, 0.0) + nice_max(u, 0.0) == 0.0 {
            continue;
        }
        section(ui, &n.name);
        facts(
            ui,
            &[("Download", rate(n.down)), ("Upload", rate(n.up)), ("Velocidade do link", format!("{} Mbps", dec(n.link_bits / 1e6, 0)))],
        );
        legend(ui, &[(BLUE, "Download".into()), (ORANGE, "Upload".into())]);
        let max = nice_max(d, 1e5).max(nice_max(u, 1e5));
        chart(
            ui,
            90.0,
            &[Series { data: d, color: BLUE, label: "Download" }, Series { data: u, color: ORANGE, label: "Upload" }],
            (0.0, max),
            step,
            rate,
        );
    }
}
