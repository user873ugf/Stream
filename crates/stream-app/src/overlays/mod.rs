//! Avisos por cima da tela, como os do Discord: quem está assistindo, o que acabou de acontecer
//! e o estado da transmissão.
//!
//! São janelas transparentes do próprio Stream, sempre por cima, que deixam o clique passar.
//! Nada é colocado dentro de outro programa, então jogo nenhum vê algo estranho; em troca, um
//! jogo em tela cheia exclusiva pode ficar na frente.
//!
//! No Windows, no macOS e no X11 são janelas do egui. No Wayland, `wayland` pede uma camada
//! ao compositor (Hyprland, Sway e KDE têm; o GNOME não).

#[cfg(target_os = "linux")]
mod wayland;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, Painter, Pos2, Rect, Vec2, ViewportBuilder, ViewportCommand, ViewportId, pos2,
    vec2,
};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use stream_net::Acontecimento;
use stream_tema::{Cor, Fonte};

use crate::assistir::{Assistir, area_util_do_monitor};
use crate::medidas::travar;
use crate::perfil::{self, Canto, Overlay};
use crate::textos::{T, t, tf};
use crate::transmissor::{Novidade, Transmissor};
use crate::visual::icones::{self, Icone};
use crate::visual::{Visual, cor, trabalho};

/// Título das janelas; serve também para escondê-las da captura no Windows.
const TITULO: &str = "Stream overlay";
/// Distância da borda da tela.
const MARGEM: f32 = 16.0;
/// Avisos guardados ao mesmo tempo.
const MAXIMO_DE_AVISOS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Qual {
    Quem,
    Avisos,
    Estado,
}

impl Qual {
    pub const TODOS: [Qual; 3] = [Qual::Quem, Qual::Avisos, Qual::Estado];

    pub fn configuracao(self, o: &perfil::Overlays) -> &Overlay {
        match self {
            Qual::Quem => &o.quem,
            Qual::Avisos => &o.avisos,
            Qual::Estado => &o.estado,
        }
    }

    pub fn configuracao_mut(self, o: &mut perfil::Overlays) -> &mut Overlay {
        match self {
            Qual::Quem => &mut o.quem,
            Qual::Avisos => &mut o.avisos,
            Qual::Estado => &mut o.estado,
        }
    }

    pub const fn nome(self) -> T {
        match self {
            Qual::Quem => T::QuemAssiste,
            Qual::Avisos => T::OverlayAvisos,
            Qual::Estado => T::OverlayEstado,
        }
    }
}

/// Um overlay pronto para desenhar.
#[derive(Debug, Clone, PartialEq)]
pub struct Quadro {
    pub linhas: Vec<(Icone, String, Color32)>,
    fonte: Fonte,
    tamanho: f32,
    fundo: Color32,
    pub canto: Canto,
}

impl Quadro {
    pub fn novo(o: &Overlay, linhas: Vec<(Icone, String, Option<Color32>)>, v: &Visual) -> Self {
        let mut fonte = v.e.text.clone();
        if !o.fonte.is_empty() {
            fonte.familia = o.fonte.clone();
        }
        let texto = Cor::ler(&o.cor_do_texto).map_or(v.texto(), cor);
        let mut fundo = Cor::ler(&o.cor_do_fundo).unwrap_or(v.painel());
        fundo.0[3] = (u16::from(o.opacidade.min(100)) * 255 / 100) as u8;
        Self {
            linhas: linhas
                .into_iter()
                .map(|(i, t, c)| (i, t, c.unwrap_or(texto)))
                .collect(),
            fonte,
            tamanho: f32::from(o.tamanho.clamp(10, 32)),
            fundo: cor(fundo),
            canto: o.canto,
        }
    }

    fn altura_da_linha(&self) -> f32 {
        (self.tamanho * 1.6).round()
    }

