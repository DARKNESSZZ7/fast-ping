//! Fast Ping: HUD com a latencia do jogador, em ms.
//!
//! Le `ClientHost::client_latency()` (media suavizada dos keep-alives que o servidor manda).
//! Um mod WebAssembly nao tem relogio (`Instant` entra em panico no wasm32), entao as leituras
//! sao amostradas pelo tick do cliente (20 por segundo), nao por quadro nem por tempo.
use std::collections::VecDeque;
use std::sync::Mutex;

use mod_api::{
    ClientHost, ClientTickPostEvent, GuiRenderPostEvent, Hooks, RegistrationContext, Registrar,
    SettingSpec,
};

/// Uma leitura a cada 10 ticks = 0,5 s; 60 leituras = 30 s.
const SAMPLE_EVERY_TICKS: u32 = 10;
const SAMPLES: usize = 60;
/// Barras do grafico (as ultimas leituras), largura de cada uma e altura maxima.
const BARS: usize = 30;
const BAR_W: f32 = 2.0;
const GRAPH_H: f32 = 16.0;
/// Ping que enche o grafico por inteiro.
const GRAPH_FULL_MS: u32 = 200;

pub fn color_for(ms: u32) -> u32 {
    match ms {
        0..=59 => 0xFF55FF55,    // verde
        60..=119 => 0xFFFFFF55,  // amarelo
        120..=199 => 0xFFFFAA00, // laranja
        _ => 0xFFFF5555,         // vermelho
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
        let sum: u64 = self.samples.iter().map(|&s| u64::from(s)).sum();
        (sum / self.samples.len() as u64) as u32
    }

    pub fn min(&self) -> u32 {
        self.samples.iter().copied().min().unwrap_or(0)
    }

    pub fn max(&self) -> u32 {
        self.samples.iter().copied().max().unwrap_or(0)
    }

    /// Jitter: a diferenca media entre leituras seguidas (como na RFC 3550), nao max - min,
    /// que um unico pico deixava alto por 30 segundos.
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

    /// As ultimas `BARS` leituras, da mais antiga para a mais nova.
    pub fn recent(&self) -> impl Iterator<Item = u32> + '_ {
        self.samples.iter().skip(self.samples.len().saturating_sub(BARS)).copied()
    }
}

/// Altura da barra de uma leitura, de 1 px ate `GRAPH_H`.
pub fn bar_height(ms: u32) -> f32 {
    let share = ms.min(GRAPH_FULL_MS) as f32 / GRAPH_FULL_MS as f32;
    (share * GRAPH_H).max(1.0)
}

/// As opcoes que o jogador escolhe em Options > Mods > Fast Ping.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub enabled: bool,
    /// 0 = superior esquerdo, 1 = superior direito, 2 = inferior esquerdo, 3 = inferior direito.
    pub corner: u8,
    pub details: bool,
    pub graph: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { enabled: true, corner: 1, details: true, graph: true }
    }
}

pub fn settings() -> [SettingSpec; 4] {
    [
        SettingSpec::toggle("enabled", "fast_ping.setting.enabled", true)
            .tooltip("fast_ping.setting.enabled.tooltip"),
        SettingSpec::range("corner", "fast_ping.setting.corner", 0.0, 3.0, 1.0, 1.0)
            .tooltip("fast_ping.setting.corner.tooltip"),
        SettingSpec::toggle("details", "fast_ping.setting.details", true)
            .tooltip("fast_ping.setting.details.tooltip"),
        SettingSpec::toggle("graph", "fast_ping.setting.graph", true)
            .tooltip("fast_ping.setting.graph.tooltip"),
    ]
}

/// Onde a caixa `w` x `h` fica na tela `sw` x `sh`.
pub fn place(corner: u8, sw: f32, sh: f32, w: f32, h: f32) -> [f32; 2] {
    const M: f32 = 2.0;
    // No canto superior direito ficam os icones de efeitos de pocao: desce um pouco.
    let top_right_y = 14.0;
    match corner {
        0 => [M, M],
        2 => [M, sh - h - M],
        3 => [sw - w - M, sh - h - M],
        _ => [sw - w - M, top_right_y],
    }
}

#[derive(Default)]
struct State {
    ticks: u32,
    history: History,
    options: Options,
}

#[derive(Default)]
struct FastPing {
    // Nunca segurado durante uma chamada ao host: ela pode disparar outro hook deste mod.
    state: Mutex<State>,
}

impl FastPing {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn read_options(host: &dyn ClientHost) -> Options {
    let d = Options::default();
    Options {
        enabled: host.setting_bool("enabled").unwrap_or(d.enabled),
        corner: (host.setting_f64("corner").unwrap_or(d.corner as f64).round() as i64).clamp(0, 3)
            as u8,
        details: host.setting_bool("details").unwrap_or(d.details),
        graph: host.setting_bool("graph").unwrap_or(d.graph),
    }
}

#[mod_api::horizon_mod]
impl Hooks for FastPing {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        for setting in settings() {
            // So uma especificacao malformada e recusada, e o teste confere todas.
            let _ = r.register_setting(setting);
        }
    }

    // 20 vezes por segundo, ate com um menu aberto: le as opcoes e amostra o ping.
    fn client_tick_post(&self, host: &mut dyn ClientHost, _: &mut ClientTickPostEvent) {
        let options = read_options(host);
        let latency = host.client_session().client_latency();
        let mut st = self.state();
        st.options = options;
        match latency {
            // Fora de um mundo: nao mistura leituras de servidores diferentes.
            None => {
                st.history.clear();
                st.ticks = 0;
            }
            Some(ms) => {
                if st.history.is_empty() || st.ticks % SAMPLE_EVERY_TICKS == 0 {
                    st.history.push(ms);
                }
                st.ticks = st.ticks.wrapping_add(1);
            }
        }
    }

