//! Som no macOS.
//!
//! - **Capturar**: o ScreenCaptureKit (macOS 13 ou mais novo) entrega o som junto da captura de
//!   um monitor. "PC inteiro" é o monitor principal com o filtro de sempre e
//!   `excludesCurrentProcessAudio` (o próprio Stream fica de fora); "um aplicativo só" é o
//!   monitor filtrado para incluir só aquele aplicativo. O vídeo dessa captura é mínimo (2 × 2
//!   pixels, 1 quadro/s) e não é usado.
//! - **Tocar**: `caixa_cpal.rs` (CoreAudio).
//!
//! O som chega em 48 kHz, estéreo, f32, com o tempo no relógio do sistema (host time), o mesmo
//! dos quadros de vídeo do ScreenCaptureKit.

use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_audio_types::kAudioFormatFlagIsNonInterleaved;
use objc2_core_media::{CMAudioFormatDescriptionGetStreamBasicDescription, CMSampleBuffer, CMTime};
use objc2_foundation::{
    NSError, NSObject, NSObjectProtocol, NSOperatingSystemVersion, NSProcessInfo,
};
use objc2_screen_capture_kit::{
    SCRunningApplication, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput,
    SCStreamOutputType,
};
use stream_capture::mac::{Fluxo, conteudo, filtro_do_monitor, texto_do_erro};
use stream_core::nome_amigavel;

use crate::{AppComSom, CANAIS, Controle, ErroAudio, FonteDeSom, TAXA, amostras_em_100ns};

pub use crate::caixa_cpal::tocar;

/// O som do ScreenCaptureKit chegou no macOS 13 (Ventura).
fn macos_13() -> bool {
    static SIM: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SIM.get_or_init(|| {
        NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(NSOperatingSystemVersion {
            majorVersion: 13,
            minorVersion: 0,
            patchVersion: 0,
        })
    })
}

pub fn suportado() -> bool {
    macos_13()
}

pub fn suporta_som_de_aplicativo() -> bool {
    macos_13()
}

/// Aplicativos com alguma janela aberta (o macOS não diz quem está tocando som agora).
pub fn listar_aplicativos() -> Result<Vec<AppComSom>, ErroAudio> {
    let conteudo = conteudo().map_err(|e| ErroAudio(e.to_string()))?;
    let meu_pid = std::process::id();
    let mut apps: Vec<AppComSom> = Vec::new();
    // SAFETY: leituras simples de propriedades de objetos válidos do ScreenCaptureKit.
    unsafe {
        for janela in conteudo.windows().iter() {
            if janela.windowLayer() != 0 {
                continue;
            }
            let Some(app) = janela.owningApplication() else {
                continue;
            };
            let pid = app.processID() as u32;
            let nome = nome_amigavel(&app.applicationName().to_string());
            if pid == meu_pid || nome.is_empty() || apps.iter().any(|a| a.pid == pid) {
                continue;
            }
            apps.push(AppComSom {
                pid,
                nome,
                tocando: false,
            });
        }
    }
    Ok(apps)
}

/// `janela` é o número da janela no macOS (`CGWindowID`, como na lista de fontes).
pub fn processo_da_janela(janela: isize) -> Option<(u32, String)> {
    let conteudo = conteudo().ok()?;
    // SAFETY: leituras simples de propriedades de objetos válidos do ScreenCaptureKit.
    unsafe {
        let janela = conteudo
            .windows()
            .iter()
            .find(|j| j.windowID() as isize == janela)?;
        let app = janela.owningApplication()?;
        Some((
            app.processID() as u32,
            nome_amigavel(&app.applicationName().to_string()),
        ))
    }
}

/// Um bloco de som já em f32 estéreo intercalado, com o tempo da primeira amostra.
type Bloco = (Vec<f32>, i64);

pub struct Interno {
    envia: Mutex<mpsc::Sender<Result<Bloco, String>>>,
}

define_class!(
    // SAFETY: NSObject não exige nada de uma subclasse, e `SaidaDeSom` não implementa `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "StreamSaidaDaCapturaDeSom"]
    #[ivars = Arc<Interno>]
    struct SaidaDeSom;

    // SAFETY: NSObjectProtocol não tem métodos obrigatórios.
    unsafe impl NSObjectProtocol for SaidaDeSom {}

    // SAFETY: a assinatura do método é a do protocolo SCStreamOutput.
    unsafe impl SCStreamOutput for SaidaDeSom {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn recebeu(&self, _stream: &SCStream, amostra: &CMSampleBuffer, tipo: SCStreamOutputType) {
            if tipo != SCStreamOutputType::Audio {
                return;
            }
            if let Some(bloco) = converter(amostra) {
                let _ = self.ivars().envia.lock().map(|e| e.send(bloco));
            }
        }
    }

    // SAFETY: a assinatura do método é a do protocolo SCStreamDelegate.
    unsafe impl SCStreamDelegate for SaidaDeSom {
        #[unsafe(method(stream:didStopWithError:))]
        fn parou(&self, _stream: &SCStream, erro: &NSError) {
            let texto = format!("a captura de som parou: {}", texto_do_erro(Some(erro)));
            let _ = self.ivars().envia.lock().map(|e| e.send(Err(texto)));
        }
    }
);

