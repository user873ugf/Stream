//! Som no Linux.
//!
//! - **PC inteiro**: o "monitor" da saída de som padrão (`pulsesrc device=@DEFAULT_MONITOR@`),
//!   que funciona tanto no PulseAudio quanto no PipeWire (pelo pipewire-pulse).
//! - **Um aplicativo só**: no PipeWire cada aplicativo tocando som é um nó; o `pipewiresrc` liga
//!   direto na saída dele. A lista vem do `pw-dump` (nós `Stream/Output/Audio`).
//! - **Tocar**: `caixa_cpal.rs`.
//!
//! O som sai do GStreamer em 48 kHz, estéreo, f32, com o tempo no `CLOCK_MONOTONIC` (o mesmo
//! relógio dos quadros de vídeo). Sem `unsafe`.

use std::process::Command;
use std::sync::atomic::Ordering;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;

use crate::{AppComSom, Controle, ErroAudio, FonteDeSom, TAXA};

pub use crate::caixa_cpal::tocar;

fn existe(elemento: &str) -> bool {
    gst::ElementFactory::find(elemento).is_some()
}

pub fn suportado() -> bool {
    gst::init().is_ok() && (existe("pulsesrc") || existe("pipewiresrc"))
}

/// Consulta o PipeWire uma vez (a tela pergunta isto a cada quadro).
pub fn suporta_som_de_aplicativo() -> bool {
    static SUPORTA: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPORTA.get_or_init(|| gst::init().is_ok() && existe("pipewiresrc") && nos_de_som().is_ok())
}

/// Um aplicativo tocando som, visto pelo PipeWire.
struct No {
    serial: u64,
    pid: u32,
    nome: String,
    tocando: bool,
}

/// Lê os nós de saída de som dos aplicativos com o `pw-dump`.
fn nos_de_som() -> Result<Vec<No>, ErroAudio> {
    let saida = Command::new("pw-dump").output().map_err(|_| {
        ErroAudio(
            "pegar o som de um aplicativo só precisa do PipeWire (o comando pw-dump não \
             foi encontrado); escolha \"PC inteiro\""
                .into(),
        )
    })?;
    let json: serde_json::Value = serde_json::from_slice(&saida.stdout)
        .map_err(|e| ErroAudio(format!("resposta estranha do pw-dump: {e}")))?;
    let mut nos = Vec::new();
    for objeto in json.as_array().into_iter().flatten() {
        let info = &objeto["info"];
        let props = &info["props"];
        if props["media.class"] != "Stream/Output/Audio" {
            continue;
        }
        let numero = |v: &serde_json::Value| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        };
        let Some(serial) = numero(&props["object.serial"]) else {
            continue;
        };
        let pid = numero(&props["application.process.id"]).unwrap_or(0) as u32;
        let nome = props["application.process.binary"]
            .as_str()
            .or_else(|| props["application.name"].as_str())
            .or_else(|| props["node.name"].as_str())
            .unwrap_or("aplicativo")
            .to_string();
        nos.push(No {
            serial,
            pid,
            nome,
            tocando: info["state"] == "running",
        });
    }
    Ok(nos)
}

pub fn listar_aplicativos() -> Result<Vec<AppComSom>, ErroAudio> {
    let mut apps: Vec<AppComSom> = Vec::new();
    let meu_pid = std::process::id();
    for no in nos_de_som()? {
        if no.pid == meu_pid || no.pid == 0 {
            continue;
        }
        match apps.iter_mut().find(|a| a.pid == no.pid) {
            Some(app) => app.tocando |= no.tocando,
            None => apps.push(AppComSom {
                pid: no.pid,
                nome: no.nome,
                tocando: no.tocando,
            }),
        }
    }
    Ok(apps)
}

/// Processo dono de uma janela do X11 (`_NET_WM_PID`) e o nome dele.
pub fn processo_da_janela(janela: isize) -> Option<(u32, String)> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
    let (conexao, _) = x11rb::connect(None).ok()?;
    let atomo = conexao
        .intern_atom(false, b"_NET_WM_PID")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let resposta = conexao
        .get_property(false, janela as u32, atomo, AtomEnum::CARDINAL, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    let pid = resposta.value32()?.next()?;
    let _ = conexao.flush();
    let nome = std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .map(|n| n.trim().to_string())
        .unwrap_or_default();
    Some((pid, nome))
}

