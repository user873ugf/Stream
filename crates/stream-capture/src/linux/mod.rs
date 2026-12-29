//! Captura de tela no Linux com o GStreamer.
//!
//! - **X11**: os monitores (RandR) e as janelas (`_NET_CLIENT_LIST`) aparecem na lista, como no
//!   Windows, e o `ximagesrc` copia a imagem pela memória compartilhada do X (XShm).
//! - **Wayland**: um programa não pode ver a tela sozinho. A lista tem uma fonte só, "Tela ou
//!   janela", e ao começar o sistema mostra a janela dele para a pessoa escolher o que
//!   compartilhar (portal `org.freedesktop.portal.ScreenCast`). A imagem chega pelo PipeWire
//!   (`pipewiresrc`).
//!
//! Os quadros saem em BGRx na memória do processador; o encoder recebe o buffer do GStreamer
//! (sem cópia) e a prévia recebe uma cópia reduzida em RGBA. O relógio dos quadros é o
//! `CLOCK_MONOTONIC` (o mesmo do som), em unidades de 100 ns.
//!
//! Este módulo não usa `unsafe`: o GStreamer, o x11rb e o portal (D-Bus) têm interfaces seguras.

mod portal;
mod programas;
mod x11;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;

use crate::{
    AoChegarQuadro, AreaDaTela, Borda, ConsumidorGpu, ErroCaptura, Fonte, FonteId, Icone,
    JanelaNaCaptura, Opcoes, Quadro, bgra_para_rgba, tamanho_reduzido,
};

/// Identificador da fonte única do Wayland (quem escolhe é o sistema).
const FONTE_DO_PORTAL: isize = -1;

/// A prévia não precisa de mais que isto (economiza processador em 4K a 60 quadros/s).
const INTERVALO_DA_PREVIA: Duration = Duration::from_millis(33);

/// Um quadro capturado, como o encoder recebe: o buffer BGRx do GStreamer (contado por
/// referência, sem cópia) e a descrição da imagem.
pub struct QuadroGpu<'a> {
    pub buffer: &'a gst::Buffer,
    pub info: &'a gst_video::VideoInfo,
    /// Tamanho útil da imagem (o mesmo do `info`).
    pub largura: u32,
    pub altura: u32,
    /// Momento da captura no `CLOCK_MONOTONIC`, em unidades de 100 ns.
    pub tempo_100ns: i64,
}

/// O GStreamer abre uma vez por processo.
pub fn iniciar_gstreamer() -> Result<(), ErroCaptura> {
    gst::init().map_err(|e| ErroCaptura::Sistema(format!("o GStreamer não abriu: {e}")))
}

/// Sessão gráfica Wayland (onde a captura passa pelo portal)?
pub fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland")
}

fn tem_elemento(nome: &str) -> bool {
    gst::ElementFactory::find(nome).is_some()
}

pub fn suportado() -> bool {
    iniciar_gstreamer().is_ok()
        && if wayland() {
            tem_elemento("pipewiresrc")
        } else {
            std::env::var_os("DISPLAY").is_some() && tem_elemento("ximagesrc")
        }
}

pub fn listar_fontes() -> Result<Vec<Fonte>, ErroCaptura> {
    iniciar_gstreamer()?;
    if wayland() {
        if !tem_elemento("pipewiresrc") {
            return Err(ErroCaptura::Sistema(
                "falta o plugin do PipeWire para o GStreamer (pacote gstreamer1.0-pipewire)".into(),
            ));
        }
        return Ok(vec![Fonte::monitor(
            FONTE_DO_PORTAL,
            String::new(),
            None,
            true,
        )]);
    }
    if std::env::var_os("DISPLAY").is_none() {
        return Err(ErroCaptura::NaoSuportado);
    }
    if !tem_elemento("ximagesrc") {
        return Err(ErroCaptura::Sistema(
            "falta o ximagesrc do GStreamer (pacote gstreamer1.0-plugins-good)".into(),
        ));
    }
    x11::listar()
}

pub fn icone(janela: isize) -> Option<Icone> {
    if wayland() {
        return None;
    }
    x11::icone(janela)
}

