//! Som no Linux.
//!
//! - **PC inteiro**: no PipeWire, a soma do som de cada aplicativo, menos o próprio Stream. Sem
//!   ele, o "monitor" da saída de som padrão (`pulsesrc device=@DEFAULT_MONITOR@`), que inclui o
//!   Stream: nesse caso o app não toca avisos.
//! - **Um aplicativo só**: no PipeWire cada aplicativo tocando som é um nó; o `pipewiresrc` liga
//!   direto na saída dele. A lista vem do `pw-dump` (nós `Stream/Output/Audio`).
//! - **Tocar**: `caixa_cpal.rs`.
//!
//! O som sai do GStreamer em 48 kHz, estéreo, f32, com o tempo no `CLOCK_MONOTONIC` (o mesmo
//! relógio dos quadros de vídeo). Sem `unsafe`.

use std::collections::VecDeque;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;

use stream_core::nome_amigavel;

use crate::{AppComSom, CANAIS, Controle, ErroAudio, FonteDeSom, TAXA, travar};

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
            .unwrap_or("aplicativo");
        nos.push(No {
            serial,
            pid,
            nome: nome_amigavel(nome),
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
        .map(|n| nome_amigavel(&n))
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
    let origem = match fonte {
        // No PipeWire, soma os aplicativos um por um e deixa o próprio Stream de fora.
        FonteDeSom::PcInteiro if suporta_som_de_aplicativo() => {
            return capturar_sem_o_stream(controle, ao_capturar);
        }
        FonteDeSom::PcInteiro => {
            travar(&controle.estado).inclui_o_stream = true;
            if existe("pulsesrc") {
                gst::ElementFactory::make("pulsesrc")
                    .property("device", "@DEFAULT_MONITOR@")
                    .build()
                    .map_err(|e| e.to_string())?
            } else {
                let e = gst::ElementFactory::make("pipewiresrc")
                    .build()
                    .map_err(|e| e.to_string())?;
                // Captura o que vai para a saída padrão (o "monitor" dela).
                let props = gst::Structure::builder("props")
                    .field("stream.capture.sink", "true")
                    .build();
                e.set_property("stream-properties", props);
                e
            }
        }
        FonteDeSom::Aplicativo { pid } => {
            let nos = nos_de_som().map_err(|e| e.0)?;
            let no = nos
                .iter()
                .filter(|n| n.pid == pid)
                .max_by_key(|n| n.tocando)
                .ok_or("o aplicativo não está tocando som agora")?;
            travar(&controle.estado).descricao = no.nome.clone();
            fonte_do_no(no.serial)?
        }
    };
    let entrada = Entrada::abrir(origem)?;
    let mut amostras: Vec<f32> = Vec::new();
    loop {
        if controle.parar.load(Ordering::Relaxed) {
            return Ok(());
        }
        if let Some(erro) = entrada.erro() {
            return Err(erro);
        }
        if let Some((tempo, interrompido)) = entrada.ler(100, &mut amostras) {
            ao_capturar(&amostras, tempo, interrompido);
        }
    }
}

fn fonte_do_no(serial: u64) -> Result<gst::Element, String> {
    gst::ElementFactory::make("pipewiresrc")
        .property("target-object", serial.to_string())
        .build()
        .map_err(|e| e.to_string())
}

/// Uma fonte de som aberta: elemento de origem → 48 kHz estéreo f32 → `appsink`.
struct Entrada {
    pipeline: gst::Pipeline,
    saida: gst_app::AppSink,
}

impl Entrada {
    fn abrir(origem: gst::Element) -> Result<Self, String> {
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
        let entrada = Self { pipeline, saida };
        entrada
            .pipeline
            .set_state(gst::State::Playing)
            .map_err(|_| entrada.erro().unwrap_or_else(|| "o som não abriu".into()))?;
        Ok(entrada)
    }

    fn erro(&self) -> Option<String> {
        erro_do_barramento(&self.pipeline)
    }

    /// Próximo bloco, esperando até `ms`. Devolve o tempo da primeira amostra e se houve corte.
    fn ler(&self, ms: u64, amostras: &mut Vec<f32>) -> Option<(i64, bool)> {
        let amostra = self
            .saida
            .try_pull_sample(gst::ClockTime::from_mseconds(ms))?;
        let buffer = amostra.buffer()?;
        let mapa = buffer.map_readable().ok()?;
        amostras.clear();
        amostras.extend(
            mapa.as_slice()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b)),
        );
        let tempo = match (self.saida.base_time(), buffer.pts()) {
            (Some(base), Some(pts)) => ((base + pts).nseconds() / 100) as i64,
            _ => agora_100ns(),
        };
        Some((tempo, buffer.flags().contains(gst::BufferFlags::DISCONT)))
    }
}

