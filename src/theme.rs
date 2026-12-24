//! Cores, fontes e ícones da especificação visual, nos temas escuro e claro.
use eframe::egui::*;
use std::sync::Arc;

pub struct Pal {
    pub win: Color32,
    pub lay: Color32,
    pub pan: Color32,
    pub cht: Color32,
    pub dlg: Color32,
    pub ctl: Color32,
    pub cth: Color32,
    pub hov: Color32,
    pub on: Color32,
    pub sel: Color32,
    pub ln: Color32,
    pub cb: Color32,
    pub chb: Color32,
    pub trk: Color32,
    pub tx: Color32,
    pub tx2: Color32,
    pub dis: Color32,
    pub ac: Color32,
    pub acf: Color32,
    pub act: Color32,
    pub wn: Color32,
    pub wnb: Color32,
    pub al: Color32,
    pub alb: Color32,
    /// Composição da memória, na ordem em que aparece na barra
    pub mem: [Color32; 7],
}

const fn c(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

static DARK: Pal = Pal {
    win: c(0x202020),
    lay: c(0x272727),
    pan: c(0x232323),
    cht: c(0x1f1f1f),
    dlg: c(0x2b2b2b),
    ctl: c(0x2d2d2d),
    cth: c(0x353535),
    hov: c(0x2e2e2e),
    on: c(0x333333),
    sel: c(0x454545),
    ln: c(0x3a3a3a),
    cb: c(0x3d3d3d),
    chb: c(0x4a4a4a),
    trk: c(0x414141),
    tx: c(0xffffff),
    tx2: c(0xc8c8c8),
    dis: c(0x8a8a8a),
    ac: c(0x4cc2ff),
    acf: c(0x1d3a49),
    act: c(0x00263a),
    wn: c(0xfce100),
    wnb: c(0x433519),
    al: c(0xff99a4),
    alb: c(0x442726),
    mem: [c(0x4cc2ff), c(0x1b6fa8), c(0xa6dfff), c(0x2f8f8a), c(0xa99be0), c(0xe8e8e8), c(0x5c5c5c)],
};

static LIGHT: Pal = Pal {
    win: c(0xf3f3f3),
    lay: c(0xfbfbfb),
    pan: c(0xf5f5f5),
    cht: c(0xffffff),
    dlg: c(0xffffff),
    ctl: c(0xffffff),
    cth: c(0xf0f0f0),
    hov: c(0xeaeaea),
    on: c(0xe4e4e4),
    sel: c(0xd6d6d6),
    ln: c(0xd6d6d6),
    cb: c(0xcccccc),
    chb: c(0xb8b8b8),
    trk: c(0xdadada),
    tx: c(0x1a1a1a),
    tx2: c(0x5a5a5a),
    dis: c(0x8f8f8f),
    ac: c(0x0067c0),
    acf: c(0xcfe4f6),
    act: c(0xffffff),
    wn: c(0x8a5100),
    wnb: c(0xfff4ce),
    al: c(0xc42b1c),
    alb: c(0xfde7e9),
    mem: [c(0x0067c0), c(0x003e73), c(0x62ade8), c(0x0b6e69), c(0x8a79c9), c(0x3a3a3a), c(0xc2c2c2)],
};

pub fn pal(ui: &Ui) -> &'static Pal {
    of(ui.visuals().dark_mode)
}
pub fn of(dark: bool) -> &'static Pal {
    if dark { &DARK } else { &LIGHT }
}

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn semi(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn install(ctx: &Context) {
    let mut f = FontDefinitions::default();
    let mut bold = f.families[&FontFamily::Proportional].clone();
    let dir = format!("{}\\Fonts", std::env::var("SystemRoot").unwrap_or("C:\\Windows".into()));
    for (name, file) in [("segoe", "segoeui.ttf"), ("segoe-semi", "seguisb.ttf")] {
        if let Ok(b) = std::fs::read(format!("{dir}\\{file}")) {
            f.font_data.insert(name.into(), Arc::new(FontData::from_owned(b)));
            let list = if name == "segoe" { f.families.get_mut(&FontFamily::Proportional).unwrap() } else { &mut bold };
            list.insert(0, name.into());
        }
    }
    f.families.insert(FontFamily::Name("semibold".into()), bold);
    ctx.set_fonts(f);
    ctx.set_theme(ThemePreference::System);
    ctx.all_styles_mut(|s| {
        let p = of(s.visuals.dark_mode);
        s.interaction.selectable_labels = false;
        s.animation_time = 0.0;
        s.spacing.item_spacing = Vec2::ZERO;
        for (k, size) in [(TextStyle::Body, 14.0), (TextStyle::Button, 14.0), (TextStyle::Small, 12.0)] {
            s.text_styles.insert(k, regular(size));
        }
        let v = &mut s.visuals;
        v.panel_fill = p.win;
        v.window_fill = p.dlg;
        v.window_stroke = Stroke::new(1.0, p.chb);
        v.override_text_color = Some(p.tx);
        v.weak_text_color = Some(p.tx2);
        v.text_edit_bg_color = Some(p.ctl);
        v.selection.bg_fill = p.ac.gamma_multiply(0.45);
        v.selection.stroke = Stroke::new(1.0, p.ac);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.ln);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
            w.bg_stroke = Stroke::new(1.0, p.cb);
            w.corner_radius = CornerRadius::same(4);
            w.expansion = 0.0;
        }
    });
}

