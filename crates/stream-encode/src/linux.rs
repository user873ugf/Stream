//! Codificação no Linux com o GStreamer.
//!
//! Cada codec tem uma lista de encoders, do melhor para o pior: primeiro os da placa de vídeo
//! (VA-API para Intel e AMD, NVENC para NVIDIA), depois, só no H.264, o x264 ou o OpenH264 no
//! processador. O primeiro que abrir fica; se um da placa falhar ao começar, tenta o próximo.
//!
//! Caminho de cada quadro: buffer BGRx da captura → `appsrc` → conversão para NV12 e tamanho de
//! envio com faixas pretas (`vapostproc` na placa quando o encoder é VA-API; senão
//! `videoconvert`/`videoscale` no processador) → encoder → parser (H.264/HEVC em Annex B com
//! SPS/PPS em cada quadro-chave; AV1 em OBUs com tamanho) → `appsink`.
//!
//! Sem `unsafe`: o GStreamer tem interface segura em Rust.

use std::path::Path;
use std::sync::{Arc, Mutex};

use gstreamer as gst;
use gstreamer::glib;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use stream_capture::{ConsumidorGpu, QuadroGpu};

use crate::{
    CodecDeVideo, Config, Destino, ErroGravacao, Pacote, Painel, bitrate_para, tamanho_de_envio,
};

type Resultado<T> = Result<T, String>;

/// Um encoder do GStreamer e o nome para mostrar.
struct Candidato {
    elemento: &'static str,
    nome: &'static str,
}

/// Encoder da placa de vídeo.
const fn placa(elemento: &'static str, nome: &'static str) -> Candidato {
    Candidato { elemento, nome }
}

/// Encoder no processador (só H.264).
const fn processador(elemento: &'static str, nome: &'static str) -> Candidato {
    Candidato { elemento, nome }
}

/// Encoders de cada codec, do melhor para o pior. HEVC e AV1 só na placa de vídeo: no
/// processador eles não dão conta de transmitir ao vivo em alta resolução.
fn candidatos(codec: CodecDeVideo) -> &'static [Candidato] {
    let software = std::env::var_os("STREAM_TESTE_SOFTWARE").is_some();
    match codec {
        CodecDeVideo::H264 => H264,
        CodecDeVideo::H265 if software => H265_TESTE,
        CodecDeVideo::H265 => H265,
        CodecDeVideo::Av1 if software => AV1_TESTE,
        CodecDeVideo::Av1 => AV1,
    }
}

/// Só para testar HEVC e AV1 num PC sem placa de vídeo (`STREAM_TESTE_SOFTWARE=1`): os
/// encoders no processador, lentos demais para uso de verdade.
const H265_TESTE: &[Candidato] = &[processador("x265enc", "x265 (teste no processador)")];
const AV1_TESTE: &[Candidato] = &[processador("svtav1enc", "SVT-AV1 (teste no processador)")];

const H264: &[Candidato] = &[
    placa("vah264enc", "VA-API H.264"),
    placa("vah264lpenc", "VA-API H.264 (baixo consumo)"),
    placa("nvcudah264enc", "NVIDIA NVENC H.264"),
    placa("nvh264enc", "NVIDIA NVENC H.264"),
    placa("vaapih264enc", "VA-API H.264"),
    processador("x264enc", "x264 (no processador)"),
    processador("openh264enc", "OpenH264 (no processador)"),
];

const H265: &[Candidato] = &[
    placa("vah265enc", "VA-API HEVC"),
    placa("vah265lpenc", "VA-API HEVC (baixo consumo)"),
    placa("nvcudah265enc", "NVIDIA NVENC HEVC"),
    placa("nvh265enc", "NVIDIA NVENC HEVC"),
    placa("vaapih265enc", "VA-API HEVC"),
];

const AV1: &[Candidato] = &[
    placa("vaav1enc", "VA-API AV1"),
    placa("vaav1lpenc", "VA-API AV1 (baixo consumo)"),
    placa("nvcudaav1enc", "NVIDIA NVENC AV1"),
    placa("nvav1enc", "NVIDIA NVENC AV1"),
];

