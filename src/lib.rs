//! Fast Ping para o Pojarush: o ping num painel arrastavel, como o contador de FPS.
//!
//! O app nao diz qual jogador e voce, entao o ping vem da lista Tab (`game::tab_list`): o nick
//! e escolhido uma vez (ou sozinho, se voce for o unico na lista) e fica salvo.
//! Segurando Tab, mostra o ping ao lado do nome de cada jogador, por cima do Tab do jogo.
use std::collections::VecDeque;

use horizon_mod_sdk::{
    Mod, Registration, game, input,
    render::{self, FillShape, Point, Rect, Shape, TextShape},
    storage,
    ui::{self, ButtonWidget, ListWidget, SliderWidget, TextWidget, WidgetV2 as Widget},
};

const FILE: &str = "fast_ping.txt";

/// Uma leitura a cada 10 ticks (0,5 s); 60 leituras = 30 s.
const SAMPLE_EVERY: u64 = 10;
const SAMPLES: usize = 60;
/// O Tab do jogo: ate 80 jogadores, 20 por coluna.
const TAB_MAX: usize = 80;
const TAB_ROWS: usize = 20;
const TAB_KEY: &str = "player_list";

const SCALE_MIN: u32 = 50;
const SCALE_MAX: u32 = 200;
const SCALE_STEP: u32 = 10;

const SHOW: u32 = 1;
const DETAILS: u32 = 2;
const LIST: u32 = 3;
const BACKGROUND: u32 = 4;
const CORNER: u32 = 5;
const RESET: u32 = 6;
const S_SIZE: u32 = 20;
const S_X: u32 = 21;
const S_Y: u32 = 22;
const S_OPACITY: u32 = 26;
const NICK_TEXT: u32 = 30;
const HELP_TEXT: u32 = 31;
const PLAYERS: u32 = 32;
const CHANGE_NICK: u32 = 8;
const C_PING: u32 = 10;
const C_DETAILS: u32 = 11;
const C_NAME: u32 = 12;
const C_BACK: u32 = 13;

/// (nome em portugues, em ingles, RGB). A primeira opcao do ping e "automatica".
const PALETTE: [(&str, &str, u32); 10] = [
    ("Branco", "White", 0xFFFFFF),
    ("Cinza", "Gray", 0xAAAAAA),
    ("Vermelho", "Red", 0xFF5555),
    ("Laranja", "Orange", 0xFFAA00),
    ("Amarelo", "Yellow", 0xFFFF55),
    ("Verde", "Green", 0x55FF55),
    ("Ciano", "Cyan", 0x55FFFF),
    ("Azul", "Blue", 0x5555FF),
    ("Roxo", "Purple", 0xAA55FF),
    ("Rosa", "Pink", 0xFF55FF),
];
const BACKS: [(&str, &str, u32); 6] = [
    ("Preto", "Black", 0x000000),
    ("Cinza", "Gray", 0x333333),
    ("Vermelho", "Red", 0x550000),
    ("Verde", "Green", 0x004400),
    ("Azul", "Blue", 0x000055),
    ("Roxo", "Purple", 0x330055),
];

const CORNERS: [(u32, u32); 4] = [(0, 0), (1000, 0), (0, 1000), (1000, 1000)];

pub fn color_for(ms: u32) -> u32 {
    match ms {
        0..=59 => 0x55FF55,
        60..=119 => 0xFFFF55,
        120..=199 => 0xFFAA00,
        _ => 0xFF5555,
    }
}

/// `choice` 0 e a cor pela qualidade; 1.. e uma cor da paleta.
pub fn ping_color(choice: u32, ms: u32) -> u32 {
    match choice {
        0 => color_for(ms),
        n => PALETTE[(n as usize - 1) % PALETTE.len()].2,
    }
}

/// As ultimas leituras e as contas em cima delas.
#[derive(Debug, Default)]
pub struct History {
    samples: VecDeque<u32>,
}