impl SaidaDeSom {
    fn nova(interno: Arc<Interno>) -> Retained<Self> {
        let este = Self::alloc().set_ivars(interno);
        // SAFETY: `init` do NSObject, chamado uma vez num objeto recém-alocado.
        unsafe { msg_send![super(este), init] }
    }
}

/// Copia o som da amostra para f32 estéreo intercalado. `None` se o formato não for f32.
fn converter(amostra: &CMSampleBuffer) -> Option<Result<Bloco, String>> {
    // SAFETY: a amostra é válida durante a chamada; o formato e os dados são lidos dela, e a
    // descrição do formato vive enquanto `formato` (uma referência nossa) existir.
    unsafe {
        let formato = amostra.format_description()?;
        let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(&formato).as_ref()?;
        let dados = amostra.data_buffer()?;
        let quadros = amostra.num_samples().max(0) as usize;
        let canais = asbd.mChannelsPerFrame.max(1) as usize;
        if asbd.mBitsPerChannel != 32 || quadros == 0 {
            return Some(Err(format!(
                "formato de som inesperado do macOS ({} bits)",
                asbd.mBitsPerChannel
            )));
        }
        let tamanho = dados.data_length();
        let mut bytes = vec![0u8; tamanho];
        let destino = std::ptr::NonNull::new(bytes.as_mut_ptr().cast())?;
        if dados.copy_data_bytes(0, tamanho, destino) != 0 {
            return None;
        }
        let valores: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_ne_bytes(*b))
            .collect();
        let separados = asbd.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0;
        let amostra_em = |quadro: usize, canal: usize| -> f32 {
            let canal = canal.min(canais - 1);
            let i = if separados {
                canal * quadros + quadro
            } else {
                quadro * canais + canal
            };
            valores.get(i).copied().unwrap_or(0.0)
        };
        let mut estereo = Vec::with_capacity(quadros * CANAIS);
        for q in 0..quadros {
            estereo.push(amostra_em(q, 0));
            estereo.push(amostra_em(q, 1));
        }
        let segundos = amostra.presentation_time_stamp().seconds();
        let tempo = if segundos.is_finite() {
            (segundos * 10_000_000.0) as i64
        } else {
            stream_capture::mac::agora_100ns()
        };
        Some(Ok((estereo, tempo)))
    }
}

/// Captura até `controle.parar`, chamando `ao_capturar(amostras, tempo_100ns, interrompido)`
/// com blocos estéreo intercalados em 48 kHz.
pub fn capturar(
    fonte: FonteDeSom,
    controle: &Controle,
    ao_capturar: &mut dyn FnMut(&[f32], i64, bool),
) -> Result<(), String> {
    if !macos_13() {
        return Err("o som precisa do macOS 13 (Ventura) ou mais novo".into());
    }
    let conteudo = conteudo().map_err(|e| e.to_string())?;
    // SAFETY: leituras de objetos válidos do ScreenCaptureKit e configuração de um objeto novo.
    let (filtro, config, descricao) = unsafe {
        let principal = objc2_core_graphics::CGMainDisplayID();
        let monitores = conteudo.displays();
        let monitor = monitores
            .iter()
            .find(|d| d.displayID() == principal)
            .or_else(|| monitores.iter().next())
            .ok_or("o macOS não mostrou nenhum monitor")?;
        let (apps, descricao): (Vec<Retained<SCRunningApplication>>, String) = match fonte {
            FonteDeSom::PcInteiro => (Vec::new(), String::new()),
            FonteDeSom::Aplicativo { pid } => {
                let app = conteudo
                    .applications()
                    .iter()
                    .find(|a| a.processID() as u32 == pid)
                    .ok_or("o aplicativo fechou ou não tem janela aberta")?;
                let descricao = nome_amigavel(&app.applicationName().to_string());
                (vec![app], descricao)
            }
        };
        let filtro = filtro_do_monitor(&conteudo, &monitor, &apps);
        let config = SCStreamConfiguration::new();
        config.setCapturesAudio(true);
        config.setSampleRate(TAXA as isize);
        config.setChannelCount(CANAIS as isize);
        config.setExcludesCurrentProcessAudio(true);
        // O vídeo desta captura não é usado: o menor possível.
        config.setWidth(2);
        config.setHeight(2);
        config.setMinimumFrameInterval(CMTime::new(1, 1));
        (filtro, config, descricao)
    };
    controle
        .estado
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .descricao = descricao;

    let (envia, recebe) = mpsc::channel();
    let saida = SaidaDeSom::nova(Arc::new(Interno {
        envia: Mutex::new(envia),
    }));
    let _fluxo = Fluxo::ligar(
        &filtro,
        &config,
        ProtocolObject::from_retained(saida.clone()),
        Some(ProtocolObject::from_ref(&*saida)),
        SCStreamOutputType::Audio,
        "stream.captura-de-som",
    )?;

    let mut esperado: Option<i64> = None;
    loop {
        if controle.parar.load(Ordering::Relaxed) {
            return Ok(());
        }
        match recebe.recv_timeout(Duration::from_millis(100)) {
            Ok(Ok((amostras, tempo))) => {
                // Um salto de mais de 20 ms no tempo é um buraco no som.
                let interrompido = esperado.is_some_and(|e| (tempo - e).abs() > 200_000);
                esperado = Some(tempo + amostras_em_100ns(amostras.len() / CANAIS));
                ao_capturar(&amostras, tempo, interrompido);
            }
            Ok(Err(erro)) => return Err(erro),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}
