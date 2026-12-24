//! Peças da interface: textos medidos, gráficos, tabelas, botões e formatação.
use crate::collect::HISTORY;
use crate::theme::*;
use eframe::egui::*;
use std::collections::VecDeque;

// ---------- formatação ----------

pub fn dec(v: f64, places: usize) -> String {
    format!("{v:.places$}").replace('.', ",")
}
/// Inteiro com ponto de milhar
pub fn int(v: f64) -> String {
    let s = format!("{:.0}", v.max(0.0));
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(ch);
    }
    out
}
pub fn bytes(b: u64) -> String {
    const MB: f64 = 1048576.0;
    let b = b as f64;
    match b {
        x if x >= 1000.0 * MB => format!("{} GB", dec(x / MB / 1024.0, 2)),
        x if x >= MB => format!("{} MB", dec(x / MB, 0)),
        x if x > 0.0 => format!("{} KB", dec(x / 1024.0, 0)),
        _ => "0".into(),
    }
}
pub fn gb1(b: u64) -> String {
    dec(b as f64 / (1u64 << 30) as f64, 1)
}
pub fn mbs(b: f64) -> String {
    dec(b / 1048576.0, 1)
}
pub fn pct(v: f64) -> String {
    format!("{}%", dec(v, 0))
}

/// Topo de escala "redondo" (1, 2, 5, 10...) que contém o maior valor visível.
pub fn nice(max: f64, floor: f64) -> f64 {
    let m = max.max(floor);
    let p = 10f64.powf(m.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * p).find(|v| *v >= m * 0.999).unwrap_or(m)
}

pub type Hist<'a> = Option<&'a VecDeque<f32>>;

pub fn peak(d: Hist) -> f64 {
    d.map_or(0.0, |d| d.iter().copied().fold(0.0, f32::max)) as f64
}

// ---------- cursor compartilhado ----------

/// Passar o mouse num gráfico mostra o mesmo instante em todos.
#[derive(Default)]
pub struct Cursor {
    pub back: Option<usize>,
    next: Option<usize>,
}

impl Cursor {
    pub fn begin(&mut self) {
        self.next = None;
    }
    pub fn end(&mut self, ctx: &Context) {
        if self.back != self.next {
            self.back = self.next;
            ctx.request_repaint();
        }
    }
    /// Valor no instante apontado, ou o atual
    pub fn at(&self, d: Hist) -> Option<f64> {
        let d = d?;
        d.len().checked_sub(self.back.unwrap_or(0) + 1).map(|i| d[i] as f64)
    }
}

// ---------- texto ----------

pub struct T<'a>(pub &'a str, pub FontId, pub Color32);

/// Escreve um ou mais trechos numa linha, centrados na vertical e cortados com reticências.
pub fn text(p: &Painter, r: Rect, align: Align, parts: &[T]) -> Rect {
    if r.width() < 4.0 {
        return r;
    }
    // Um galley por trecho: o egui não alinha pela linha de base quando os tamanhos diferem.
    let big = parts.iter().map(|t| t.1.size).fold(0.0, f32::max);
    let mut left = r.width() + 0.5;
    let mut galleys = vec![];
    for T(s, f, c) in parts {
        if left < 4.0 {
            break;
        }
        let mut job = text::LayoutJob::simple_singleline(s.to_string(), f.clone(), *c);
        job.wrap = text::TextWrapping::truncate_at_width(left);
        let g = p.ctx().fonts_mut(|f| f.layout_job(job));
        left -= g.size().x;
        // Na Segoe UI, a parte abaixo da linha de base mede 0,251 do corpo.
        galleys.push((g, (big - f.size) * 0.251));
    }
    let size = galleys.iter().fold(Vec2::ZERO, |a, (g, _)| vec2(a.x + g.size().x, a.y.max(g.size().y)));
    let x = match align {
        Align::Min => r.left(),
        Align::Center => r.center().x - size.x / 2.0,
        Align::Max => r.right() - size.x,
    };
    let out = Rect::from_min_size(pos2(x, r.center().y - size.y / 2.0), size);
    let mut x = x;
    for (g, up) in galleys {
        let w = g.size().x;
        p.galley(pos2(x, out.bottom() - g.size().y - up), g, Color32::PLACEHOLDER);
        x += w;
    }
    out
}

/// Uma linha de texto que ocupa toda a largura disponível.
pub fn line(ui: &mut Ui, h: f32, align: Align, parts: &[T]) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, parts.iter().map(|t| t.0).collect::<String>()));
    text(ui.painter(), r, align, parts);
    resp
}

