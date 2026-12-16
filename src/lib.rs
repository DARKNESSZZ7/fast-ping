//! Fast Ping para o Pojarush: o ping num painel arrastavel, como o contador de FPS.
//!
//! O app nao diz qual jogador e voce, entao o ping vem da lista Tab (`game::tab_list`) e o
//! jogador escolhe o proprio nick uma vez, na pagina do mod em Opcoes > Mods.
use std::collections::VecDeque;

use horizon_mod_sdk::{
    Mod, Registration, game,
    render::{self, FillShape, Point, Rect, Shape, TextShape},
    storage,
    ui::{self, ButtonWidget, ListWidget, SliderWidget, TextWidget, WidgetV2 as Widget},
};

const FILE: &str = "fast_ping.txt";

/// Uma leitura a cada 10 ticks (0,5 s); 60 leituras = 30 s.
const SAMPLE_EVERY: u64 = 10;
const SAMPLES: usize = 60;
const BARS: usize = 30;
const BAR_W: f32 = 2.0;
const GRAPH_H: f32 = 14.0;
const GRAPH_FULL_MS: u32 = 200;

const SCALE_MIN: u32 = 50;
const SCALE_MAX: u32 = 200;
const SCALE_STEP: u32 = 10;

const SHOW: u32 = 1;
const DETAILS: u32 = 2;
const GRAPH: u32 = 3;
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

const CORNERS: [(u32, u32); 4] = [(0, 0), (1000, 0), (0, 1000), (1000, 1000)];

pub fn color_for(ms: u32) -> u32 {
    match ms {
        0..=59 => 0x55FF55,
        60..=119 => 0xFFFF55,
        120..=199 => 0xFFAA00,
        _ => 0xFF5555,
    }
}

