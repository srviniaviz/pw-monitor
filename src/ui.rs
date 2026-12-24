//! Telas do programa. Visual definido em docs/prompt-claude-design.md e na especificação.
use crate::collect::*;
use crate::cputemp::SensorOff;
use crate::memmap;
use crate::sys::{self, Core};
use crate::theme::{self, *};
use crate::update;
use crate::widgets::*;
use eframe::egui::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Acima disso a tela de CPU entra em alerta: é o limite de operação dos Ryzen de mesa.
const HOT: f64 = 90.0;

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

/// (coluna, título, largura, dica)
const COLS: [(Col, &str, f32, &str); 11] = [
    (Col::Name, "Nome", 0.0, ""),
    (Col::Pid, "PID", 58.0, ""),
    (Col::Cpu, "CPU", 54.0, "Do total do processador"),
    (Col::Ram, "RAM", 72.0, "Privada: o que volta se o processo fechar"),
    (Col::Ws, "RAM total", 72.0, "Inclui DLLs e memória compartilhada com outros processos"),
    (Col::Commit, "Commit", 72.0, "Memória prometida ao processo, na RAM ou no disco"),
    (Col::Gpu, "GPU", 52.0, "Motor mais ocupado da placa"),
    (Col::Vram, "VRAM", 66.0, "Memória da placa de vídeo"),
    (Col::Io, "E/S", 48.0, "Leitura e escrita em MB/s: disco, rede e dispositivos"),
    (Col::Threads, "Threads", 62.0, ""),
    (Col::Handles, "Handles", 66.0, "Objetos do Windows abertos"),
];

type Key = (u32, i64);

#[derive(Clone, PartialEq)]
enum Sel {
    Program(String),
    Process(Key),
}

type ReportSlot = Arc<Mutex<Option<Result<memmap::Report, String>>>>;

struct Detail {
    sel: Sel,
    info: sys::ProcInfo,
    report: ReportSlot,
    running: bool,
}

pub struct App {
    shared: Arc<Mutex<Shared>>,
    interval: Arc<AtomicU64>,
    tab: Tab,
    admin: bool,
    cursor: Cursor,
    hwnd: isize,
    dark: Option<bool>,
    filter: String,
    sort: (Col, bool),
    grouped: bool,
    open: HashSet<String>,
    detail: Option<Detail>,
    roles: HashMap<Key, String>,
    kill: Option<(String, Vec<(Key, String)>)>,
    message: Option<String>,
    owners: Arc<Mutex<Option<HashMap<[u8; 4], Vec<String>>>>>,
    owners_started: bool,
    start_pid: Option<u32>,
    update: update::Shared,
    reset_history: bool,
}

pub fn run() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    // --pid N abre direto nos detalhes daquele processo
    let pid: Option<u32> = arg("--pid").and_then(|p| p.parse().ok());
    let tab = match arg("--tab").as_deref() {
        _ if pid.is_some() => Tab::Procs,
        Some("mem") => Tab::Mem,
        Some("gpu") => Tab::Gpu,
        Some("io") => Tab::Io,
        Some("procs") => Tab::Procs,
        _ => Tab::Cpu,
    };
    let forced = match arg("--theme").as_deref() {
        Some("claro") => Some(ThemePreference::Light),
        Some("escuro") => Some(ThemePreference::Dark),
        _ => None,
    };
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default();
    let opts = eframe::NativeOptions {
        viewport: ViewportBuilder::default().with_inner_size([1240.0, 764.0]).with_min_inner_size([940.0, 524.0]).with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        "PW Monitor",
        opts,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            if let Some(t) = forced {
                cc.egui_ctx.set_theme(t);
            }
            let hwnd = match cc.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
                _ => 0,
            };
            let shared = Arc::new(Mutex::new(Shared::default()));
            let interval = Arc::new(AtomicU64::new(1000));
            let ctx = cc.egui_ctx.clone();
            spawn(shared.clone(), interval.clone(), move || ctx.request_repaint());
            let update = update::Shared::default();
            let ctx = cc.egui_ctx.clone();
            update::watch(update.clone(), move || ctx.request_repaint());
            Ok(Box::new(App {
                shared,
                interval,
                tab,
                admin: sys::is_admin(),
                cursor: Cursor::default(),
                hwnd,
                dark: None,
                filter: String::new(),
                sort: (Col::Ram, true),
                grouped: true,
                open: HashSet::new(),
                detail: None,
                roles: HashMap::new(),
                kill: None,
                message: None,
                owners: Arc::default(),
                owners_started: false,
                start_pid: pid,
                update,
                reset_history: false,
            }))
        }),
    )
}

// ---------- dados ----------

fn describe(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().as_str() {
        "vmmemwsl" | "vmmem" => "Máquina virtual do WSL/Docker. Para liberar a RAM: wsl --shutdown",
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

/// (nome curto, explicação)
fn tag_hint(tag: &[u8; 4]) -> Option<(&'static str, &'static str)> {
    Some(match tag {
        b"EtwB" => ("Buffers de rastreamento ETW", "Alguma ferramenta está gravando eventos do Windows"),
        b"FMfn" => ("Cache de nomes de arquivos", "Usado pelos filtros de disco, como o antivírus"),
        b"MmSt" => ("Controle de arquivos mapeados", ""),
        b"HalD" => ("Buffers de DMA", "Transferência direta entre dispositivos e RAM"),
        b"NtfF" | b"Ntff" | b"Ntfx" => ("Metadados do NTFS", ""),
        b"File" => ("Arquivos abertos", ""),
        b"Thre" => ("Threads", ""),
        b"Proc" => ("Processos", ""),
        b"Toke" => ("Tokens de segurança", ""),
        b"smNp" | b"smCB" | b"smBt" => ("Compressão de memória", ""),
        b"Gpbm" | b"Gh05" => ("Bitmaps de janelas", ""),
        b"CM31" | b"CM25" => ("Registro do Windows", ""),
        _ => return None,
    })
}

/// Papel de um subprocesso de navegador ou app Electron, pela linha de comando.
fn role(cmd: &str) -> &'static str {
    let Some(t) = cmd.split("--type=").nth(1) else { return "principal" };
    match t.split_whitespace().next().unwrap_or("") {
        "renderer" if cmd.contains("--extension-process") => "extensão",
        "renderer" => "página",
        "gpu-process" => "processo da GPU",
        "crashpad-handler" => "relatório de falhas",
        "utility" if cmd.contains("network.mojom") => "rede",
        "utility" if cmd.contains("audio.mojom") => "áudio",
        "utility" => "serviço",
        _ => "auxiliar",
    }
}

/// "AMD Ryzen 7 5700X 8-Core Processor" -> "AMD Ryzen 7 5700X"
fn cpu_name(full: &str) -> String {
    let words: Vec<&str> = full.split_whitespace().filter(|w| !w.ends_with("-Core") && *w != "Processor").collect();
    words.join(" ")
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

fn value(l: &[&Proc], c: Col) -> f64 {
    let sum = |f: &dyn Fn(&Proc) -> f64| l.iter().map(|p| f(p)).sum::<f64>();
    match c {
        Col::Name => 0.0,
        Col::Pid => l[0].raw.pid as f64,
        Col::Cpu => sum(&|p| p.cpu),
        Col::Ram => sum(&|p| p.ram() as f64),
        Col::Ws => sum(&|p| p.raw.ws as f64),
        Col::Commit => sum(&|p| p.raw.commit as f64),
        Col::Gpu => sum(&|p| p.gpu).min(100.0),
        Col::Vram => sum(&|p| p.vram as f64),
        Col::Io => sum(&|p| p.io),
        Col::Threads => sum(&|p| p.raw.threads as f64),
        Col::Handles => sum(&|p| p.raw.handles as f64),
    }
}

fn show(v: f64, c: Col) -> String {
    match c {
        Col::Name => String::new(),
        Col::Pid => format!("{v:.0}"),
        Col::Cpu | Col::Gpu => format!("{}%", dec(v, 1)),
        Col::Ram | Col::Ws | Col::Commit | Col::Vram => bytes(v as u64),
        Col::Io => mbs(v),
        Col::Threads | Col::Handles => int(v),
    }
}

fn order(a: &[&Proc], b: &[&Proc], (col, desc): (Col, bool)) -> std::cmp::Ordering {
    let o = if col == Col::Name {
        a[0].raw.name.to_lowercase().cmp(&b[0].raw.name.to_lowercase())
    } else {
        value(a, col).total_cmp(&value(b, col))
    };
    let o = if desc { o.reverse() } else { o };
    o.then_with(|| a[0].raw.name.cmp(&b[0].raw.name)).then(a[0].raw.pid.cmp(&b[0].raw.pid))
}

// ---------- janela ----------

impl eframe::App for App {
    fn ui(&mut self, root: &mut Ui, _: &mut eframe::Frame) {
        let dark = root.visuals().dark_mode;
        if self.dark != Some(dark) {
            self.dark = Some(dark);
            theme::title_bar(self.hwnd, dark);
        }
        if matches!(*self.update.lock().unwrap(), update::State::Installing) {
            root.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
        self.cursor.begin();
        let p = pal(root);
        let shared = self.shared.clone();
        let sh = shared.lock().unwrap();
        let (s, info) = (sh.snap.clone(), sh.info.clone());
        if let Some(q) = self.start_pid.filter(|_| !s.procs.is_empty()).and_then(|pid| s.procs.iter().find(|q| q.raw.pid == pid)) {
            self.start_pid = None;
            self.open.insert(q.raw.name.clone());
            self.detail = Some(Detail::process(q));
        }
        Panel::bottom("status").exact_size(26.0).resizable(false).show_separator_line(false).frame(Frame::new().fill(p.win)).show(
            root,
            |ui| {
                self.status(ui, &s);
            },
        );
        Panel::left("nav")
            .exact_size(216.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(p.win).inner_margin(Margin { left: 6, right: 6, top: 6, bottom: 10 }))
            .show(root, |ui| self.nav(ui, &sh, &s));
        CentralPanel::default().frame(Frame::new().fill(p.win)).show(root, |ui| {
            let r = ui.max_rect();
            // Só o canto superior esquerdo aparece arredondado; os outros ficam fora da janela.
            ui.painter_at(r).rect(
                Rect::from_min_max(r.min, r.max + vec2(20.0, 20.0)),
                8,
                p.lay,
                Stroke::new(1.0, p.on),
                StrokeKind::Inside,
            );
            if self.tab == Tab::Procs {
                self.procs(ui, &s);
                return;
            }
            let inner = Rect::from_min_max(r.min + vec2(20.0, 1.0), r.max);
            let mut c = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)));
            let view = inner.height();
            ScrollArea::vertical().id_salt(self.tab as u8).auto_shrink(false).show(&mut c, |ui| {
                ui.set_width(inner.width() - 20.0);
                ui.add_space(13.0);
                match self.tab {
                    Tab::Cpu => self.cpu(ui, &sh, &s, &info, view),
                    Tab::Mem => self.mem(ui, &s, &info),
                    Tab::Gpu => self.gpu(ui, &sh, &s, &info),
                    _ => self.io(ui, &sh, &s, &info),
                }
                ui.add_space(16.0);
            });
        });
        drop(sh);
        if std::mem::take(&mut self.reset_history) {
            shared.lock().unwrap().hist.clear();
        }
        self.dialogs(root.ctx());
        self.cursor.end(root.ctx());
    }
}