    fn galera(&self, p: &Painter, texto: &str, c: Color32) -> Arc<egui::Galley> {
        let mut job = trabalho(texto, &self.fonte, self.tamanho, c);
        job.wrap = egui::text::TextWrapping::truncate_at_width(self.tamanho * 24.0);
        p.layout_job(job)
    }

    /// Tamanho que o overlay ocupa.
    pub fn medir(&self, p: &Painter) -> Vec2 {
        let largura = self
            .linhas
            .iter()
            .map(|(_, t, c)| self.galera(p, t, *c).size().x)
            .fold(0.0, f32::max);
        vec2(
            largura + self.tamanho * 1.5 + 24.0,
            self.altura_da_linha() * self.linhas.len() as f32 + 14.0,
        )
        .ceil()
    }

    pub fn pintar(&self, p: &Painter, area: Rect) {
        p.rect_filled(area, 10, self.fundo);
        for (i, (icone, texto, c)) in self.linhas.iter().enumerate() {
            let y = area.top() + 7.0 + self.altura_da_linha() * (i as f32 + 0.5);
            let lado = self.tamanho * 1.1;
            icones::desenhar(
                p,
                Rect::from_center_size(pos2(area.left() + 12.0 + lado / 2.0, y), Vec2::splat(lado)),
                *icone,
                *c,
            );
            let galera = self.galera(p, texto, *c);
            p.galley(
                pos2(
                    area.left() + 12.0 + self.tamanho * 1.5,
                    y - galera.size().y / 2.0,
                ),
                galera,
                *c,
            );
        }
    }
}

/// Onde fica um overlay de `tamanho` num canto de `area`.
pub fn posicao(canto: Canto, area: Rect, tamanho: Vec2, margem: f32) -> Pos2 {
    let (x, y) = match canto {
        Canto::CimaEsquerda => (0.0, 0.0),
        Canto::CimaMeio => (0.5, 0.0),
        Canto::CimaDireita => (1.0, 0.0),
        Canto::BaixoEsquerda => (0.0, 1.0),
        Canto::BaixoMeio => (0.5, 1.0),
        Canto::BaixoDireita => (1.0, 1.0),
    };
    let sobra = area.size() - tamanho - Vec2::splat(margem * 2.0);
    area.min + Vec2::splat(margem) + sobra * vec2(x, y)
}

/// O texto de um acontecimento.
fn texto_da_novidade(n: &Novidade) -> (Icone, String) {
    match n {
        Novidade::Inicio => (Icone::Antena, t(T::SomInicio).into()),
        Novidade::Fim => (Icone::Parar, t(T::SomFim).into()),
        Novidade::Sala(a) => match a {
            Acontecimento::Pedido(Some(nome)) => {
                (Icone::Sino, tf(T::QuerAssistir, &[("nome", nome)]))
            }
            Acontecimento::Pedido(None) => (Icone::Sino, t(T::SomPedido).into()),
            Acontecimento::Aceito => (Icone::Certo, t(T::SomAceito).into()),
            Acontecimento::Entrou(nome) => (Icone::Pessoa, tf(T::EntrouNome, &[("nome", nome)])),
            Acontecimento::Saiu(nome) => (Icone::Voltar, tf(T::SaiuNome, &[("nome", nome)])),
        },
    }
}

pub struct Overlays {
    /// Escondidos pelo atalho ou pelo ícone da barra, até a pessoa mostrar de novo.
    pub escondidos: bool,
    wayland: bool,
    /// O compositor não tem camadas (GNOME).
    #[cfg(target_os = "linux")]
    camada: Option<wayland::Camada>,
    #[cfg(target_os = "linux")]
    sem_camada: bool,
    avisos: Vec<(Icone, String, Instant)>,
    /// O que cada overlay mostrou por último e quando mudou, para os que somem sozinhos.
    mudou: [(Vec<String>, Instant); 3],
    /// Os quadros de agora, divididos com as janelas do egui.
    quadros: [Arc<Mutex<Option<Quadro>>>; 3],
    abertas: [bool; 3],
    area: Option<Rect>,
    atalho: Option<GlobalHotKeyManager>,
    atalho_tentado: bool,
    apertou: Arc<AtomicBool>,
    escondeu_da_captura: Option<Instant>,
}