/// Captura até `controle.parar`, chamando `ao_capturar(amostras, tempo_100ns, interrompido)`
/// com blocos estéreo intercalados em 48 kHz.
pub fn capturar(
    fonte: FonteDeSom,
    controle: &Controle,
    ao_capturar: &mut dyn FnMut(&[f32], i64, bool),
) -> Result<(), String> {
    gst::init().map_err(|e| format!("o GStreamer não abriu: {e}"))?;
    let (origem, descricao) = match fonte {
        FonteDeSom::PcInteiro => {
            if existe("pulsesrc") {
                let e = gst::ElementFactory::make("pulsesrc")
                    .property("device", "@DEFAULT_MONITOR@")
                    .build()
                    .map_err(|e| e.to_string())?;
                (e, "Som do PC inteiro".to_string())
            } else {
                let e = gst::ElementFactory::make("pipewiresrc")
                    .build()
                    .map_err(|e| e.to_string())?;
                // Captura o que vai para a saída padrão (o "monitor" dela).
                let props = gst::Structure::builder("props")
                    .field("stream.capture.sink", "true")
                    .build();
                e.set_property("stream-properties", props);
                (e, "Som do PC inteiro".to_string())
            }
        }
        FonteDeSom::Aplicativo { pid } => {
            let nos = nos_de_som().map_err(|e| e.0)?;
            let no = nos
                .iter()
                .filter(|n| n.pid == pid)
                .max_by_key(|n| n.tocando)
                .ok_or("o aplicativo não está tocando som agora")?;
            let e = gst::ElementFactory::make("pipewiresrc")
                .property("target-object", no.serial.to_string())
                .build()
                .map_err(|e| e.to_string())?;
            (e, format!("Som de {}", no.nome))
        }
    };
    controle
        .estado
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .descricao = descricao;

    let pipeline = gst::Pipeline::new();
    let converter = gst::ElementFactory::make("audioconvert")
        .build()
        .map_err(|e| e.to_string())?;
    let reamostrar = gst::ElementFactory::make("audioresample")
        .build()
        .map_err(|e| e.to_string())?;
    let caps = gst::Caps::builder("audio/x-raw")
        .field("format", "F32LE")
        .field("rate", TAXA as i32)
        .field("channels", 2)
        .field("layout", "interleaved")
        .build();
    let saida = gst_app::AppSink::builder()
        .caps(&caps)
        .sync(false)
        .max_buffers(50)
        .build();
    let elementos: [&gst::Element; 4] = [&origem, &converter, &reamostrar, saida.upcast_ref()];
    pipeline.add_many(elementos).map_err(|e| e.to_string())?;
    gst::Element::link_many(elementos).map_err(|e| e.to_string())?;
    pipeline
        .set_state(gst::State::Playing)
        .map_err(|_| erro_do_barramento(&pipeline).unwrap_or_else(|| "o som não abriu".into()))?;

    let mut amostras: Vec<f32> = Vec::new();
    let resultado = loop {
        if controle.parar.load(Ordering::Relaxed) {
            break Ok(());
        }
        if let Some(erro) = erro_do_barramento(&pipeline) {
            break Err(erro);
        }
        let Some(amostra) = saida.try_pull_sample(gst::ClockTime::from_mseconds(100)) else {
            continue;
        };
        let Some(buffer) = amostra.buffer() else {
            continue;
        };
        let Ok(mapa) = buffer.map_readable() else {
            continue;
        };
        amostras.clear();
        amostras.extend(
            mapa.as_slice()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b)),
        );
        let tempo = match (saida.base_time(), buffer.pts()) {
            (Some(base), Some(pts)) => ((base + pts).nseconds() / 100) as i64,
            _ => (gst::SystemClock::obtain().time().nseconds() / 100) as i64,
        };
        let interrompido = buffer.flags().contains(gst::BufferFlags::DISCONT);
        ao_capturar(&amostras, tempo, interrompido);
    };
    let _ = pipeline.set_state(gst::State::Null);
    resultado
}

fn erro_do_barramento(pipeline: &gst::Pipeline) -> Option<String> {
    let mensagem = pipeline.bus()?.pop_filtered(&[gst::MessageType::Error])?;
    match mensagem.view() {
        gst::MessageView::Error(e) => Some(format!("erro no som: {}", e.error())),
        _ => None,
    }
}