impl History {
    pub fn push(&mut self, ms: u32) {
        if self.samples.len() == SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(ms);
    }
    pub fn clear(&mut self) {
        self.samples.clear();
    }
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
    pub fn avg(&self) -> u32 {
        if self.samples.is_empty() {
            return 0;
        }
        (self.samples.iter().map(|&s| u64::from(s)).sum::<u64>() / self.samples.len() as u64) as u32
    }
    pub fn min(&self) -> u32 {
        self.samples.iter().copied().min().unwrap_or(0)
    }
    pub fn max(&self) -> u32 {
        self.samples.iter().copied().max().unwrap_or(0)
    }
    /// Diferenca media entre leituras seguidas (como na RFC 3550): um pico so nao a prende.
    pub fn jitter(&self) -> u32 {
        if self.samples.len() < 2 {
            return 0;
        }
        let sum: u64 = self
            .samples
            .iter()
            .zip(self.samples.iter().skip(1))
            .map(|(&a, &b)| u64::from(a.abs_diff(b)))
            .sum();
        (sum / (self.samples.len() as u64 - 1)) as u32
    }
}

/// O ping do jogador `nick` na lista, sem diferenciar maiusculas.
pub fn ping_of(entries: &[(String, i32)], nick: &str) -> Option<u32> {
    if nick.is_empty() {
        return None;
    }
    entries
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(nick))
        .map(|(_, ping)| (*ping).max(0) as u32)
}

struct FastPing {
    show: bool,
    details: bool,
    list: bool,
    /// Tab apertado agora.
    tab_held: bool,
    c_ping: u32,
    c_details: u32,
    c_name: u32,
    c_back: u32,
    /// Mostrando a escolha de nick na pagina.
    picking: bool,
    background: bool,
    scale: u32,
    x: u32,
    y: u32,
    opacity: u32,
    nick: String,
    history: History,
    /// O ping de agora; none sem leitura (titulo, nick fora da lista).
    current: Option<u32>,
    /// A lista Tab tem alguem (estamos dentro de um servidor).
    in_server: bool,
    players: Vec<(String, i32)>,
    last: String,
    drawn: bool,
    area: (f32, f32, f32, f32, f32, f32),
}

fn pt() -> bool {
    ui::language().to_lowercase().starts_with("pt")
}

fn tr(pt_text: &'static str, en: &'static str) -> &'static str {
    if pt() { pt_text } else { en }
}

fn on_off(on: bool) -> &'static str {
    if on { tr("Ligado", "On") } else { tr("Desligado", "Off") }
}