impl Drop for Entrada {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

fn agora_100ns() -> i64 {
    (gst::SystemClock::obtain().time().nseconds() / 100) as i64
}

/// Som do PC inteiro sem o do próprio Stream: abre a saída de cada aplicativo e soma.
fn capturar_sem_o_stream(
    controle: &Controle,
    ao_capturar: &mut dyn FnMut(&[f32], i64, bool),
) -> Result<(), String> {
    // Outra thread relê a lista: abrir o `pw-dump` demora mais que um bloco de som.
    let nos: Arc<Mutex<Vec<u64>>> = Arc::default();
    let (n, vivo) = (Arc::downgrade(&nos), std::process::id());
    std::thread::Builder::new()
        .name("lista-de-som".into())
        .spawn(move || {
            while let Some(nos) = n.upgrade() {
                if let Ok(lista) = nos_de_som() {
                    *travar(&nos) = lista
                        .iter()
                        .filter(|n| n.pid != vivo)
                        .map(|n| n.serial)
                        .collect();
                }
                drop(nos);
                std::thread::sleep(Duration::from_millis(700));
            }
        })
        .map_err(|e| e.to_string())?;

    let mut abertas: Vec<(u64, Option<Entrada>, Voz)> = Vec::new();
    let mut mistura = Mistura::nova(agora_100ns());
    let mut amostras = Vec::new();
    while !controle.parar.load(Ordering::Relaxed) {
        let atuais = travar(&nos).clone();
        abertas.retain(|(serial, _, _)| atuais.contains(serial));
        for serial in atuais {
            if !abertas.iter().any(|(s, _, _)| *s == serial) {
                // Um que não abrir fica marcado, para não tentar a cada volta.
                let entrada = fonte_do_no(serial).and_then(Entrada::abrir).ok();
                abertas.push((serial, entrada, Voz::default()));
            }
        }
        for (_, entrada, voz) in &mut abertas {
            let Some(aberta) = entrada else { continue };
            while let Some((tempo, corte)) = aberta.ler(0, &mut amostras) {
                mistura.somar(voz, &amostras, tempo, corte);
            }
            if aberta.erro().is_some() {
                *entrada = None;
            }
        }
        while let Some((bloco, tempo)) = mistura.pronto(agora_100ns()) {
            ao_capturar(&bloco, tempo, false);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

/// Amostras (por canal) de cada bloco misturado: 10 ms.
const BLOCO: usize = TAXA as usize / 100;
/// Quanto a mistura espera os aplicativos entregarem antes de fechar um bloco.
const ESPERA_DA_MISTURA_100NS: i64 = 500_000;
/// Diferença entre o relógio e a contagem de amostras que faz um aplicativo recomeçar a posição.
const FOLGA_DA_VOZ: i64 = TAXA as i64 / 50;

/// Onde o próximo bloco de um aplicativo entra, em amostras desde o começo da mistura.
#[derive(Default)]
struct Voz {
    proxima: Option<i64>,
}

/// Soma vários sons numa linha do tempo só.
struct Mistura {
    inicio: i64,
    /// Amostras já entregues.
    entregues: i64,
    /// Som somado, a partir de `entregues`.
    soma: VecDeque<f32>,
}

impl Mistura {
    fn nova(inicio: i64) -> Self {
        Self {
            inicio,
            entregues: 0,
            soma: VecDeque::new(),
        }
    }

    fn somar(&mut self, voz: &mut Voz, amostras: &[f32], tempo: i64, corte: bool) {
        let pelo_relogio = (tempo - self.inicio) * i64::from(TAXA) / 10_000_000;
        // Os blocos de um aplicativo são contínuos: seguir a contagem evita estalos.
        let posicao = match voz.proxima {
            Some(p) if !corte && (p - pelo_relogio).abs() < FOLGA_DA_VOZ => p,
            _ => pelo_relogio,
        };
        voz.proxima = Some(posicao + (amostras.len() / CANAIS) as i64);
        for (i, quadro) in amostras.as_chunks::<CANAIS>().0.iter().enumerate() {
            let onde = posicao + i as i64 - self.entregues;
            // Atrasado demais, ou um tempo absurdo no futuro: fora.
            if !(0..i64::from(TAXA)).contains(&onde) {
                continue;
            }
            let onde = onde as usize * CANAIS;
            if self.soma.len() < onde + CANAIS {
                self.soma.resize(onde + CANAIS, 0.0);
            }
            self.soma[onde] += quadro[0];
            self.soma[onde + 1] += quadro[1];
        }
    }

    /// O próximo bloco, se já passou o tempo de espera dele.
    fn pronto(&mut self, agora: i64) -> Option<(Vec<f32>, i64)> {
        let tempo = self.inicio + self.entregues * 10_000_000 / i64::from(TAXA);
        let fim = tempo + BLOCO as i64 * 10_000_000 / i64::from(TAXA);
        if agora < fim + ESPERA_DA_MISTURA_100NS {
            return None;
        }
        let bloco = (0..BLOCO * CANAIS)
            .map(|_| self.soma.pop_front().unwrap_or(0.0).clamp(-1.0, 1.0))
            .collect();
        self.entregues += BLOCO as i64;
        Some((bloco, tempo))
    }
}

fn erro_do_barramento(pipeline: &gst::Pipeline) -> Option<String> {
    let mensagem = pipeline.bus()?.pop_filtered(&[gst::MessageType::Error])?;
    match mensagem.view() {
        gst::MessageView::Error(e) => Some(format!("erro no som: {}", e.error())),
        _ => None,
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn mistura_soma_na_hora_certa_e_nunca_para() {
        let mut m = Mistura::nova(1_000_000);
        let (mut a, mut b) = (Voz::default(), Voz::default());
        // Dois aplicativos: um desde o começo, outro 5 ms depois.
        m.somar(&mut a, &[0.25; BLOCO * CANAIS], 1_000_000, true);
        m.somar(&mut b, &[0.5; BLOCO * CANAIS], 1_050_000, true);
        assert!(m.pronto(1_100_000).is_none(), "espera os atrasados");
        let (bloco, tempo) = m.pronto(1_600_000).unwrap();
        assert_eq!(tempo, 1_000_000);
        assert_eq!(bloco[0], 0.25);
        assert_eq!(bloco[BLOCO * CANAIS - 1], 0.75);
        let (bloco, tempo) = m.pronto(1_700_000).unwrap();
        assert_eq!(tempo, 1_100_000);
        assert_eq!((bloco[0], bloco[BLOCO * CANAIS - 1]), (0.5, 0.0));
        // Sem ninguém tocando sai silêncio, no mesmo ritmo.
        assert_eq!(m.pronto(9_999_999).unwrap().0.len(), BLOCO * CANAIS);
        // Tempos absurdos não crescem a memória.
        m.somar(&mut a, &[1.0; 8], i64::from(i32::MAX) * 1000, true);
        assert!(m.soma.len() < TAXA as usize * 4);
    }

    #[test]
    fn mistura_ignora_a_tremida_do_relogio() {
        let mut m = Mistura::nova(0);
        let mut v = Voz::default();
        for (n, tremida) in [0i64, 3_000, -4_000, 5_000].into_iter().enumerate() {
            let tempo = n as i64 * 100_000 + tremida;
            m.somar(&mut v, &[0.5; BLOCO * CANAIS], tempo, false);
        }
        for _ in 0..4 {
            let (bloco, _) = m.pronto(i64::MAX / 2).unwrap();
            assert!(
                bloco.iter().all(|x| *x == 0.5),
                "sem buraco nem soma dobrada"
            );
        }
    }
}