fn existe(elemento: &str) -> bool {
    gst::ElementFactory::find(elemento).is_some()
}

/// Os plugins de VA-API e NVENC só registram os encoders que a placa de verdade tem.
pub fn codecs_suportados() -> Vec<CodecDeVideo> {
    if gst::init().is_err() {
        return Vec::new();
    }
    CodecDeVideo::PREFERENCIA
        .into_iter()
        .filter(|&c| candidatos(c).iter().any(|e| existe(e.elemento)))
        .collect()
}

/// Muda uma propriedade se o elemento tiver e o valor servir (cada encoder tem nomes e
/// unidades próprios); senão não faz nada.
fn opcao(elemento: &gst::Element, nome: &str, valor: &str) -> bool {
    let Some(especificacao) = elemento.find_property(nome) else {
        return false;
    };
    match <glib::Value as GstValueExt>::deserialize(valor, especificacao.value_type()) {
        Ok(v) => {
            elemento.set_property_from_value(nome, &v);
            true
        }
        Err(_) => false,
    }
}

/// Muda a taxa de bits, também com o encoder em uso.
fn definir_bitrate(elemento: &gst::Element, candidato: &Candidato, bitrate: u32) {
    let kbps = (bitrate / 1000).to_string();
    match candidato.elemento {
        "svtav1enc" => opcao(elemento, "target-bitrate", &kbps),
        "openh264enc" => opcao(elemento, "bitrate", &bitrate.to_string()),
        _ => opcao(elemento, "bitrate", &kbps),
    };
}

/// Taxa constante, sem quadros B, um quadro-chave a cada 2 s e o modo mais rápido de cada encoder.
fn configurar(elemento: &gst::Element, candidato: &Candidato, bitrate: u32, fps: u32) {
    definir_bitrate(elemento, candidato, bitrate);
    let gop = (fps * 2).to_string();
    match candidato.elemento {
        "x264enc" => {
            opcao(elemento, "tune", "zerolatency");
            opcao(elemento, "speed-preset", "superfast");
            opcao(elemento, "key-int-max", &gop);
            opcao(elemento, "threads", "0");
        }
        "x265enc" => {
            opcao(elemento, "tune", "zerolatency");
            opcao(elemento, "speed-preset", "ultrafast");
            opcao(elemento, "key-int-max", &gop);
        }
        "svtav1enc" => {
            opcao(elemento, "preset", "12");
            opcao(elemento, "intra-period-length", &gop);
        }
        "openh264enc" => {
            opcao(elemento, "gop-size", &gop);
            opcao(elemento, "complexity", "low");
            opcao(elemento, "rate-control", "bitrate");
            opcao(elemento, "usage-type", "screen");
        }
        _ => {
            if !opcao(elemento, "rate-control", "cbr") {
                opcao(elemento, "rc-mode", "cbr");
            }
            for nome in ["key-int-max", "gop-size", "keyframe-period"] {
                opcao(elemento, nome, &gop);
            }
            for nome in ["b-frames", "bframes", "max-bframes"] {
                opcao(elemento, nome, "0");
            }
            // VA-API: 1 = melhor qualidade, 7 = mais rápido.
            opcao(elemento, "target-usage", "6");
            // NVENC: o antigo usa "low-latency-hq"; o novo (nvcuda*) usa preset + tune.
            if !opcao(elemento, "preset", "low-latency-hq") {
                opcao(elemento, "preset", "p4");
            }
            if !opcao(elemento, "tune", "ultra-low-latency") {
                opcao(elemento, "tune", "low-latency");
            }
            opcao(elemento, "zerolatency", "true");
        }
    }
}