pub fn bar_height(ms: u32) -> f32 {
    let share = ms.min(GRAPH_FULL_MS) as f32 / GRAPH_FULL_MS as f32;
    (share * GRAPH_H).max(1.0)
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
    pub fn recent(&self) -> Vec<u32> {
        let skip = self.samples.len().saturating_sub(BARS);
        self.samples.iter().skip(skip).copied().collect()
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
    graph: bool,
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
    players: Vec<String>,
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
            graph: true,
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
        me.graph = stored(cfg, "graph", 1, 0, 1) == 1;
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
            "show={}\ndetails={}\ngraph={}\nbackground={}\nscale={}\nx={}\ny={}\nopacity={}\nnick={}\n",
            u32::from(self.show),
            u32::from(self.details),
            u32::from(self.graph),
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

    /// Le a lista Tab: o ping de quem o jogador escolheu e quem esta na lista.
    fn read_tab(&mut self) {
        let entries: Vec<(String, i32)> =
            game::tab_list().into_iter().map(|e| (e.name, e.ping)).collect();
        self.in_server = !entries.is_empty();
        self.players = entries.iter().map(|(n, _)| n.clone()).collect();
        self.current = ping_of(&entries, &self.nick);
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
        let nick = if self.nick.is_empty() { "--" } else { self.nick.as_str() };
        let mut widgets = vec![
            Self::button(SHOW, format!("{}: {}", tr("Mostrar ping", "Show ping"), on_off(self.show))),
            Self::button(DETAILS, format!("{}: {}", tr("Média, mínimo, máximo, jitter", "Average, min, max, jitter"), on_off(self.details))),
            Self::button(GRAPH, format!("{}: {}", tr("Gráfico", "Graph"), on_off(self.graph))),
            Self::button(BACKGROUND, format!("{}: {}", tr("Fundo", "Background"), on_off(self.background))),
            Self::button(CORNER, tr("Mover para o próximo canto", "Move to the next corner").into()),
            self.slider(S_SIZE),
            self.slider(S_X),
            self.slider(S_Y),
            self.slider(S_OPACITY),
            Self::button(RESET, tr("Restaurar padrões", "Reset to defaults").into()),
            Widget::Text(TextWidget { id: NICK_TEXT, text: format!("{}: {nick}", tr("Seu nick", "Your nickname")), color: 0xFFFF55 }),
        ];
        if self.players.is_empty() {
            widgets.push(Widget::Text(TextWidget {
                id: HELP_TEXT,
                text: tr(
                    "Entre num servidor e abra esta página de novo para escolher seu nick na lista.",
                    "Join a server and open this page again to pick your nickname from the list.",
                )
                .into(),
                color: 0xAAAAAA,
            }));
        } else {
            widgets.push(Widget::Text(TextWidget {
                id: HELP_TEXT,
                text: tr("Toque no seu nick:", "Tap your nickname:").into(),
                color: 0xAAAAAA,
            }));
            let selected = self.players.iter().position(|n| n.eq_ignore_ascii_case(&self.nick)).map(|i| i as u32);
            widgets.push(Widget::List(ListWidget { id: PLAYERS, rows: self.players.clone(), selected }));
        }
        ui::set_settings_v2(&widgets);
        ui::set_resets(&[SHOW, DETAILS, GRAPH, BACKGROUND, S_SIZE, S_X, S_Y, S_OPACITY]);
    }

    fn lines(&self) -> (Vec<(String, u32)>, Vec<u32>) {
        let mut lines = Vec::new();
        let mut bars = Vec::new();
        match self.current {
            Some(ms) => {
                lines.push((format!("Ping: {ms} ms"), color_for(ms)));
                if self.details && !self.history.is_empty() {
                    let h = &self.history;
                    lines.push((
                        format!("med {}  min {}  max {}  jit {}", h.avg(), h.min(), h.max(), h.jitter()),
                        0xCCCCCC,
                    ));
                }
                if self.graph {
                    bars = self.history.recent();
                }
            }
            None => {
                lines.push(("Ping: -- ms".to_string(), 0xAAAAAA));
                let why = if self.nick.is_empty() {
                    tr("escolha seu nick: Opções > Mods", "pick your nick: Options > Mods")
                } else if self.in_server {
                    tr("seu nick não está no Tab", "your nick is not in the Tab list")
                } else {
                    tr("entre num servidor", "join a server")
                };
                lines.push((why.to_string(), 0x888888));
            }
        }
        (lines, bars)
    }

    fn draw(&mut self) {
        if !self.show {
            if self.drawn {
                render::set_hud(&[]);
                render::set_hud_drag(None);
                self.drawn = false;
            }
            return;
        }
        let (gw, gh) = render::gui_size();
        let (lines, bars) = self.lines();
        let sig = format!(
            "{lines:?}|{bars:?}|{}x{}|{}|{},{}|{}|{}",
            gw as u32, gh as u32, self.scale, self.x, self.y, self.opacity, self.background
        );
        if self.drawn && sig == self.last {
            return;
        }
        self.last = sig;
        self.drawn = true;

        let scale = self.scale_f();
        let (w, h) = (gw / scale, gh / scale);
        let pad = 2.0;
        let text_w = lines.iter().map(|(t, _)| render::text_width(t)).fold(0.0, f32::max);
        let graph_w = if bars.is_empty() { 0.0 } else { BARS as f32 * BAR_W };
        let box_w = text_w.max(graph_w) + pad * 2.0;
        let graph_h = if bars.is_empty() { 0.0 } else { GRAPH_H + 2.0 };
        let box_h = lines.len() as f32 * 10.0 + graph_h + pad * 2.0 - 1.0;
        let left = (w - box_w).max(0.0) * self.x as f32 / 1000.0;
        let top = (h - box_h).max(0.0) * self.y as f32 / 1000.0;

        let mut shapes = Vec::new();
        if self.background {
            shapes.push(Shape::Fill(FillShape {
                rect: Rect { x: left, y: top, w: box_w, h: box_h },
                color: (self.opacity * 255 / 100) << 24,
            }));
        }
        for (row, (text, color)) in lines.iter().enumerate() {
            shapes.push(Shape::Text(TextShape {
                text: text.clone(),
                at: Point { x: left + pad, y: top + pad + row as f32 * 10.0 },
                color: *color,
                centered: false,
                shadow: true,
            }));
        }
        if !bars.is_empty() {
            let base = top + pad + lines.len() as f32 * 10.0 + 1.0 + GRAPH_H;
            let first = left + pad + (BARS - bars.len()) as f32 * BAR_W;
            for (i, &ms) in bars.iter().enumerate() {
                let bh = bar_height(ms);
                shapes.push(Shape::Fill(FillShape {
                    rect: Rect { x: first + i as f32 * BAR_W, y: base - bh, w: BAR_W - 0.5, h: bh },
                    color: 0xFF00_0000 | color_for(ms),
                }));
            }
        }
        render::set_hud_scale(scale);
        render::set_hud_always(true);
        render::set_hud(&shapes);
        render::set_hud_drag(Some(Rect { x: left, y: top, w: box_w, h: box_h }));
        self.area = (left, top, box_w, box_h, w, h);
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
        Ok((me, Registration::new().on_tick().on_frame()))
    }

    fn tick(&mut self, tick: u64) {
        self.read_tab();
        match self.current {
            None => self.history.clear(),
            Some(ms) => {
                if self.history.is_empty() || tick % SAMPLE_EVERY == 0 {
                    self.history.push(ms);
                }
            }
        }
    }

    fn frame(&mut self, _seconds: f32) {
        self.dragged();
        self.draw();
    }

    fn ui_settings_opened(&mut self) {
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
                GRAPH => self.graph = d.graph,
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
                if let Some(name) = self.players.get(row as usize) {
                    self.nick = name.clone();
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
            GRAPH => self.graph = !self.graph,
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
        assert_eq!(h.recent().len(), BARS);
        assert_eq!(h.recent().last(), Some(&(SAMPLES as u32 + 9)));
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