fn load_config() -> Vec<(String, String)> {
    storage::get(FILE)
        .and_then(|v| String::from_utf8(v).ok())
        .map(|text| {
            text.lines()
                .filter_map(|l| {
                    let l = l.trim();
                    if l.is_empty() || l.starts_with('#') {
                        return None;
                    }
                    let (k, v) = l.split_once('=')?;
                    Some((k.trim().to_owned(), v.trim().to_owned()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn stored(cfg: &[(String, String)], key: &str, default: u32, min: u32, max: u32) -> u32 {
    cfg.iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| v.parse::<u32>().ok())
        .map_or(default, |v| v.clamp(min, max))
}

impl FastPing {
    fn defaults() -> Self {
        Self {
            show: true,
            details: true,
            list: true,
            tab_held: false,
            c_ping: 0,
            c_details: 2,
            c_name: 1,
            c_back: 0,
            picking: false,
            background: true,
            scale: 100,
            x: 1000,
            y: 0,
            opacity: 50,
            nick: String::new(),
            history: History::default(),
            current: None,
            in_server: false,
            players: Vec::new(),
            last: String::new(),
            drawn: false,
            area: (0.0, 0.0, 0.0, 0.0, 0.0, 0.0),
        }
    }

    fn from_config(cfg: &[(String, String)]) -> Self {
        let mut me = Self::defaults();
        me.show = stored(cfg, "show", 1, 0, 1) == 1;
        me.details = stored(cfg, "details", 1, 0, 1) == 1;
        me.list = stored(cfg, "list", 1, 0, 1) == 1;
        me.c_ping = stored(cfg, "c_ping", 0, 0, PALETTE.len() as u32);
        me.c_details = stored(cfg, "c_details", 2, 1, PALETTE.len() as u32);
        me.c_name = stored(cfg, "c_name", 1, 1, PALETTE.len() as u32);
        me.c_back = stored(cfg, "c_back", 0, 0, BACKS.len() as u32 - 1);
        me.background = stored(cfg, "background", 1, 0, 1) == 1;
        me.scale = stored(cfg, "scale", 100, SCALE_MIN, SCALE_MAX) / SCALE_STEP * SCALE_STEP;
        me.x = stored(cfg, "x", 1000, 0, 1000);
        me.y = stored(cfg, "y", 0, 0, 1000);
        me.opacity = stored(cfg, "opacity", 50, 0, 100);
        if let Some((_, nick)) = cfg.iter().find(|(k, _)| k == "nick") {
            me.nick = nick.clone();
        }
        me
    }

    fn save(&self) {
        let text = format!(
            "show={}\ndetails={}\nlist={}\nc_ping={}\nc_details={}\nc_name={}\nc_back={}\nbackground={}\nscale={}\nx={}\ny={}\nopacity={}\nnick={}\n",
            u32::from(self.show),
            u32::from(self.details),
            u32::from(self.list),
            self.c_ping,
            self.c_details,
            self.c_name,
            self.c_back,
            u32::from(self.background),
            self.scale,
            self.x,
            self.y,
            self.opacity,
            self.nick,
        );
        let _ = storage::set(FILE, text.as_bytes());
    }

    fn scale_f(&self) -> f32 {
        self.scale as f32 / 100.0
    }

    /// Le a lista Tab: quem esta nela e o ping do seu nick.
    fn read_tab(&mut self) {
        self.players = game::tab_list().into_iter().map(|e| (e.name, e.ping)).collect();
        self.in_server = !self.players.is_empty();
        // Sozinho na lista: so pode ser voce.
        if self.nick.is_empty() && self.players.len() == 1 {
            self.nick = self.players[0].0.clone();
            self.save();
        }
        self.current = ping_of(&self.players, &self.nick);
    }

    fn slider_label(&self, id: u32) -> (String, u32, u32) {
        match id {
            S_SIZE => (
                format!("{}: {:.1}x", tr("Tamanho", "Size"), self.scale_f()),
                (SCALE_MAX - SCALE_MIN) / SCALE_STEP,
                (self.scale - SCALE_MIN) / SCALE_STEP,
            ),
            S_X => (format!("{}: {:.1}%", tr("Posição horizontal", "Horizontal position"), self.x as f32 / 10.0), 200, self.x / 5),
            S_Y => (format!("{}: {:.1}%", tr("Posição vertical", "Vertical position"), self.y as f32 / 10.0), 200, self.y / 5),
            _ => (format!("{}: {}%", tr("Opacidade do fundo", "Background opacity"), self.opacity), 100, self.opacity),
        }
    }

    fn slider(&self, id: u32) -> Widget {
        let (label, steps, position) = self.slider_label(id);
        Widget::Slider(SliderWidget { id, label, steps, position })
    }

    fn button(id: u32, label: String) -> Widget {
        Widget::Button(ButtonWidget { id, label })
    }

    fn page(&self) {
        let color = |id: u32, what: &str, choice: u32| {
            let name = match choice {
                0 => tr("Automática", "Automatic"),
                n => {
                    let c = PALETTE[(n as usize - 1) % PALETTE.len()];
                    tr(c.0, c.1)
                }
            };
            Self::button(id, format!("{what}: {name}"))
        };
        let back = BACKS[self.c_back as usize % BACKS.len()];
        let mut widgets = vec![
            Self::button(SHOW, format!("{}: {}", tr("Meu ping", "My ping"), on_off(self.show))),
            Self::button(DETAILS, format!("{}: {}", tr("Estatísticas", "Stats"), on_off(self.details))),
            Self::button(LIST, format!("{}: {}", tr("Ping no Tab", "Ping in Tab"), on_off(self.list))),
            color(C_PING, tr("Cor do ping", "Ping color"), self.c_ping),
            color(C_DETAILS, tr("Cor das estatísticas", "Stats color"), self.c_details),
            color(C_NAME, tr("Cor dos nomes", "Name color"), self.c_name),
            Self::button(C_BACK, format!("{}: {}", tr("Cor do fundo", "Background color"), tr(back.0, back.1))),
            Self::button(BACKGROUND, format!("{}: {}", tr("Fundo", "Background"), on_off(self.background))),
            self.slider(S_OPACITY),
            self.slider(S_SIZE),
            Self::button(CORNER, tr("Mover meu ping de canto", "Move my ping's corner").into()),
            self.slider(S_X),
            self.slider(S_Y),
            Self::button(RESET, tr("Restaurar padrões", "Reset to defaults").into()),
        ];
        let text = |id, text: String, color| Widget::Text(TextWidget { id, text, color });
        if !self.nick.is_empty() && !self.picking {
            widgets.push(text(NICK_TEXT, format!("{}: {}", tr("Seu nick", "Your nickname"), self.nick), 0x55FFFF));
            widgets.push(Self::button(CHANGE_NICK, tr("Trocar nick", "Change nickname").into()));
        } else if self.players.is_empty() {
            widgets.push(text(HELP_TEXT, tr("Entre num servidor para achar seu nick.", "Join a server to find your nickname.").into(), 0xAAAAAA));
        } else {
            widgets.push(text(HELP_TEXT, tr("Toque no seu nick (só uma vez):", "Tap your nickname (only once):").into(), 0xAAAAAA));
            let selected = self.players.iter().position(|(n, _)| n.eq_ignore_ascii_case(&self.nick)).map(|i| i as u32);
            let rows = self.players.iter().map(|(n, _)| n.clone()).collect();
            widgets.push(Widget::List(ListWidget { id: PLAYERS, rows, selected }));
        }
        ui::set_settings_v2(&widgets);
        ui::set_resets(&[SHOW, DETAILS, LIST, C_PING, C_DETAILS, C_NAME, C_BACK, BACKGROUND, S_SIZE, S_X, S_Y, S_OPACITY]);
    }

    /// As linhas do seu painel.
    fn lines(&self) -> Vec<(String, u32)> {
        let mut lines = Vec::new();
        match self.current {
            Some(ms) => {
                lines.push((format!("Ping: {ms} ms"), ping_color(self.c_ping, ms)));
                if self.details && !self.history.is_empty() {
                    let h = &self.history;
                    lines.push((
                        format!("med {}  min {}  max {}  jit {}", h.avg(), h.min(), h.max(), h.jitter()),
                        ping_color(self.c_details, 0),
                    ));
                }
            }
            None => {
                lines.push(("Ping: -- ms".to_string(), 0xAAAAAA));
                let why = if self.nick.is_empty() {
                    tr("escolha seu nick: botão Mods > Fast Ping", "pick your nick: Mods > Fast Ping")
                } else if self.in_server {
                    tr("seu nick não está no Tab", "your nick is not in the Tab list")
                } else {
                    tr("entre num servidor", "join a server")
                };
                lines.push((why.to_string(), 0x888888));
            }
        }
        lines
    }

    fn back_color(&self) -> u32 {
        (self.opacity * 255 / 100) << 24 | BACKS[self.c_back as usize % BACKS.len()].2
    }

    /// O "Tab com ping": opaco, no topo e no meio, por cima do Tab do jogo.
    fn draw_tab(&self, gw: f32, gh: f32) {
        let rows: Vec<(&str, String, u32, bool)> = self
            .players
            .iter()
            .take(TAB_MAX)
            .map(|(name, ping)| {
                let ms = (*ping).max(0) as u32;
                let me = name.eq_ignore_ascii_case(&self.nick);
                (name.as_str(), format!("{ms} ms"), ping_color(self.c_ping, ms), me)
            })
            .collect();
        let per_col = rows.len().clamp(1, TAB_ROWS);
        let cols = rows.len().div_ceil(per_col).max(1);
        let name_w = rows.iter().map(|r| render::text_width(r.0)).fold(0.0, f32::max);
        let ping_w = rows.iter().map(|r| render::text_width(&r.1)).fold(0.0, f32::max);
        let col_w = name_w + ping_w + 12.0;
        let title = match self.current {
            Some(ms) => format!("{}: {ms} ms", tr("Seu ping", "Your ping")),
            None => format!("{}: -- ms", tr("Seu ping", "Your ping")),
        };
        let need_w = (col_w * cols as f32).max(render::text_width(&title)) + 8.0;
        // Encolhe se nao couber; a largura minima esconde o Tab que esta embaixo.
        let scale = (gw / need_w).clamp(0.25, 1.0);
        let w = gw / scale;
        let box_w = need_w.max(w * 0.8).min(w);
        let box_h = (per_col as f32 * 10.0 + 48.0).min(gh / scale);
        let left = (w - box_w) / 2.0;
        let mut shapes = vec![Shape::Fill(FillShape {
            rect: Rect { x: left, y: 0.0, w: box_w, h: box_h },
            color: 0xF000_0000 | BACKS[self.c_back as usize % BACKS.len()].2,
        })];
        let mut put = |text: String, x: f32, y: f32, color: u32, centered: bool| {
            shapes.push(Shape::Text(TextShape { text, at: Point { x, y }, color, centered, shadow: true }));
        };
        put(title, w / 2.0, 6.0, self.current.map_or(0xAAAAAA, |ms| ping_color(self.c_ping, ms)), true);
        let first = (w - col_w * cols as f32) / 2.0;
        let name_color = ping_color(self.c_name, 0);
        for (i, (name, ms, color, me)) in rows.into_iter().enumerate() {
            let x = first + (i / per_col) as f32 * col_w;
            let y = 20.0 + (i % per_col) as f32 * 10.0;
            // Voce aparece marcado com ">".
            if me {
                put(">".into(), x - 3.0, y, 0x55FFFF, false);
            }
            put(name.to_string(), x + 4.0, y, if me { 0x55FFFF } else { name_color }, false);
            put(ms, x + name_w + 9.0, y, color, false);
        }
        render::set_hud_scale(scale);
        // So o "sempre por cima" passa na frente do Tab do jogo.
        render::set_hud_always(true);
        render::set_hud(&shapes);
        render::set_hud_drag(None);
    }

    fn draw(&mut self) {
        let tab = self.list && self.tab_held && !self.players.is_empty();
        if !self.show && !tab {
            if self.drawn {
                render::set_hud(&[]);
                render::set_hud_drag(None);
                self.drawn = false;
            }
            return;
        }
        let (gw, gh) = render::gui_size();
        let lines = if self.show { self.lines() } else { Vec::new() };
        let players: &[(String, i32)] = if tab { &self.players } else { &[] };
        // Mudancas de opcao zeram `drawn`; aqui so o que muda sozinho.
        let sig = format!("{tab}|{lines:?}|{players:?}|{}x{}", gw as u32, gh as u32);
        if self.drawn && sig == self.last {
            return;
        }
        self.last = sig;
        self.drawn = true;
        if tab {
            self.draw_tab(gw, gh);
            return;
        }

        let scale = self.scale_f();
        let (w, h) = (gw / scale, gh / scale);
        let mut shapes = Vec::new();
        let mut drag = None;
        if !lines.is_empty() {
            let pad = 2.0;
            let text_w = lines.iter().map(|(t, _)| render::text_width(t)).fold(0.0, f32::max);
            let box_w = text_w + pad * 2.0;
            let box_h = lines.len() as f32 * 10.0 + pad * 2.0 - 1.0;
            let left = (w - box_w).max(0.0) * self.x as f32 / 1000.0;
            let top = (h - box_h).max(0.0) * self.y as f32 / 1000.0;
            if self.background {
                shapes.push(Shape::Fill(FillShape { rect: Rect { x: left, y: top, w: box_w, h: box_h }, color: self.back_color() }));
            }
            for (row, (text, color)) in lines.into_iter().enumerate() {
                shapes.push(Shape::Text(TextShape {
                    text,
                    at: Point { x: left + pad, y: top + pad + row as f32 * 10.0 },
                    color,
                    centered: false,
                    shadow: true,
                }));
            }
            drag = Some(Rect { x: left, y: top, w: box_w, h: box_h });
            self.area = (left, top, box_w, box_h, w, h);
        }
        render::set_hud_scale(scale);
        // Embaixo dos menus: antes o painel cobria os botoes das opcoes.
        render::set_hud_always(false);
        render::set_hud(&shapes);
        render::set_hud_drag(drag);
    }

    fn dragged(&mut self) {
        let Some(d) = render::take_hud_drag() else { return };
        let (left, top, box_w, box_h, w, h) = self.area;
        let left = (left + d.dx).clamp(0.0, (w - box_w).max(0.0));
        let top = (top + d.dy).clamp(0.0, (h - box_h).max(0.0));
        self.x = ((left / (w - box_w).max(1.0)) * 1000.0).round().clamp(0.0, 1000.0) as u32;
        self.y = ((top / (h - box_h).max(1.0)) * 1000.0).round().clamp(0.0, 1000.0) as u32;
        self.drawn = false;
        if d.done {
            self.save();
            self.page();
        }
    }
}

impl Mod for FastPing {
    fn init() -> Result<(Self, Registration), String> {
        let me = Self::from_config(&load_config());
        me.save();
        me.page();
        input::register_key(TAB_KEY, tr("Ping no Tab", "Ping in Tab"), "key.keyboard.tab")?;
        Ok((me, Registration::new().on_tick().on_frame()))
    }

    fn tick(&mut self, tick: u64) {
        // Ler a lista 2x por segundo basta; o servidor atualiza o ping bem menos.
        if !tick.is_multiple_of(SAMPLE_EVERY) {
            return;
        }
        self.read_tab();
        match self.current {
            None => self.history.clear(),
            Some(ms) => {
                self.history.push(ms);
            }
        }
    }

    fn frame(&mut self, _seconds: f32) {
        for event in input::poll() {
            match event {
                input::Event::KeyDown(k) if k == TAB_KEY => {
                    self.tab_held = true;
                    self.read_tab();
                }
                input::Event::KeyUp(k) if k == TAB_KEY => self.tab_held = false,
                _ => {}
            }
        }
        self.dragged();
        self.draw();
    }

    fn ui_settings_opened(&mut self) {
        self.picking = false;
        self.read_tab();
        self.page();
    }

    fn ui_select(&mut self, id: u32, row: u32) {
        if row == u32::MAX {
            // Shift + toque: so essa opcao volta ao padrao.
            let d = Self::defaults();
            match id {
                SHOW => self.show = d.show,
                DETAILS => self.details = d.details,
                LIST => self.list = d.list,
                C_PING => self.c_ping = d.c_ping,
                C_DETAILS => self.c_details = d.c_details,
                C_NAME => self.c_name = d.c_name,
                C_BACK => self.c_back = d.c_back,
                BACKGROUND => self.background = d.background,
                S_SIZE => self.scale = d.scale,
                S_X => self.x = d.x,
                S_Y => self.y = d.y,
                S_OPACITY => self.opacity = d.opacity,
                _ => return,
            }
            self.drawn = false;
            self.save();
            self.page();
            return;
        }
        match id {
            PLAYERS => {
                if let Some((name, _)) = self.players.get(row as usize) {
                    self.nick = name.clone();
                    self.picking = false;
                    self.history.clear();
                    self.read_tab();
                }
            }
            S_SIZE => self.scale = SCALE_MIN + row * SCALE_STEP,
            S_X => self.x = (row * 5).min(1000),
            S_Y => self.y = (row * 5).min(1000),
            S_OPACITY => self.opacity = row.min(100),
            SHOW => self.show = !self.show,
            DETAILS => self.details = !self.details,
            LIST => self.list = !self.list,
            C_PING => self.c_ping = (self.c_ping + 1) % (PALETTE.len() as u32 + 1),
            C_DETAILS => self.c_details = self.c_details % PALETTE.len() as u32 + 1,
            C_NAME => self.c_name = self.c_name % PALETTE.len() as u32 + 1,
            C_BACK => self.c_back = (self.c_back + 1) % BACKS.len() as u32,
            CHANGE_NICK => self.picking = true,
            BACKGROUND => self.background = !self.background,
            CORNER => {
                let next = CORNERS
                    .iter()
                    .position(|c| c.0 == self.x && c.1 == self.y)
                    .map_or(0, |i| (i + 1) % CORNERS.len());
                self.x = CORNERS[next].0;
                self.y = CORNERS[next].1;
            }
            RESET => {
                let nick = std::mem::take(&mut self.nick);
                let history = std::mem::take(&mut self.history);
                let players = std::mem::take(&mut self.players);
                *self = Self::defaults();
                self.nick = nick;
                self.history = history;
                self.players = players;
            }
            _ => return,
        }
        self.drawn = false;
        self.save();
        if matches!(id, S_SIZE | S_X | S_Y | S_OPACITY) {
            let (label, _, position) = self.slider_label(id);
            ui::set_slider(id, position, &label);
        } else {
            self.page();
        }
    }
}

horizon_mod_sdk::export_mod!(FastPing);

#[cfg(test)]
mod tests {
    use super::*;

    fn history(values: &[u32]) -> History {
        let mut h = History::default();
        for &v in values {
            h.push(v);
        }
        h
    }

    #[test]
    fn colors_follow_the_quality() {
        assert_eq!(color_for(59), 0x55FF55);
        assert_eq!(color_for(60), 0xFFFF55);
        assert_eq!(color_for(150), 0xFFAA00);
        assert_eq!(color_for(900), 0xFF5555);
    }

    #[test]
    fn chosen_colors_override_the_automatic_one() {
        assert_eq!(ping_color(0, 10), 0x55FF55);
        assert_eq!(ping_color(1, 900), 0xFFFFFF);
        assert_eq!(ping_color(PALETTE.len() as u32, 10), 0xFF55FF);
    }

    #[test]
    fn stats_of_some_readings() {
        let h = history(&[40, 50, 30, 60]);
        assert_eq!((h.avg(), h.min(), h.max(), h.jitter()), (45, 30, 60, 20));
        assert_eq!(History::default().jitter(), 0);
    }

    #[test]
    fn one_spike_does_not_pin_the_jitter() {
        let mut values = vec![40; 20];
        values[3] = 400;
        assert_eq!(history(&values).jitter(), 720 / 19);
    }

    #[test]
    fn keeps_only_the_last_samples() {
        let mut h = History::default();
        for i in 0..(SAMPLES as u32 + 10) {
            h.push(i);
        }
        assert_eq!(h.min(), 10);
        assert_eq!(h.max(), SAMPLES as u32 + 9);
    }

    #[test]
    fn finds_the_players_ping_by_nick() {
        let tab = vec![("Alice".to_string(), 42), (".Joao_1".to_string(), 80), ("Bob".to_string(), -1)];
        assert_eq!(ping_of(&tab, "alice"), Some(42));
        assert_eq!(ping_of(&tab, ".joao_1"), Some(80));
        assert_eq!(ping_of(&tab, "Bob"), Some(0));
        assert_eq!(ping_of(&tab, "nobody"), None);
        assert_eq!(ping_of(&tab, ""), None);
    }
}