pub fn heading(ui: &mut Ui, title: &str, right: &str) {
    let p = pal(ui);
    let r = line(ui, 30.0, Align::Min, &[T(title, semi(22.0), p.tx)]).rect;
    let half = Rect::from_min_max(pos2(r.left() + r.width() * 0.4, r.top()), r.max);
    text(ui.painter(), half, Align::Max, &[T(right, regular(15.0), p.tx)]);
    ui.add_space(12.0);
}

pub fn section(ui: &mut Ui, t: &str) {
    let p = pal(ui);
    line(ui, 20.0, Align::Min, &[T(t, semi(14.0), p.tx)]);
    ui.add_space(5.0);
}

/// Texto corrido, com quebra de linha.
pub fn para(ui: &mut Ui, t: &str, size: f32, color: Color32) -> Response {
    ui.add(Label::new(RichText::new(t).font(regular(size)).color(color)).wrap())
}

// ---------- layout ----------

/// Colunas alinhadas no topo, com larguras em pixels.
pub fn columns(ui: &mut Ui, widths: &[f32], gap: f32, mut f: impl FnMut(usize, &mut Ui)) {
    let top = ui.cursor().min;
    let (mut x, mut h) = (top.x, 0.0f32);
    for (i, w) in widths.iter().enumerate() {
        let r = Rect::from_min_size(pos2(x, top.y), vec2(*w, ui.available_height().max(20.0)));
        let mut child = ui.new_child(UiBuilder::new().max_rect(r).layout(Layout::top_down(Align::Min)).id_salt(("col", i)));
        f(i, &mut child);
        h = h.max(child.min_rect().height());
        x += w + gap;
    }
    ui.allocate_rect(Rect::from_min_size(top, vec2(x - gap - top.x, h)), Sense::hover());
}

pub fn even(ui: &Ui, n: usize, gap: f32) -> Vec<f32> {
    vec![(ui.available_width() - gap * (n - 1) as f32) / n as f32; n]
}

pub fn rule(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0, pal(ui).ln);
}

/// Lista de rótulo à esquerda e valor à direita.
pub fn details(ui: &mut Ui, h: f32, size: f32, items: &[(&str, String)]) {
    let p = pal(ui);
    rule(ui);
    ui.add_space(5.0);
    for (k, v) in items {
        let r = line(ui, h, Align::Min, &[T(k, regular(size), p.tx2)]).rect;
        let left = ui.painter().layout_no_wrap(k.to_string(), regular(size), p.tx2).size().x + 10.0;
        let vr = Rect::from_min_max(pos2(r.left() + left, r.top()), r.max);
        let drawn = text(ui.painter(), vr, Align::Max, &[T(v, regular(size), p.tx)]);
        if drawn.width() > vr.width() - 2.0 {
            ui.interact(r, ui.id().with(("det", *k)), Sense::hover()).on_hover_text(v);
        }
    }
}

// ---------- controles ----------

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Normal,
    On,
    Primary,
}

pub fn button(ui: &mut Ui, size: Vec2, label: &str, ic: Option<&Icon>, look: Look) -> Response {
    let p = pal(ui);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    let hot = resp.hovered();
    let (fill, border, ink) = match look {
        _ if !ui.is_enabled() => (p.win, p.cb, p.dis),
        Look::Primary => (if hot { p.ac.gamma_multiply(0.9) } else { p.ac }, p.ac, p.act),
        Look::On => (p.sel, p.cb, p.tx),
        Look::Normal => (if hot { p.cth } else { p.ctl }, p.cb, p.tx),
    };
    let pt = ui.painter();
    pt.rect(r, 4, fill, Stroke::new(1.0, border), StrokeKind::Inside);
    if resp.has_focus() {
        pt.rect_stroke(r.expand(1.0), 5, Stroke::new(2.0, p.tx), StrokeKind::Outside);
    }
    let tw = pt.layout_no_wrap(label.into(), regular(14.0), ink).size().x;
    let iw = ic.map_or(0.0, |i| i.1 + 8.0);
    let x = (r.center().x - (tw + iw) / 2.0).max(r.left() + 6.0);
    if let Some(i) = ic {
        icon(pt, pos2(x, r.center().y - i.1 / 2.0), i, ink, 1.2);
    }
    text(pt, Rect::from_min_max(pos2(x + iw, r.top()), r.max - vec2(4.0, 0.0)), Align::Min, &[T(label, regular(14.0), ink)]);
    resp
}