fn parser_e_caps(codec: CodecDeVideo) -> (&'static str, gst::Caps) {
    match codec {
        CodecDeVideo::H264 => (
            "h264parse",
            gst::Caps::builder("video/x-h264")
                .field("stream-format", "byte-stream")
                .field("alignment", "au")
                .build(),
        ),
        CodecDeVideo::H265 => (
            "h265parse",
            gst::Caps::builder("video/x-h265")
                .field("stream-format", "byte-stream")
                .field("alignment", "au")
                .build(),
        ),
        CodecDeVideo::Av1 => (
            "av1parse",
            gst::Caps::builder("video/x-av1")
                .field("stream-format", "obu-stream")
                .field("alignment", "tu")
                .build(),
        ),
    }
}

fn fazer(nome: &str) -> Resultado<gst::Element> {
    gst::ElementFactory::make(nome)
        .build()
        .map_err(|_| format!("falta o elemento {nome} do GStreamer"))
}

// ---------------------------------------------------------------- codificador

pub struct Codificador {
    config: Config,
    destino: Arc<Mutex<Destino>>,
    painel: Painel,
    motor: Option<Motor>,
    /// Próximo encoder da lista a tentar.
    proximo: usize,
    desistiu: bool,
}

impl Codificador {
    pub fn novo(config: Config, destino: Destino, painel: Painel) -> Self {
        Self {
            config,
            destino: Arc::new(Mutex::new(destino)),
            painel,
            motor: None,
            proximo: 0,
            desistiu: false,
        }
    }

    fn falhar(&mut self, erro: String) {
        self.motor = None;
        self.desistiu = true;
        self.painel.alterar(|e| e.erro = Some(erro));
    }

    /// Abre o próximo encoder da lista que existir.
    fn abrir(&mut self, quadro: &QuadroGpu<'_>) -> Resultado<()> {
        gst::init().map_err(|e| format!("o GStreamer não abriu: {e}"))?;
        let lista = candidatos(self.config.codec);
        let mut ultimo_erro = None;
        while self.proximo < lista.len() {
            let candidato = &lista[self.proximo];
            self.proximo += 1;
            if !existe(candidato.elemento) {
                continue;
            }
            match Motor::abrir(
                quadro,
                self.config,
                candidato,
                Arc::clone(&self.destino),
                self.painel.clone(),
            ) {
                Ok(motor) => {
                    self.motor = Some(motor);
                    return Ok(());
                }
                Err(e) => ultimo_erro = Some(format!("{}: {e}", candidato.nome)),
            }
        }
        Err(ultimo_erro.unwrap_or_else(|| {
            format!(
                "nenhum encoder {} disponível (instale os plugins do GStreamer: \
                 gstreamer1.0-plugins-bad e gstreamer1.0-plugins-ugly, ou o driver VA-API)",
                self.config.codec.nome()
            )
        }))
    }
}

impl ConsumidorGpu for Codificador {
    fn quadro(&mut self, quadro: &QuadroGpu<'_>) {
        if self.desistiu {
            return;
        }
        // O encoder da placa pode falhar só depois de receber os primeiros quadros (driver sem
        // suporte ao tamanho, por exemplo): nesse caso tenta o próximo da lista.
        if let Some(motor) = &self.motor
            && let Some(erro) = motor.erro()
        {
            if motor.produziu() {
                return self.falhar(erro);
            }
            self.motor = None;
            self.painel.alterar(|e| e.erro = Some(erro));
        }
        if self.motor.is_none()
            && let Err(e) = self.abrir(quadro)
        {
            return self.falhar(e);
        }
        if let Some(motor) = &mut self.motor {
            motor.enviar(quadro);
        }
    }
}

struct Motor {
    pipeline: gst::Pipeline,
    entrada: gst_app::AppSrc,
    encoder: gst::Element,
    candidato: &'static Candidato,
    /// Taxa ideal para o tamanho e taxa em uso.
    ideal: u32,
    bitrate: u32,
    painel: Painel,
    /// Formato de entrada atual (a captura pode mudar de tamanho).
    caps: gst::Caps,
    /// Bytes de dois quadros: mais que isso esperando no appsrc é atraso.
    limite_da_fila: u64,
    /// Tempo do primeiro quadro: os tempos no pipeline contam a partir dele.
    inicio: i64,
    duracao: gst::ClockTime,
}