impl Overlays {
    pub fn novo(ctx: &egui::Context, wayland: bool) -> Self {
        let apertou = Arc::new(AtomicBool::new(false));
        let (a, ctx) = (Arc::clone(&apertou), ctx.clone());
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state() == HotKeyState::Pressed {
                a.store(true, Ordering::Release);
                ctx.request_repaint();
            }
        }));
        let agora = Instant::now();
        Self {
            escondidos: false,
            wayland,
            #[cfg(target_os = "linux")]
            camada: None,
            #[cfg(target_os = "linux")]
            sem_camada: false,
            avisos: Vec::new(),
            mudou: std::array::from_fn(|_| (Vec::new(), agora)),
            quadros: std::array::from_fn(|_| Arc::default()),
            abertas: [false; 3],
            area: None,
            atalho: None,
            atalho_tentado: false,
            apertou,
            escondeu_da_captura: None,
        }
    }

    /// Este sistema não tem como pôr janelas por cima das outras.
    pub fn sem_suporte(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.sem_camada
        }
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// O atalho geral não existe aqui (no Wayland só o ícone da barra esconde).
    pub fn sem_atalho(&self) -> bool {
        self.wayland || (self.atalho_tentado && self.atalho.is_none())
    }

    pub fn contar(&mut self, n: &Novidade) {
        let (icone, texto) = texto_da_novidade(n);
        self.avisos.push((icone, texto, Instant::now()));
        if self.avisos.len() > MAXIMO_DE_AVISOS {
            self.avisos.remove(0);
        }
    }

    fn cuidar_do_atalho(&mut self, ligado: bool) {
        if self.wayland {
            return;
        }
        if !ligado {
            self.atalho = None;
            self.atalho_tentado = false;
        } else if !self.atalho_tentado {
            self.atalho_tentado = true;
            let teclas = HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyO);
            // Outro programa pode já ter o atalho: aí fica só o ícone da barra.
            self.atalho = GlobalHotKeyManager::new()
                .ok()
                .filter(|m| m.register(teclas).is_ok());
        }
        if self.apertou.swap(false, Ordering::AcqRel) {
            self.escondidos = !self.escondidos;
        }
    }

    /// Decide o que cada overlay mostra. Roda também com a janela minimizada.
    pub fn cuidar(
        &mut self,
        ctx: &egui::Context,
        config: &perfil::Overlays,
        motor: &Transmissor,
        assistir: &Assistir,
        v: &Visual,
    ) {
        let assistindo = assistir.sala();
        let ativo = config.ligados && (motor.ao_vivo() || assistindo.is_some());
        // Os avisos ficam uns segundos depois do fim, para dar tempo de ler "encerrada".
        let validade = Duration::from_secs(u64::from(config.avisos.segundos.clamp(2, 60)));
        self.avisos
            .retain(|(.., quando)| quando.elapsed() < validade);
        self.cuidar_do_atalho(config.ligados && config.atalho && ativo);
        if !config.ligados || (!ativo && self.avisos.is_empty()) {
            self.escondidos &= config.ligados;
        }
        let mut novos: [Option<Quadro>; 3] = [None, None, None];
        if config.ligados && !self.escondidos {
            for (i, qual) in Qual::TODOS.into_iter().enumerate() {
                let o = qual.configuracao(config);
                if !o.ligado {
                    continue;
                }
                let linhas = match qual {
                    Qual::Avisos => self
                        .avisos
                        .iter()
                        .map(|(icone, texto, _)| (*icone, texto.clone(), None))
                        .collect(),
                    _ if !ativo => Vec::new(),
                    Qual::Quem => {
                        let mut nomes = motor.nomes();
                        if let Some((_, pessoas)) = &assistindo {
                            nomes.extend(pessoas.iter().cloned());
                        }
                        nomes
                            .into_iter()
                            .take(12)
                            .map(|n| (Icone::Pessoa, n, None))
                            .collect()
                    }
                    Qual::Estado => estado(motor, assistindo.as_ref(), v),
                };
                if linhas.is_empty() {
                    self.mudou[i].0.clear();
                    continue;
                }
                let textos: Vec<String> = linhas.iter().map(|(_, t, _)| t.clone()).collect();
                let (antes, quando) = &mut self.mudou[i];
                // Os números do estado mudam sempre: só a primeira linha conta como mudança.
                let conta = if qual == Qual::Estado {
                    textos[..1].to_vec()
                } else {
                    textos
                };
                if *antes != conta {
                    *antes = conta;
                    *quando = Instant::now();
                }
                let some = qual != Qual::Avisos
                    && o.segundos > 0
                    && quando.elapsed() > Duration::from_secs(u64::from(o.segundos));
                if !some {
                    novos[i] = Some(Quadro::novo(o, linhas, v));
                }
            }
        }
        if novos.iter().any(Option::is_some) || self.abertas.contains(&true) {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        let mut mudou = false;
        for (atual, novo) in self.quadros.iter().zip(&novos) {
            let mut atual = travar(atual);
            if *atual != *novo {
                atual.clone_from(novo);
                mudou = true;
            }
        }
        if self.wayland {
            #[cfg(target_os = "linux")]
            self.mandar_para_a_camada(mudou, novos.into_iter().flatten().collect());
        } else if mudou {
            // Com a janela principal minimizada, a `ui` (que cria as janelas) não rodaria.
            ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
        }
    }

    #[cfg(target_os = "linux")]
    fn mandar_para_a_camada(&mut self, mudou: bool, quadros: Vec<Quadro>) {
        if self.sem_camada {
            return;
        }
        if self.camada.as_ref().is_some_and(wayland::Camada::morreu) {
            self.camada = None;
            self.sem_camada = true;
            return;
        }
        if quadros.is_empty() && self.camada.is_none() {
            return;
        }
        let nova = self.camada.is_none();
        let camada = self.camada.get_or_insert_with(wayland::Camada::abrir);
        if mudou || nova {
            camada.mostrar(quadros);
        }
    }

    /// Cria ou atualiza as janelas (menos no Wayland). Chamada pela `ui` da janela principal.
    pub fn janela(&mut self, ctx: &egui::Context, config: &perfil::Overlays, _v: &Visual) {
        if self.wayland {
            return;
        }
        // Minimizada, a janela diz que está num lugar que não existe: vale o último monitor bom.
        let (fora, monitor, minimizada) = ctx.input(|i| {
            let v = i.viewport();
            (v.outer_rect, v.monitor_size, v.minimized == Some(true))
        });
        if (!minimizada || self.area.is_none())
            && let Some(area) = area_util_do_monitor(ctx, fora, monitor)
        {
            self.area = Some(area);
        }
        let Some(area) = self.area else { return };
        let mut abriu = false;
        for (i, qual) in Qual::TODOS.into_iter().enumerate() {
            let quadro = Arc::clone(&self.quadros[i]);
            let Some(q) = travar(&quadro).clone() else {
                self.abertas[i] = false;
                continue;
            };
            let p = ctx.debug_painter();
            let tamanho = q.medir(&p);
            // Dois overlays no mesmo canto ficam um embaixo do outro.
            let desvio: f32 = (0..i)
                .filter(|j| {
                    Qual::TODOS[*j].configuracao(config).canto == qual.configuracao(config).canto
                })
                .filter_map(|j| {
                    travar(&self.quadros[j])
                        .as_ref()
                        .map(|q| q.medir(&p).y + 8.0)
                })
                .sum();
            let em = posicao(q.canto, area, tamanho, MARGEM);
            let em = if em.y > area.center().y {
                em - vec2(0.0, desvio)
            } else {
                em + vec2(0.0, desvio)
            };
            abriu |= !self.abertas[i];
            self.abertas[i] = true;
            ctx.show_viewport_deferred(
                ViewportId::from_hash_of(("overlay", i)),
                ViewportBuilder::default()
                    .with_title(TITULO)
                    .with_decorations(false)
                    .with_transparent(true)
                    .with_resizable(false)
                    .with_has_shadow(false)
                    .with_always_on_top()
                    .with_mouse_passthrough(true)
                    .with_active(false)
                    .with_taskbar(false)
                    .with_window_type(egui::X11WindowType::Notification)
                    .with_override_redirect(true)
                    .with_position(em)
                    .with_inner_size(tamanho)
                    .with_min_inner_size(vec2(1.0, 1.0)),
                move |ui, _| {
                    let area = ui.max_rect();
                    if let Some(q) = &*travar(&quadro) {
                        q.pintar(ui.painter(), area);
                    }
                },
            );
            ctx.request_repaint_of(ViewportId::from_hash_of(("overlay", i)));
        }
        // As janelas novas nascem visíveis na captura: esconde logo que existirem.
        if abriu {
            self.escondeu_da_captura = Some(Instant::now());
        }
        if let Some(desde) = self.escondeu_da_captura {
            stream_capture::esconder_janelas_com_titulo(TITULO);
            if desde.elapsed() > Duration::from_secs(2) {
                self.escondeu_da_captura = None;
            }
        }
    }
}