/// No Linux não há como tirar uma janela das capturas de tela.
pub fn esconder_da_captura(
    _janela: isize,
    _esconder: bool,
) -> Result<JanelaNaCaptura, ErroCaptura> {
    Ok(JanelaNaCaptura::Visivel)
}

pub fn borda_pode_ser_desligada() -> bool {
    false
}

pub fn area_util_do_monitor(x: i32, y: i32) -> Option<AreaDaTela> {
    if wayland() {
        return None;
    }
    x11::area_do_monitor(x, y)
}

/// O que a thread do GStreamer e a interface dividem.
struct Compartilhado {
    ultimo: Mutex<Option<Quadro>>,
    erro: Mutex<Option<ErroCaptura>>,
    numero: AtomicU64,
    parar: AtomicBool,
}

fn travar<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct CapturaSistema {
    compartilhado: Arc<Compartilhado>,
    pipeline: Arc<Mutex<Option<gst::Pipeline>>>,
    /// Thread que espera o portal (Wayland) e depois abre o pipeline.
    abrindo: Option<JoinHandle<()>>,
    /// Sessão do portal: a captura vale enquanto ela existir.
    portal: Arc<Mutex<Option<portal::Sessao>>>,
    /// Só na captura de uma janela do X11.
    vigia: Mutex<Option<x11::Vigia>>,
}

impl CapturaSistema {
    pub fn iniciar(
        fonte: FonteId,
        opcoes: Opcoes,
        ao_chegar: AoChegarQuadro,
        consumidor: Option<Box<dyn ConsumidorGpu>>,
    ) -> Result<Self, ErroCaptura> {
        iniciar_gstreamer()?;
        let compartilhado = Arc::new(Compartilhado {
            ultimo: Mutex::new(None),
            erro: Mutex::new(None),
            numero: AtomicU64::new(0),
            parar: AtomicBool::new(false),
        });
        let pipeline = Arc::new(Mutex::new(None));
        let portal_sessao = Arc::new(Mutex::new(None));

        if fonte == FonteId::Monitor(FONTE_DO_PORTAL) {
            // O portal mostra uma janela do sistema e espera a pessoa escolher: isso acontece
            // numa thread, para a interface do Stream não travar.
            let (c, p, s) = (
                Arc::clone(&compartilhado),
                Arc::clone(&pipeline),
                Arc::clone(&portal_sessao),
            );
            let abrindo = thread::Builder::new()
                .name("portal".into())
                .spawn(move || {
                    let resultado = portal::abrir(opcoes.mostrar_cursor).and_then(|sessao| {
                        let fonte = gst::ElementFactory::make("pipewiresrc")
                            .property("do-timestamp", true)
                            .build()
                            .map_err(|e| ErroCaptura::Sistema(e.to_string()))?;
                        fonte.set_property_from_str("fd", &sessao.fd().to_string());
                        fonte.set_property("path", sessao.no().to_string());
                        // Repete o último quadro quando a tela fica parada (quem entra no meio
                        // precisa de imagem). Só existe no GStreamer 1.22 ou mais novo.
                        if fonte.find_property("keepalive-time").is_some() {
                            fonte.set_property_from_str("keepalive-time", "500");
                        }
                        *travar(&s) = Some(sessao);
                        if c.parar.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        let novo = montar(fonte, None, opcoes, ao_chegar, consumidor, &c)?;
                        if c.parar.load(Ordering::Relaxed) {
                            // A captura foi fechada enquanto o pipeline abria.
                            let _ = novo.set_state(gst::State::Null);
                        } else {
                            *travar(&p) = Some(novo);
                        }
                        Ok(())
                    });
                    if let Err(e) = resultado {
                        *travar(&c.erro) = Some(e);
                    }
                })
                .map_err(|e| ErroCaptura::Sistema(e.to_string()))?;
            return Ok(Self {
                compartilhado,
                pipeline,
                abrindo: Some(abrindo),
                portal: portal_sessao,
                vigia: Mutex::new(None),
            });
        }

        let fonte_gst = x11::fonte(fonte, opcoes)?;
        let novo = montar(
            fonte_gst,
            Some(60),
            opcoes,
            ao_chegar,
            consumidor,
            &compartilhado,
        )?;
        *travar(&pipeline) = Some(novo);
        Ok(Self {
            compartilhado,
            pipeline,
            abrindo: None,
            portal: portal_sessao,
            vigia: Mutex::new(match fonte {
                FonteId::Janela(janela) => x11::Vigia::nova(janela),
                FonteId::Monitor(_) => None,
            }),
        })
    }

