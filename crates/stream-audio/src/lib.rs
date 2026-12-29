//! Som do Stream.
//!
//! - Quem transmite: [`CapturaDeSom`] pega o som de **um aplicativo só** (o jogo, sem o
//!   Discord nem as notificações) ou do **PC inteiro**, e entrega pacotes Opus de 20 ms
//!   ([`PacoteDeAudio`]) marcados com o mesmo relógio dos quadros de vídeo. [`listar_aplicativos`]
//!   diz quem está tocando som; [`processo_da_janela`] acha o aplicativo da janela capturada.
//! - Quem assiste: [`Reprodutor`] decodifica e toca o som na caixa de som padrão, esperando o
//!   necessário para sair junto com a imagem (veja `sincronia.rs`).
//!
//! - Os dois lados: [`Avisador`] toca os sons curtos do app (alguém entrou, saiu...), que nunca
//!   fazem parte da transmissão.
//!
//! Nada é gravado. No Windows a captura usa o WASAPI: o som de um aplicativo usa o "loopback
//! de processo" (Windows 10 versão 2004 ou mais novo); o PC inteiro usa o mesmo recurso
//! excluindo o próprio Stream ou, em versões antigas, o loopback da saída de som padrão. No
//! Linux, o GStreamer (monitor da saída padrão, ou o nó do aplicativo no PipeWire); no macOS, o
//! ScreenCaptureKit (macOS 13 ou mais novo). A caixa de som no Linux e no Mac usa o `cpal`.

// `unsafe` só é liberado dentro do módulo do sistema (ver Cargo.toml).
#![deny(unsafe_code)]

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use opus_pure::OpusDecoder;

pub mod avisos;
mod empacotador;
mod ganho;
mod sincronia;

#[cfg(windows)]
#[allow(unsafe_code)]
mod win;
#[cfg(windows)]
use win as sistema;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod caixa_cpal;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as sistema;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod mac;
#[cfg(target_os = "macos")]
use mac as sistema;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod outros;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use outros as sistema;

pub use avisos::{Amostras, Avisador, ErroDoSom, MAXIMO_BYTES, Pronto, ler_arquivo};
use empacotador::Empacotador;
pub use ganho::{GANHO_MAXIMO, LIMIAR, Limitador};
use sincronia::{Fila, Sincronia, amostra_de};

/// Amostras por segundo em cada canal (o Windows converte o som do PC para isto).
pub const TAXA: u32 = 48_000;
/// Estéreo.
pub const CANAIS: usize = 2;
/// 20 ms por pacote Opus.
pub const AMOSTRAS_POR_PACOTE: usize = 960;
/// Maior pacote Opus (120 ms).
const MAXIMO_POR_PACOTE: usize = 5_760;

/// Duração de `amostras` (por canal) em unidades de 100 ns.
pub fn amostras_em_100ns(amostras: usize) -> i64 {
    amostras as i64 * 10_000_000 / i64::from(TAXA)
}

/// De onde vem o som transmitido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FonteDeSom {
    /// Tudo o que toca no PC (menos o próprio Stream, quando o Windows permite).
    PcInteiro,
    /// Só um aplicativo (e os processos filhos dele, como as abas de um navegador).
    Aplicativo { pid: u32 },
}

/// Um aplicativo com som, para a lista de escolha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppComSom {
    pub pid: u32,
    /// Nome do aplicativo, já para mostrar ("Brave").
    pub nome: String,
    /// Tocando agora (os outros abriram som há pouco e estão quietos).
    pub tocando: bool,
}

/// Erro de som, já em texto para mostrar na tela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErroAudio(pub String);

impl fmt::Display for ErroAudio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ErroAudio {}

/// Um pacote Opus de 20 ms. `tempo_100ns` é o momento da primeira amostra no mesmo relógio
/// dos quadros de vídeo (o contador de alta precisão do Windows, em unidades de 100 ns).
#[derive(Debug, Clone)]
pub struct PacoteDeAudio {
    pub dados: Vec<u8>,
    pub tempo_100ns: i64,
}

fn travar<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Por que não há som, quando [`suportado`] responde `false`.
pub const MENSAGEM_SEM_SOM: &str = if cfg!(target_os = "linux") {
    "o som não abriu: faltam os plugins de som do GStreamer (pacotes gstreamer1.0-pulseaudio ou \
     gstreamer1.0-pipewire)"
} else if cfg!(target_os = "macos") {
    "o som precisa do macOS 13 (Ventura) ou mais novo"
} else {
    "o som não funciona neste sistema"
};

/// Este sistema tem som nesta versão do app?
pub fn suportado() -> bool {
    sistema::suportado()
}

/// Dá para pegar o som de um aplicativo só? (Ver [`REQUISITO_DO_SOM_DE_APLICATIVO`].)
pub fn suporta_som_de_aplicativo() -> bool {
    sistema::suporta_som_de_aplicativo()
}