impl Motor {
    fn abrir(
        quadro: &QuadroGpu<'_>,
        config: Config,
        candidato: &'static Candidato,
        destino: Arc<Mutex<Destino>>,
        painel: Painel,
    ) -> Resultado<Motor> {
        let fps = config.quadros_por_segundo.max(1);
        let (largura, altura) =
            tamanho_de_envio(quadro.largura, quadro.altura, config.resolucao.caixa());
        let ideal = bitrate_para(largura, altura, fps);
        let bitrate = painel.bitrate(ideal);
        let caps = caps_de_entrada(quadro.info, fps)?;

        let pipeline = gst::Pipeline::new();
        let entrada = gst_app::AppSrc::builder()
            .caps(&caps)
            .format(gst::Format::Time)
            .is_live(true)
            .do_timestamp(false)
            .build();
        // Se o encoder atrasar, o quadro mais velho da fila é jogado fora (nunca segura a captura).
        let fila = gst::ElementFactory::make("queue")
            .property("max-size-buffers", 2u32)
            .property("max-size-bytes", 0u32)
            .property("max-size-time", 0u64)
            .build()
            .map_err(|e| e.to_string())?;
        fila.set_property_from_str("leaky", "downstream");

        let usa_va =
            candidato.elemento.starts_with("va") && !candidato.elemento.starts_with("vaapi");
        let mut conversao: Vec<gst::Element> = Vec::new();
        let caps_nv12 = if usa_va && existe("vapostproc") {
            let pos = fazer("vapostproc")?;
            opcao(&pos, "add-borders", "true");
            conversao.push(pos);
            gst::Caps::builder("video/x-raw")
                .features(["memory:VAMemory"])
                .field("format", "NV12")
                .field("width", largura as i32)
                .field("height", altura as i32)
                .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
                .build()
        } else {
            let escala = fazer("videoscale")?;
            opcao(&escala, "add-borders", "true");
            let cor = fazer("videoconvert")?;
            opcao(&cor, "n-threads", "0");
            opcao(&escala, "n-threads", "0");
            conversao.push(escala);
            conversao.push(cor);
            // O formato fica livre: cada encoder pede o dele (NV12 nos da placa, I420 no x264).
            gst::Caps::builder("video/x-raw")
                .field("width", largura as i32)
                .field("height", altura as i32)
                .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
                .build()
        };
        let filtro = gst::ElementFactory::make("capsfilter")
            .property("caps", &caps_nv12)
            .build()
            .map_err(|e| e.to_string())?;
        let encoder = fazer(candidato.elemento)?;
        configurar(&encoder, candidato, bitrate, fps);
        let (parser, caps_saida) = parser_e_caps(config.codec);
        let parser = fazer(parser)?;
        opcao(&parser, "config-interval", "-1");
        let saida = gst_app::AppSink::builder()
            .caps(&caps_saida)
            .sync(false)
            .build();

        let mut elementos: Vec<&gst::Element> = vec![entrada.upcast_ref(), &fila];
        elementos.extend(conversao.iter());
        elementos.extend([&filtro, &encoder, &parser, saida.upcast_ref()]);
        pipeline
            .add_many(elementos.iter().copied())
            .map_err(|e| e.to_string())?;
        gst::Element::link_many(elementos.iter().copied())
            .map_err(|_| format!("o {} não aceitou {largura} × {altura}", candidato.nome))?;

        let inicio = quadro.tempo_100ns;
        let versao = config.versao();
        let painel_saida = painel.clone();
        saida.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let amostra = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    let Some(buffer) = amostra.buffer() else {
                        return Ok(gst::FlowSuccess::Ok);
                    };
                    let Ok(mapa) = buffer.map_readable() else {
                        return Ok(gst::FlowSuccess::Ok);
                    };
                    let pts = buffer.pts().map_or(0, |t| t.nseconds() / 100) as i64;
                    let pacote = Pacote {
                        versao,
                        dados: mapa.as_slice().to_vec(),
                        tempo_100ns: inicio + pts,
                        chave: !buffer.flags().contains(gst::BufferFlags::DELTA_UNIT),
                    };
                    painel_saida.alterar(|e| {
                        e.quadros += 1;
                        e.bytes += pacote.dados.len() as u64;
                        if pacote.chave {
                            e.quadros_chave += 1;
                        }
                    });
                    (destino.lock().unwrap_or_else(|e| e.into_inner()))(&pacote);
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );

        pipeline
            .set_state(gst::State::Playing)
            .map_err(|_| erro_do_barramento(&pipeline).unwrap_or_else(|| "não começou".into()))?;

        painel.alterar(|e| {
            e.encoder = Some(candidato.nome.to_string());
            e.largura = largura;
            e.altura = altura;
            e.quadros_por_segundo = fps;
            e.bitrate_alvo = bitrate;
            e.erro = None;
        });
        Ok(Motor {
            pipeline,
            entrada,
            encoder,
            candidato,
            ideal,
            bitrate,
            painel,
            limite_da_fila: u64::from(quadro.info.size() as u32) * 2,
            caps,
            inicio,
            duracao: gst::ClockTime::from_nseconds(1_000_000_000 / u64::from(fps)),
        })
    }

    fn enviar(&mut self, quadro: &QuadroGpu<'_>) {
        if let Some(nova) = self.painel.bitrate_novo(self.bitrate, self.ideal) {
            self.bitrate = nova;
            definir_bitrate(&self.encoder, self.candidato, nova);
            self.painel.alterar(|e| e.bitrate_alvo = nova);
        }
        if self.painel.quadro_chave_pedido() {
            let evento = gst_video::DownstreamForceKeyUnitEvent::builder()
                .all_headers(true)
                .build();
            self.entrada.send_event(evento);
        }
        // A captura mudou de tamanho: o appsrc passa a anunciar o formato novo.
        if let Ok(caps) = caps_de_entrada(quadro.info, 0)
            && !caps.is_subset(&self.caps)
        {
            let fps = self
                .caps
                .structure(0)
                .and_then(|s| s.get::<gst::Fraction>("framerate").ok());
            let caps = match fps {
                Some(f) => {
                    let mut c = caps;
                    c.make_mut().set("framerate", f);
                    c
                }
                None => caps,
            };
            self.entrada.set_caps(Some(&caps));
            self.caps = caps;
        }
        // Encoder atrasado: o appsrc já tem quadros esperando, este fica de fora.
        if self.entrada.current_level_bytes() > self.limite_da_fila {
            self.painel.alterar(|e| e.descartados += 1);
            return;
        }
        // Outra referência ao mesmo buffer da captura (a imagem não é copiada).
        let mut buffer = quadro.buffer.clone();
        {
            let b = buffer.make_mut();
            let pts = (quadro.tempo_100ns - self.inicio).max(0) as u64 * 100;
            b.set_pts(gst::ClockTime::from_nseconds(pts));
            b.set_dts(gst::ClockTime::NONE);
            b.set_duration(self.duracao);
        }
        let _ = self.entrada.push_buffer(buffer);
    }

    fn erro(&self) -> Option<String> {
        erro_do_barramento(&self.pipeline)
    }

    fn produziu(&self) -> bool {
        self.painel.estado().quadros > 0
    }
}