    pub fn ultimo_quadro(&self) -> Option<Quadro> {
        travar(&self.compartilhado.ultimo).take()
    }

    pub fn borda(&self) -> Borda {
        Borda::Mostrando
    }

    pub fn erro(&self) -> Option<ErroCaptura> {
        if let Some(pipeline) = travar(&self.pipeline).as_ref()
            && let Some(bus) = pipeline.bus()
        {
            while let Some(mensagem) = bus.pop() {
                match mensagem.view() {
                    gst::MessageView::Error(e) => {
                        let texto = e.error().to_string();
                        *travar(&self.compartilhado.erro) =
                            Some(if texto.contains("window") || texto.contains("BadWindow") {
                                ErroCaptura::FonteIndisponivel
                            } else {
                                ErroCaptura::Sistema(texto)
                            });
                    }
                    gst::MessageView::Eos(_) => {
                        *travar(&self.compartilhado.erro) = Some(ErroCaptura::FonteIndisponivel);
                    }
                    _ => {}
                }
            }
        }
        if travar(&self.vigia).as_mut().is_some_and(x11::Vigia::fechou) {
            *travar(&self.compartilhado.erro) = Some(ErroCaptura::FonteIndisponivel);
        }
        travar(&self.compartilhado.erro).clone()
    }
}

impl Drop for CapturaSistema {
    fn drop(&mut self) {
        self.compartilhado.parar.store(true, Ordering::Relaxed);
        if let Some(pipeline) = travar(&self.pipeline).take() {
            let _ = pipeline.set_state(gst::State::Null);
        }
        // A thread do portal pode estar esperando a pessoa escolher: ela vê o `parar` quando a
        // escolha terminar e não liga o pipeline (não dá para fechar a janela do sistema daqui).
        if let Some(t) = self.abrindo.take()
            && t.is_finished()
        {
            let _ = t.join();
            if let Some(pipeline) = travar(&self.pipeline).take() {
                let _ = pipeline.set_state(gst::State::Null);
            }
        }
        drop(travar(&self.portal).take());
    }
}

/// Monta e liga: fonte → (taxa de quadros) → conversão para BGRx → appsink.
fn montar(
    fonte: gst::Element,
    quadros_por_segundo: Option<i32>,
    opcoes: Opcoes,
    ao_chegar: AoChegarQuadro,
    consumidor: Option<Box<dyn ConsumidorGpu>>,
    compartilhado: &Arc<Compartilhado>,
) -> Result<gst::Pipeline, ErroCaptura> {
    let erro = |e: &dyn std::fmt::Display| ErroCaptura::Sistema(e.to_string());
    let pipeline = gst::Pipeline::new();
    let mut elementos = vec![fonte];
    if let Some(fps) = quadros_por_segundo {
        let taxa = gst::Caps::builder("video/x-raw")
            .field("framerate", gst::Fraction::new(fps, 1))
            .build();
        elementos.push(
            gst::ElementFactory::make("capsfilter")
                .property("caps", taxa)
                .build()
                .map_err(|e| erro(&e))?,
        );
    }
    let conversor = gst::ElementFactory::make("videoconvert")
        .build()
        .map_err(|e| erro(&e))?;
    if conversor.find_property("n-threads").is_some() {
        conversor.set_property("n-threads", 0u32);
    }
    elementos.push(conversor);
    let caps = gst::Caps::builder("video/x-raw")
        .field("format", "BGRx")
        .build();
    let saida = gst_app::AppSink::builder()
        .caps(&caps)
        .sync(false)
        .max_buffers(2)
        .drop(true)
        .build();
    for e in &elementos {
        pipeline.add(e).map_err(|e| erro(&e))?;
    }
    pipeline.add(&saida).map_err(|e| erro(&e))?;
    let mut ligar: Vec<&gst::Element> = elementos.iter().collect();
    ligar.push(saida.upcast_ref());
    gst::Element::link_many(ligar).map_err(|e| erro(&e))?;

    let mut entrega = Entrega {
        consumidor,
        ao_chegar,
        compartilhado: Arc::clone(compartilhado),
        lado_maximo: opcoes.lado_maximo,
        info: None,
        ultima_previa: None,
    };
    saida.set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |sink| {
                let amostra = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                entrega.quadro(sink, &amostra);
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );
    pipeline.set_state(gst::State::Playing).map_err(|_| {
        // O motivo de verdade vem no barramento.
        let detalhe = pipeline
            .bus()
            .and_then(|b| b.pop_filtered(&[gst::MessageType::Error]))
            .and_then(|m| match m.view() {
                gst::MessageView::Error(e) => Some(e.error().to_string()),
                _ => None,
            })
            .unwrap_or_else(|| "o GStreamer não começou a capturar".into());
        ErroCaptura::Sistema(detalhe)
    })?;
    Ok(pipeline)
}