/// O que falta quando [`suporta_som_de_aplicativo`] responde `false`, para mostrar na tela.
pub const REQUISITO_DO_SOM_DE_APLICATIVO: &str = if cfg!(windows) {
    "precisa do Windows 10 versão 2004 ou mais novo"
} else if cfg!(target_os = "linux") {
    "precisa do PipeWire e do plugin dele para o GStreamer (pacote gstreamer1.0-pipewire)"
} else if cfg!(target_os = "macos") {
    "precisa do macOS 13 (Ventura) ou mais novo"
} else {
    "não funciona neste sistema"
};

/// Aplicativos com som aberto agora (os que estão tocando primeiro). O próprio Stream fica de fora.
pub fn listar_aplicativos() -> Result<Vec<AppComSom>, ErroAudio> {
    let mut apps = sistema::listar_aplicativos()?;
    apps.sort_by(|a, b| b.tocando.cmp(&a.tocando).then(a.nome.cmp(&b.nome)));
    Ok(apps)
}

/// Processo dono de uma janela (no Windows, `HWND`) e o nome do executável dele.
pub fn processo_da_janela(janela: isize) -> Option<(u32, String)> {
    sistema::processo_da_janela(janela)
}

/// Situação da captura de som, para a tela.
#[derive(Debug, Clone, Default)]
pub struct EstadoCaptura {
    /// Aplicativo que está sendo capturado (vazio = PC inteiro).
    pub descricao: String,
    /// O som do próprio Stream também entra (sistemas antigos): não tocar avisos agora.
    pub inclui_o_stream: bool,
    /// Por que a captura parou ou não começou.
    pub erro: Option<String>,
    /// Volume do som capturado agora (0 a 1), para mostrar que está chegando.
    pub nivel: f32,
    pub pacotes: u64,
}

/// O que a thread de captura e quem a abriu compartilham.
pub(crate) struct Controle {
    pub parar: AtomicBool,
    pub estado: Mutex<EstadoCaptura>,
    /// Ganho do som enviado (f32 em bits), de 1 a [`GANHO_MAXIMO`].
    ganho: AtomicU32,
}

/// Captura de som em andamento (numa thread própria). Para ao ser descartada.
pub struct CapturaDeSom {
    controle: Arc<Controle>,
    thread: Option<JoinHandle<()>>,
}

impl CapturaDeSom {
    /// Começa a capturar. `destino` roda na thread do som para cada pacote Opus (deve ser rápido).
    /// Erros que só aparecem depois de começar (aplicativo fechado, sem placa de som) ficam em
    /// [`CapturaDeSom::estado`].
    pub fn iniciar(
        fonte: FonteDeSom,
        mut destino: Box<dyn FnMut(PacoteDeAudio) + Send>,
    ) -> Result<Self, ErroAudio> {
        if !suportado() {
            return Err(ErroAudio(MENSAGEM_SEM_SOM.into()));
        }
        if matches!(fonte, FonteDeSom::Aplicativo { .. }) && !suporta_som_de_aplicativo() {
            return Err(ErroAudio(format!(
                "pegar o som de um aplicativo só {REQUISITO_DO_SOM_DE_APLICATIVO}; escolha \
                 \"PC inteiro\""
            )));
        }
        let mut empacotador = Empacotador::novo().map_err(ErroAudio)?;
        let controle = Arc::new(Controle {
            parar: AtomicBool::new(false),
            estado: Mutex::new(EstadoCaptura::default()),
            ganho: AtomicU32::new(1.0f32.to_bits()),
        });
        let c = Arc::clone(&controle);
        let thread = thread::Builder::new()
            .name("captura-de-som".into())
            .spawn(move || {
                let mut nivel = Nivel::default();
                let mut limitador = Limitador::novo();
                let mut com_ganho: Vec<f32> = Vec::new();
                let mut entregar = |p: PacoteDeAudio| {
                    travar(&c.estado).pacotes += 1;
                    destino(p);
                };
                let resultado =
                    sistema::capturar(fonte, &c, &mut |amostras, tempo, interrompido| {
                        com_ganho.clear();
                        com_ganho.extend_from_slice(amostras);
                        let ganho = f32::from_bits(c.ganho.load(Ordering::Relaxed));
                        limitador.processar(&mut com_ganho, ganho);
                        empacotador.bloco(&com_ganho, tempo, interrompido, &mut entregar);
                        travar(&c.estado).nivel = nivel.medir(&com_ganho);
                    });
                empacotador.fechar(&mut entregar);
                if let Err(erro) = resultado {
                    let mut estado = travar(&c.estado);
                    estado.erro = Some(erro);
                    estado.nivel = 0.0;
                }
            })
            .map_err(|e| ErroAudio(e.to_string()))?;
        Ok(Self {
            controle,
            thread: Some(thread),
        })
    }