/// Faixa de aviso (amarela) ou de alerta (vermelha), sempre com ícone e texto.
pub fn banner(ui: &mut Ui, strong: &str, msg: &str, alert: bool) {
    let p = pal(ui);
    let (ink, bg) = if alert { (p.al, p.alb) } else { (p.wn, p.wnb) };
    Frame::new().fill(bg).stroke(Stroke::new(1.0, p.ln)).corner_radius(4).inner_margin(Margin::symmetric(12, 9)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
            icon(ui.painter(), r.min, &WARN, ink, 1.4);
            ui.add_space(10.0);
            let mut job = text::LayoutJob::default();
            for (s, f) in [(strong, semi(14.0)), (msg, regular(14.0))] {
                job.append(s, 0.0, TextFormat { font_id: f, color: p.tx, ..Default::default() });
            }
            ui.add(Label::new(job).wrap());
        });
    });
}

pub fn bar(p: &Painter, r: Rect, frac: f64, pal: &Pal) {
    let r = Rect::from_center_size(r.center(), vec2(r.width(), 6.0));
    p.rect_filled(r, 3, pal.trk);
    if frac > 0.0 {
        let w = (r.width() * frac.min(1.0) as f32).max(2.0);
        p.rect_filled(Rect::from_min_size(r.min, vec2(w, 6.0)), 3, pal.ac);
    }
}

// ---------- gráficos ----------

pub fn spark(p: &Painter, r: Rect, d: Hist, range: (f64, f64), color: Color32, width: f32) {
    let Some(d) = d.filter(|d| d.len() > 1) else { return };
    let dx = r.width() / (HISTORY - 1) as f32;
    let x0 = r.right() - (d.len() - 1) as f32 * dx;
    p.add(Shape::line(
        d.iter().enumerate().map(|(i, v)| pos2(x0 + i as f32 * dx, y_of(r, *v, range))).collect(),
        Stroke::new(width, color),
    ));
}

fn y_of(r: Rect, v: f32, (lo, hi): (f64, f64)) -> f32 {
    r.bottom() - ((v as f64 - lo) / (hi - lo).max(1e-9)).clamp(0.0, 1.0) as f32 * r.height()
}

/// Atualiza o cursor compartilhado e desenha a linha vertical.
pub fn track(ui: &Ui, r: Rect, resp: &Response, cur: &mut Cursor) {
    let dx = r.width() / (HISTORY - 1) as f32;
    if let Some(m) = resp.hover_pos() {
        cur.next = Some((((r.right() - m.x) / dx).round().max(0.0) as usize).min(HISTORY - 1));
    }
    if let Some(b) = cur.back {
        ui.painter().vline(r.right() - b as f32 * dx, r.y_range(), Stroke::new(1.0, pal(ui).tx));
    }
}

pub struct Metric<'a> {
    pub name: &'a str,
    /// `None` enquanto não há leitura
    pub value: Option<String>,
    pub unit: String,
    pub hist: Hist<'a>,
    pub range: (f64, f64),
    pub ends: (String, String),
    pub alert: bool,
    /// Mensagem no lugar do gráfico quando o sensor não existe
    pub off: Option<&'a str>,
}