    fn gui_render_post(&self, host: &dyn ClientHost, event: &mut GuiRenderPostEvent<'_>) {
        // F1 esconde o ping junto com o resto da tela.
        if event.gui_hidden {
            return;
        }
        let session = host.client_session();
        let latency = session.client_latency();
        // Fora de um mundo (menu inicial) nao ha nada para mostrar. Dentro de um servidor que
        // nao lista voce no Tab, `client_latency` vem vazio: mostra "--" em vez de sumir.
        if latency.is_none() && session.client_server().is_none() {
            return;
        }

        let st = self.state();
        let o = st.options;
        if !o.enabled {
            return;
        }

        let (head, head_color) = match latency {
            Some(ms) => (format!("Ping: {ms} ms"), color_for(ms)),
            None => ("Ping: -- ms".to_string(), 0xFFAAAAAA),
        };
        let detail = if !o.details {
            None
        } else if latency.is_none() {
            Some("o servidor nao informa o ping".to_string())
        } else if st.history.is_empty() {
            None
        } else {
            Some(format!(
                "med {}  min {}  max {}  jit {}",
                st.history.avg(),
                st.history.min(),
                st.history.max(),
                st.history.jitter()
            ))
        };
        let bars: Vec<u32> = if o.graph { st.history.recent().collect() } else { Vec::new() };
        drop(st);

        let batch = &mut event.batch;
        let mut w = batch.text_width(&head);
        let mut h = 12.0;
        if let Some(d) = &detail {
            w = w.max(batch.text_width(d));
            h += 10.0;
        }
        if !bars.is_empty() {
            w = w.max(BARS as f32 * BAR_W);
            h += GRAPH_H + 2.0;
        }
        w += 6.0;

        let [sw, sh] = batch.size();
        let [x, y] = place(o.corner, sw, sh, w, h);

        batch.fill([x, y, w, h], 0x78000000);
        batch.text(&head, [x + 3.0, y + 2.0], head_color, true);
        let mut row = y + 12.0;
        if let Some(d) = &detail {
            batch.text(d, [x + 3.0, row], 0xFFCCCCCC, false);
            row += 10.0;
        }
        if !bars.is_empty() {
            let base = row + GRAPH_H;
            // As barras novas ficam na direita, como num grafico de tempo.
            let first_x = x + 3.0 + (BARS - bars.len()) as f32 * BAR_W;
            for (i, &v) in bars.iter().enumerate() {
                let bh = bar_height(v);
                batch.fill([first_x + i as f32 * BAR_W, base - bh, BAR_W - 0.5, bh], color_for(v));
            }
        }
    }
}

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
    fn every_setting_is_one_the_game_takes() {
        for setting in settings() {
            assert_eq!(setting.check(), Ok(()), "{}", setting.key);
        }
    }

    #[test]
    fn colors_follow_the_quality() {
        assert_eq!(color_for(0), 0xFF55FF55);
        assert_eq!(color_for(59), 0xFF55FF55);
        assert_eq!(color_for(60), 0xFFFFFF55);
        assert_eq!(color_for(150), 0xFFFFAA00);
        assert_eq!(color_for(900), 0xFFFF5555);
    }

    #[test]
    fn stats_of_an_empty_history_are_zero() {
        let h = History::default();
        assert!(h.is_empty());
        assert_eq!((h.avg(), h.min(), h.max(), h.jitter()), (0, 0, 0, 0));
    }

    #[test]
    fn stats_of_some_readings() {
        let h = history(&[40, 50, 30, 60]);
        assert_eq!((h.avg(), h.min(), h.max()), (45, 30, 60));
        // |50-40| + |30-50| + |60-30| = 60, em 3 pares.
        assert_eq!(h.jitter(), 20);
    }

    #[test]
    fn one_spike_does_not_pin_the_jitter() {
        let mut values = vec![40; 20];
        values[3] = 400;
        // Dois saltos de 360 em 19 pares, nao max - min = 360.
        assert_eq!(history(&values).jitter(), 720 / 19);
    }

    #[test]
    fn keeps_only_the_last_samples() {
        let mut h = History::default();
        for i in 0..(SAMPLES as u32 + 10) {
            h.push(i);
        }
        assert_eq!(h.min(), 10);
        assert_eq!(h.recent().count(), BARS);
        assert_eq!(h.recent().last(), Some(SAMPLES as u32 + 9));
    }

    #[test]
    fn bars_stay_inside_the_graph() {
        assert_eq!(bar_height(0), 1.0);
        assert_eq!(bar_height(GRAPH_FULL_MS), GRAPH_H);
        assert_eq!(bar_height(5000), GRAPH_H);
    }

    #[test]
    fn the_box_stays_on_the_screen_in_every_corner() {
        let (sw, sh, w, h) = (400.0, 225.0, 80.0, 40.0);
        for corner in 0..=3 {
            let [x, y] = place(corner, sw, sh, w, h);
            assert!(x >= 0.0 && y >= 0.0 && x + w <= sw && y + h <= sh, "corner {corner}");
        }
        assert_eq!(place(0, sw, sh, w, h), [2.0, 2.0]);
        assert_eq!(place(9, sw, sh, w, h), place(1, sw, sh, w, h));
    }
}