impl App {
    fn step(&self) -> f64 {
        self.interval.load(Ordering::Relaxed) as f64 / 1000.0
    }

    /// Período coberto pelos gráficos no intervalo atual
    fn span(&self) -> String {
        let m = self.step() * HISTORY as f64 / 60.0;
        format!("{} min", dec(m, if m.fract() == 0.0 { 0 } else { 1 }))
    }

    fn elevate(&self, ctx: &Context) {
        if sys::relaunch_as_admin() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn status(&self, ui: &mut Ui, s: &Snapshot) {
        let p = pal(ui);
        let r = ui.max_rect();
        ui.painter().hline(r.x_range(), r.top() + 0.5, Stroke::new(1.0, p.on));
        let r = r.shrink2(vec2(14.0, 0.0));
        let ready = !s.procs.is_empty();
        let left = match self.cursor.back {
            _ if !ready => "Lendo sensores…".to_string(),
            Some(b) if b > 0 => format!("Valores de {} s atrás", dec(b as f64 * self.step(), if self.step() < 1.0 { 1 } else { 0 })),
            _ if self.tab == Tab::Procs => format!("{} processos", int(s.procs.len() as f64)),
            _ => "Ao vivo".into(),
        };
        let l = text(ui.painter(), r, Align::Min, &[T(&left, regular(12.0), p.tx2)]);
        ui.interact(l, ui.id().with("live"), Sense::hover()).on_hover_text(format!("Última leitura levou {} ms", dec(s.cost_ms, 0)));
        if !ready {
            return;
        }
        let mut items = vec![];
        if self.tab != Tab::Procs {
            items.push(format!("{} processos", int(s.procs.len() as f64)));
        }
        if let Some(t) = s.gpus.first().and_then(|g| g.temp).filter(|_| self.tab != Tab::Gpu) {
            items.push(format!("GPU {t} °C"));
        }
        if self.tab != Tab::Mem {
            items.push(format!("Memória {} de {} GB", gb1(s.mem.in_use), gb1(s.mem.total)));
        }
        if self.tab != Tab::Cpu {
            items.push(match s.cpu.temp {
                Some(t) => format!("CPU {}  {t:.0} °C", pct(s.cpu.load)),
                None => format!("CPU {}", pct(s.cpu.load)),
            });
        }
        let mut right = r;
        for i in items {
            right.max.x = text(ui.painter(), right, Align::Max, &[T(&i, regular(12.0), p.tx2)]).left() - 24.0;
        }
    }

    fn nav(&mut self, ui: &mut Ui, sh: &Shared, s: &Snapshot) {
        let p = pal(ui);
        let ready = !s.procs.is_empty();
        let hot = s.cpu.temp.filter(|t| *t >= HOT);
        let ghz = self.last(sh, "ghz").unwrap_or(0.0);
        let g = s.gpus.first();
        let traffic: f64 = s.nets.iter().map(|n| n.down + n.up).sum::<f64>() + s.disks.iter().map(|d| d.read + d.write).sum::<f64>();
        let total = s.mem.total.max(1) as f64;
        let net = sh.hist.get("net");
        let procs = sh.hist.get("procs");
        let items = [
            (
                Tab::Cpu,
                &CPU,
                "CPU",
                match (hot, s.cpu.temp) {
                    (Some(t), _) => format!("Quente demais: {t:.0} °C"),
                    (_, Some(t)) => format!("{}  {} GHz  {t:.0} °C", pct(s.cpu.load), dec(ghz, 2)),
                    _ => format!("{}  {} GHz", pct(s.cpu.load), dec(ghz, 2)),
                },
                sh.hist.get("cpu"),
                (0.0, 100.0),
            ),
            (Tab::Mem, &MEM, "Memória", format!("{} de {} GB", gb1(s.mem.in_use), gb1(s.mem.total)), sh.hist.get("mem"), (0.0, total)),
            (
                Tab::Gpu,
                &GPU,
                "GPU",
                g.map_or("Sem sensores".into(), |g| {
                    [g.util.map(|u| format!("{u}%")), g.temp.map(|t| format!("{t} °C"))]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join("  ")
                }),
                sh.hist.get("gpu0.util"),
                (0.0, 100.0),
            ),
            (Tab::Io, &IO, "Disco e rede", format!("{} MB/s", mbs(traffic)), net, (0.0, nice(peak(net), 1e5))),
            (Tab::Procs, &PROCS, "Processos", int(s.procs.len() as f64), procs, (0.0, nice(peak(procs), 100.0))),
        ];
        for (tab, ic, name, sub, hist, range) in items {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
            resp.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, self.tab == tab, name));
            let pt = ui.painter();
            if self.tab == tab {
                pt.rect_filled(r, 4, p.on);
                pt.rect_filled(Rect::from_min_max(r.min + vec2(0.0, 16.0), pos2(r.left() + 3.0, r.bottom() - 16.0)), 2, p.ac);
            } else if resp.hovered() {
                pt.rect_filled(r, 4, p.hov);
            }
            if resp.has_focus() {
                pt.rect_stroke(r, 4, Stroke::new(2.0, p.tx), StrokeKind::Inside);
            }
            icon(pt, pos2(r.left() + 13.0, r.center().y - 9.0), ic, p.tx, 1.2);
            let tr = Rect::from_min_max(r.min + vec2(43.0, 7.0), pos2(r.right() - 58.0, r.top() + 26.0));
            text(pt, tr, Align::Min, &[T(name, regular(14.0), p.tx)]);
            if ready {
                let ink = if tab == Tab::Cpu && hot.is_some() { p.al } else { p.tx2 };
                let sr = Rect::from_min_max(pos2(r.left() + 43.0, r.top() + 26.0), pos2(r.right() - 6.0, r.top() + 44.0));
                text(pt, sr, Align::Min, &[T(&sub, regular(12.0), ink)]);
                spark(
                    pt,
                    Rect::from_min_size(pos2(r.right() - 54.0, r.top() + 8.0), vec2(44.0, 18.0)),
                    hist,
                    range,
                    if ink == p.al { p.al } else { p.ac },
                    1.2,
                );
            }
            if resp.clicked() {
                self.tab = tab;
            }
            ui.add_space(3.0);
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            let w = ui.available_width() - 12.0;
            let row = |ui: &mut Ui, h: f32, f: &mut dyn FnMut(&mut Ui)| {
                ui.allocate_ui_with_layout(vec2(w + 12.0, h), Layout::left_to_right(Align::Center), |ui| {
                    ui.add_space(6.0);
                    f(ui);
                });
                ui.add_space(8.0);
            };
            row(ui, 30.0, &mut |ui| {
                if self.admin {
                    let (r, _) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
                    icon(ui.painter(), pos2(r.left(), r.center().y - 7.0), &SHIELD, p.tx2, 1.2);
                    text(
                        ui.painter(),
                        Rect::from_min_max(r.min + vec2(22.0, 0.0), r.max),
                        Align::Min,
                        &[T("Modo administrador", regular(12.0), p.tx2)],
                    );
                } else if button(ui, vec2(w, 30.0), "Reabrir como admin", Some(&SHIELD), Look::Normal)
                    .on_hover_text("Libera a temperatura da CPU e a análise de processos do sistema")
                    .clicked()
                {
                    self.elevate(ui.ctx());
                }
            });
            row(ui, 30.0, &mut |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
                ui.painter().rect(r, 4, p.ctl, Stroke::new(1.0, p.ln), StrokeKind::Inside);
                let now = self.interval.load(Ordering::Relaxed);
                let sw = (w - 8.0) / 3.0;
                for (i, (ms, t)) in [(500, "0,5 s"), (1000, "1 s"), (2000, "2 s")].into_iter().enumerate() {
                    let b = Rect::from_min_size(r.min + vec2(2.0 + i as f32 * (sw + 2.0), 2.0), vec2(sw, 26.0));
                    let resp = ui.interact(b, ui.id().with(("seg", ms)), Sense::click());
                    resp.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, now == ms, t));
                    let on = now == ms;
                    if on || resp.hovered() {
                        ui.painter().rect_filled(b, 3, if on { p.sel } else { p.cth });
                    }
                    if resp.has_focus() {
                        ui.painter().rect_stroke(b, 3, Stroke::new(2.0, p.tx), StrokeKind::Inside);
                    }
                    text(ui.painter(), b, Align::Center, &[T(t, regular(14.0), if on { p.tx } else { p.tx2 })]);
                    if resp.clicked() && !on {
                        self.interval.store(ms, Ordering::Relaxed);
                        // O eixo do tempo muda de escala: recomeça para não misturar intervalos.
                        self.reset_history = true;
                    }
                }
            });
            ui.add_space(-2.0);
            row(ui, 16.0, &mut |ui| {
                line(ui, 16.0, Align::Min, &[T("Intervalo de atualização", regular(12.0), p.tx2)]);
            });
            self.update_button(ui, w);
        });
    }

    fn update_button(&mut self, ui: &mut Ui, w: f32) {
        let p = pal(ui);
        let state = self.update.lock().unwrap().clone();
        ui.allocate_ui_with_layout(vec2(w + 12.0, 34.0), Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(6.0);
            match state {
                update::State::None => {}
                update::State::Available(r) => {
                    let label = format!("Atualizar para {}", r.version);
                    let auto = update::installed();
                    let tip = if auto {
                        "Baixa, confere e instala. O programa fecha e abre de novo"
                    } else {
                        "Esta cópia não foi instalada pelo MSI: abre a página de download"
                    };
                    if button(ui, vec2(w, 30.0), &label, Some(&DOWN), Look::Primary).on_hover_text(tip).clicked() {
                        if auto {
                            let ctx = ui.ctx().clone();
                            update::install(r, self.update.clone(), move || ctx.request_repaint());
                        } else {
                            ui.ctx().open_url(OpenUrl::new_tab("https://github.com/srviniaviz/pw-monitor/releases/latest"));
                        }
                    }
                }
                update::State::Downloading(f) => {
                    let (r, _) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
                    let top = Rect::from_min_size(r.min, vec2(w, 18.0));
                    text(ui.painter(), top, Align::Min, &[T(&format!("Baixando… {}", pct(f as f64 * 100.0)), regular(12.0), p.tx2)]);
                    bar(ui.painter(), Rect::from_min_max(pos2(r.left(), r.top() + 20.0), r.max), f as f64, p);
                }
                update::State::Installing => {
                    line(ui, 30.0, Align::Min, &[T("Instalando…", regular(12.0), p.tx2)]);
                }
                update::State::Failed(e) => {
                    if button(ui, vec2(w, 30.0), "Falhou, tentar de novo", Some(&WARN), Look::Normal).on_hover_text(e).clicked() {
                        let (st, ctx) = (self.update.clone(), ui.ctx().clone());
                        std::thread::spawn(move || {
                            if let Ok(Some(r)) = update::check() {
                                update::install(r, st, move || ctx.request_repaint());
                            }
                        });
                    }
                }
            }
        });
    }

    fn last(&self, sh: &Shared, k: &str) -> Option<f64> {
        sh.hist.get(k).and_then(|d| d.back()).map(|v| *v as f64)
    }

    // ---------- CPU ----------

    fn cpu(&mut self, ui: &mut Ui, sh: &Shared, s: &Snapshot, info: &Static, view: f32) {
        let c = &s.cpu;
        let topo = &info.topo;
        let n = topo.cores.len();
        let hybrid = topo.cores.iter().any(|x| x.efficiency != topo.cores[0].efficiency);
        heading(ui, "CPU", &cpu_name(&topo.name));
        let hot = c.temp.filter(|t| *t >= HOT);
        if let Some(t) = hot {
            banner(ui, "Temperatura alta. ", &format!("A CPU está em {t:.0} °C e o limite é {HOT:.0} °C. O clock pode cair."), true);
            ui.add_space(12.0);
        }

        // Escala comum a todos os clocks, para os núcleos serem comparáveis entre si.
        let clocks = || sh.hist.iter().filter(|(k, _)| k.starts_with("ghz")).flat_map(|(_, d)| d.iter()).map(|v| *v as f64);
        let base = c.base_mhz / 1000.0;
        let lo = (clocks().fold(base, f64::min) * 5.0).floor() / 5.0;
        let hi = ((clocks().fold(base, f64::max) * 5.0).ceil() / 5.0).max(lo + 0.4);

        let many = n > 8;
        let wide = ui.available_width() >= 860.0;
        let used = if many { 520.0 } else { 220.0 + 38.0 * n as f32 };
        let h = if many { 100.0 } else { (view - used - if hot.is_some() { 60.0 } else { 0.0 }).clamp(130.0, 260.0) };
        let off = info.cpu_sensor_off.map(|e| match e {
            SensorOff::NeedAdmin => "Sensor indisponível.\nAbra como admin para ler.",
            SensorOff::NoDriver => "Sensor indisponível.\nInstale o PawnIO para ler.",
            SensorOff::Unsupported => "Sensor indisponível\npara este processador.",
        });
        let admin = info.cpu_sensor_off == Some(SensorOff::NeedAdmin);
        let (temp, watts, ghz, load) = (sh.hist.get("cpu.temp"), sh.hist.get("cpu.watts"), sh.hist.get("ghz"), sh.hist.get("cpu"));
        let top_temp = if hot.is_some() || peak(temp) > 90.0 { 100.0 } else { 90.0 };
        let top_w = nice(peak(watts), 80.0).max(80.0);
        let cur = &mut self.cursor;
        let ms = [
            Metric {
                name: "Temperatura",
                value: cur.at(temp).map(|v| dec(v, 0)),
                unit: "°C".into(),
                hist: temp,
                range: (30.0, top_temp),
                ends: ("30 °C".into(), format!("{top_temp:.0} °C")),
                alert: hot.is_some(),
                off,
            },
            Metric {
                name: "Clock médio",
                value: cur.at(ghz).map(|v| dec(v, 2)),
                unit: "GHz".into(),
                hist: ghz,
                range: (lo, hi),
                ends: (format!("{} GHz", dec(lo, 1)), format!("{} GHz", dec(hi, 1))),
                alert: false,
                off: None,
            },
            Metric {
                name: "Uso total",
                value: cur.at(load).map(|v| dec(v, 0)),
                unit: "%".into(),
                hist: load,
                range: (0.0, 100.0),
                ends: ("0%".into(), "100%".into()),
                alert: false,
                off: None,
            },
            Metric {
                name: "Consumo",
                value: cur.at(watts).map(|v| dec(v, 0)),
                unit: "W".into(),
                hist: watts,
                range: (0.0, top_w),
                ends: ("0 W".into(), format!("{top_w:.0} W")),
                alert: false,
                off,
            },
        ];
        let span = self.span();
        let widths = even(ui, 4, 18.0);
        let mut elevate = false;
        columns(ui, &widths, 18.0, |i, ui| elevate |= metric(ui, &ms[i], h, 28.0, &span, admin, &mut self.cursor));
        if elevate {
            self.elevate(ui.ctx());
        }
        if n == 0 {
            return;
        }
        ui.add_space(16.0);

        let scale = format!("Últimos {span}, de {} a {} GHz", dec(lo, 1), dec(hi, 1));
        let p = pal(ui);
        let best = topo.cores.iter().map(|x| x.efficiency).max().unwrap_or(0);
        let p_count = topo.cores.iter().filter(|x| x.efficiency == best).count();
        let name = |i: usize, core: &Core| match (hybrid, core.efficiency == best) {
            (false, _) => format!("Núcleo {}", i + 1),
            (true, true) => format!("P{}", i + 1),
            (true, false) => format!("E{}", i + 1 - p_count.min(i)),
        };
        let row = |ui: &mut Ui, cols: &[Rangef], i: usize, core: &Core, cur: &mut Cursor| {
            let hist = sh.hist.get(&format!("ghz{i}"));
            let v = cur.at(hist).map_or("—".into(), |v| dec(v, 2));
            let id = name(i, core);
            let rh = if many { 27.0 } else { 38.0 };
            let (r, _) = trow(ui, rh, &format!("{id} {v} GHz"), false);
            let pt = ui.painter();
            text(pt, cell(r, cols[0]), Align::Min, &[T(&id, regular(14.0), p.tx)]);
            let big = semi(if many { 15.0 } else { 18.0 });
            text(pt, cell(r, cols[1]), Align::Max, &[T(&v, big, p.tx), T(" GHz", regular(12.0), p.tx2)]);
            let g = cell(r, cols[2]).shrink2(vec2(0.0, if many { 3.5 } else { 5.0 }));
            pt.rect_filled(g, 0, p.cht);
            spark(pt, g, hist, (lo, hi), p.ac, 1.3);
            let resp = ui.interact(g, ui.id().with(("ghz", i)), Sense::hover());
            track(ui, g, &resp, cur);
            let pt = ui.painter();
            let loads: Vec<f64> = core.threads.iter().filter_map(|t| c.threads.get(*t)).map(|t| t.0).collect();
            if many {
                let r = cell(r, cols[3]);
                let label = loads.iter().map(|l| pct(*l)).collect::<Vec<_>>().join("  ");
                text(pt, r, Align::Max, &[T(&label, regular(12.0), p.tx)]);
                let area = Rect::from_min_max(r.min, pos2(r.right() - 74.0, r.bottom()));
                for (k, l) in loads.iter().enumerate() {
                    let y = r.center().y + (k as f32 - (loads.len() - 1) as f32 / 2.0) * 8.0;
                    bar(pt, Rect::from_center_size(pos2(area.center().x, y), vec2(area.width(), 6.0)), l / 100.0, p);
                }
            } else {
                for (l, col) in loads.iter().zip(&cols[3..]) {
                    let r = cell(r, *col);
                    text(pt, r, Align::Max, &[T(&pct(*l), regular(14.0), p.tx)]);
                    bar(pt, Rect::from_min_max(r.min, pos2(r.right() - 44.0, r.bottom())), l / 100.0, p);
                }
            }
        };
        let kib = |b: u64| if b >= 1 << 20 { format!("{} MB", b >> 20) } else { format!("{} KB", b >> 10) };
        let cache = |lvl: u8| topo.caches.iter().filter(|c| c.0 == lvl).map(|c| c.2 as u64 * c.3 as u64).sum::<u64>();
        let up = sys::uptime_secs();
        let threads: usize = topo.cores.iter().map(|c| c.threads.len()).sum();
        let facts = [
            ("Clock base", format!("{} GHz", dec(base, 2))),
            ("Núcleos", if hybrid { format!("{p_count} P e {} E", n - p_count) } else { n.to_string() }),
            ("Threads", threads.to_string()),
            ("Cache L1", kib(cache(1))),
            ("Cache L2", kib(cache(2))),
            ("Cache L3", kib(cache(3))),
            ("Tempo no kernel", format!("{}%", dec(c.kernel, 0))),
            ("Em drivers (DPC)", format!("{}%", dec(c.dpc + c.interrupt, 1))),
            ("Interrupções", format!("{}/s", int(c.interrupts))),
            ("Trocas de contexto", format!("{}/s", int(c.ctx_switches))),
            ("Threads na fila", int(c.queue)),
            ("Tempo ligado", format!("{} d {} h", up / 86400, up / 3600 % 24)),
        ];
        if many {
            section(ui, "Núcleos");
            let half = n.div_ceil(2);
            let widths = even(ui, 2, 26.0);
            columns(ui, &widths, 26.0, |k, ui| {
                let cols = thead(
                    ui,
                    &[
                        Head("Núcleo", 0.2, Align::Min),
                        Head("Clock", 0.2, Align::Max),
                        Head(&span, 0.27, Align::Min),
                        Head("Threads", 0.33, Align::Min),
                    ],
                );
                for (i, core) in topo.cores.iter().enumerate().skip(k * half).take(half) {
                    row(ui, &cols, i, core, &mut self.cursor);
                }
            });
            ui.add_space(16.0);
        }
        let list = |ui: &mut Ui| {
            section(ui, "Detalhes");
            details(ui, 27.0, 14.0, &facts);
        };
        if many {
            list(ui);
            return;
        }
        let full = ui.available_width();
        let widths = if wide { vec![full - 270.0, 246.0] } else { vec![full] };
        columns(ui, &widths, 24.0, |k, ui| {
            if k == 1 {
                return list(ui);
            }
            section(ui, "Núcleos");
            let cols = thead(
                ui,
                &[
                    Head("Núcleo", 0.13, Align::Min),
                    Head("Clock", 0.15, Align::Max),
                    Head(&scale, 0.30, Align::Min),
                    Head("Thread 1", 0.21, Align::Min),
                    Head("Thread 2", 0.21, Align::Min),
                ],
            );
            for (i, core) in topo.cores.iter().enumerate() {
                row(ui, &cols, i, core, &mut self.cursor);
            }
        });
        if !wide {
            ui.add_space(16.0);
            list(ui);
        }
    }

    // ---------- Memória ----------

    fn mem(&mut self, ui: &mut Ui, s: &Snapshot, info: &Static) {
        let p = pal(ui);
        let m = &s.mem;
        let same = info.sticks.iter().all(|k| k.bytes == info.sticks[0].bytes);
        let kit = match info.sticks.first() {
            Some(k) if same => format!("{} × {} GB {}", info.sticks.len(), k.bytes >> 30, k.kind),
            Some(k) => format!("{} GB {}", info.sticks.iter().map(|k| k.bytes).sum::<u64>() >> 30, k.kind),
            None => String::new(),
        };
        heading(ui, "Memória", &kit);
        let r = line(
            ui,
            36.0,
            Align::Min,
            &[T(&format!("{} GB ", gb1(m.in_use)), semi(28.0), p.tx), T(&format!(" em uso de {} GB", gb1(m.total)), regular(15.0), p.tx)],
        )
        .rect;
        let avail = format!("{} GB ", gb1(m.standby + m.free));
        text(ui.painter(), r, Align::Max, &[T(&avail, semi(28.0), p.tx), T(" disponíveis", regular(15.0), p.tx)]);
        ui.add_space(8.0);

        const USE: &str = "Em uso";
        const FREE: &str = "Disponível";
        let parts = [
            ("Programas", m.processes, p.mem[0], USE, "RAM privada somada de todos os processos"),
            ("Comprimida", m.compressed, p.mem[1], USE, "Páginas de programas parados que o Windows comprimiu"),
            ("Kernel e drivers", m.nonpaged + m.paged + m.drivers, p.mem[2], USE, "Memória alocada pelo sistema e pelos drivers"),
            ("Cache ativo", m.sys_cache, p.mem[3], USE, "Arquivos que o sistema está usando agora"),
            (
                "Compartilhada e outros",
                m.other,
                p.mem[4],
                USE,
                "Calculada por diferença: DLLs, memória dividida entre programas, tabelas de páginas e memória travada por drivers. O Windows não diz de quem é cada parte.",
            ),
            ("Modificada", m.modified, p.mem[5], USE, "Esperando ser gravada no disco antes de ser liberada"),
            ("Em cache", m.standby, p.mem[6], FREE, "Cópias de arquivos já lidos"),
            ("Livre", m.free, p.cht, FREE, "Sem uso nenhum"),
        ];
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
        // Cada fatia tem no mínimo 4 px; o resto é proporcional.
        let gaps = 2.0 * 6.0 + 8.0;
        let free_w = r.width() - gaps - 4.0 * parts.len() as f32;
        let sum: f64 = parts.iter().map(|x| x.1 as f64).sum::<f64>().max(1.0);
        let mut x = r.left();
        for (i, (name, v, color, _, tip)) in parts.iter().enumerate() {
            let w = 4.0 + free_w * (*v as f64 / sum) as f32;
            let seg = Rect::from_min_size(pos2(x, r.top()), vec2(w, r.height()));
            ui.painter().rect_filled(seg, 0, *color);
            if *name == "Livre" {
                ui.painter().rect_stroke(seg, 0, Stroke::new(1.0, p.chb), StrokeKind::Inside);
            }
            ui.interact(seg, ui.id().with(name), Sense::hover()).on_hover_text(format!("{name}: {}\n{tip}", bytes(*v)));
            x += w + if i == 5 { 8.0 } else { 2.0 };
        }
        ui.add_space(22.0);

        let mut groups = group(&s.procs);
        groups.sort_by(|a, b| order(&a.list, &b.list, (Col::Ram, true)));
        self.find_owners(ui, s);
        let widths = even(ui, 2, 28.0);
        let mut goto = None;
        columns(ui, &widths, 28.0, |k, ui| {
            if k == 0 {
                section(ui, "Composição");
                let cols =
                    thead(ui, &[Head("Tipo", 0.46, Align::Min), Head("Conta como", 0.26, Align::Min), Head("Tamanho", 0.28, Align::Max)]);
                for (name, v, color, kind, tip) in &parts {
                    let (r, resp) = trow(ui, 29.0, &format!("{name} {}", bytes(*v)), false);
                    let c = cell(r, cols[0]);
                    let sw = Rect::from_min_size(pos2(c.left(), c.center().y - 5.5), vec2(11.0, 11.0));
                    ui.painter().rect(sw, 0, *color, Stroke::new(1.0, p.chb), StrokeKind::Inside);
                    text(ui.painter(), Rect::from_min_max(c.min + vec2(21.0, 0.0), c.max), Align::Min, &[T(name, regular(14.0), p.tx)]);
                    text(ui.painter(), cell(r, cols[1]), Align::Min, &[T(kind, regular(14.0), p.tx)]);
                    text(ui.painter(), cell(r, cols[2]), Align::Max, &[T(&bytes(*v), regular(14.0), p.tx)]);
                    resp.on_hover_text(*tip);
                }
                ui.add_space(6.0);
                line(ui, 18.0, Align::Min, &[T("O que está em cache é liberado na hora se um programa precisar.", regular(12.0), p.tx2)]);
                ui.add_space(14.0);
                section(ui, "Pentes");
                let adv = info.sticks.first().and_then(|k| sys::advertised_speed(&k.part));
                let mut list = vec![("Instalados", kit.clone())];
                if let Some(k) = info.sticks.first() {
                    list.push(("Velocidade atual", format!("{} MT/s", k.configured)));
                    if let Some(a) = adv {
                        list.push(("Velocidade do modelo", format!("{a} MT/s")));
                    }
                    list.push(("Modelo", k.part.clone()));
                    list.push(("Encaixes", info.sticks.iter().map(|k| k.slot.clone()).collect::<Vec<_>>().join(", ")));
                    if k.millivolts > 0 {
                        list.push(("Tensão", format!("{} V", dec(k.millivolts as f64 / 1000.0, 2))));
                    }
                }
                details(ui, 27.0, 14.0, &list);
                if info.sticks.first().zip(adv).is_some_and(|(k, a)| k.configured > 0 && a > k.configured + 50) {
                    ui.add_space(8.0);
                    banner(ui, "", "A memória roda abaixo do modelo. O XMP pode estar desligado na BIOS.", false);
                }
                ui.add_space(16.0);
                section(ui, "Detalhes");
                details(
                    ui,
                    27.0,
                    14.0,
                    &[
                        ("Prometida aos programas (commit)", format!("{} de {} GB", gb1(m.commit), gb1(m.commit_limit))),
                        ("Pool não paginável", bytes(m.nonpaged)),
                        ("Pool paginável na RAM", bytes(m.paged)),
                        ("Emprestada para a GPU", bytes(s.gpu_shared)),
                        ("Páginas lidas do disco", format!("{}/s", int(m.hard_faults))),
                        ("Reservada pelo hardware", bytes(m.installed - m.total)),
                    ],
                );
                return;
            }
            let heads = |n| [Head(n, 0.48, Align::Min), Head("RAM", 0.2, Align::Max), Head("", 0.32, Align::Min)];
            section(ui, "Quem está usando");
            let cols = thead(ui, &heads("Programa"));
            let top = groups.first().map_or(1, |g| value(&g.list, Col::Ram) as u64);
            for g in groups.iter().take(12) {
                let count = if g.list.len() > 1 { format!(" ({})", g.list.len()) } else { String::new() };
                let mut r = usage_row(ui, &cols, g.name, &count, value(&g.list, Col::Ram) as u64, top, true);
                if let Some(d) = describe(g.name) {
                    r = r.on_hover_text(d);
                }
                if r.clicked() {
                    goto = Some((g.name.to_string(), g.list.len() > 1, g.list[0]));
                }
            }
            ui.add_space(22.0);
            section(ui, "Dentro do kernel");
            let owners = self.owners.lock().unwrap();
            let cols = thead(ui, &heads("Origem"));
            if s.pool.is_empty() {
                line(ui, 29.0, Align::Min, &[T("   O Windows não liberou esta leitura.", regular(14.0), p.tx2)]);
            }
            let top = s.pool.first().map_or(1, |t| t.paged + t.nonpaged);
            for t in s.pool.iter().take(10) {
                let tag = String::from_utf8_lossy(&t.tag).to_string();
                let own = owners.as_ref().and_then(|o| o.get(&t.tag));
                let who = match own {
                    Some(v) if v.is_empty() || v.len() > 3 => None,
                    Some(v) => Some(v.join(", ")),
                    None => None,
                };
                let hint = tag_hint(&t.tag);
                let label = hint.map(|h| h.0.to_string()).or(who.clone()).unwrap_or(format!("Etiqueta {tag}"));
                let tip = format!(
                    "Etiqueta {tag}\nDriver provável: {}\nNão paginável: {}\nPaginável: {} (parte pode estar no disco){}",
                    who.unwrap_or("não identificado".into()),
                    bytes(t.nonpaged),
                    bytes(t.paged),
                    hint.filter(|h| !h.1.is_empty()).map_or(String::new(), |h| format!("\n{}", h.1))
                );
                usage_row(ui, &cols, &label, "", t.paged + t.nonpaged, top, false).on_hover_text(tip);
            }
        });
        if let Some((name, many, first)) = goto {
            self.tab = Tab::Procs;
            self.filter.clear();
            self.grouped = true;
            self.sort = (Col::Ram, true);
            self.detail = Some(if many { Detail::program(&name, first.raw.pid) } else { Detail::process(first) });
            self.open.insert(name);
        }
    }

    fn find_owners(&mut self, ui: &Ui, s: &Snapshot) {
        if self.owners_started || s.pool.is_empty() {
            return;
        }
        self.owners_started = true;
        let (out, tags, ctx) = (self.owners.clone(), s.pool.iter().map(|t| t.tag).collect::<Vec<_>>(), ui.ctx().clone());
        std::thread::spawn(move || {
            let r = sys::tag_owners(&tags);
            *out.lock().unwrap() = Some(r);
            ctx.request_repaint();
        });
    }

    // ---------- GPU ----------

    fn gpu(&mut self, ui: &mut Ui, sh: &Shared, s: &Snapshot, info: &Static) {
        let p = pal(ui);
        let span = self.span();
        if s.gpus.is_empty() {
            heading(ui, "GPU", "");
            if !s.procs.is_empty() {
                banner(ui, "", "Clock, temperatura e consumo só estão disponíveis em placas NVIDIA. O uso abaixo vem do Windows.", false);
                ui.add_space(16.0);
            }
        }
        let mut rows: Vec<(&str, String)> = vec![];
        for (i, (g, st)) in s.gpus.iter().zip(&info.gpus).enumerate() {
            heading(ui, if i == 0 { "GPU" } else { "" }, &st.name);
            let hot = g.limits.iter().any(|l| l.starts_with("temperatura"));
            if hot {
                banner(ui, "Temperatura alta. ", "A placa está reduzindo o clock para esfriar.", true);
                ui.add_space(12.0);
            }
            let h = |k: &str| sh.hist.get(&format!("gpu{i}.{k}"));
            let cur = &self.cursor;
            let of = |v: Option<u32>, u: &str| v.map_or(u.to_string(), |v| format!("de {} {u}", int(v as f64)));
            let mk = |name, key, places: Option<usize>, unit: String, lo: f64, hi: f64, ends: (String, String)| Metric {
                name,
                value: cur.at(h(key)).map(|v| places.map_or_else(|| int(v), |n| dec(v, n))),
                unit,
                hist: h(key),
                range: (lo, hi),
                ends,
                alert: hot && key == "temp",
                off: None,
            };
            let (mc, mm) = (st.max_core.unwrap_or(3000) as f64, st.max_mem.unwrap_or(10000) as f64);
            let mw = st.power_limit.unwrap_or(200.0);
            let vt = g.vram_total as f64;
            let mut vram = mk(
                "VRAM",
                "vram",
                None,
                format!("de {} GB", dec(vt / 1073741824.0, 2)),
                0.0,
                vt,
                ("0 GB".into(), format!("{} GB", dec(vt / 1073741824.0, 2))),
            );
            vram.value = cur.at(h("vram")).map(|v| dec(v / 1073741824.0, 2));
            let ms = [
                mk("Temperatura", "temp", Some(0), "°C".into(), 30.0, 90.0, ("30 °C".into(), "90 °C".into())),
                mk("Uso", "util", Some(0), "%".into(), 0.0, 100.0, ("0%".into(), "100%".into())),
                mk("Consumo", "watts", Some(1), format!("de {mw:.0} W"), 0.0, mw, ("0 W".into(), format!("{mw:.0} W"))),
                mk("Clock do núcleo", "core", None, of(st.max_core, "MHz"), 0.0, mc, ("0 MHz".into(), format!("{} MHz", int(mc)))),
                mk("Clock da memória", "mem", None, of(st.max_mem, "MHz"), 0.0, mm, ("0 MHz".into(), format!("{} MHz", int(mm)))),
                vram,
            ];
            for row in ms.chunks(3) {
                let widths = even(ui, 3, 20.0);
                columns(ui, &widths, 20.0, |k, ui| {
                    metric(ui, &row[k], 120.0, 24.0, &span, false, &mut self.cursor);
                });
                ui.add_space(12.0);
            }
            let fans: Vec<String> = g
                .fans
                .iter()
                .map(|(pc, rpm)| {
                    if *pc == 0 && rpm.unwrap_or(0) == 0 {
                        "parada".into()
                    } else {
                        rpm.map_or(format!("{pc}%"), |r| format!("{} RPM", int(r as f64)))
                    }
                })
                .collect();
            let num = |v: Option<u32>, u: &str| v.map(|v| format!("{}{u}", int(v as f64)));
            let list = [
                (
                    "Ventoinhas",
                    (!fans.is_empty()).then(|| if fans.iter().all(|f| f == "parada") { "Paradas".into() } else { fans.join(", ") }),
                ),
                (
                    "Conexão",
                    g.pcie.map(|(a, b)| {
                        format!("PCIe {a}.0 x{b}{}", st.pcie_max.filter(|m| m.0 > a).map_or(String::new(), |m| format!(" (até {}.0)", m.0)))
                    }),
                ),
                ("Tráfego PCIe", g.pcie_rx.zip(g.pcie_tx).map(|(a, b)| format!("{} MB/s", mbs(a + b)))),
                ("Estado de energia", Some(g.pstate.clone())),
                ("Limite do clock", Some(if g.limits.is_empty() { "Nenhum".into() } else { g.limits.join(", ") })),
                ("Codificação de vídeo", num(g.enc, "%")),
                ("Decodificação de vídeo", num(g.dec, "%")),
                ("Controlador de memória", num(g.mem_util, "%")),
                ("Clock de vídeo", num(g.video, " MHz")),
                ("Clock dos shaders", num(g.shader, " MHz")),
                ("Barramento da VRAM", num(st.bus_width, " bits")),
                ("Núcleos CUDA", num(st.cuda_cores, "")),
                ("Driver", Some(st.driver.clone())),
                ("VBIOS", Some(st.vbios.clone())),
            ];
            rows.extend(list.into_iter().filter_map(|(k, v)| v.map(|v| (k, v))));
        }
        ui.add_space(2.0);
        let full = ui.available_width();
        let widths = if rows.is_empty() { vec![full] } else { vec![full - 328.0, 300.0] };
        columns(ui, &widths, 28.0, |k, ui| {
            if k == 1 {
                section(ui, "Detalhes");
                details(ui, 27.0, 14.0, &rows);
                return;
            }
            section(ui, "VRAM por programa");
            let cols = thead(ui, &[Head("Programa", 0.36, Align::Min), Head("VRAM", 0.18, Align::Max), Head("", 0.46, Align::Min)]);
            let mut g = group(&s.procs);
            g.sort_by(|a, b| order(&a.list, &b.list, (Col::Vram, true)));
            let vram = |g: &Group| value(&g.list, Col::Vram) as u64;
            let top = g.first().map_or(1, &vram);
            for x in g.iter().filter(|x| vram(x) >= 1 << 20).take(8) {
                usage_row(ui, &cols, x.name, "", vram(x), top, false);
            }
            ui.add_space(20.0);
            section(ui, "Motores");
            let cols = thead(ui, &[Head("Motor", 0.36, Align::Min), Head("Uso", 0.18, Align::Max), Head("", 0.46, Align::Min)]);
            for (n, v) in s.engines.iter().filter(|e| e.1 >= 0.05 || ["3D", "Copy", "VideoDecode", "VideoEncode"].contains(&e.0.as_str())) {
                let name = match n.as_str() {
                    "Copy" => "Cópia",
                    "VideoDecode" => "Decodificar vídeo",
                    "VideoEncode" => "Codificar vídeo",
                    x => x,
                };
                let (r, _) = trow(ui, 29.0, &format!("{name} {}", pct(*v)), false);
                text(ui.painter(), cell(r, cols[0]), Align::Min, &[T(name, regular(14.0), p.tx)]);
                text(ui.painter(), cell(r, cols[1]), Align::Max, &[T(&format!("{}%", dec(*v, 1)), regular(14.0), p.tx)]);
                bar(ui.painter(), cell(r, cols[2]), v / 100.0, p);
            }
        });
    }

    // ---------- Disco e rede ----------

    fn io(&mut self, ui: &mut Ui, sh: &Shared, s: &Snapshot, info: &Static) {
        let p = pal(ui);
        let span = self.span();
        let total: f64 = s.disks.iter().map(|d| d.read + d.write).sum::<f64>() + s.nets.iter().map(|n| n.down + n.up).sum::<f64>();
        heading(ui, "Disco e rede", &format!("{} MB/s no total", mbs(total)));
        let mb = |name, key: String, top: f64, cur: &Cursor| {
            let hist = sh.hist.get(&key);
            let end = dec(top / 1048576.0, if top < 1048576.0 { 1 } else { 0 });
            Metric {
                name,
                value: cur.at(hist).map(mbs),
                unit: "MB/s".into(),
                hist,
                range: (0.0, top),
                ends: ("0 MB/s".into(), format!("{end} MB/s")),
                alert: false,
                off: None,
            }
        };
        // Leitura e escrita do mesmo aparelho dividem a escala, para serem comparáveis.
        let scale = |a: &str, b: &str| nice(peak(sh.hist.get(a)).max(peak(sh.hist.get(b))) / 1048576.0, 0.5) * 1048576.0;
        let mut devs: Vec<(String, String, Option<f64>, Vec<Metric>)> = vec![];
        for d in &s.disks {
            let mut it = d.name.splitn(2, ' ');
            let (num, vol) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
            let title = if vol.is_empty() { format!("Disco {num}") } else { format!("Disco {num} ({vol})") };
            let sub = num.parse().ok().and_then(|n: u32| info.disks.get(&n)).cloned().unwrap_or_default();
            let (r, w) = (format!("disk.r.{}", d.name), format!("disk.w.{}", d.name));
            let top = scale(&r, &w);
            let hist = sh.hist.get(&format!("disk.a.{}", d.name));
            let active = Metric {
                name: "Tempo ativo",
                value: self.cursor.at(hist).map(|v| dec(v, 0)),
                unit: "%".into(),
                hist,
                range: (0.0, 100.0),
                ends: ("0%".into(), "100%".into()),
                alert: false,
                off: None,
            };
            devs.push((
                title,
                sub,
                Some(d.latency_ms),
                vec![active, mb("Leitura", r, top, &self.cursor), mb("Escrita", w, top, &self.cursor)],
            ));
        }
        for n in &s.nets {
            let (d, u) = (format!("net.d.{}", n.name), format!("net.u.{}", n.name));
            // Adaptadores virtuais que nunca trafegaram só ocupariam espaço.
            if peak(sh.hist.get(&d)) + peak(sh.hist.get(&u)) == 0.0 {
                continue;
            }
            let top = scale(&d, &u);
            let link =
                if n.link_bits >= 1e9 { format!("{} Gbps", dec(n.link_bits / 1e9, 1)) } else { format!("{:.0} Mbps", n.link_bits / 1e6) };
            devs.push((
                "Rede".into(),
                format!("{}, {link}", n.name),
                None,
                vec![mb("Download", d, top, &self.cursor), mb("Upload", u, top, &self.cursor)],
            ));
        }
        for (title, sub, lat, ms) in &devs {
            rule(ui);
            ui.add_space(12.0);
            let full = ui.available_width();
            columns(ui, &[180.0, full - 202.0], 22.0, |k, ui| {
                if k == 1 {
                    let widths = even(ui, ms.len(), 20.0);
                    columns(ui, &widths, 20.0, |i, ui| {
                        metric(ui, &ms[i], 114.0, 24.0, &span, false, &mut self.cursor);
                    });
                    return;
                }
                line(ui, 21.0, Align::Min, &[T(title, semi(15.0), p.tx)]);
                para(ui, sub, 13.0, p.tx2);
                if let Some(l) = lat {
                    ui.add_space(22.0);
                    line(ui, 18.0, Align::Min, &[T("Latência", regular(13.0), p.tx2)]);
                    line(ui, 31.0, Align::Min, &[T(&dec(*l, 1), semi(24.0), p.tx), T(" ms", regular(14.0), p.tx)]);
                }
            });
            ui.add_space(14.0);
        }
    }

    // ---------- Processos ----------

    fn procs(&mut self, ui: &mut Ui, s: &Snapshot) {
        let p = pal(ui);
        let full = ui.max_rect();
        let head = Rect::from_min_size(full.min + vec2(1.0, 1.0), vec2(full.width() - 1.0, 54.0));
        ui.painter().hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, p.on));
        text(
            ui.painter(),
            Rect::from_min_max(head.min + vec2(19.0, 0.0), pos2(head.left() + 220.0, head.bottom())),
            Align::Min,
            &[T("Processos", semi(22.0), p.tx)],
        );
        let mut h = ui.new_child(UiBuilder::new().max_rect(head.shrink2(vec2(14.0, 0.0))).layout(Layout::right_to_left(Align::Center)));
        let look = if self.grouped { Look::On } else { Look::Normal };
        if button(&mut h, vec2(182.0, 30.0), "Agrupar por programa", Some(&GROUP), look).clicked() {
            self.grouped = !self.grouped;
        }
        h.add_space(10.0);
        let edit = TextEdit::singleline(&mut self.filter)
            .hint_text(RichText::new("Buscar por nome, PID ou serviço").color(p.tx2))
            .vertical_align(Align::Center)
            .margin(Margin::symmetric(10, 7))
            .min_size(vec2(270.0, 32.0))
            .desired_width(270.0);
        let e = h.add(edit);
        let (lw, lc) = if e.has_focus() { (2.0, p.ac) } else { (1.0, p.tx2) };
        h.painter().hline(e.rect.x_range().shrink(3.0), e.rect.bottom() - lw / 2.0, Stroke::new(lw, lc));

        let mut body = Rect::from_min_max(pos2(full.left() + 1.0, head.bottom()), full.max);
        if self.detail.is_some() {
            let side = Rect::from_min_max(pos2(body.right() - 250.0, body.top()), body.max);
            body.max.x = side.left();
            ui.painter().rect_filled(side, 0, p.pan);
            ui.painter().vline(side.left() + 0.5, side.y_range(), Stroke::new(1.0, p.ln));
            let mut c =
                ui.new_child(UiBuilder::new().max_rect(side.shrink2(vec2(16.0, 0.0))).layout(Layout::top_down(Align::Min)).id_salt("side"));
            ScrollArea::vertical().id_salt("side").auto_shrink(false).show(&mut c, |ui| {
                ui.add_space(14.0);
                self.detail(ui, s);
                ui.add_space(14.0);
            });
        }
        if s.procs.is_empty() {
            return;
        }

        let f = self.filter.trim().to_lowercase();
        let hit = |q: &Proc| {
            f.is_empty()
                || q.raw.name.to_lowercase().contains(&f)
                || q.raw.pid.to_string().starts_with(&f)
                || s.services.get(&q.raw.pid).is_some_and(|v| v.iter().any(|n| n.to_lowercase().contains(&f)))
        };
        let mut groups = group(&s.procs);
        groups.iter_mut().for_each(|g| g.list.retain(|q| hit(q)));
        groups.retain(|g| !g.list.is_empty());
        // Máximo de cada coluna, para a intensidade do calor
        let max = |c: Col| groups.iter().map(|g| value(&g.list, c)).fold(0.0, f64::max);
        let heat = [
            (Col::Cpu, max(Col::Cpu).max(7.0)),
            (Col::Ram, max(Col::Ram)),
            (Col::Gpu, max(Col::Gpu).max(5.0)),
            (Col::Vram, max(Col::Vram)),
        ];
        // (processos, é filho de um grupo aberto)
        let mut rows: Vec<(Vec<&Proc>, bool)> = vec![];
        if self.grouped {
            groups.sort_by(|a, b| order(&a.list, &b.list, self.sort));
            for x in groups {
                let mut kids: Vec<_> = if x.list.len() > 1 && self.open.contains(x.name) { x.list.clone() } else { vec![] };
                rows.push((x.list, false));
                kids.sort_by(|a, b| order(&[*a], &[*b], self.sort));
                rows.extend(kids.into_iter().map(|q| (vec![q], true)));
            }
        } else {
            rows = groups.into_iter().flat_map(|g| g.list).map(|q| (vec![q], false)).collect();
            rows.sort_by(|a, b| order(&a.0, &b.0, self.sort));
        }

        // Janela estreita: as últimas colunas saem antes de o nome ficar ilegível.
        let mut cols: Vec<_> = COLS.to_vec();
        let others = |c: &[(Col, &str, f32, &str)]| c.iter().map(|x| x.2).sum::<f32>();
        while body.width() - others(&cols) < 160.0 && cols.len() > 4 {
            cols.pop();
        }
        cols[0].2 = body.width() - 10.0 - others(&cols);
        let mut t = ui.new_child(UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)).id_salt("table"));
        let ui = &mut t;
        let (hr, _) = ui.allocate_exact_size(vec2(body.width(), 30.0), Sense::hover());
        let mut x = hr.left();
        for (i, (c, name, w, tip)) in cols.iter().enumerate() {
            let r = Rect::from_min_size(pos2(x, hr.top()), vec2(*w, 30.0));
            x += w;
            let resp = ui.interact(r, ui.id().with(("h", i)), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("Ordenar por {name}")));
            if resp.hovered() {
                ui.painter().rect_filled(r, 0, p.on);
            }
            if i + 1 < cols.len() {
                ui.painter().vline(r.right() - 0.5, r.y_range(), Stroke::new(1.0, p.on));
            }
            let arrow = if self.sort.0 != *c {
                ""
            } else if self.sort.1 {
                " ↓"
            } else {
                " ↑"
            };
            let (tr, al) = if i == 0 {
                (Rect::from_min_max(r.min + vec2(20.0, 0.0), r.max), Align::Min)
            } else {
                (r.shrink2(vec2(6.0, 0.0)), Align::Max)
            };
            text(ui.painter(), tr, al, &[T(name, regular(12.0), p.tx2), T(arrow, regular(12.0), p.tx2)]);
            if resp.clicked() {
                self.sort = (*c, if self.sort.0 == *c { !self.sort.1 } else { *c != Col::Name });
            }
            if !tip.is_empty() {
                resp.on_hover_text(*tip);
            }
        }
        ui.painter().hline(hr.x_range(), hr.bottom() - 0.5, Stroke::new(1.0, p.ln));

        if rows.is_empty() {
            ui.add_space(90.0);
            line(ui, 24.0, Align::Center, &[T("Nenhum processo encontrado", semi(16.0), p.tx)]);
            line(ui, 22.0, Align::Center, &[T(&format!("Nada corresponde a “{}”.", self.filter.trim()), regular(14.0), p.tx2)]);
            ui.add_space(14.0);
            ui.vertical_centered(|ui| {
                if button(ui, vec2(120.0, 30.0), "Limpar busca", None, Look::Normal).clicked() {
                    self.filter.clear();
                }
            });
            return;
        }
        let sel = self.detail.as_ref().map(|d| d.sel.clone());
        let mut pick = None;
        let mut toggle = None;
        ScrollArea::vertical().id_salt("rows").auto_shrink(false).show_rows(ui, 27.0, rows.len(), |ui, range| {
            for (l, child) in &rows[range] {
                let q = l[0];
                let many = l.len() > 1;
                let id = if many { Id::new(("g", &q.raw.name)) } else { Id::new((q.raw.pid, q.raw.create_time, *child)) };
                let (r, _) = ui.allocate_exact_size(vec2(body.width(), 27.0), Sense::hover());
                let resp = ui.interact(r, id, Sense::click());
                resp.widget_info(|| {
                    WidgetInfo::labeled(WidgetType::Button, true, format!("{} {}", q.raw.name, bytes(value(l, Col::Ram) as u64)))
                });
                let pt = ui.painter();
                let mut x = r.left();
                for (c, _, w, _) in &cols {
                    let cr = Rect::from_min_size(pos2(x, r.top()), vec2(*w, 27.0));
                    x += w;
                    if *c == Col::Name {
                        let x0 = cr.left() + if *child { 18.0 } else { 0.0 };
                        if many {
                            let open = self.open.contains(&q.raw.name);
                            let ch = Rect::from_min_size(pos2(x0, cr.top()), vec2(20.0, 27.0));
                            let o = ch.center();
                            let pts = if open {
                                [o + vec2(-3.0, -1.5), o + vec2(0.0, 1.5), o + vec2(3.0, -1.5)]
                            } else {
                                [o + vec2(-1.5, -3.0), o + vec2(1.5, 0.0), o + vec2(-1.5, 3.0)]
                            };
                            pt.add(Shape::line(pts.to_vec(), Stroke::new(1.2, p.tx)));
                            if ui.interact(ch, id.with("chev"), Sense::click()).clicked() {
                                toggle = Some(q.raw.name.clone());
                            }
                        }
                        let note = if many {
                            format!(" ({})", l.len())
                        } else if let Some(v) = s.services.get(&q.raw.pid) {
                            format!("  {}", v.join(", "))
                        } else if *child {
                            format!("  {}", self.role_of(q))
                        } else {
                            String::new()
                        };
                        let tr = Rect::from_min_max(pos2(x0 + 20.0, cr.top()), pos2(cr.right() - 6.0, cr.bottom()));
                        text(ui.painter(), tr, Align::Min, &[T(&q.raw.name, regular(13.0), p.tx), T(&note, regular(13.0), p.tx2)]);
                        continue;
                    }
                    let v = value(l, *c);
                    if let Some((_, top)) = heat.iter().find(|h| h.0 == *c) {
                        let k = (v / top.max(1e-9)).sqrt().min(1.0);
                        if k >= 0.18 {
                            ui.painter().rect_filled(cr, 0, p.ac.gamma_multiply(k as f32 * 0.34));
                        }
                    }
                    let ink = if *c == Col::Pid { p.tx2 } else { p.tx };
                    text(
                        ui.painter(),
                        cr.shrink2(vec2(6.0, 0.0)),
                        Align::Max,
                        &[T(&if many && *c == Col::Pid { String::new() } else { show(v, *c) }, regular(13.0), ink)],
                    );
                }
                let me = if many { Sel::Program(q.raw.name.clone()) } else { Sel::Process((q.raw.pid, q.raw.create_time)) };
                if resp.hovered() || resp.has_focus() {
                    ui.painter().rect_filled(r, 0, p.tx.gamma_multiply(0.06));
                }
                if sel.as_ref() == Some(&me) {
                    for y in [r.top() + 0.5, r.bottom() - 0.5] {
                        ui.painter().hline(r.x_range(), y, Stroke::new(1.0, p.ac));
                    }
                }
                if resp.double_clicked() && many {
                    toggle = Some(q.raw.name.clone());
                } else if resp.clicked() {
                    pick = Some(if many { Detail::program(&q.raw.name, q.raw.pid) } else { Detail::process(q) });
                }
            }
        });
        if let Some(n) = toggle
            && !self.open.remove(&n)
        {
            self.open.insert(n);
        }
        if let Some(d) = pick
            && sel.as_ref() != Some(&d.sel)
        {
            self.detail = Some(d);
        }
    }

    fn role_of(&mut self, q: &Proc) -> String {
        if self.roles.len() > 4000 {
            self.roles.clear();
        }
        self.roles
            .entry((q.raw.pid, q.raw.create_time))
            .or_insert_with(|| match sys::proc_info(q.raw.pid).cmdline {
                Some(c) if c.contains("--type=") => role(&c).into(),
                _ => String::new(),
            })
            .clone()
    }

    fn detail(&mut self, ui: &mut Ui, s: &Snapshot) {
        let p = pal(ui);
        let Some(d) = &mut self.detail else { return };
        let list: Vec<&Proc> = match &d.sel {
            Sel::Program(n) => s.procs.iter().filter(|q| q.raw.name == *n).collect(),
            Sel::Process(k) => s.procs.iter().filter(|q| (q.raw.pid, q.raw.create_time) == *k).collect(),
        };
        let w = ui.available_width();
        if list.is_empty() {
            if !s.procs.is_empty() {
                para(ui, "Este processo terminou.", 14.0, p.tx);
                ui.add_space(10.0);
                if button(ui, vec2(w, 30.0), "Fechar painel", None, Look::Normal).clicked() {
                    self.detail = None;
                }
            }
            return;
        }
        let q = list[0];
        let r = &q.raw;
        let many = matches!(d.sel, Sel::Program(_));
        let close = {
            let (hr, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
            let x = Rect::from_min_size(pos2(hr.right() - 24.0, hr.top()), vec2(24.0, 24.0));
            let title = text(
                ui.painter(),
                Rect::from_min_max(hr.min, pos2(x.left() - 4.0, hr.bottom())),
                Align::Min,
                &[T(&r.name, semi(16.0), p.tx)],
            );
            ui.interact(title, ui.id().with("title"), Sense::hover()).on_hover_text(&r.name);
            let resp = ui.interact(x, ui.id().with("close"), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Fechar painel"));
            if resp.hovered() || resp.has_focus() {
                ui.painter().rect_filled(x, 4, p.cth);
            }
            let c = x.center();
            for k in [1.0, -1.0] {
                ui.painter().line_segment([c + vec2(-4.0, -4.0 * k), c + vec2(4.0, 4.0 * k)], Stroke::new(1.2, p.tx));
            }
            resp.clicked()
        };
        let sub = if many { format!("{} processos", list.len()) } else { format!("PID {}", r.pid) };
        line(ui, 17.0, Align::Min, &[T(&sub, regular(12.0), p.tx2)]);
        if let Some(t) = describe(&r.name) {
            ui.add_space(4.0);
            para(ui, t, 12.0, p.tx2);
        }
        ui.add_space(14.0);
        let half = (w - 6.0) / 2.0;
        ui.horizontal(|ui| {
            if button(ui, vec2(half, 30.0), "Finalizar", None, Look::Normal).clicked() {
                self.kill = Some((r.name.clone(), list.iter().map(|q| ((q.raw.pid, q.raw.create_time), q.raw.name.clone())).collect()));
            }
            ui.add_space(6.0);
            let has = d.info.path.is_some();
            ui.add_enabled_ui(has, |ui| {
                if button(ui, vec2(half, 30.0), "Abrir local", None, Look::Normal).clicked()
                    && let Some(path) = &d.info.path
                {
                    sys::reveal(path);
                }
            });
        });
        ui.add_space(6.0);
        let rep = d.report.lock().unwrap().clone();
        let busy = d.running && rep.is_none();
        let label = if busy {
            "Analisando…"
        } else if rep.is_some() {
            "Analisar de novo"
        } else {
            "Analisar memória"
        };
        ui.add_enabled_ui(!busy, |ui| {
            if button(ui, vec2(w, 30.0), label, None, Look::Normal).clicked() {
                d.running = true;
                d.report = Arc::default();
                let pids: Vec<u32> = list.iter().map(|q| q.raw.pid).collect();
                let (out, ctx) = (d.report.clone(), ui.ctx().clone());
                std::thread::spawn(move || {
                    let r = memmap::analyze_all(&pids);
                    *out.lock().unwrap() = Some(r);
                    ctx.request_repaint();
                });
            }
        });
        ui.add_space(14.0);
        let get = |c: Col| show(value(&list, c), c);
        let mut facts = vec![
            ("CPU", get(Col::Cpu)),
            ("RAM", get(Col::Ram)),
            ("RAM total", get(Col::Ws)),
            ("Commit", get(Col::Commit)),
            ("GPU", get(Col::Gpu)),
            ("VRAM", get(Col::Vram)),
            ("E/S", format!("{} MB/s", get(Col::Io))),
            ("Threads", get(Col::Threads)),
            ("Handles", get(Col::Handles)),
        ];
        if !many {
            let parent = s.procs.iter().find(|x| x.raw.pid == r.parent && x.raw.create_time <= r.create_time);
            facts.push(("Pico de RAM", bytes(r.ws_peak)));
            facts.push(("Lido até agora", bytes(r.read)));
            facts.push(("Gravado até agora", bytes(r.written)));
            facts.push(("Aberto por", parent.map_or("já encerrado".into(), |x| x.raw.name.clone())));
        }
        details(ui, 25.0, 13.0, &facts);
        ui.add_space(12.0);

        let usage = |ui: &mut Ui, name: &str, v: u64, top: u64| {
            let r = line(ui, 18.0, Align::Min, &[]).rect;
            let vr = text(ui.painter(), r, Align::Max, &[T(&bytes(v), regular(13.0), p.tx)]);
            text(ui.painter(), Rect::from_min_max(r.min, pos2(vr.left() - 8.0, r.bottom())), Align::Min, &[T(name, regular(13.0), p.tx)]);
            let (b, _) = ui.allocate_exact_size(vec2(w, 14.0), Sense::hover());
            bar(ui.painter(), Rect::from_min_size(b.min, vec2(w, 10.0)), v as f64 / top.max(1) as f64, p);
            r.union(b)
        };
        match &rep {
            Some(Err(e)) => {
                rule(ui);
                ui.add_space(12.0);
                para(ui, &format!("Não deu para ler: {e}."), 13.0, p.tx);
                if !self.admin {
                    para(ui, "Abrir como admin costuma resolver, exceto em processos protegidos.", 12.0, p.tx2);
                }
                ui.add_space(12.0);
            }
            Some(Ok(rep)) => {
                rule(ui);
                ui.add_space(12.0);
                section(ui, "O que ocupa a RAM");
                let kinds = rep.kinds();
                for (k, v, shared) in kinds.iter().filter(|k| k.1 >= 1 << 16) {
                    let r = usage(ui, k.label(), *v, rep.private);
                    if !many {
                        ui.interact(r, ui.id().with(k), Sense::hover())
                            .on_hover_text(format!("Mais {} que podem ser divididos com outros processos", bytes(*shared)));
                    }
                }
                if !many {
                    para(ui, &format!("Mais {} compartilháveis com outros processos.", bytes(rep.shared)), 12.0, p.tx2);
                }
                if rep.denied > 0 {
                    para(ui, &format!("{} processos não puderam ser lidos.", rep.denied), 12.0, p.tx2);
                }
                ui.add_space(14.0);
                let files: Vec<_> = rep.items.iter().filter(|i| !many && !i.path.is_empty()).take(15).collect();
                if !files.is_empty() {
                    section(ui, "Maiores DLLs e arquivos");
                    let top = files[0].private + files[0].shared;
                    for (n, i) in files.into_iter().enumerate() {
                        let r = usage(ui, &i.name, i.private + i.shared, top);
                        let tip = format!(
                            "{}\nSó dele: {}\nCompartilhável: {}\nRegiões: {}",
                            i.path,
                            bytes(i.private),
                            bytes(i.shared),
                            i.regions
                        );
                        ui.interact(r, ui.id().with(("file", n)), Sense::hover()).on_hover_text(tip);
                    }
                    ui.add_space(8.0);
                }
            }
            None => {}
        }
        let services = s.services.get(&r.pid).filter(|_| !many).map(|v| v.join(", "));
        let extra = [
            ("Serviços", services.as_ref()),
            ("Caminho", d.info.path.as_ref()),
            ("Linha de comando", d.info.cmdline.as_ref().filter(|_| !many)),
        ];
        for (k, v) in extra {
            if let Some(v) = v {
                line(ui, 18.0, Align::Min, &[T(k, regular(12.0), p.tx2)]);
                let short: String = v.chars().take(400).collect();
                ui.add(Label::new(RichText::new(short).font(regular(12.0))).wrap().selectable(true));
                ui.add_space(8.0);
            }
        }
        if close {
            self.detail = None;
        }
    }

    // ---------- diálogos ----------

    fn dialogs(&mut self, ctx: &Context) {
        if let Some((name, list)) = &self.kill {
            let warn = if list.len() > 1 {
                format!("Os {} processos deste programa serão encerrados.", list.len())
            } else {
                "O processo será encerrado.".into()
            };
            let answer = dialog(
                ctx,
                &format!("Finalizar {name}?"),
                &format!("{warn} Dados não salvos serão perdidos."),
                Some("Finalizar"),
                "Cancelar",
            );
            if answer == Some(true) {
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
            if answer.is_some() {
                self.kill = None;
            }
        }
        if let Some(t) = &self.message
            && dialog(ctx, "Não foi possível finalizar", t, None, "Entendi").is_some()
        {
            self.message = None;
        }
    }
}

/// `Some(true)` ao confirmar, `Some(false)` ao cancelar ou fechar. O botão seguro é o destacado.
fn dialog(ctx: &Context, title: &str, msg: &str, yes: Option<&str>, no: &str) -> Option<bool> {
    let p = of(ctx.global_style().visuals.dark_mode);
    let mut out = None;
    let frame = Frame::new().fill(p.win).stroke(Stroke::new(1.0, p.chb)).corner_radius(8);
    let m = Modal::new(Id::new(title)).backdrop_color(Color32::from_black_alpha(115)).frame(frame).show(ctx, |ui| {
        ui.set_width(420.0);
        Frame::new().fill(p.dlg).corner_radius(CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }).inner_margin(Margin::symmetric(24, 22)).show(
            ui,
            |ui| {
                ui.set_width(372.0);
                ui.add(Label::new(RichText::new(title).font(semi(19.0))).wrap());
                ui.add_space(8.0);
                para(ui, msg, 14.0, p.tx);
            },
        );
        rule(ui);
        Frame::new().inner_margin(Margin::symmetric(24, 16)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let w = 182.0;
                match yes {
                    Some(y) => {
                        if button(ui, vec2(w, 30.0), y, None, Look::Normal).clicked() {
                            out = Some(true);
                        }
                    }
                    None => ui.add_space(w),
                }
                ui.add_space(8.0);
                if button(ui, vec2(w, 30.0), no, None, Look::Primary).clicked() {
                    out = Some(false);
                }
            });
        });
    });
    if out.is_none() && m.should_close() { Some(false) } else { out }
}

impl Detail {
    fn process(q: &Proc) -> Self {
        Self { sel: Sel::Process((q.raw.pid, q.raw.create_time)), info: sys::proc_info(q.raw.pid), report: Arc::default(), running: false }
    }
    fn program(name: &str, pid: u32) -> Self {
        Self { sel: Sel::Program(name.into()), info: sys::proc_info(pid), report: Arc::default(), running: false }
    }
}