/// Entrega cada quadro ao encoder e, de vez em quando, à prévia.
struct Entrega {
    consumidor: Option<Box<dyn ConsumidorGpu>>,
    ao_chegar: AoChegarQuadro,
    compartilhado: Arc<Compartilhado>,
    lado_maximo: u32,
    info: Option<gst_video::VideoInfo>,
    ultima_previa: Option<Instant>,
}

impl Entrega {
    fn quadro(&mut self, sink: &gst_app::AppSink, amostra: &gst::Sample) {
        let (Some(buffer), Some(caps)) = (amostra.buffer_owned(), amostra.caps()) else {
            return;
        };
        if self
            .info
            .as_ref()
            .is_none_or(|i| i.to_caps().ok().as_deref() != Some(caps))
        {
            self.info = gst_video::VideoInfo::from_caps(caps).ok();
        }
        let Some(info) = &self.info else {
            return;
        };
        let numero = self.compartilhado.numero.fetch_add(1, Ordering::Relaxed) + 1;
        let tempo_100ns = tempo_no_relogio(sink.upcast_ref(), &buffer);

        if let Some(consumidor) = &mut self.consumidor {
            consumidor.quadro(&QuadroGpu {
                buffer: &buffer,
                info,
                largura: info.width(),
                altura: info.height(),
                tempo_100ns,
            });
        }

        let agora = Instant::now();
        if self
            .ultima_previa
            .is_some_and(|t| agora.duration_since(t) < INTERVALO_DA_PREVIA)
        {
            return;
        }
        // Se a interface estiver lendo a prévia agora, pula este quadro.
        let Ok(mut ultimo) = self.compartilhado.ultimo.try_lock() else {
            return;
        };
        let Ok(mapa) = buffer.map_readable() else {
            return;
        };
        let (largura, altura) = (info.width(), info.height());
        let (l, a, passo) = tamanho_reduzido(largura, altura, self.lado_maximo);
        let rgba = bgra_para_rgba(
            mapa.as_slice(),
            largura,
            altura,
            info.stride()[0] as usize,
            passo,
        );
        *ultimo = Some(Quadro {
            largura: l,
            altura: a,
            rgba,
            largura_original: largura,
            altura_original: altura,
            numero,
        });
        drop(ultimo);
        self.ultima_previa = Some(agora);
        (self.ao_chegar)();
    }
}

/// Momento do buffer no relógio do pipeline (o `CLOCK_MONOTONIC` do sistema), em 100 ns.
/// Sem marca de tempo, usa o agora.
pub fn tempo_no_relogio(elemento: &gst::Element, buffer: &gst::BufferRef) -> i64 {
    match (elemento.base_time(), buffer.pts()) {
        (Some(base), Some(pts)) => ((base + pts).nseconds() / 100) as i64,
        _ => agora_100ns(),
    }
}

/// Agora no `CLOCK_MONOTONIC`, em 100 ns (o relógio do sistema do GStreamer usa o mesmo).
pub fn agora_100ns() -> i64 {
    (gst::SystemClock::obtain().time().nseconds() / 100) as i64
}