/// As linhas do overlay de estado.
fn estado(
    motor: &Transmissor,
    assistindo: Option<&(String, Vec<String>)>,
    v: &Visual,
) -> Vec<(Icone, String, Option<Color32>)> {
    let mut linhas = Vec::new();
    if motor.ao_vivo() {
        linhas.push(if motor.pausada {
            (Icone::Pausar, t(T::Pausada).into(), Some(v.alerta()))
        } else {
            (Icone::Antena, t(T::AoVivo).into(), Some(v.vivo()))
        });
        if !motor.pausada {
            if motor.atual.is_some() {
                linhas.push((
                    Icone::Tv,
                    format!(
                        "{} · {}",
                        crate::transmitir::nome_da_qualidade(motor.resolucao),
                        tf(
                            T::QuadrosPorSegundo,
                            &[("n", &format!("{:.0}", motor.medida.quadros_por_segundo))]
                        )
                    ),
                    None,
                ));
            } else {
                let texto = match &motor.perdida {
                    Some(nome) => tf(T::FonteFechou, &[("nome", nome)]),
                    None => t(T::ImagemParada).into(),
                };
                linhas.push((Icone::Alerta, texto, Some(v.alerta())));
            }
            linhas.push(if motor.som.is_some() {
                (Icone::Som, t(T::ComSom).into(), None)
            } else {
                (Icone::Mudo, t(T::SemSom).into(), None)
            });
        }
    }
    if let Some((nome, _)) = assistindo {
        linhas.push((Icone::Olho, tf(T::StreamDe, &[("nome", nome)]), None));
    }
    linhas
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn os_cantos_ficam_dentro_da_tela() {
        let area = Rect::from_min_size(pos2(100.0, 0.0), vec2(1000.0, 600.0));
        for canto in [
            Canto::CimaEsquerda,
            Canto::CimaMeio,
            Canto::CimaDireita,
            Canto::BaixoEsquerda,
            Canto::BaixoMeio,
            Canto::BaixoDireita,
        ] {
            let em = Rect::from_min_size(
                posicao(canto, area, vec2(200.0, 50.0), 16.0),
                vec2(200.0, 50.0),
            );
            assert!(area.shrink(15.9).contains_rect(em), "{canto:?} {em:?}");
        }
    }
}
