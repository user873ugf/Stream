//! Decodificação no Linux com o GStreamer.
//!
//! Para cada codec tenta primeiro o decodificador da placa de vídeo (VA-API para Intel e AMD,
//! NVDEC para NVIDIA) e depois os do processador (FFmpeg/libav, dav1d para AV1, OpenH264). A
//! imagem sai já em RGBA (o `videoconvert` usa todos os núcleos).
//!
//! Sem `unsafe`: o GStreamer tem interface segura em Rust.

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;

use crate::{CodecDeVideo, QuadroDecodificado};

type Resultado<T> = Result<T, String>;

/// Decodificadores de cada codec, do melhor para o pior: (elemento, nome, na placa).
fn candidatos(codec: CodecDeVideo) -> &'static [(&'static str, &'static str, bool)] {
    match codec {
        CodecDeVideo::H264 => &[
            ("vah264dec", "VA-API H.264", true),
            ("nvh264dec", "NVIDIA NVDEC H.264", true),
            ("avdec_h264", "FFmpeg H.264", false),
            ("openh264dec", "OpenH264", false),
        ],
        CodecDeVideo::H265 => &[
            ("vah265dec", "VA-API HEVC", true),
            ("nvh265dec", "NVIDIA NVDEC HEVC", true),
            ("avdec_h265", "FFmpeg HEVC", false),
        ],
        CodecDeVideo::Av1 => &[
            ("vaav1dec", "VA-API AV1", true),
            ("nvav1dec", "NVIDIA NVDEC AV1", true),
            ("dav1ddec", "dav1d AV1", false),
            ("av1dec", "libaom AV1", false),
        ],
    }
}

fn existe(elemento: &str) -> bool {
    gst::ElementFactory::find(elemento).is_some()
}

/// Codecs com algum decodificador (e o parser) instalado.
pub fn codecs_suportados() -> Vec<CodecDeVideo> {
    if gst::init().is_err() {
        return Vec::new();
    }
    CodecDeVideo::PREFERENCIA
        .into_iter()
        .filter(|&c| existe(entrada(c).0) && candidatos(c).iter().any(|(e, _, _)| existe(e)))
        .collect()
}

