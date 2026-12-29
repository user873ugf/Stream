//! Som no Windows com o WASAPI.
//!
//! - Som de um aplicativo: "loopback de processo" (`ActivateAudioInterfaceAsync` com
//!   `VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK`), que pega só o que o processo (e os filhos dele)
//!   toca, em qualquer saída de som. Existe a partir do Windows 10 versão 2004 (build 19041).
//! - PC inteiro: o mesmo recurso no modo "tudo menos este processo", excluindo o próprio Stream
//!   (assim o som de quem assiste no mesmo PC não volta para a transmissão). Em versões antigas,
//!   o loopback clássico da saída de som padrão.
//! - Reprodução: cliente WASAPI compartilhado na saída padrão, com o Windows convertendo o
//!   formato (`AUTOCONVERTPCM`).
//!
//! Captura e reprodução usam 48 kHz, estéreo, 16 bits; o Windows converte do formato da placa.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use ::windows::Wdk::System::SystemServices::RtlGetVersion;
use ::windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use ::windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    ActivateAudioInterfaceAsync, AudioSessionStateActive, DEVICE_STATE_ACTIVE,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    IAudioRenderClient, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    MMDeviceEnumerator, PROCESS_LOOPBACK_MODE, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVE_FORMAT_PCM, WAVEFORMATEX, eConsole, eRender,
};
use ::windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use ::windows::Win32::System::Com::{
    BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use ::windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use ::windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use ::windows::Win32::System::Threading::{
    CreateEventW, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW, WaitForSingleObject,
};
use ::windows::Win32::System::Variant::VT_BLOB;
use ::windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
use ::windows::core::{HRESULT, IUnknown, Interface, PWSTR, Ref, implement};

use stream_core::nome_amigavel;

use crate::{AppComSom, CANAIS, Comum, Controle, ErroAudio, FonteDeSom, TAXA, travar};

/// Primeira versão com loopback de processo (Windows 10 versão 2004).
const BUILD_DO_LOOPBACK_DE_PROCESSO: u32 = 19041;

/// Buffer pedido ao Windows na captura (200 ms).
const BUFFER_DA_CAPTURA_100NS: i64 = 2_000_000;

/// Buffer da caixa de som (100 ms) e quanto dele manter cheio (40 ms).
const BUFFER_DA_SAIDA_100NS: i64 = 1_000_000;
const SAIDA_CHEIA: u32 = TAXA * 40 / 1000;

/// Bytes por amostra (16 bits) vezes canais.
const BYTES_POR_QUADRO: usize = 2 * CANAIS;

pub fn suportado() -> bool {
    true
}

/// Número do build do Windows (19045 = Windows 10 22H2, 22631 = Windows 11 23H2...).
fn build_do_windows() -> u32 {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` é um OSVERSIONINFOW com o tamanho preenchido, como a função pede. Ao
    // contrário de GetVersionEx, RtlGetVersion devolve a versão real.
    let status = unsafe { RtlGetVersion(&mut info) };
    if status.is_ok() {
        info.dwBuildNumber
    } else {
        0
    }
}

pub fn suporta_som_de_aplicativo() -> bool {
    build_do_windows() >= BUILD_DO_LOOPBACK_DE_PROCESSO
}

/// Formato pedido ao Windows: 48 kHz, estéreo, 16 bits.
fn formato() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: CANAIS as u16,
        nSamplesPerSec: TAXA,
        nAvgBytesPerSec: TAXA * BYTES_POR_QUADRO as u32,
        nBlockAlign: BYTES_POR_QUADRO as u16,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

fn texto(e: ::windows::core::Error) -> String {
    let mensagem = e.message();
    if mensagem.is_empty() {
        format!("código {:#010x}", e.code().0)
    } else {
        format!("{mensagem} ({:#010x})", e.code().0)
    }
}

/// COM no modo multithread enquanto a thread usa o som.
struct Com {
    /// O CoInitializeEx deu certo (S_OK ou S_FALSE) e precisa do CoUninitialize no fim.
    iniciado: bool,
}

impl Com {
    fn iniciar() -> Self {
        // SAFETY: sem ponteiros; se a thread já tiver COM em outro modo, o erro é ignorado e o
        // WASAPI continua funcionando (ele não exige um modo específico).
        let iniciado = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        Com { iniciado }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.iniciado {
            // SAFETY: par do CoInitializeEx que deu certo acima, na mesma thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Evento do Windows fechado ao sair de escopo.
struct Evento(HANDLE);

impl Evento {
    fn novo() -> Result<Self, String> {
        // SAFETY: sem atributos nem nome; o handle devolvido é fechado no Drop.
        unsafe { CreateEventW(None, false, false, None) }
            .map(Evento)
            .map_err(texto)
    }

    fn esperar(&self, ms: u32) {
        // SAFETY: o handle é um evento válido enquanto `self` existe.
        let _ = unsafe { WaitForSingleObject(self.0, ms) };
    }
}

impl Drop for Evento {
    fn drop(&mut self) {
        // SAFETY: handle criado em `novo` e ainda não fechado.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Agora, no relógio de alta precisão do Windows, em unidades de 100 ns (o mesmo relógio dos
/// quadros da captura de tela e do momento que o WASAPI dá para cada bloco de som).
fn agora_100ns() -> i64 {
    let mut contador = 0i64;
    let mut frequencia = 0i64;
    // SAFETY: as duas funções só escrevem no i64 passado.
    let ok = unsafe {
        QueryPerformanceCounter(&mut contador).is_ok()
            && QueryPerformanceFrequency(&mut frequencia).is_ok()
    };
    if !ok || frequencia <= 0 {
        return 0;
    }
    (i128::from(contador) * 10_000_000 / i128::from(frequencia)) as i64
}

fn nome_do_processo(pid: u32) -> Option<String> {
    // SAFETY: abre o processo só para consulta; o handle é fechado logo abaixo. O buffer
    // tem o tamanho informado em `tamanho`.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 1024];
        let mut tamanho = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut tamanho,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok {
            return None;
        }
        let caminho = String::from_utf16_lossy(&buffer[..tamanho as usize]);
        Some(nome_amigavel(&caminho))
    }
}

pub fn processo_da_janela(janela: isize) -> Option<(u32, String)> {
    let mut pid = 0u32;
    // SAFETY: só passa o HWND e um u32 para receber o número do processo; uma janela que não
    // existe mais devolve 0.
    unsafe { GetWindowThreadProcessId(HWND(janela as *mut _), Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    let nome = nome_do_processo(pid).unwrap_or_else(|| format!("processo {pid}"));
    Some((pid, nome))
}

pub fn listar_aplicativos() -> Result<Vec<AppComSom>, ErroAudio> {
    // Numa thread própria: a thread da interface já tem COM em outro modo (o do arrastar e soltar).
    std::thread::spawn(|| {
        let _com = Com::iniciar();
        listar_sessoes().map_err(|e| ErroAudio(texto(e)))
    })
    .join()
    .unwrap_or_else(|_| Err(ErroAudio("a lista de aplicativos falhou".into())))
}

/// Sessões de som de todas as saídas ativas, uma por processo.
fn listar_sessoes() -> ::windows::core::Result<Vec<AppComSom>> {
    let eu = std::process::id();
    let mut apps: Vec<AppComSom> = Vec::new();
    // SAFETY: chamadas COM comuns com objetos válidos devolvidos pelas próprias chamadas; a
    // thread tem COM iniciado (`listar_aplicativos`).
    unsafe {
        let enumerador: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let saidas = enumerador.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..saidas.GetCount()? {
            let Ok(saida) = saidas.Item(i) else { continue };
            let Ok(gerente) = saida.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(sessoes) = gerente.GetSessionEnumerator() else {
                continue;
            };
            for j in 0..sessoes.GetCount().unwrap_or(0) {
                let Ok(sessao) = sessoes.GetSession(j) else {
                    continue;
                };
                let Ok(sessao2) = sessao.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                // 0 = sons do sistema.
                let pid = sessao2.GetProcessId().unwrap_or(0);
                if pid == 0 || pid == eu {
                    continue;
                }
                let tocando = sessao
                    .GetState()
                    .is_ok_and(|s| s == AudioSessionStateActive);
                match apps.iter_mut().find(|a| a.pid == pid) {
                    Some(app) => app.tocando |= tocando,
                    None => {
                        let Some(nome) = nome_do_processo(pid) else {
                            continue;
                        };
                        apps.push(AppComSom { pid, nome, tocando });
                    }
                }
            }
        }
    }
    Ok(apps)
}

/// Aviso de que a interface de som pedida a `ActivateAudioInterfaceAsync` está pronta.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct AoAtivar {
    pronto: Arc<(Mutex<bool>, Condvar)>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for AoAtivar_Impl {
    fn ActivateCompleted(
        &self,
        _operacao: Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> ::windows::core::Result<()> {
        let (pronto, aviso) = &*self.pronto;
        *travar(pronto) = true;
        aviso.notify_all();
        Ok(())
    }
}

/// Cliente de som que capta só um processo (e os filhos), ou tudo menos ele.
fn ativar_loopback_de_processo(
    pid: u32,
    modo: PROCESS_LOOPBACK_MODE,
) -> Result<IAudioClient, String> {
    // Numa caixa: se o Windows não responder no prazo, ele ainda pode ler os parâmetros depois,
    // e aí a caixa é abandonada em vez de solta.
    let parametros = Box::new(AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: modo,
            },
        },
    });
    // O PROPVARIANT só aponta para `parametros`; não é dono de nada. O `Drop` do PROPVARIANT do
    // crate `windows` chama PropVariantClear, que num VT_BLOB libera `pBlobData` com
    // CoTaskMemFree: com um ponteiro que não veio do CoTaskMemAlloc, isso corrompe a memória e o
    // app fecha (0xc0000374). Por isso ele nunca é solto (ManuallyDrop).
    let propriedade = std::mem::ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: &*parametros as *const _ as *mut u8,
                    },
                },
            }),
        },
    });
    let pronto = Arc::new((Mutex::new(false), Condvar::new()));
    let aviso: IActivateAudioInterfaceCompletionHandler = AoAtivar {
        pronto: Arc::clone(&pronto),
    }
    .into();
    // SAFETY: `propriedade` e `parametros` vivem até a resposta chegar (esperada logo abaixo; sem
    // resposta, `parametros` é abandonado); o aviso é um objeto COM nosso, mantido vivo pela
    // própria operação.
    let operacao = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*propriedade),
            &aviso,
        )
    }
    .map_err(texto)?;
    {
        let (feito, sinal) = &*pronto;
        let mut feito = travar(feito);
        let prazo = Instant::now() + Duration::from_secs(5);
        while !*feito {
            let resta = prazo.saturating_duration_since(Instant::now());
            if resta.is_zero() {
                Box::leak(parametros);
                return Err("o Windows não respondeu ao pedido de som".into());
            }
            feito = sinal
                .wait_timeout(feito, resta)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
    let mut resultado = HRESULT(0);
    let mut interface: Option<IUnknown> = None;
    // SAFETY: a operação terminou (aviso recebido); os dois ponteiros são locais.
    unsafe { operacao.GetActivateResult(&mut resultado, &mut interface) }.map_err(texto)?;
    resultado.ok().map_err(texto)?;
    interface
        .ok_or_else(|| "o Windows não devolveu o cliente de som".to_string())?
        .cast::<IAudioClient>()
        .map_err(texto)
}

/// Cliente de som da saída padrão (para o loopback clássico e para tocar).
fn cliente_da_saida_padrao() -> ::windows::core::Result<IAudioClient> {
    // SAFETY: chamadas COM comuns; a thread tem COM iniciado.
    unsafe {
        let enumerador: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let saida = enumerador.GetDefaultAudioEndpoint(eRender, eConsole)?;
        saida.Activate::<IAudioClient>(CLSCTX_ALL, None)
    }
}

/// Abre o cliente de captura certo para a fonte e diz o que ele capta.
/// O `bool` diz se o som do próprio Stream também entra.
fn abrir_captura(fonte: FonteDeSom) -> Result<(IAudioClient, String, bool), String> {
    match fonte {
        FonteDeSom::Aplicativo { pid } => {
            let nome = nome_do_processo(pid).unwrap_or_else(|| format!("processo {pid}"));
            let cliente =
                ativar_loopback_de_processo(pid, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE)
                    .map_err(|e| format!("não deu para pegar o som de {nome}: {e}"))?;
            Ok((cliente, nome, false))
        }
        FonteDeSom::PcInteiro => {
            if suporta_som_de_aplicativo()
                && let Ok(cliente) = ativar_loopback_de_processo(
                    std::process::id(),
                    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
                )
            {
                return Ok((cliente, String::new(), false));
            }
            let cliente = cliente_da_saida_padrao()
                .map_err(|e| format!("não deu para abrir a saída de som: {}", texto(e)))?;
            Ok((cliente, String::new(), true))
        }
    }
}

pub fn capturar(
    fonte: FonteDeSom,
    controle: &Controle,
    ao_capturar: &mut dyn FnMut(&[f32], i64, bool),
) -> Result<(), String> {
    let _com = Com::iniciar();
    let evento = Evento::novo()?;
    // Primeiro com o Windows convertendo para 48 kHz/16 bits; se recusar, de novo (num cliente
    // novo: um cliente só aceita uma tentativa) sem a conversão, que o loopback de processo
    // dispensa por já entregar no formato pedido.
    let (cliente, descricao, inclui_o_stream) = abrir_captura(fonte)?;
    let conversao = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    let (cliente, captura) = match iniciar_captura(&cliente, &evento, conversao) {
        Ok(captura) => (cliente, captura),
        Err(_) => {
            let (cliente, _, _) = abrir_captura(fonte)?;
            let captura = iniciar_captura(&cliente, &evento, 0)
                .map_err(|e| format!("o Windows recusou o formato do som: {e}"))?;
            (cliente, captura)
        }
    };
    {
        let mut estado = travar(&controle.estado);
        estado.descricao = descricao;
        estado.inclui_o_stream = inclui_o_stream;
    }

    let mut amostras: Vec<f32> = Vec::new();
    let resultado = loop {
        if controle.parar.load(Ordering::Relaxed) {
            break Ok(());
        }
        // O loopback clássico não avisa quando nada toca: o prazo faz a vez de um relógio.
        evento.esperar(10);
        if let Err(e) = ler_pacotes(&captura, &mut amostras, ao_capturar) {
            break Err(format!("a captura de som parou: {}", texto(e)));
        }
    };
    // SAFETY: cliente iniciado acima.
    let _ = unsafe { cliente.Stop() };
    resultado
}

/// Prepara e inicia um cliente de captura em loopback, avisando `evento` quando houver som.
fn iniciar_captura(
    cliente: &IAudioClient,
    evento: &Evento,
    conversao: u32,
) -> Result<IAudioCaptureClient, String> {
    let formato = formato();
    // SAFETY: `formato` vive durante a chamada; o evento vive mais que o cliente (quem chama
    // descarta o cliente antes). O serviço de captura vem do próprio cliente.
    unsafe {
        cliente
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | conversao,
                BUFFER_DA_CAPTURA_100NS,
                0,
                &formato,
                None,
            )
            .map_err(texto)?;
        cliente.SetEventHandle(evento.0).map_err(texto)?;
        let captura = cliente.GetService().map_err(texto)?;
        cliente.Start().map_err(texto)?;
        Ok(captura)
    }
}

/// Lê tudo o que o Windows tem pronto.
fn ler_pacotes(
    captura: &IAudioCaptureClient,
    amostras: &mut Vec<f32>,
    ao_capturar: &mut dyn FnMut(&[f32], i64, bool),
) -> ::windows::core::Result<()> {
    loop {
        // SAFETY: serviço de captura válido.
        if unsafe { captura.GetNextPacketSize() }? == 0 {
            return Ok(());
        }
        let mut dados: *mut u8 = std::ptr::null_mut();
        let mut quadros = 0u32;
        let mut bandeiras = 0u32;
        let mut qpc = 0u64;
        // SAFETY: todos os ponteiros são locais; o buffer devolvido vale até ReleaseBuffer.
        unsafe {
            captura.GetBuffer(
                &mut dados,
                &mut quadros,
                &mut bandeiras,
                None,
                Some(&mut qpc),
            )?;
        }
        let n = quadros as usize * CANAIS;
        amostras.clear();
        if bandeiras & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || dados.is_null() {
            amostras.resize(n, 0.0);
        } else {
            // SAFETY: o Windows entregou `quadros` quadros no formato pedido (16 bits, estéreo),
            // ou seja, `n` amostras i16 a partir de `dados`, válidas até ReleaseBuffer.
            let pcm = unsafe { std::slice::from_raw_parts(dados as *const i16, n) };
            amostras.extend(pcm.iter().map(|&x| f32::from(x) / 32_768.0));
        }
        // SAFETY: devolve exatamente o que foi lido.
        unsafe { captura.ReleaseBuffer(quadros) }?;
        // O momento da primeira amostra vem no relógio de alta precisão (100 ns). Se o Windows
        // não informar (ou vier um valor absurdo), estima a partir de agora.
        let agora = agora_100ns();
        let estimado = agora - crate::amostras_em_100ns(quadros as usize);
        let tempo = match i64::try_from(qpc) {
            Ok(t) if t > 0 && (t - estimado).abs() < 10_000_000 => t,
            _ => estimado,
        };
        let interrompido = bandeiras & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
        if quadros > 0 {
            ao_capturar(amostras, tempo, interrompido);
        }
    }
}

/// Thread da caixa de som: toca até `comum.parar`, reabrindo a saída se ela sumir (fone
/// desconectado, placa trocada).
pub fn tocar(comum: &Comum) {
    let _com = Com::iniciar();
    while !comum.parar.load(Ordering::Relaxed) {
        match tocar_na_saida_padrao(comum) {
            Ok(()) => {}
            Err(e) => {
                comum.definir_erro(Some(e));
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

fn tocar_na_saida_padrao(comum: &Comum) -> Result<(), String> {
    let cliente =
        cliente_da_saida_padrao().map_err(|e| format!("sem caixa de som: {}", texto(e)))?;
    let formato = formato();
    let evento = Evento::novo()?;
    // SAFETY: como na captura: `formato` vive durante a chamada e o evento vive mais que o
    // cliente.
    let (saida, tamanho, latencia): (IAudioRenderClient, u32, i64) = unsafe {
        cliente
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                BUFFER_DA_SAIDA_100NS,
                0,
                &formato,
                None,
            )
            .map_err(|e| format!("a caixa de som recusou o formato: {}", texto(e)))?;
        cliente.SetEventHandle(evento.0).map_err(texto)?;
        let saida = cliente.GetService().map_err(texto)?;
        let tamanho = cliente.GetBufferSize().map_err(texto)?;
        let latencia = cliente.GetStreamLatency().unwrap_or(0);
        cliente.Start().map_err(texto)?;
        (saida, tamanho, latencia)
    };
    comum.definir_erro(None);
    let latencia = Duration::from_nanos(latencia.max(0) as u64 * 100);
    let mut pcm: Vec<f32> = Vec::new();
    let resultado = loop {
        if comum.parar.load(Ordering::Relaxed) {
            break Ok(());
        }
        evento.esperar(20);
        // SAFETY: cliente iniciado acima.
        let ocupado = match unsafe { cliente.GetCurrentPadding() } {
            Ok(n) => n,
            Err(e) => break Err(format!("a caixa de som parou: {}", texto(e))),
        };
        let quadros = SAIDA_CHEIA.min(tamanho).saturating_sub(ocupado);
        if quadros == 0 {
            continue;
        }
        // O primeiro quadro escrito agora sai depois do que já está no buffer.
        let audivel_em = Instant::now()
            + latencia
            + Duration::from_nanos(u64::from(ocupado) * 1_000_000_000 / u64::from(TAXA));
        pcm.resize(quadros as usize * CANAIS, 0.0);
        comum.preencher(&mut pcm, audivel_em);
        // SAFETY: pede `quadros` quadros (cabem: `ocupado + quadros <= tamanho`); o buffer
        // devolvido tem `quadros × 4` bytes (16 bits, estéreo) e vale até ReleaseBuffer.
        let escrito = unsafe {
            saida.GetBuffer(quadros).and_then(|dados| {
                let destino =
                    std::slice::from_raw_parts_mut(dados as *mut i16, quadros as usize * CANAIS);
                for (d, x) in destino.iter_mut().zip(&pcm) {
                    *d = (x.clamp(-1.0, 1.0) * 32_767.0) as i16;
                }
                saida.ReleaseBuffer(quadros, 0)
            })
        };
        if let Err(e) = escrito {
            break Err(format!("a caixa de som parou: {}", texto(e)));
        }
    };
    // SAFETY: cliente iniciado acima.
    let _ = unsafe { cliente.Stop() };
    resultado
}