    pub fn estado(&self) -> EstadoCaptura {
        travar(&self.controle.estado).clone()
    }

    /// Ganho do som enviado, de 1 (100 %) a [`GANHO_MAXIMO`] (500 %), com limitador para não
    /// estourar. Pode mudar com a captura rodando.
    pub fn definir_ganho(&self, ganho: f32) {
        let ganho = if ganho.is_finite() { ganho } else { 1.0 };
        self.controle
            .ganho
            .store(ganho.clamp(1.0, GANHO_MAXIMO).to_bits(), Ordering::Relaxed);
    }
}

impl Drop for CapturaDeSom {
    fn drop(&mut self) {
        self.controle.parar.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Pico do som que cai devagar, como o medidor de volume do Windows.
#[derive(Default)]
struct Nivel {
    pico: f32,
    ultima: Option<Instant>,
}

impl Nivel {
    fn medir(&mut self, amostras: &[f32]) -> f32 {
        let agora = Instant::now();
        let passou = self
            .ultima
            .map_or(0.0, |t| agora.duration_since(t).as_secs_f32());
        self.ultima = Some(agora);
        let pico = amostras.iter().fold(0.0f32, |m, x| m.max(x.abs())).min(1.0);
        self.pico = pico.max(self.pico - passou * 1.5).max(0.0);
        self.pico
    }
}

/// Situação do som em quem assiste.
#[derive(Debug, Clone, Default)]
pub struct EstadoReproducao {
    /// Chegou som no último segundo.
    pub recebendo: bool,
    /// Quanto o som espera depois de chegar (ms): folga para a variação da rede mais o que
    /// for preciso para sair junto com a imagem.
    pub atraso_ms: Option<f64>,
    /// Problema com a caixa de som.
    pub erro: Option<String>,
    /// Volume do que está saindo agora (0 a 1).
    pub nivel: f32,
}

/// O que a thread da caixa de som e a rede compartilham.
pub(crate) struct Comum {
    sincronia: Mutex<Sincronia>,
    fila: Mutex<Fila>,
    decodificador: Mutex<Option<OpusDecoder>>,
    pcm: Mutex<Vec<f32>>,
    /// Volume (f32 em bits), de 0 a [`GANHO_MAXIMO`].
    volume: AtomicU32,
    limitador: Mutex<Limitador>,
    pub parar: AtomicBool,
    estado: Mutex<EstadoReproducao>,
    ultimo_som: Mutex<Option<Instant>>,
    nivel: Mutex<Nivel>,
    /// Quando existe, esta saída toca avisos em vez da transmissão.
    avisos: Option<avisos::Fila>,
}

impl Comum {
    fn novo() -> Self {
        Self {
            sincronia: Mutex::new(Sincronia::nova(Instant::now())),
            fila: Mutex::new(Fila::default()),
            decodificador: Mutex::new(OpusDecoder::new(TAXA as i32, CANAIS).ok()),
            pcm: Mutex::new(vec![0.0; MAXIMO_POR_PACOTE * CANAIS]),
            volume: AtomicU32::new(1.0f32.to_bits()),
            limitador: Mutex::new(Limitador::novo()),
            parar: AtomicBool::new(false),
            estado: Mutex::new(EstadoReproducao::default()),
            ultimo_som: Mutex::new(None),
            nivel: Mutex::new(Nivel::default()),
            avisos: None,
        }
    }

    fn som_chegou(&self, dados: &[u8], tempo_100ns: i64, chegada: Instant) {
        travar(&self.sincronia).som_chegou(tempo_100ns, chegada);
        *travar(&self.ultimo_som) = Some(chegada);
        let mut pcm = travar(&self.pcm);
        let amostras = match travar(&self.decodificador).as_mut() {
            Some(d) => d.decode(dados, MAXIMO_POR_PACOTE, &mut pcm).unwrap_or(0),
            None => 0,
        };
        if amostras > 0 {
            travar(&self.fila).inserir(amostra_de(tempo_100ns), pcm[..amostras * CANAIS].to_vec());
        }
    }

    /// Preenche `saida` (intercalada, estéreo, 48 kHz) com o som que deve ser ouvido a partir
    /// de `audivel_em` (quando a primeira amostra vai sair da caixa de som).
    pub fn preencher(&self, saida: &mut [f32], audivel_em: Instant) {
        if let Some(avisos) = &self.avisos {
            if !avisos.preencher(saida) {
                self.parar.store(true, Ordering::Relaxed);
            }
            return;
        }
        let alvo = travar(&self.sincronia)
            .tempo_do_som(audivel_em)
            .map(amostra_de);
        travar(&self.fila).ler(saida, alvo);
        let volume = f32::from_bits(self.volume.load(Ordering::Relaxed));
        travar(&self.limitador).processar(saida, volume);
        let nivel = travar(&self.nivel).medir(saida);
        travar(&self.estado).nivel = nivel;
    }

    pub fn definir_erro(&self, erro: Option<String>) {
        travar(&self.estado).erro = erro;
    }
}

/// Toca o som recebido na caixa de som padrão, sincronizado com a imagem. Para ao ser descartado.
pub struct Reprodutor {
    comum: Arc<Comum>,
    thread: Option<JoinHandle<()>>,
}

impl Default for Reprodutor {
    fn default() -> Self {
        Self::novo()
    }
}

impl Reprodutor {
    pub fn novo() -> Self {
        let comum = Arc::new(Comum::novo());
        let c = Arc::clone(&comum);
        let thread = thread::Builder::new()
            .name("caixa-de-som".into())
            .spawn(move || sistema::tocar(&c))
            .ok();
        Self { comum, thread }
    }

    /// Um pacote de som chegou (chamado na thread da rede).
    pub fn som_chegou(&self, dados: &[u8], tempo_100ns: i64, chegada: Instant) {
        self.comum.som_chegou(dados, tempo_100ns, chegada);
    }

    /// Um quadro de vídeo chegou (chamado na thread da rede): serve de referência para o som
    /// sair junto com a imagem.
    pub fn video_chegou(&self, tempo_100ns: i64, chegada: Instant) {
        travar(&self.comum.sincronia).video_chegou(tempo_100ns, chegada);
    }

    /// Volume de 0 (mudo) a [`GANHO_MAXIMO`] (500 %); acima de 1 um limitador evita estourar.
    pub fn definir_volume(&self, volume: f32) {
        let volume = if volume.is_finite() { volume } else { 1.0 };
        self.comum
            .volume
            .store(volume.clamp(0.0, GANHO_MAXIMO).to_bits(), Ordering::Relaxed);
    }

    pub fn estado(&self) -> EstadoReproducao {
        let agora = Instant::now();
        let mut estado = travar(&self.comum.estado).clone();
        estado.recebendo = travar(&self.comum.ultimo_som)
            .is_some_and(|t| agora.duration_since(t) < Duration::from_secs(1));
        if estado.recebendo {
            estado.atraso_ms = travar(&self.comum.sincronia).espera_ms(agora);
        }
        estado
    }
}

impl Drop for Reprodutor {
    fn drop(&mut self) {
        self.comum.parar.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    /// Codifica um tom de 440 Hz e manda os pacotes como se chegassem da rede 20 ms depois.
    fn pacotes_de_tom(segundos: usize, inicio: i64) -> Vec<PacoteDeAudio> {
        let mut e = Empacotador::novo().unwrap();
        let mut pacotes = Vec::new();
        let amostras: Vec<f32> = (0..TAXA as usize * segundos)
            .flat_map(|i| {
                let x = (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / TAXA as f32).sin() * 0.5;
                [x, x]
            })
            .collect();
        e.bloco(&amostras, inicio, false, &mut |p| pacotes.push(p));
        pacotes
    }

    #[test]
    fn som_recebido_sai_na_hora_marcada() {
        let comum = Comum::novo();
        let zero = Instant::now();
        // Relógio de quem transmite bem diferente do daqui.
        let inicio = 77_000_000_000;
        for (n, p) in pacotes_de_tom(1, inicio).iter().enumerate() {
            let chegada = zero + Duration::from_millis(20 * n as u64 + 20);
            comum.som_chegou(&p.dados, p.tempo_100ns, chegada);
        }
        // Pacotes chegam 20 ms depois; o som espera mais 30 ms de folga: o começo do tom sai em
        // zero + 50 ms. Antes disso, silêncio.
        let mut saida = vec![0.0; 480 * CANAIS];
        comum.preencher(&mut saida, zero + Duration::from_millis(30));
        assert!(saida.iter().all(|x| *x == 0.0));
        let mut saida = vec![0.0; 4_800 * CANAIS];
        comum.preencher(&mut saida, zero + Duration::from_millis(100));
        let pico = saida.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(pico > 0.3, "pico {pico}");
        assert!(travar(&comum.estado).nivel > 0.3);
        // Volume 500 %: bem mais alto, mas sem passar do limiar.
        comum.volume.store(5.0f32.to_bits(), Ordering::Relaxed);
        comum.preencher(&mut saida, zero + Duration::from_millis(200));
        let alto = saida.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(
            alto > pico && alto <= LIMIAR,
            "pico {pico}, com 500 % {alto}"
        );
        // Volume zero: silêncio.
        comum.volume.store(0.0f32.to_bits(), Ordering::Relaxed);
        comum.preencher(&mut saida, zero + Duration::from_millis(200));
        assert!(saida.iter().all(|x| *x == 0.0));
    }
}