/// Parser e formato do que chega pela rede.
fn entrada(codec: CodecDeVideo) -> (&'static str, gst::Caps) {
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

pub struct Motor {
    pipeline: gst::Pipeline,
    entrada: gst_app::AppSrc,
    saida: gst_app::AppSink,
    nome: String,
    na_placa: bool,
}

impl Motor {
    pub fn abrir(codec: CodecDeVideo) -> Resultado<Self> {
        gst::init().map_err(|e| format!("o GStreamer não abriu: {e}"))?;
        let mut ultimo_erro = None;
        for (elemento, nome, na_placa) in candidatos(codec) {
            if !existe(elemento) {
                continue;
            }
            match Self::montar(codec, elemento) {
                Ok((pipeline, entrada, saida)) => {
                    return Ok(Self {
                        pipeline,
                        entrada,
                        saida,
                        nome: (*nome).to_string(),
                        na_placa: *na_placa,
                    });
                }
                Err(e) => ultimo_erro = Some(format!("{nome}: {e}")),
            }
        }
        Err(ultimo_erro.unwrap_or_else(|| {
            format!(
                "nenhum decodificador {} instalado (pacotes gstreamer1.0-libav e \
                 gstreamer1.0-plugins-bad)",
                codec.nome()
            )
        }))
    }

    fn montar(
        codec: CodecDeVideo,
        decodificador: &str,
    ) -> Resultado<(gst::Pipeline, gst_app::AppSrc, gst_app::AppSink)> {
        let fazer = |nome: &str| {
            gst::ElementFactory::make(nome)
                .build()
                .map_err(|_| format!("falta o elemento {nome} do GStreamer"))
        };
        let (parser, caps) = entrada(codec);
        let fonte = gst_app::AppSrc::builder()
            .caps(&caps)
            .format(gst::Format::Time)
            .is_live(true)
            .build();
        let parser = fazer(parser)?;
        let dec = fazer(decodificador)?;
        let conversor = fazer("videoconvert")?;
        if conversor.find_property("n-threads").is_some() {
            conversor.set_property("n-threads", 0u32);
        }
        let saida = gst_app::AppSink::builder()
            .caps(
                &gst::Caps::builder("video/x-raw")
                    .field("format", "RGBA")
                    .build(),
            )
            .sync(false)
            .max_buffers(3)
            .drop(true)
            .build();
        let pipeline = gst::Pipeline::new();
        let elementos: [&gst::Element; 5] = [
            fonte.upcast_ref(),
            &parser,
            &dec,
            &conversor,
            saida.upcast_ref(),
        ];
        pipeline.add_many(elementos).map_err(|e| e.to_string())?;
        gst::Element::link_many(elementos).map_err(|e| e.to_string())?;
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|_| "não começou".to_string())?;
        Ok((pipeline, fonte, saida))
    }

    pub fn nome(&self) -> String {
        self.nome.clone()
    }

    pub fn na_placa(&self) -> bool {
        self.na_placa
    }

    pub fn decodificar(
        &mut self,
        dados: &[u8],
        tempo_100ns: i64,
        saida: &mut dyn FnMut(QuadroDecodificado),
    ) -> Resultado<()> {
        if let Some(erro) = erro_do_barramento(&self.pipeline) {
            return Err(erro);
        }
        let mut buffer = gst::Buffer::from_mut_slice(dados.to_vec());
        if let Some(b) = buffer.get_mut() {
            b.set_pts(gst::ClockTime::from_nseconds(
                tempo_100ns.max(0) as u64 * 100,
            ));
        }
        self.entrada
            .push_buffer(buffer)
            .map_err(|e| format!("o decodificador recusou um quadro: {e:?}"))?;
        // Espera um pouco a imagem deste quadro; as que já estiverem prontas saem juntas.
        // (Atenção: `None` no try_pull_sample é esperar para sempre; depois da primeira, zero.)
        let mut espera = gst::ClockTime::from_mseconds(12);
        let mut ultima = None;
        while let Some(amostra) = self.saida.try_pull_sample(espera) {
            ultima = Some(amostra);
            espera = gst::ClockTime::ZERO;
        }
        if let Some(amostra) = ultima
            && let Some(quadro) = converter(&amostra)
        {
            saida(quadro);
        }
        Ok(())
    }
}

impl Drop for Motor {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

/// Copia a imagem RGBA da amostra (sem a folga no fim das linhas, se houver).
fn converter(amostra: &gst::Sample) -> Option<QuadroDecodificado> {
    let info = gst_video::VideoInfo::from_caps(amostra.caps()?).ok()?;
    let buffer = amostra.buffer()?;
    let mapa = buffer.map_readable().ok()?;
    let (largura, altura) = (info.width(), info.height());
    let linha = largura as usize * 4;
    let passo = info.stride()[0] as usize;
    let dados = mapa.as_slice();
    let rgba = if passo == linha {
        dados.get(..linha * altura as usize)?.to_vec()
    } else {
        let mut rgba = Vec::with_capacity(linha * altura as usize);
        for y in 0..altura as usize {
            rgba.extend_from_slice(dados.get(y * passo..y * passo + linha)?);
        }
        rgba
    };
    Some(QuadroDecodificado {
        largura,
        altura,
        rgba,
    })
}

fn erro_do_barramento(pipeline: &gst::Pipeline) -> Option<String> {
    let bus = pipeline.bus()?;
    let mensagem = bus.pop_filtered(&[gst::MessageType::Error])?;
    match mensagem.view() {
        gst::MessageView::Error(e) => Some(e.error().to_string()),
        _ => None,
    }
}