/// Bloco com nome, valor grande, escala e histórico. Devolve true se pediram para abrir como admin.
pub fn metric(ui: &mut Ui, m: &Metric, h: f32, big: f32, span: &str, admin_button: bool, cur: &mut Cursor) -> bool {
    let p = pal(ui);
    line(ui, 18.0, Align::Min, &[T(m.name, regular(13.0), p.tx2)]);
    let ink = if m.alert { p.al } else { p.tx };
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), big * 1.3), Sense::hover());
    let end = text(ui.painter(), r.translate(vec2(0.0, big * 0.18)), Align::Max, &[T(&m.ends.1, regular(12.0), p.tx2)]);
    let vr = Rect::from_min_max(r.min, pos2(end.left() - 6.0, r.bottom()));
    match (&m.value, m.off) {
        (_, Some(_)) => {
            text(ui.painter(), vr, Align::Min, &[T("—", semi(big), p.tx)]);
        }
        (Some(v), _) => {
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, format!("{}: {v} {}", m.name, m.unit)));
            let unit = format!(" {}", m.unit);
            text(ui.painter(), vr, Align::Min, &[T(v, semi(big), ink), T(&unit, regular(big * 0.55), ink)]);
        }
        _ => {
            ui.painter().rect_filled(Rect::from_min_size(vr.min + vec2(0.0, 5.0), vec2(90.0f32.min(vr.width()), big * 0.9)), 3, p.trk);
        }
    }
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let mut clicked = false;
    let pt = ui.painter_at(r);
    pt.rect_filled(r, 0, p.cht);
    if let Some(msg) = m.off {
        let mut c = ui.new_child(UiBuilder::new().max_rect(r.shrink(8.0)).layout(Layout::top_down(Align::Center)));
        c.add_space((h - if admin_button { 92.0 } else { 52.0 }).max(0.0) / 2.0);
        c.label(RichText::new(msg).font(regular(13.0)));
        if admin_button {
            c.add_space(10.0);
            let w = 160f32.min(c.available_width());
            clicked = button(&mut c, vec2(w, 30.0), "Reabrir como admin", None, Look::Normal).clicked();
        }
    } else {
        let grid = Stroke::new(1.0, p.on);
        for k in 1..4 {
            pt.hline(r.x_range(), r.top() + h * k as f32 / 4.0, grid);
        }
        for k in 1..3 {
            pt.vline(r.left() + r.width() * k as f32 / 3.0, r.y_range(), grid);
        }
        if let Some(d) = m.hist.filter(|d| d.len() > 1) {
            let dx = r.width() / (HISTORY - 1) as f32;
            let x0 = r.right() - (d.len() - 1) as f32 * dx;
            let fill = if m.alert { p.alb } else { p.acf };
            let mut mesh = Mesh::default();
            for (i, v) in d.iter().enumerate() {
                let x = x0 + i as f32 * dx;
                mesh.colored_vertex(pos2(x, y_of(r, *v, m.range)), fill);
                mesh.colored_vertex(pos2(x, r.bottom()), fill);
                if i > 0 {
                    let k = i as u32 * 2;
                    mesh.add_triangle(k - 2, k - 1, k);
                    mesh.add_triangle(k - 1, k, k + 1);
                }
            }
            pt.add(Shape::mesh(mesh));
            spark(&pt, r, m.hist, m.range, if m.alert { p.al } else { p.ac }, 1.4);
        }
        track(ui, r, &resp, cur);
    }
    ui.painter().rect_stroke(r, 0, Stroke::new(1.0, p.chb), StrokeKind::Inside);
    let r = line(ui, 19.0, Align::Min, &[T(span, regular(12.0), p.tx2)]).rect;
    text(ui.painter(), r, Align::Max, &[T(&m.ends.0, regular(12.0), p.tx2)]);
    clicked
}

// ---------- tabelas ----------

pub struct Head<'a>(pub &'a str, pub f32, pub Align);

/// Cabeçalho com colunas em frações da largura. Devolve os limites de cada coluna.
pub fn thead(ui: &mut Ui, cols: &[Head]) -> Vec<Rangef> {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let mut x = r.left();
    let mut out = vec![];
    for (i, Head(t, f, a)) in cols.iter().enumerate() {
        let c = Rangef::new(x, x + r.width() * f);
        text(ui.painter(), cell(r, c), *a, &[T(t, regular(12.0), p.tx2)]);
        if i + 1 < cols.len() {
            ui.painter().vline(c.max, r.y_range(), Stroke::new(1.0, p.on));
        }
        x = c.max;
        out.push(c);
    }
    ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, p.ln));
    out
}

pub fn cell(row: Rect, c: Rangef) -> Rect {
    Rect::from_x_y_ranges(Rangef::new(c.min + 12.0, c.max - 12.0), row.y_range())
}

pub fn trow(ui: &mut Ui, h: f32, name: &str, click: bool) -> (Rect, Response) {
    let p = pal(ui);
    let sense = if click { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), sense);
    resp.widget_info(|| WidgetInfo::labeled(if click { WidgetType::Button } else { WidgetType::Label }, true, name));
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(r, 0, p.hov);
    }
    ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, p.on));
    (r, resp)
}

/// Linha "nome, valor, barra" usada nas listas de quem usa memória.
pub fn usage_row(ui: &mut Ui, cols: &[Rangef], name: &str, note: &str, v: u64, top: u64, click: bool) -> Response {
    let p = pal(ui);
    let (r, resp) = trow(ui, 29.0, &format!("{name} {}", bytes(v)), click);
    text(ui.painter(), cell(r, cols[0]), Align::Min, &[T(name, regular(14.0), p.tx), T(note, regular(14.0), p.tx2)]);
    text(ui.painter(), cell(r, cols[1]), Align::Max, &[T(&bytes(v), regular(14.0), p.tx)]);
    bar(ui.painter(), cell(r, cols[2]), v as f64 / top.max(1) as f64, p);
    resp
}