/// Pinta a barra de título nativa com a cor da janela, mantendo os botões e o encaixe do Windows.
pub fn title_bar(hwnd: isize, dark: bool) {
    use windows_sys::Win32::Graphics::Dwm::*;
    let w = of(dark).win;
    let color = u32::from_le_bytes([w.r(), w.g(), w.b(), 0]);
    let immersive = dark as u32;
    unsafe {
        DwmSetWindowAttribute(hwnd as _, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, (&raw const immersive).cast(), 4);
        DwmSetWindowAttribute(hwnd as _, DWMWA_CAPTION_COLOR as u32, (&raw const color).cast(), 4);
    }
}

pub struct Icon(pub &'static str, pub f32);

pub const CPU: Icon = Icon("M4.5 4.5h9v9h-9zM7 7h4v4H7zM7 2v2.5M11 2v2.5M7 13.5V16M11 13.5V16M2 7h2.5M2 11h2.5M13.5 7H16M13.5 11H16", 18.0);
pub const MEM: Icon = Icon("M2 5h14v7H2zM4 12v2M7 12v2M11 12v2M14 12v2M5 7.5v2M9 7.5v2M13 7.5v2", 18.0);
pub const GPU: Icon = Icon("M2 3v12M2 5h14v7H2M11 6.5o2M5 7.5h2M5 9.5h2", 18.0);
pub const IO: Icon = Icon("M3 10h12v5H3zM3 10l2 -6h8l2 6M12 12.5h.5", 18.0);
pub const PROCS: Icon = Icon("M3 4h12M3 9h12M3 14h12M6 2.5v13", 18.0);
pub const SHIELD: Icon = Icon("M7 1l5 1.8v3.7l-.6 2.6l-1.6 2.2l-2.8 1.7l-2.8 -1.7l-1.6 -2.2l-.6 -2.6V2.8z", 14.0);
pub const GROUP: Icon = Icon("M1 3h12M4 7h9M4 11h9M1 3v8h3M1 7h3", 14.0);
pub const WARN: Icon = Icon("M8 2l6.5 11.5h-13zM8 6.5v3.5M8 11.8v.6", 16.0);
pub const DOWN: Icon = Icon("M7 1v8M3.5 5.5l3.5 3.5l3.5 -3.5M1.5 12.5h11", 14.0);

/// Desenha o subconjunto de comandos SVG usado acima (`o` = círculo de raio r abaixo do ponto).
pub fn icon(p: &Painter, at: Pos2, i: &Icon, color: Color32, width: f32) {
    let st = Stroke::new(width, color);
    let mut line: Vec<Pos2> = vec![];
    let (mut cur, mut start) = (Vec2::ZERO, Vec2::ZERO);
    let flush = |line: &mut Vec<Pos2>| {
        if line.len() > 1 {
            p.add(Shape::line(std::mem::take(line), st));
        }
        line.clear();
    };
    let s = i.0;
    let cmds: Vec<usize> = s.char_indices().filter(|(_, ch)| ch.is_ascii_alphabetic()).map(|x| x.0).collect();
    for (k, at_) in cmds.iter().enumerate() {
        let args: Vec<f32> =
            s[at_ + 1..cmds.get(k + 1).copied().unwrap_or(s.len())].split_whitespace().filter_map(|x| x.parse().ok()).collect();
        let a = |n: usize| args.get(n).copied().unwrap_or(0.0);
        match s.as_bytes()[*at_] {
            b'M' => {
                flush(&mut line);
                cur = vec2(a(0), a(1));
                start = cur;
            }
            b'h' => cur.x += a(0),
            b'v' => cur.y += a(0),
            b'H' => cur.x = a(0),
            b'V' => cur.y = a(0),
            b'l' => cur += vec2(a(0), a(1)),
            b'z' => cur = start,
            b'o' => {
                p.circle_stroke(at + cur + vec2(0.0, a(0)), a(0), st);
                continue;
            }
            _ => {}
        }
        line.push(at + cur);
    }
    flush(&mut line);
}