impl Drop for Motor {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

/// Formato do buffer da captura, com a taxa de quadros (0 = não informar).
fn caps_de_entrada(info: &gst_video::VideoInfo, fps: u32) -> Resultado<gst::Caps> {
    let mut caps = info.to_caps().map_err(|e| e.to_string())?;
    if fps > 0 {
        caps.make_mut()
            .set("framerate", gst::Fraction::new(fps as i32, 1));
    }
    Ok(caps)
}

/// A primeira mensagem de erro do pipeline, se houver.
fn erro_do_barramento(pipeline: &gst::Pipeline) -> Option<String> {
    let bus = pipeline.bus()?;
    while let Some(mensagem) = bus.pop_filtered(&[gst::MessageType::Error]) {
        if let gst::MessageView::Error(e) = mensagem.view() {
            return Some(e.error().to_string());
        }
    }
    None
}

// ---------------------------------------------------------------- gravador .mp4

/// Grava H.264 num .mp4 com o `mp4mux` do GStreamer, sem codificar de novo.
pub struct GravadorSistema {
    pipeline: gst::Pipeline,
    entrada: gst_app::AppSrc,
    inicio: Option<i64>,
    ultimo: i64,
    duracao: gst::ClockTime,
}

impl GravadorSistema {
    pub fn novo(
        caminho: &Path,
        _largura: u32,
        _altura: u32,
        quadros_por_segundo: u32,
    ) -> Result<Self, ErroGravacao> {
        let erro = |e: &dyn std::fmt::Display| ErroGravacao(e.to_string());
        gst::init().map_err(|e| erro(&e))?;
        let caps = gst::Caps::builder("video/x-h264")
            .field("stream-format", "byte-stream")
            .field("alignment", "au")
            .build();
        let entrada = gst_app::AppSrc::builder()
            .caps(&caps)
            .format(gst::Format::Time)
            .build();
        let parser = fazer("h264parse").map_err(|e| erro(&e))?;
        let mux = fazer("mp4mux").map_err(|e| erro(&e))?;
        let arquivo = gst::ElementFactory::make("filesink")
            .property("location", caminho.to_string_lossy().as_ref())
            .build()
            .map_err(|e| erro(&e))?;
        let pipeline = gst::Pipeline::new();
        let elementos: [&gst::Element; 4] = [entrada.upcast_ref(), &parser, &mux, &arquivo];
        pipeline.add_many(elementos).map_err(|e| erro(&e))?;
        gst::Element::link_many(elementos).map_err(|e| erro(&e))?;
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| erro(&e))?;
        Ok(Self {
            pipeline,
            entrada,
            inicio: None,
            ultimo: 0,
            duracao: gst::ClockTime::from_nseconds(
                1_000_000_000 / u64::from(quadros_por_segundo.max(1)),
            ),
        })
    }

    pub fn escrever(&mut self, pacote: &Pacote) -> Result<(), ErroGravacao> {
        if self.inicio.is_none() {
            // Só começa num quadro-chave, que traz o cabeçalho (SPS e PPS).
            if !pacote.chave {
                return Ok(());
            }
            self.inicio = Some(pacote.tempo_100ns);
        }
        let inicio = self.inicio.unwrap_or(pacote.tempo_100ns);
        let relativo = (pacote.tempo_100ns - inicio).max(self.ultimo);
        self.ultimo = relativo;
        let mut buffer = gst::Buffer::from_mut_slice(pacote.dados.clone());
        {
            let b = buffer.make_mut();
            b.set_pts(gst::ClockTime::from_nseconds(relativo as u64 * 100));
            b.set_duration(self.duracao);
            if !pacote.chave {
                b.set_flags(gst::BufferFlags::DELTA_UNIT);
            }
        }
        self.entrada
            .push_buffer(buffer)
            .map(|_| ())
            .map_err(|e| ErroGravacao(format!("não deu para gravar: {e:?}")))
    }

    pub fn segundos(&self) -> f64 {
        self.ultimo as f64 / 10_000_000.0
    }

    /// Fecha o arquivo (o .mp4 só fica legível depois do índice escrito no fim).
    pub fn finalizar(self) -> Result<(), ErroGravacao> {
        let _ = self.entrada.end_of_stream();
        if let Some(bus) = self.pipeline.bus() {
            bus.timed_pop_filtered(
                gst::ClockTime::from_seconds(5),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            );
        }
        let _ = self.pipeline.set_state(gst::State::Null);
        Ok(())
    }
}

impl Drop for GravadorSistema {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}
